use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, Utc};
use csv::{ReaderBuilder, StringRecord};
use serde::{Deserialize, Serialize};

use crate::artifact::{SourceFingerprint, fingerprint_file, path_for_json};
use crate::csv_io::{CsvColumns, parse_bar};
use crate::ohlcv::{OhlcvBar, TickSpec};
use crate::validate::{ValidationFinding, ValidationReport, ValidationStatus};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TvExtensionSource {
    pub path: PathBuf,
    pub sha256: String,
    pub bytes: u64,
    pub rows: usize,
    pub first_timestamp: Option<DateTime<Utc>>,
    pub last_timestamp: Option<DateTime<Utc>>,
    pub header: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TvAppendRecord {
    pub source_line_number: u64,
    pub timestamp: DateTime<Utc>,
    pub byte_start: u64,
    pub byte_end: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TvExtensionPlan {
    pub schema_version: u32,
    pub base: TvExtensionSource,
    pub incoming: TvExtensionSource,
    pub overlap_rows: usize,
    pub exact_ohlcv_rows: usize,
    pub mismatch_rows: usize,
    pub append_rows: usize,
    pub output_rows: usize,
    pub base_prefix_bytes: u64,
    pub first_append_timestamp: Option<DateTime<Utc>>,
    pub last_append_timestamp: Option<DateTime<Utc>>,
    pub append_records: Vec<TvAppendRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TvExtensionValidation {
    pub schema_version: u32,
    pub status: ValidationStatus,
    pub report: ValidationReport,
    pub plan: TvExtensionPlan,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TvExtensionWriteSummary {
    pub schema_version: u32,
    pub output_path: PathBuf,
    pub output_sha256: String,
    pub output_bytes: u64,
    pub base_prefix_bytes: u64,
    pub base_prefix_matches: bool,
    pub inserted_separator_newline: bool,
    pub append_rows: usize,
    pub first_append_timestamp: Option<DateTime<Utc>>,
    pub last_append_timestamp: Option<DateTime<Utc>>,
}

pub fn validate_tv_extension(
    base_path: PathBuf,
    incoming_path: PathBuf,
    tick_spec: TickSpec,
) -> Result<TvExtensionValidation> {
    let base_fingerprint = fingerprint_file(&base_path)?;
    let incoming_fingerprint = fingerprint_file(&incoming_path)?;
    let base = CsvSnapshot::read(&base_path, tick_spec, &base_fingerprint)?;
    let incoming = CsvSnapshot::read(&incoming_path, tick_spec, &incoming_fingerprint)?;

    let mut report = ValidationReport::new(
        "tv-extend validate",
        "Existing-output extension from TradingView backadjusted data",
    );

    if base.rows.is_empty() {
        report.push(ValidationFinding::error(
            "empty-base",
            "base file has no data rows",
        ));
    }
    if incoming.rows.is_empty() {
        report.push(ValidationFinding::error(
            "empty-incoming",
            "incoming TradingView file has no data rows",
        ));
    }
    if base.headers != incoming.headers {
        report.push(ValidationFinding::error(
            "header-mismatch",
            "base and incoming TradingView files do not have identical headers",
        ));
    }
    check_sorted_unique("base", &base.rows, &mut report);
    check_sorted_unique("incoming", &incoming.rows, &mut report);

    let base_map = rows_by_timestamp(&base.rows);
    let incoming_map = rows_by_timestamp(&incoming.rows);
    let mut overlap_rows = 0;
    let mut exact_ohlcv_rows = 0;
    let mut mismatch_rows = 0;
    for (timestamp, base_row) in &base_map {
        let Some(incoming_row) = incoming_map.get(timestamp) else {
            continue;
        };
        overlap_rows += 1;
        if base_row.bar == incoming_row.bar {
            exact_ohlcv_rows += 1;
        } else {
            mismatch_rows += 1;
            if mismatch_rows <= 25 {
                report.push(
                    ValidationFinding::error(
                        "overlap-mismatch",
                        "base and incoming TradingView rows differ",
                    )
                    .at(*timestamp),
                );
            }
        }
    }
    report.fail_if(
        overlap_rows == 0,
        "no-overlap",
        "base and incoming TradingView files have no overlapping timestamps",
    );
    report.fail_if(
        mismatch_rows > 25,
        "overlap-mismatch-truncated",
        format!("{mismatch_rows} overlap rows differ; first 25 were reported"),
    );

    let base_last = base.rows.last().map(|row| row.bar.timestamp);
    if let Some(base_last) = base_last {
        if !incoming_map.contains_key(&base_last) {
            report.push(
                ValidationFinding::error(
                    "boundary-not-validated",
                    "incoming TradingView file does not include the base file's final row",
                )
                .at(base_last),
            );
        }
    }

    let append_records = base_last.map_or_else(Vec::new, |last| {
        incoming
            .rows
            .iter()
            .filter(|row| row.bar.timestamp > last)
            .map(|row| TvAppendRecord {
                source_line_number: row.source_line_number,
                timestamp: row.bar.timestamp,
                byte_start: row.byte_start,
                byte_end: row.byte_end,
            })
            .collect::<Vec<_>>()
    });
    if append_records.is_empty() {
        report.push(ValidationFinding::warning(
            "no-extension",
            "incoming TradingView file has no rows after the base file",
        ));
    }

    let plan = TvExtensionPlan {
        schema_version: 1,
        base: base.source,
        incoming: incoming.source,
        overlap_rows,
        exact_ohlcv_rows,
        mismatch_rows,
        append_rows: append_records.len(),
        output_rows: base.rows.len() + append_records.len(),
        base_prefix_bytes: base.bytes.len() as u64,
        first_append_timestamp: append_records.first().map(|record| record.timestamp),
        last_append_timestamp: append_records.last().map(|record| record.timestamp),
        append_records,
    };

    Ok(TvExtensionValidation {
        schema_version: 1,
        status: report.status,
        report,
        plan,
    })
}

pub fn write_tv_extension_output(
    validation: &TvExtensionValidation,
    output: &Path,
    force: bool,
) -> Result<TvExtensionWriteSummary> {
    if !validation.status.is_pass() {
        return Err(anyhow!("TV extension validation status is not pass"));
    }
    if output.exists() && !force {
        return Err(anyhow!(
            "{} already exists. Pass --force to replace it.",
            output.display()
        ));
    }

    let base_fingerprint = fingerprint_file(&validation.plan.base.path)?;
    let incoming_fingerprint = fingerprint_file(&validation.plan.incoming.path)?;
    if base_fingerprint.sha256 != validation.plan.base.sha256 {
        return Err(anyhow!("base source hash changed since validation"));
    }
    if incoming_fingerprint.sha256 != validation.plan.incoming.sha256 {
        return Err(anyhow!("incoming source hash changed since validation"));
    }

    let base_bytes = fs::read(&validation.plan.base.path).with_context(|| {
        format!(
            "failed to read base file {}",
            validation.plan.base.path.display()
        )
    })?;
    let incoming_bytes = fs::read(&validation.plan.incoming.path).with_context(|| {
        format!(
            "failed to read incoming file {}",
            validation.plan.incoming.path.display()
        )
    })?;

    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let tmp_path = output.with_extension("csv.tmp");
    let mut writer = File::create(&tmp_path)
        .with_context(|| format!("failed to create {}", tmp_path.display()))?;
    writer.write_all(&base_bytes)?;
    let inserted_separator_newline =
        !validation.plan.append_records.is_empty() && !has_trailing_newline(&base_bytes);
    if inserted_separator_newline {
        writer.write_all(line_ending_for(&base_bytes))?;
    }
    for record in &validation.plan.append_records {
        let start = usize::try_from(record.byte_start)
            .map_err(|_| anyhow!("append byte offset is too large"))?;
        let end = usize::try_from(record.byte_end)
            .map_err(|_| anyhow!("append byte offset is too large"))?;
        if start >= end || end > incoming_bytes.len() {
            return Err(anyhow!(
                "append byte range {}..{} is outside {}",
                start,
                end,
                path_for_json(&validation.plan.incoming.path)
            ));
        }
        writer.write_all(&incoming_bytes[start..end])?;
    }
    writer.flush()?;
    drop(writer);
    fs::rename(&tmp_path, output)
        .with_context(|| format!("failed to replace {}", output.display()))?;

    let base_prefix_matches = output_has_prefix(output, &base_bytes)?;
    if !base_prefix_matches {
        return Err(anyhow!(
            "written output does not preserve the base file as its byte prefix"
        ));
    }

    let output_fingerprint = fingerprint_file(output)?;
    Ok(TvExtensionWriteSummary {
        schema_version: 1,
        output_path: output.to_path_buf(),
        output_sha256: output_fingerprint.sha256,
        output_bytes: output_fingerprint.bytes,
        base_prefix_bytes: base_bytes.len() as u64,
        base_prefix_matches,
        inserted_separator_newline,
        append_rows: validation.plan.append_rows,
        first_append_timestamp: validation.plan.first_append_timestamp,
        last_append_timestamp: validation.plan.last_append_timestamp,
    })
}

#[derive(Debug)]
struct CsvSnapshot {
    bytes: Vec<u8>,
    headers: StringRecord,
    rows: Vec<CsvSourceRow>,
    source: TvExtensionSource,
}

#[derive(Debug)]
struct CsvSourceRow {
    bar: OhlcvBar,
    source_line_number: u64,
    byte_start: u64,
    byte_end: u64,
}

impl CsvSnapshot {
    fn read(path: &Path, tick_spec: TickSpec, fingerprint: &SourceFingerprint) -> Result<Self> {
        let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
        let mut reader = ReaderBuilder::new()
            .has_headers(true)
            .from_reader(Cursor::new(bytes.as_slice()));
        let headers = reader.headers()?.clone();
        let columns = CsvColumns::from_headers(&headers)?;
        let mut record = StringRecord::new();
        let mut rows = Vec::new();
        while reader.read_record(&mut record)? {
            let position = record
                .position()
                .ok_or_else(|| anyhow!("missing CSV position for {}", path.display()))?
                .clone();
            let byte_start = position.byte();
            let byte_end = reader.position().byte();
            if byte_end <= byte_start || byte_end as usize > bytes.len() {
                return Err(anyhow!(
                    "invalid byte range {}..{} while reading {}",
                    byte_start,
                    byte_end,
                    path.display()
                ));
            }
            let bar = parse_bar(&record, &columns, tick_spec).with_context(|| {
                format!("failed to parse {} row {}", path.display(), position.line())
            })?;
            rows.push(CsvSourceRow {
                bar,
                source_line_number: position.line(),
                byte_start,
                byte_end,
            });
        }

        let source = TvExtensionSource {
            path: path.to_path_buf(),
            sha256: fingerprint.sha256.clone(),
            bytes: fingerprint.bytes,
            rows: rows.len(),
            first_timestamp: rows.first().map(|row| row.bar.timestamp),
            last_timestamp: rows.last().map(|row| row.bar.timestamp),
            header: headers.iter().map(str::to_string).collect(),
        };
        Ok(Self {
            bytes,
            headers,
            rows,
            source,
        })
    }
}

fn rows_by_timestamp(rows: &[CsvSourceRow]) -> BTreeMap<DateTime<Utc>, &CsvSourceRow> {
    rows.iter().map(|row| (row.bar.timestamp, row)).collect()
}

fn check_sorted_unique(label: &str, rows: &[CsvSourceRow], report: &mut ValidationReport) {
    let mut seen = HashSet::with_capacity(rows.len());
    let mut previous = None;
    for row in rows {
        let timestamp = row.bar.timestamp;
        if !seen.insert(timestamp) {
            report.push(
                ValidationFinding::error(
                    format!("{label}-duplicate-timestamp"),
                    format!("{label} file has duplicate timestamps"),
                )
                .at(timestamp),
            );
        }
        if previous.is_some_and(|previous| timestamp <= previous) {
            report.push(
                ValidationFinding::error(
                    format!("{label}-non-monotonic"),
                    format!("{label} timestamps are not strictly increasing"),
                )
                .at(timestamp),
            );
        }
        previous = Some(timestamp);
    }
}

fn has_trailing_newline(bytes: &[u8]) -> bool {
    bytes
        .last()
        .is_none_or(|byte| *byte == b'\n' || *byte == b'\r')
}

fn line_ending_for(bytes: &[u8]) -> &'static [u8] {
    if bytes.windows(2).any(|window| window == b"\r\n") {
        b"\r\n"
    } else {
        b"\n"
    }
}

fn output_has_prefix(output: &Path, expected_prefix: &[u8]) -> Result<bool> {
    let mut file =
        File::open(output).with_context(|| format!("failed to open {}", output.display()))?;
    let mut actual = vec![0; expected_prefix.len()];
    file.read_exact(&mut actual)?;
    Ok(actual == expected_prefix)
}
