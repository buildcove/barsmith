use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use anyhow::{Result, anyhow};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ohlcv::OhlcvBar;
use crate::validate::{ValidationFinding, ValidationReport, ValidationStatus};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StitchSource {
    pub path: PathBuf,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StitchPlan {
    pub schema_version: u32,
    pub base: StitchSource,
    pub incoming: StitchSource,
    pub overlap_rows: usize,
    pub extension_rows: usize,
    pub output_rows: usize,
    pub first_output_timestamp: Option<DateTime<Utc>>,
    pub last_output_timestamp: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StitchValidation {
    pub schema_version: u32,
    pub status: ValidationStatus,
    pub report: ValidationReport,
    pub plan: StitchPlan,
}

pub fn validate_stitch(
    base_path: PathBuf,
    base_sha256: String,
    base: &[OhlcvBar],
    incoming_path: PathBuf,
    incoming_sha256: String,
    incoming: &[OhlcvBar],
) -> StitchValidation {
    let mut report =
        ValidationReport::new("stitch validate", "Canonical dataset stitch validation");

    check_sorted_unique("base", base, &mut report);
    check_sorted_unique("incoming", incoming, &mut report);

    let base_map = base
        .iter()
        .map(|bar| (bar.timestamp, bar))
        .collect::<BTreeMap<_, _>>();
    let incoming_map = incoming
        .iter()
        .map(|bar| (bar.timestamp, bar))
        .collect::<BTreeMap<_, _>>();

    let mut overlap_rows = 0;
    let mut mismatch_rows = 0;
    for (timestamp, base_bar) in &base_map {
        if let Some(incoming_bar) = incoming_map.get(timestamp) {
            overlap_rows += 1;
            if *base_bar != *incoming_bar {
                mismatch_rows += 1;
                if mismatch_rows <= 25 {
                    report.push(
                        ValidationFinding::error(
                            "overlap-mismatch",
                            "base and incoming overlap rows differ",
                        )
                        .at(*timestamp),
                    );
                }
            }
        }
    }
    report.fail_if(
        overlap_rows == 0,
        "no-overlap",
        "base and incoming files have no overlap",
    );
    report.fail_if(
        mismatch_rows > 25,
        "overlap-mismatch-truncated",
        format!("{mismatch_rows} overlap rows differ; first 25 were reported"),
    );

    let base_last = base.last().map(|bar| bar.timestamp);
    let extension_rows = base_last.map_or(0, |last| {
        incoming.iter().filter(|bar| bar.timestamp > last).count()
    });
    if let Some(last) = base_last {
        if extension_rows > 0 && !incoming_map.contains_key(&last) {
            report.push(
                ValidationFinding::error(
                    "boundary-not-validated",
                    "incoming file extends the base but does not include the base file's final row",
                )
                .at(last),
            );
        }
    }
    report.fail_if(
        extension_rows == 0,
        "no-extension",
        "incoming file has no rows after the base file",
    );

    let last_output_timestamp = base_last.and_then(|last| {
        incoming
            .iter()
            .filter(|bar| bar.timestamp > last)
            .map(|bar| bar.timestamp)
            .max()
            .or(Some(last))
    });
    let output_rows = base.len() + extension_rows;
    let plan = StitchPlan {
        schema_version: 1,
        base: StitchSource {
            path: base_path,
            sha256: base_sha256,
        },
        incoming: StitchSource {
            path: incoming_path,
            sha256: incoming_sha256,
        },
        overlap_rows,
        extension_rows,
        output_rows,
        first_output_timestamp: base.first().map(|bar| bar.timestamp),
        last_output_timestamp,
    };

    StitchValidation {
        schema_version: 1,
        status: report.status,
        report,
        plan,
    }
}

pub fn stitch_bars(
    validation: &StitchValidation,
    base: &[OhlcvBar],
    incoming: &[OhlcvBar],
) -> Result<Vec<OhlcvBar>> {
    if !validation.status.is_pass() {
        return Err(anyhow!("stitch validation status is not pass"));
    }
    let base_last = base
        .last()
        .map(|bar| bar.timestamp)
        .ok_or_else(|| anyhow!("base dataset is empty"))?;
    let mut output = Vec::with_capacity(validation.plan.output_rows);
    output.extend_from_slice(base);
    output.extend(
        incoming
            .iter()
            .filter(|bar| bar.timestamp > base_last)
            .cloned(),
    );
    Ok(output)
}

fn check_sorted_unique(label: &str, bars: &[OhlcvBar], report: &mut ValidationReport) {
    let mut seen = HashSet::with_capacity(bars.len());
    let mut previous = None;
    for bar in bars {
        if !seen.insert(bar.timestamp) {
            report.push(
                ValidationFinding::error(
                    format!("{label}-duplicate-timestamp"),
                    format!("{label} has duplicate timestamps"),
                )
                .at(bar.timestamp),
            );
        }
        if previous.is_some_and(|previous| bar.timestamp <= previous) {
            report.push(
                ValidationFinding::error(
                    format!("{label}-non-monotonic"),
                    format!("{label} timestamps are not strictly increasing"),
                )
                .at(bar.timestamp),
            );
        }
        previous = Some(bar.timestamp);
    }
}
