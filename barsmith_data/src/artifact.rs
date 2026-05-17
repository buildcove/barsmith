use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, Utc};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::validate::ValidationStatus;

#[derive(Debug, Clone)]
pub struct DataRunPaths {
    pub artifact_dir: PathBuf,
    pub registry_path: PathBuf,
    pub reports_dir: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
pub struct CommandRecord {
    pub schema_version: u32,
    pub command: String,
    pub dataset_id: String,
    pub run_id: String,
    pub created_at: DateTime<Utc>,
    pub git_sha: Option<String>,
    pub git_short_sha: Option<String>,
    pub git_dirty: Option<bool>,
    pub git_status_sha256: Option<String>,
    pub force_run: bool,
    pub previous_artifact_sha256: Option<String>,
    pub argv: Vec<String>,
    pub command_line: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DataRegistryRecord {
    pub schema_version: u32,
    pub run_kind: &'static str,
    pub command: String,
    pub dataset_id: String,
    pub run_id: String,
    pub status: ValidationStatus,
    pub started_at: DateTime<Utc>,
    pub completed_at: DateTime<Utc>,
    pub git_sha: Option<String>,
    pub git_short_sha: Option<String>,
    pub git_dirty: Option<bool>,
    pub git_status_sha256: Option<String>,
    pub run_path: String,
    pub command_sha256: String,
    pub checksum_file: String,
    pub manifest_sha256: Option<String>,
    pub summary_report: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SourceFingerprint {
    pub label: String,
    pub sha256: String,
    pub bytes: u64,
}

pub fn data_run_paths(
    runs_root: &Path,
    registry_dir: &Path,
    dataset_id: &str,
    run_id: &str,
) -> DataRunPaths {
    let artifact_dir = runs_root.join("data").join(dataset_id).join(run_id);
    let registry_path = registry_dir
        .join("data")
        .join(dataset_id)
        .join(format!("{run_id}.json"));
    let reports_dir = artifact_dir.join("reports");
    DataRunPaths {
        artifact_dir,
        registry_path,
        reports_dir,
    }
}

pub fn prepare_start_files(
    paths: &DataRunPaths,
    command: &str,
    dataset_id: &str,
    run_id: &str,
    force_run: bool,
    argv: &[String],
) -> Result<CommandRecord> {
    let dataset_id = validate_path_segment("dataset-id", dataset_id)?;
    let run_id = validate_path_segment("run-id", run_id)?;
    let previous_artifact_sha256 = existing_artifact_hash(&paths.artifact_dir)?;
    if previous_artifact_sha256.is_some() && !force_run {
        return Err(anyhow!(
            "{} already contains data-run artifacts. Pass --force-run to replace that run id.",
            paths.artifact_dir.display()
        ));
    }

    fs::create_dir_all(&paths.reports_dir)
        .with_context(|| format!("failed to create {}", paths.reports_dir.display()))?;
    let git_status = git_status_porcelain();
    let record = CommandRecord {
        schema_version: 1,
        command: command.to_string(),
        dataset_id,
        run_id,
        created_at: Utc::now(),
        git_sha: git_rev_parse(["rev-parse", "HEAD"]),
        git_short_sha: git_rev_parse(["rev-parse", "--short", "HEAD"]),
        git_dirty: git_status.as_ref().map(|status| !status.trim().is_empty()),
        git_status_sha256: git_status
            .as_ref()
            .map(|status| sha256_bytes(status.as_bytes())),
        force_run,
        previous_artifact_sha256,
        argv: argv.to_vec(),
        command_line: shell_join(argv),
    };
    write_text_atomic(
        &paths.artifact_dir.join("command.txt"),
        &record.command_line,
    )?;
    write_json_atomic(&paths.artifact_dir.join("command.json"), &record)?;
    Ok(record)
}

pub fn write_registry_record(
    paths: &DataRunPaths,
    command: &CommandRecord,
    status: ValidationStatus,
) -> Result<()> {
    let manifest_path = paths.artifact_dir.join("manifest.json");
    let record = DataRegistryRecord {
        schema_version: 3,
        run_kind: "data",
        command: command.command.clone(),
        dataset_id: command.dataset_id.clone(),
        run_id: command.run_id.clone(),
        status,
        started_at: command.created_at,
        completed_at: Utc::now(),
        git_sha: command.git_sha.clone(),
        git_short_sha: command.git_short_sha.clone(),
        git_dirty: command.git_dirty,
        git_status_sha256: command.git_status_sha256.clone(),
        run_path: path_for_json(&paths.artifact_dir),
        command_sha256: sha256_bytes(command.command_line.as_bytes()),
        checksum_file: "checksums.sha256".to_string(),
        manifest_sha256: manifest_path
            .exists()
            .then(|| hash_file_lossy(&manifest_path)),
        summary_report: path_for_json(&paths.reports_dir.join("summary.md")),
    };
    write_json_atomic(&paths.registry_path, &record)
}

pub fn fingerprint_file(path: &Path) -> Result<SourceFingerprint> {
    let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    Ok(SourceFingerprint {
        label: path_for_json(path),
        sha256: sha256_bytes(&bytes),
        bytes: bytes.len() as u64,
    })
}

pub fn fingerprint_path(path: &Path) -> Result<SourceFingerprint> {
    if path.is_file() {
        return fingerprint_file(path);
    }
    if !path.is_dir() {
        return Err(anyhow!("{} is not a file or directory", path.display()));
    }

    let mut entries = Vec::new();
    collect_files(path, &mut entries)?;
    entries.sort();
    let mut hasher = Sha256::new();
    let mut total_bytes = 0_u64;
    for entry in entries {
        let rel = entry.strip_prefix(path).unwrap_or(&entry);
        hasher.update(path_for_json(rel).as_bytes());
        let bytes = fs::read(&entry)?;
        total_bytes += bytes.len() as u64;
        hasher.update(Sha256::digest(&bytes));
    }
    Ok(SourceFingerprint {
        label: path_for_json(path),
        sha256: hex::encode(hasher.finalize()),
        bytes: total_bytes,
    })
}

pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let tmp_path = path.with_extension("json.tmp");
    let payload = serde_json::to_vec_pretty(value)?;
    fs::write(&tmp_path, payload)
        .with_context(|| format!("failed to write {}", tmp_path.display()))?;
    fs::rename(&tmp_path, path).with_context(|| format!("failed to replace {}", path.display()))
}

pub fn write_text_atomic(path: &Path, value: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let tmp_path = path.with_extension("tmp");
    fs::write(&tmp_path, value)
        .with_context(|| format!("failed to write {}", tmp_path.display()))?;
    fs::rename(&tmp_path, path).with_context(|| format!("failed to replace {}", path.display()))
}

pub fn copy_file_atomic(source: &Path, destination: &Path) -> Result<()> {
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let tmp_path = destination.with_extension("tmp");
    fs::copy(source, &tmp_path).with_context(|| {
        format!(
            "failed to copy {} to {}",
            source.display(),
            tmp_path.display()
        )
    })?;
    fs::rename(&tmp_path, destination)
        .with_context(|| format!("failed to replace {}", destination.display()))
}

pub fn write_checksums(paths: &DataRunPaths) -> Result<()> {
    let mut files = Vec::new();
    collect_files(&paths.artifact_dir, &mut files)?;
    files
        .retain(|path| path.file_name().and_then(|name| name.to_str()) != Some("checksums.sha256"));
    files.sort();
    let mut lines = String::new();
    for path in files {
        let hash = hash_file_lossy(&path);
        let rel = path.strip_prefix(&paths.artifact_dir).unwrap_or(&path);
        lines.push_str(&format!("{hash}  {}\n", path_for_json(rel)));
    }
    write_text_atomic(&paths.artifact_dir.join("checksums.sha256"), &lines)
}

pub fn path_for_json(path: &Path) -> String {
    path.components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

pub fn sanitize_segment(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last_was_sep = false;
    for ch in raw.trim().chars() {
        let normalized = if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
            ch.to_ascii_lowercase()
        } else {
            '_'
        };
        if normalized == '_' {
            if !last_was_sep {
                out.push('_');
            }
            last_was_sep = true;
        } else {
            out.push(normalized);
            last_was_sep = false;
        }
    }
    let trimmed = out.trim_matches(['_', '.', '-']).to_string();
    if trimmed.is_empty() {
        "run".to_string()
    } else {
        trimmed
    }
}

pub fn dataset_id_from_path(path: &Path) -> String {
    path.file_stem()
        .and_then(|value| value.to_str())
        .map(sanitize_segment)
        .unwrap_or_else(|| "dataset".to_string())
}

pub fn default_run_id(prefix: &str) -> String {
    let now = Utc::now();
    format!(
        "{}_{}t{}z",
        sanitize_segment(prefix),
        now.format("%Y%m%d"),
        now.format("%H%M%S")
    )
}

fn shell_join(argv: &[String]) -> String {
    argv.iter()
        .map(|arg| {
            if arg
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || "-_./:=,+".contains(ch))
            {
                arg.clone()
            } else {
                format!("'{}'", arg.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn git_rev_parse<const N: usize>(args: [&str; N]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if value.is_empty() { None } else { Some(value) }
}

fn git_status_porcelain() -> Option<String> {
    let output = Command::new("git")
        .args(["status", "--porcelain=v1", "--untracked-files=all"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).to_string())
}

fn collect_files(path: &Path, output: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, output)?;
        } else if path.is_file() {
            output.push(path);
        }
    }
    Ok(())
}

fn existing_artifact_hash(path: &Path) -> Result<Option<String>> {
    if !path.exists() {
        return Ok(None);
    }
    if !path.is_dir() {
        return Err(anyhow!(
            "{} exists but is not a data-run directory",
            path.display()
        ));
    }
    let mut files = Vec::new();
    collect_files(path, &mut files)?;
    if files.is_empty() {
        Ok(None)
    } else {
        Ok(Some(fingerprint_path(path)?.sha256))
    }
}

fn validate_path_segment(label: &str, raw: &str) -> Result<String> {
    let normalized = sanitize_segment(raw);
    if normalized != raw {
        return Err(anyhow!(
            "{label} '{raw}' is not path-safe; use '{normalized}'"
        ));
    }
    Ok(normalized)
}

fn hash_file_lossy(path: &Path) -> String {
    fs::read(path)
        .map(|bytes| sha256_bytes(&bytes))
        .unwrap_or_else(|_| "unavailable".to_string())
}

pub fn sha256_bytes(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
