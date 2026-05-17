use anyhow::{Result, anyhow};

use crate::contract::{BarMap, ContractMap};
use crate::ohlcv::OhlcvBar;
use crate::rolls::RollSchedule;
use crate::validate::{ValidationFinding, ValidationReport};

#[derive(Debug, Clone)]
pub struct BackadjustOutput {
    pub bars: Vec<OhlcvBar>,
    pub report: ValidationReport,
}

pub fn backadjust_from_contracts(
    schedule: &RollSchedule,
    contract_map: &ContractMap,
    contract_bars: &std::collections::HashMap<String, BarMap>,
) -> Result<BackadjustOutput> {
    let mut report = ValidationReport::new(
        "backadjust-databento",
        "TradingView-style additive backadjustment from Databento contracts",
    );
    let mut output = Vec::new();

    for segment in &schedule.segments {
        let Some(mapping) = contract_map.for_segment(segment.index) else {
            report.push(ValidationFinding::error(
                "missing-contract-map-segment",
                format!("contract map has no segment {}", segment.index),
            ));
            continue;
        };
        if mapping.delta_ticks != segment.delta_ticks {
            report.push(ValidationFinding::error(
                "contract-map-delta-mismatch",
                format!(
                    "segment {} contract map delta {} differs from roll schedule delta {}",
                    segment.index, mapping.delta_ticks, segment.delta_ticks
                ),
            ));
        }
        let Some(bars) = contract_bars.get(&mapping.contract) else {
            report.push(ValidationFinding::error(
                "missing-contract-bars",
                format!("contract {} was not loaded", mapping.contract),
            ));
            continue;
        };
        let mut segment_bars = bars
            .values()
            .filter(|bar| bar.timestamp >= segment.start && bar.timestamp <= segment.end)
            .map(|bar| bar.adjusted(segment.delta_ticks))
            .collect::<Vec<_>>();
        if segment_bars.is_empty() {
            report.push(ValidationFinding::warning(
                "empty-backadjust-segment",
                format!(
                    "segment {} mapped to {} but produced no rows",
                    segment.index, mapping.contract
                ),
            ));
        }
        segment_bars.sort_by_key(|bar| bar.timestamp);
        output.extend(segment_bars);
    }

    output.sort_by_key(|bar| bar.timestamp);
    let before_dedup = output.len();
    output.dedup_by_key(|bar| bar.timestamp);
    if output.len() != before_dedup {
        report.push(ValidationFinding::error(
            "duplicate-output-timestamps",
            "backadjustment produced duplicate timestamps at segment boundaries",
        ));
    }
    if output.is_empty() && report.status.is_pass() {
        return Err(anyhow!("backadjustment produced no rows"));
    }

    Ok(BackadjustOutput {
        bars: output,
        report,
    })
}
