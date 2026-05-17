use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use csv::WriterBuilder;
use serde::Serialize;

use crate::ohlcv::{OhlcvBar, TickSpec, format_volume};

/// One timestamp where a candidate series differs from the reference series.
///
/// Prices are formatted with the same tick specification used by the data
/// command, so this file is reviewable without re-running the parser.
#[derive(Debug, Clone, Serialize)]
pub struct OhlcvMismatchDetail {
    pub timestamp: DateTime<Utc>,
    pub mismatch_kind: &'static str,
    pub candidate_open: String,
    pub reference_open: String,
    pub candidate_high: String,
    pub reference_high: String,
    pub candidate_low: String,
    pub reference_low: String,
    pub candidate_close: String,
    pub reference_close: String,
    pub candidate_volume: String,
    pub reference_volume: String,
}

pub fn collect_ohlcv_mismatch_details(
    candidate: &[OhlcvBar],
    reference: &[OhlcvBar],
    reference_prefix_end: Option<DateTime<Utc>>,
    tick_spec: TickSpec,
) -> Vec<OhlcvMismatchDetail> {
    let mut candidate_by_timestamp = HashMap::with_capacity(candidate.len());
    for bar in candidate {
        candidate_by_timestamp.insert(bar.timestamp, bar);
    }
    let mut details = Vec::new();

    for reference_bar in reference {
        if reference_prefix_end.is_some_and(|end| reference_bar.timestamp > end) {
            continue;
        }
        let Some(candidate_bar) = candidate_by_timestamp.get(&reference_bar.timestamp) else {
            continue;
        };
        if *candidate_bar == reference_bar {
            continue;
        }

        let mismatch_kind = if candidate_bar.same_ohlc(reference_bar) {
            "volume-only"
        } else {
            "price"
        };
        details.push(OhlcvMismatchDetail {
            timestamp: reference_bar.timestamp,
            mismatch_kind,
            candidate_open: candidate_bar.open.format(tick_spec),
            reference_open: reference_bar.open.format(tick_spec),
            candidate_high: candidate_bar.high.format(tick_spec),
            reference_high: reference_bar.high.format(tick_spec),
            candidate_low: candidate_bar.low.format(tick_spec),
            reference_low: reference_bar.low.format(tick_spec),
            candidate_close: candidate_bar.close.format(tick_spec),
            reference_close: reference_bar.close.format(tick_spec),
            candidate_volume: format_volume(candidate_bar.volume),
            reference_volume: format_volume(reference_bar.volume),
        });
    }

    details
}

pub fn write_ohlcv_mismatch_details_csv(
    path: &Path,
    details: &[OhlcvMismatchDetail],
) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let tmp_path = path.with_extension("csv.tmp");
    let mut writer = WriterBuilder::new()
        .has_headers(false)
        .from_path(&tmp_path)
        .with_context(|| format!("failed to create {}", tmp_path.display()))?;
    writer
        .write_record([
            "timestamp",
            "mismatch_kind",
            "candidate_open",
            "reference_open",
            "candidate_high",
            "reference_high",
            "candidate_low",
            "reference_low",
            "candidate_close",
            "reference_close",
            "candidate_volume",
            "reference_volume",
        ])
        .with_context(|| format!("failed to write header to {}", tmp_path.display()))?;
    for detail in details {
        writer
            .serialize(detail)
            .with_context(|| format!("failed to write {}", tmp_path.display()))?;
    }
    writer
        .flush()
        .with_context(|| format!("failed to flush {}", tmp_path.display()))?;
    std::fs::rename(&tmp_path, path)
        .with_context(|| format!("failed to replace {}", path.display()))
}
