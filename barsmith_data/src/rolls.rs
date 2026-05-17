use anyhow::{Result, anyhow};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ohlcv::{OhlcvBar, TickSpec};
use crate::validate::{ValidationFinding, ValidationReport};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RollSegment {
    pub index: usize,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub delta_ticks: i64,
    pub contract: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RollSchedule {
    pub schema_version: u32,
    pub tick_size: String,
    pub segments: Vec<RollSegment>,
}

impl RollSchedule {
    pub fn without_contracts(tick_spec: TickSpec, segments: Vec<RollSegment>) -> Self {
        Self {
            schema_version: 1,
            tick_size: tick_spec.tick_size_label(),
            segments,
        }
    }
}

pub fn infer_tv_rolls(
    raw: &[OhlcvBar],
    backadjusted: &[OhlcvBar],
    tick_spec: TickSpec,
    allow_volume_mismatches: usize,
) -> (RollSchedule, ValidationReport) {
    let mut report = ValidationReport::new("tv-rolls", "TradingView roll inference");
    if raw.len() != backadjusted.len() {
        report.push(ValidationFinding::error(
            "row-count-mismatch",
            format!(
                "raw and backadjusted exports have different row counts: {} vs {}",
                raw.len(),
                backadjusted.len()
            ),
        ));
    }

    let row_count = raw.len().min(backadjusted.len());
    let mut segments = Vec::new();
    let mut active_start = None;
    let mut active_delta = None;
    let mut previous_timestamp = None;
    let mut volume_mismatches = 0;

    for index in 0..row_count {
        let raw_bar = &raw[index];
        let adjusted_bar = &backadjusted[index];
        if raw_bar.timestamp != adjusted_bar.timestamp {
            report.push(
                ValidationFinding::error(
                    "timestamp-mismatch",
                    "raw and backadjusted rows are not timestamp-aligned",
                )
                .at(raw_bar.timestamp)
                .details(format!("backadjusted timestamp {}", adjusted_bar.timestamp)),
            );
            continue;
        }
        if previous_timestamp.is_some_and(|previous| raw_bar.timestamp <= previous) {
            report.push(
                ValidationFinding::error(
                    "non-monotonic-timestamp",
                    "TradingView rows must be strictly increasing by timestamp",
                )
                .at(raw_bar.timestamp),
            );
            continue;
        }
        if raw_bar.volume != adjusted_bar.volume {
            volume_mismatches += 1;
            if volume_mismatches <= 25 {
                report.push(
                    ValidationFinding::warning(
                        "volume-mismatch",
                        "TradingView raw/backadjusted volume changed",
                    )
                    .at(raw_bar.timestamp)
                    .details(format!(
                        "raw={} backadjusted={}",
                        raw_bar.volume, adjusted_bar.volume
                    )),
                );
            }
        }

        let deltas = [
            adjusted_bar.open.0 - raw_bar.open.0,
            adjusted_bar.high.0 - raw_bar.high.0,
            adjusted_bar.low.0 - raw_bar.low.0,
            adjusted_bar.close.0 - raw_bar.close.0,
        ];
        if deltas.iter().any(|delta| *delta != deltas[0]) {
            report.push(
                ValidationFinding::error(
                    "ohlc-delta-mismatch",
                    "TradingView row does not use one additive OHLC delta",
                )
                .at(raw_bar.timestamp)
                .details(format!("deltas={deltas:?}")),
            );
            continue;
        }

        let delta = deltas[0];
        match (active_start, active_delta) {
            (None, None) => {
                active_start = Some(raw_bar.timestamp);
                active_delta = Some(delta);
            }
            (Some(start), Some(current_delta)) if current_delta != delta => {
                if let Some(end) = previous_timestamp {
                    segments.push(RollSegment {
                        index: segments.len(),
                        start,
                        end,
                        delta_ticks: current_delta,
                        contract: None,
                    });
                }
                active_start = Some(raw_bar.timestamp);
                active_delta = Some(delta);
            }
            _ => {}
        }
        previous_timestamp = Some(raw_bar.timestamp);
    }

    if let (Some(start), Some(delta), Some(end)) = (active_start, active_delta, previous_timestamp)
    {
        segments.push(RollSegment {
            index: segments.len(),
            start,
            end,
            delta_ticks: delta,
            contract: None,
        });
    }

    report.fail_if(
        segments.is_empty(),
        "no-roll-segments",
        "no roll segments were inferred",
    );
    report.fail_if(
        volume_mismatches > allow_volume_mismatches,
        "volume-mismatch-budget-exceeded",
        format!(
            "{volume_mismatches} TradingView raw/backadjusted volume mismatches exceed allowed budget {allow_volume_mismatches}"
        ),
    );
    (RollSchedule::without_contracts(tick_spec, segments), report)
}

pub fn read_roll_schedule(path: &std::path::Path) -> Result<RollSchedule> {
    let raw = std::fs::read_to_string(path)?;
    let schedule: RollSchedule = serde_json::from_str(&raw)?;
    if schedule.schema_version != 1 {
        return Err(anyhow!(
            "{} uses unsupported roll schedule schema {}",
            path.display(),
            schedule.schema_version
        ));
    }
    Ok(schedule)
}
