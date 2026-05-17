use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ohlcv::OhlcvBar;
use crate::validate::{ValidationFinding, ValidationReport};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TvParitySummary {
    pub schema_version: u32,
    pub candidate_rows: usize,
    pub tv_rows: usize,
    pub output_rows: usize,
    pub overlap_rows: usize,
    pub exact_ohlcv_rows: usize,
    pub price_mismatch_rows: usize,
    pub volume_only_mismatch_rows: usize,
    pub tv_only_rows: usize,
    pub candidate_only_rows: usize,
    pub candidate_only_inside_tv_range_rows: usize,
    pub candidate_only_outside_tv_range_rows: usize,
    pub allowed_price_mismatch_rows: usize,
    pub allowed_volume_only_mismatch_rows: usize,
    pub first_candidate_timestamp: Option<DateTime<Utc>>,
    pub last_candidate_timestamp: Option<DateTime<Utc>>,
    pub first_tv_timestamp: Option<DateTime<Utc>>,
    pub last_tv_timestamp: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
pub struct TvParityResult {
    pub bars: Vec<OhlcvBar>,
    pub summary: TvParitySummary,
    pub report: ValidationReport,
}

pub fn validate_tv_backadjusted_parity(
    candidate: &[OhlcvBar],
    tv_backadjusted: &[OhlcvBar],
    allowed_price_mismatch_rows: usize,
    allowed_volume_only_mismatch_rows: usize,
) -> TvParityResult {
    let mut report = ValidationReport::new(
        "tv-backadjusted-parity",
        "Databento-authored TradingView-basis parity validation",
    );

    let candidate_map = rows_by_timestamp(candidate);
    let tv_map = rows_by_timestamp(tv_backadjusted);
    report.fail_if(
        candidate_map.len() != candidate.len(),
        "candidate-duplicate-timestamps",
        "candidate has duplicate timestamps and cannot be validated unambiguously",
    );
    report.fail_if(
        tv_map.len() != tv_backadjusted.len(),
        "tv-duplicate-timestamps",
        "TradingView backadjusted file has duplicate timestamps and cannot be validated unambiguously",
    );

    let tv_first = tv_map.keys().next().copied();
    let tv_last = tv_map.keys().next_back().copied();
    let mut overlap_rows = 0;
    let mut exact_ohlcv_rows = 0;
    let mut price_mismatch_rows = 0;
    let mut volume_only_mismatch_rows = 0;
    let mut tv_only_rows = 0;
    let mut detailed_findings = 0;

    for (timestamp, tv_bar) in &tv_map {
        let Some(candidate_bar) = candidate_map.get(timestamp) else {
            tv_only_rows += 1;
            continue;
        };
        overlap_rows += 1;
        if *candidate_bar == *tv_bar {
            exact_ohlcv_rows += 1;
        } else if candidate_bar.same_ohlc(tv_bar) {
            volume_only_mismatch_rows += 1;
            if detailed_findings < 25 {
                detailed_findings += 1;
                report.push(
                    ValidationFinding::info(
                        "volume-only-mismatch",
                        "Databento candidate volume differs from TradingView",
                    )
                    .at(*timestamp),
                );
            }
        } else {
            price_mismatch_rows += 1;
            if detailed_findings < 25 {
                detailed_findings += 1;
                report.push(
                    ValidationFinding::info(
                        "price-mismatch",
                        "Databento candidate OHLC differs from TradingView",
                    )
                    .at(*timestamp),
                );
            }
        }
    }

    let mut candidate_only_rows = 0;
    let mut candidate_only_inside_tv_range_rows = 0;
    let mut candidate_only_outside_tv_range_rows = 0;
    for timestamp in candidate_map.keys() {
        if tv_map.contains_key(timestamp) {
            continue;
        }
        candidate_only_rows += 1;
        if tv_first.is_some_and(|first| *timestamp >= first)
            && tv_last.is_some_and(|last| *timestamp <= last)
        {
            candidate_only_inside_tv_range_rows += 1;
        } else {
            candidate_only_outside_tv_range_rows += 1;
        }
    }

    report.fail_if(
        overlap_rows == 0,
        "no-overlap",
        "Databento candidate and TradingView backadjusted file have no overlapping timestamps",
    );
    report.fail_if(
        price_mismatch_rows > allowed_price_mismatch_rows,
        "price-mismatch-budget-exceeded",
        format!(
            "{price_mismatch_rows} price mismatch rows exceed the allowed budget of {allowed_price_mismatch_rows}"
        ),
    );
    report.fail_if(
        volume_only_mismatch_rows > allowed_volume_only_mismatch_rows,
        "volume-mismatch-budget-exceeded",
        format!(
            "{volume_only_mismatch_rows} volume-only mismatch rows exceed the allowed budget of {allowed_volume_only_mismatch_rows}"
        ),
    );
    report.warn_if(
        tv_only_rows > 0,
        "tv-only-rows",
        format!("{tv_only_rows} TradingView rows had no Databento candidate row"),
    );
    report.warn_if(
        candidate_only_rows > 0,
        "candidate-only-rows",
        format!("{candidate_only_rows} Databento candidate rows had no TradingView row"),
    );

    let summary = TvParitySummary {
        schema_version: 1,
        candidate_rows: candidate.len(),
        tv_rows: tv_backadjusted.len(),
        output_rows: candidate.len(),
        overlap_rows,
        exact_ohlcv_rows,
        price_mismatch_rows,
        volume_only_mismatch_rows,
        tv_only_rows,
        candidate_only_rows,
        candidate_only_inside_tv_range_rows,
        candidate_only_outside_tv_range_rows,
        allowed_price_mismatch_rows,
        allowed_volume_only_mismatch_rows,
        first_candidate_timestamp: candidate.first().map(|bar| bar.timestamp),
        last_candidate_timestamp: candidate.last().map(|bar| bar.timestamp),
        first_tv_timestamp: tv_backadjusted.first().map(|bar| bar.timestamp),
        last_tv_timestamp: tv_backadjusted.last().map(|bar| bar.timestamp),
    };

    TvParityResult {
        bars: candidate.to_vec(),
        summary,
        report,
    }
}

fn rows_by_timestamp(rows: &[OhlcvBar]) -> BTreeMap<DateTime<Utc>, &OhlcvBar> {
    rows.iter().map(|bar| (bar.timestamp, bar)).collect()
}
