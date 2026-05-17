use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::artifact::fingerprint_file;
use crate::csv_io::{read_ohlcv_csv, write_ohlcv_csv};
use crate::ohlcv::{OhlcvBar, TickSpec};
use crate::validate::{ValidationFinding, ValidationReport, ValidationStatus};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HybridTailSource {
    pub path: PathBuf,
    pub sha256: String,
    pub rows: usize,
    pub first_timestamp: Option<DateTime<Utc>>,
    pub last_timestamp: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HybridTailMismatchPolicy {
    pub allowed_price_mismatch_rows: usize,
    pub allowed_volume_only_mismatch_rows: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RowSourceRange {
    pub source: String,
    pub rows: usize,
    pub first_timestamp: Option<DateTime<Utc>>,
    pub last_timestamp: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HybridTailPlan {
    pub schema_version: u32,
    pub output_schema: String,
    pub databento_candidate: HybridTailSource,
    pub tv_backadjusted: HybridTailSource,
    pub mismatch_policy: HybridTailMismatchPolicy,
    pub boundary_timestamp: Option<DateTime<Utc>>,
    pub first_tv_tail_timestamp: Option<DateTime<Utc>>,
    pub last_tv_tail_timestamp: Option<DateTime<Utc>>,
    pub databento_prefix_rows: usize,
    pub tv_tail_rows: usize,
    pub output_rows: usize,
    pub overlap_rows: usize,
    pub exact_ohlcv_rows: usize,
    pub price_mismatch_rows: usize,
    pub volume_only_mismatch_rows: usize,
    pub tv_prefix_rows_missing_databento: usize,
    pub candidate_rows_after_boundary: usize,
    pub row_source_ranges: Vec<RowSourceRange>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HybridTailValidation {
    pub schema_version: u32,
    pub status: ValidationStatus,
    pub report: ValidationReport,
    pub plan: HybridTailPlan,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HybridTailWriteSummary {
    pub schema_version: u32,
    pub output_path: PathBuf,
    pub output_sha256: String,
    pub output_rows: usize,
    pub output_schema: String,
    pub boundary_timestamp: Option<DateTime<Utc>>,
    pub databento_prefix_rows: usize,
    pub tv_tail_rows: usize,
    pub row_source_ranges: Vec<RowSourceRange>,
}

pub fn validate_hybrid_tail_files(
    databento_candidate_path: PathBuf,
    tv_backadjusted_path: PathBuf,
    tick_spec: TickSpec,
    allowed_price_mismatch_rows: usize,
    allowed_volume_only_mismatch_rows: usize,
) -> Result<HybridTailValidation> {
    let candidate_fingerprint = fingerprint_file(&databento_candidate_path)?;
    let tv_fingerprint = fingerprint_file(&tv_backadjusted_path)?;
    let candidate = read_ohlcv_csv(&databento_candidate_path, tick_spec)?;
    let tv_backadjusted = read_ohlcv_csv(&tv_backadjusted_path, tick_spec)?;
    Ok(validate_hybrid_tail(
        HybridTailInput {
            path: databento_candidate_path,
            sha256: candidate_fingerprint.sha256,
            bars: &candidate,
        },
        HybridTailInput {
            path: tv_backadjusted_path,
            sha256: tv_fingerprint.sha256,
            bars: &tv_backadjusted,
        },
        allowed_price_mismatch_rows,
        allowed_volume_only_mismatch_rows,
    ))
}

pub struct HybridTailInput<'a> {
    pub path: PathBuf,
    pub sha256: String,
    pub bars: &'a [OhlcvBar],
}

pub fn validate_hybrid_tail(
    candidate: HybridTailInput<'_>,
    tv_backadjusted: HybridTailInput<'_>,
    allowed_price_mismatch_rows: usize,
    allowed_volume_only_mismatch_rows: usize,
) -> HybridTailValidation {
    let mut report = ValidationReport::new(
        "hybrid-tv-tail validate",
        "Databento-prefix and TradingView-tail validation",
    );
    check_sorted_unique("databento-candidate", candidate.bars, &mut report);
    check_sorted_unique("tv-backadjusted", tv_backadjusted.bars, &mut report);

    let candidate_map = rows_by_timestamp(candidate.bars);
    let tv_map = rows_by_timestamp(tv_backadjusted.bars);
    let boundary_timestamp = candidate
        .bars
        .iter()
        .rev()
        .find(|bar| tv_map.contains_key(&bar.timestamp))
        .map(|bar| bar.timestamp);

    let Some(boundary) = boundary_timestamp else {
        let plan = empty_plan(
            candidate,
            tv_backadjusted,
            allowed_price_mismatch_rows,
            allowed_volume_only_mismatch_rows,
        );
        report.push(ValidationFinding::error(
            "no-overlap",
            "Databento candidate and TradingView backadjusted file have no overlapping timestamps",
        ));
        return HybridTailValidation {
            schema_version: 1,
            status: report.status,
            report,
            plan,
        };
    };

    let mut overlap_rows = 0;
    let mut exact_ohlcv_rows = 0;
    let mut price_mismatch_rows = 0;
    let mut volume_only_mismatch_rows = 0;
    let mut tv_prefix_rows_missing_databento = 0;
    let mut detailed_findings = 0;

    for tv_bar in tv_backadjusted
        .bars
        .iter()
        .filter(|bar| bar.timestamp <= boundary)
    {
        let Some(candidate_bar) = candidate_map.get(&tv_bar.timestamp) else {
            tv_prefix_rows_missing_databento += 1;
            if detailed_findings < 25 {
                detailed_findings += 1;
                report.push(
                    ValidationFinding::error(
                        "tv-prefix-row-missing-databento",
                        "TradingView has a prefix row missing from the Databento candidate",
                    )
                    .at(tv_bar.timestamp),
                );
            }
            continue;
        };
        overlap_rows += 1;
        if *candidate_bar == tv_bar {
            exact_ohlcv_rows += 1;
        } else if candidate_bar.same_ohlc(tv_bar) {
            volume_only_mismatch_rows += 1;
            if detailed_findings < 25 {
                detailed_findings += 1;
                report.push(
                    ValidationFinding::info(
                        "volume-only-mismatch",
                        "Databento prefix volume differs from TradingView",
                    )
                    .at(tv_bar.timestamp),
                );
            }
        } else {
            price_mismatch_rows += 1;
            if detailed_findings < 25 {
                detailed_findings += 1;
                report.push(
                    ValidationFinding::info(
                        "price-mismatch",
                        "Databento prefix OHLC differs from TradingView",
                    )
                    .at(tv_bar.timestamp),
                );
            }
        }
    }

    let candidate_rows_after_boundary = candidate
        .bars
        .iter()
        .filter(|bar| bar.timestamp > boundary)
        .count();
    let databento_prefix_rows = candidate
        .bars
        .iter()
        .filter(|bar| bar.timestamp <= boundary)
        .count();
    let tv_tail = tv_backadjusted
        .bars
        .iter()
        .filter(|bar| bar.timestamp > boundary)
        .collect::<Vec<_>>();
    let tv_tail_rows = tv_tail.len();

    report.fail_if(
        price_mismatch_rows > allowed_price_mismatch_rows,
        "price-mismatch-budget-exceeded",
        format!(
            "{price_mismatch_rows} prefix price mismatch rows exceed the allowed budget of {allowed_price_mismatch_rows}"
        ),
    );
    report.fail_if(
        volume_only_mismatch_rows > allowed_volume_only_mismatch_rows,
        "volume-mismatch-budget-exceeded",
        format!(
            "{volume_only_mismatch_rows} prefix volume-only mismatch rows exceed the allowed budget of {allowed_volume_only_mismatch_rows}"
        ),
    );
    report.fail_if(
        candidate_rows_after_boundary > 0,
        "candidate-rows-after-boundary",
        format!(
            "{candidate_rows_after_boundary} Databento rows appear after the final validated TradingView overlap"
        ),
    );
    if tv_tail_rows == 0 {
        report.push(ValidationFinding::info(
            "no-tv-tail",
            "TradingView has no rows after the Databento boundary",
        ));
    }

    let row_source_ranges = row_source_ranges(
        candidate.bars,
        tv_backadjusted.bars,
        boundary,
        databento_prefix_rows,
        tv_tail_rows,
    );
    let plan = HybridTailPlan {
        schema_version: 1,
        output_schema: "canonical-ohlcv".to_string(),
        databento_candidate: source(candidate.path, candidate.sha256, candidate.bars),
        tv_backadjusted: source(
            tv_backadjusted.path,
            tv_backadjusted.sha256,
            tv_backadjusted.bars,
        ),
        mismatch_policy: HybridTailMismatchPolicy {
            allowed_price_mismatch_rows,
            allowed_volume_only_mismatch_rows,
        },
        boundary_timestamp: Some(boundary),
        first_tv_tail_timestamp: tv_tail.first().map(|bar| bar.timestamp),
        last_tv_tail_timestamp: tv_tail.last().map(|bar| bar.timestamp),
        databento_prefix_rows,
        tv_tail_rows,
        output_rows: databento_prefix_rows + tv_tail_rows,
        overlap_rows,
        exact_ohlcv_rows,
        price_mismatch_rows,
        volume_only_mismatch_rows,
        tv_prefix_rows_missing_databento,
        candidate_rows_after_boundary,
        row_source_ranges,
    };

    HybridTailValidation {
        schema_version: 1,
        status: report.status,
        report,
        plan,
    }
}

pub fn write_hybrid_tail_output(
    validation: &HybridTailValidation,
    output: &Path,
    force: bool,
    tick_spec: TickSpec,
) -> Result<HybridTailWriteSummary> {
    if !validation.status.is_pass() {
        return Err(anyhow!("hybrid tail validation status is not pass"));
    }
    if output.exists() && !force {
        return Err(anyhow!(
            "{} already exists. Pass --force to replace it.",
            output.display()
        ));
    }
    let candidate_fingerprint = fingerprint_file(&validation.plan.databento_candidate.path)?;
    let tv_fingerprint = fingerprint_file(&validation.plan.tv_backadjusted.path)?;
    if candidate_fingerprint.sha256 != validation.plan.databento_candidate.sha256 {
        return Err(anyhow!(
            "Databento candidate source hash changed since validation"
        ));
    }
    if tv_fingerprint.sha256 != validation.plan.tv_backadjusted.sha256 {
        return Err(anyhow!(
            "TradingView backadjusted source hash changed since validation"
        ));
    }

    let boundary = validation
        .plan
        .boundary_timestamp
        .ok_or_else(|| anyhow!("hybrid validation has no boundary timestamp"))?;
    let candidate = read_ohlcv_csv(&validation.plan.databento_candidate.path, tick_spec)?;
    let tv_backadjusted = read_ohlcv_csv(&validation.plan.tv_backadjusted.path, tick_spec)?;
    let mut output_bars = Vec::with_capacity(validation.plan.output_rows);
    output_bars.extend(
        candidate
            .iter()
            .filter(|bar| bar.timestamp <= boundary)
            .cloned(),
    );
    output_bars.extend(
        tv_backadjusted
            .iter()
            .filter(|bar| bar.timestamp > boundary)
            .cloned(),
    );
    if output_bars.len() != validation.plan.output_rows {
        return Err(anyhow!(
            "hybrid output row count changed from validation: expected {}, got {}",
            validation.plan.output_rows,
            output_bars.len()
        ));
    }

    write_ohlcv_csv(output, &output_bars, tick_spec)?;
    let output_fingerprint = fingerprint_file(output)?;
    Ok(HybridTailWriteSummary {
        schema_version: 1,
        output_path: output.to_path_buf(),
        output_sha256: output_fingerprint.sha256,
        output_rows: output_bars.len(),
        output_schema: validation.plan.output_schema.clone(),
        boundary_timestamp: validation.plan.boundary_timestamp,
        databento_prefix_rows: validation.plan.databento_prefix_rows,
        tv_tail_rows: validation.plan.tv_tail_rows,
        row_source_ranges: validation.plan.row_source_ranges.clone(),
    })
}

fn empty_plan(
    candidate: HybridTailInput<'_>,
    tv_backadjusted: HybridTailInput<'_>,
    allowed_price_mismatch_rows: usize,
    allowed_volume_only_mismatch_rows: usize,
) -> HybridTailPlan {
    HybridTailPlan {
        schema_version: 1,
        output_schema: "canonical-ohlcv".to_string(),
        databento_candidate: source(candidate.path, candidate.sha256, candidate.bars),
        tv_backadjusted: source(
            tv_backadjusted.path,
            tv_backadjusted.sha256,
            tv_backadjusted.bars,
        ),
        mismatch_policy: HybridTailMismatchPolicy {
            allowed_price_mismatch_rows,
            allowed_volume_only_mismatch_rows,
        },
        boundary_timestamp: None,
        first_tv_tail_timestamp: None,
        last_tv_tail_timestamp: None,
        databento_prefix_rows: 0,
        tv_tail_rows: 0,
        output_rows: 0,
        overlap_rows: 0,
        exact_ohlcv_rows: 0,
        price_mismatch_rows: 0,
        volume_only_mismatch_rows: 0,
        tv_prefix_rows_missing_databento: 0,
        candidate_rows_after_boundary: 0,
        row_source_ranges: Vec::new(),
    }
}

fn source(path: PathBuf, sha256: String, bars: &[OhlcvBar]) -> HybridTailSource {
    HybridTailSource {
        path,
        sha256,
        rows: bars.len(),
        first_timestamp: bars.first().map(|bar| bar.timestamp),
        last_timestamp: bars.last().map(|bar| bar.timestamp),
    }
}

fn rows_by_timestamp(rows: &[OhlcvBar]) -> BTreeMap<DateTime<Utc>, &OhlcvBar> {
    rows.iter().map(|bar| (bar.timestamp, bar)).collect()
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

fn row_source_ranges(
    candidate: &[OhlcvBar],
    tv_backadjusted: &[OhlcvBar],
    boundary: DateTime<Utc>,
    databento_prefix_rows: usize,
    tv_tail_rows: usize,
) -> Vec<RowSourceRange> {
    let mut ranges = Vec::new();
    let databento_first = candidate
        .iter()
        .find(|bar| bar.timestamp <= boundary)
        .map(|bar| bar.timestamp);
    ranges.push(RowSourceRange {
        source: "databento".to_string(),
        rows: databento_prefix_rows,
        first_timestamp: databento_first,
        last_timestamp: Some(boundary),
    });
    if tv_tail_rows > 0 {
        let mut tail = tv_backadjusted
            .iter()
            .filter(|bar| bar.timestamp > boundary);
        let first = tail.next().map(|bar| bar.timestamp);
        let last = tv_backadjusted
            .iter()
            .rev()
            .find(|bar| bar.timestamp > boundary)
            .map(|bar| bar.timestamp);
        ranges.push(RowSourceRange {
            source: "tradingview".to_string(),
            rows: tv_tail_rows,
            first_timestamp: first,
            last_timestamp: last,
        });
    }
    ranges
}

pub fn summary_lines(validation: &HybridTailValidation) -> Vec<String> {
    vec![
        format!(
            "boundary: `{}`",
            validation
                .plan
                .boundary_timestamp
                .map(|value| value.to_rfc3339())
                .unwrap_or_else(|| "none".to_string())
        ),
        format!(
            "Databento prefix rows: {}",
            validation.plan.databento_prefix_rows
        ),
        format!("TradingView tail rows: {}", validation.plan.tv_tail_rows),
        format!("overlap rows: {}", validation.plan.overlap_rows),
        format!(
            "price mismatch rows: {}",
            validation.plan.price_mismatch_rows
        ),
        format!(
            "volume-only mismatch rows: {}",
            validation.plan.volume_only_mismatch_rows
        ),
    ]
}
