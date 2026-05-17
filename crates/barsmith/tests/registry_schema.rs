use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

const REGISTRY_SCHEMA_VERSION: u64 = 3;

#[test]
fn tracked_registry_records_match_current_schema() {
    let root = workspace_root();
    let registry_dir = root.join("runs/registry");
    let records = collect_json_files(&registry_dir).expect("registry records should be readable");

    assert!(
        !records.is_empty(),
        "runs/registry should contain at least one tracked example record"
    );

    for path in records {
        let raw = fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
        let value: Value = serde_json::from_str(&raw)
            .unwrap_or_else(|err| panic!("invalid JSON in {}: {err}", path.display()));
        validate_common_record(&path, &value);
        match value.get("run_kind").and_then(Value::as_str) {
            Some("comb") => validate_comb_record(&path, &value),
            Some("data") => validate_data_record(&path, &value),
            Some("forward-test") => validate_forward_record(&path, &value),
            other => panic!("{} has unsupported run_kind {other:?}", path.display()),
        }
    }
}

fn validate_common_record(path: &Path, value: &Value) {
    assert_eq!(
        value.get("schema_version").and_then(Value::as_u64),
        Some(REGISTRY_SCHEMA_VERSION),
        "{} should use registry schema version {REGISTRY_SCHEMA_VERSION}",
        path.display()
    );

    for field in [
        "run_kind",
        "run_id",
        "dataset_id",
        "started_at",
        "completed_at",
        "run_path",
        "command_sha256",
        "checksum_file",
        "git_dirty",
        "git_status_sha256",
    ] {
        assert!(
            value.get(field).is_some(),
            "{} is missing required field {field}",
            path.display()
        );
    }

    let run_path = value
        .get("run_path")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        !run_path.starts_with('/') && !run_path.contains(".."),
        "{} should store a portable run_path, got {run_path:?}",
        path.display()
    );
    assert!(
        !raw_json_contains_private_path(value),
        "{} should not store private local paths",
        path.display()
    );
    assert!(
        value
            .get("git_dirty")
            .is_some_and(|value| value.is_boolean() || value.is_null()),
        "{} should store git_dirty as bool or null",
        path.display()
    );
    assert!(
        value
            .get("git_status_sha256")
            .is_some_and(|value| value.is_string() || value.is_null()),
        "{} should store git_status_sha256 as string or null",
        path.display()
    );
}

fn validate_comb_record(path: &Path, value: &Value) {
    for field in [
        "target",
        "direction",
        "position_sizing",
        "stop_distance_unit",
        "risk_model",
        "top_calmar",
        "top_total_r",
    ] {
        assert!(
            value.get(field).is_some(),
            "{} is missing comb registry field {field}",
            path.display()
        );
    }
}

fn validate_data_record(path: &Path, value: &Value) {
    for field in ["command", "status", "manifest_sha256", "summary_report"] {
        assert!(
            value.get(field).is_some(),
            "{} is missing data registry field {field}",
            path.display()
        );
    }
}

fn validate_forward_record(path: &Path, value: &Value) {
    for field in [
        "target",
        "cutoff",
        "prepared_sha256",
        "formulas_sha256",
        "position_sizing",
        "stop_distance_unit",
        "risk_model",
        "workflow_status",
        "strict_protocol",
        "artifact_files",
    ] {
        assert!(
            value.get(field).is_some(),
            "{} is missing forward-test registry field {field}",
            path.display()
        );
    }
}

fn raw_json_contains_private_path(value: &Value) -> bool {
    let raw = value.to_string();
    raw.contains("/Users/") || raw.contains("personal/algotrade") || raw.contains("../algotrade")
}

fn collect_json_files(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    collect_json_files_inner(dir, &mut files)?;
    files.sort();
    Ok(files)
}

fn collect_json_files_inner(dir: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_json_files_inner(&path, files)?;
        } else if path.extension().is_some_and(|ext| ext == "json") {
            files.push(path);
        }
    }
    Ok(())
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("barsmith should live under the workspace root")
        .to_path_buf()
}
