use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow};
use csv::WriterBuilder;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParentDirSync {
    Sync,
    Skip,
}

pub fn write_json_pretty<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(value)?;
    write_bytes(path, &bytes, ParentDirSync::Sync)
}

pub fn write_text(path: &Path, text: impl AsRef<str>) -> Result<()> {
    write_bytes(path, text.as_ref().as_bytes(), ParentDirSync::Sync)
}

pub fn write_bytes(path: &Path, bytes: &[u8], parent_sync: ParentDirSync) -> Result<()> {
    write_file(path, parent_sync, |mut file, _tmp_path| {
        file.write_all(bytes)?;
        Ok(file)
    })
}

pub fn write_csv<F>(
    path: &Path,
    builder: WriterBuilder,
    write_records: F,
    parent_sync: ParentDirSync,
) -> Result<()>
where
    F: FnOnce(&mut csv::Writer<File>) -> Result<()>,
{
    write_file(path, parent_sync, |file, _tmp_path| {
        let mut writer = builder.from_writer(file);
        write_records(&mut writer)?;
        writer.flush()?;
        writer
            .into_inner()
            .map_err(|error| anyhow!(error.into_error()))
    })
}

pub fn write_file<F>(path: &Path, parent_sync: ParentDirSync, write_file: F) -> Result<()>
where
    F: FnOnce(File, &Path) -> Result<File>,
{
    let (tmp_path, file) = create_temp_file_for_path(path)?;
    let write_result = write_file(file, &tmp_path).and_then(|file| {
        file.sync_all()
            .with_context(|| format!("failed to sync {}", tmp_path.display()))
    });
    if let Err(error) = write_result {
        let _ = fs::remove_file(&tmp_path);
        return Err(error);
    }
    replace_temp_file(&tmp_path, path, parent_sync)
}

pub fn create_temp_file_for_path(path: &Path) -> Result<(PathBuf, File)> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).with_context(|| format!("failed to create {}", parent.display()))?;
    let file_name = path
        .file_name()
        .ok_or_else(|| anyhow!("output path must include a file name: {}", path.display()))?;

    for attempt in 0..32 {
        let tmp_path = temp_path(parent, file_name, attempt);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
        {
            Ok(file) => return Ok((tmp_path, file)),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("failed to create {}", tmp_path.display()));
            }
        }
    }
    Err(anyhow!(
        "failed to create unique temporary output for {}",
        path.display()
    ))
}

pub fn replace_temp_file(
    tmp_path: &Path,
    destination: &Path,
    parent_sync: ParentDirSync,
) -> Result<()> {
    if let Err(error) = fs::rename(tmp_path, destination)
        .with_context(|| format!("failed to replace {}", destination.display()))
    {
        let _ = fs::remove_file(tmp_path);
        return Err(error);
    }
    if parent_sync == ParentDirSync::Sync {
        sync_parent_dir(destination)?;
    }
    Ok(())
}

pub fn sync_parent_dir(path: &Path) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    File::open(parent)
        .with_context(|| format!("failed to open directory {}", parent.display()))?
        .sync_all()
        .with_context(|| format!("failed to sync directory {}", parent.display()))
}

fn temp_path(parent: &Path, file_name: &OsStr, attempt: u32) -> PathBuf {
    parent.join(format!(
        ".{}.tmp-{}-{}-{attempt}",
        file_name.to_string_lossy(),
        std::process::id(),
        temp_stamp()
    ))
}

fn temp_stamp() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write as _;

    use super::*;

    #[test]
    fn write_helpers_replace_existing_files_without_leftovers() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let text_path = dir.path().join("report.md");
        let json_path = dir.path().join("report.json");
        let csv_path = dir.path().join("report.csv");

        write_text(&text_path, "old")?;
        write_text(&text_path, "new")?;
        write_json_pretty(&json_path, &serde_json::json!({"value": "old"}))?;
        write_json_pretty(&json_path, &serde_json::json!({"value": "new"}))?;
        write_csv(
            &csv_path,
            WriterBuilder::new(),
            |writer| {
                writer.write_record(["name"])?;
                writer.write_record(["value"])?;
                Ok(())
            },
            ParentDirSync::Sync,
        )?;

        assert_eq!(fs::read_to_string(&text_path)?, "new");
        let json: serde_json::Value = serde_json::from_slice(&fs::read(&json_path)?)?;
        assert_eq!(json["value"], "new");
        assert!(fs::read_to_string(&csv_path)?.contains("value"));

        let leftovers = fs::read_dir(dir.path())?
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .count();
        assert_eq!(leftovers, 0);
        Ok(())
    }

    #[test]
    fn write_file_cleans_temp_and_preserves_existing_file_on_failure() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("report.txt");

        write_text(&path, "old")?;
        let error = write_file(&path, ParentDirSync::Sync, |mut file, _tmp_path| {
            file.write_all(b"partial")?;
            Err(anyhow!("forced write failure"))
        })
        .expect_err("forced writer failure should be returned");

        assert!(error.to_string().contains("forced write failure"));
        assert_eq!(fs::read_to_string(&path)?, "old");
        let leftovers = fs::read_dir(dir.path())?
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp-"))
            .count();
        assert_eq!(leftovers, 0);
        Ok(())
    }
}
