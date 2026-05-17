use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::ohlcv::OhlcvBar;
use crate::rolls::RollSchedule;
use crate::validate::{ValidationFinding, ValidationReport};

#[derive(Debug, Clone)]
pub struct ContractFile {
    pub symbol: String,
    pub path: PathBuf,
    sort_key: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SegmentContract {
    pub segment_index: usize,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub delta_ticks: i64,
    pub contract: String,
    pub overlap_rows: usize,
    pub exact_ohlc_rows: usize,
    pub exact_volume_rows: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContractMap {
    pub schema_version: u32,
    pub source: String,
    pub segments: Vec<SegmentContract>,
}

impl ContractMap {
    pub fn for_segment(&self, index: usize) -> Option<&SegmentContract> {
        self.segments
            .iter()
            .find(|segment| segment.segment_index == index)
    }
}

pub type BarMap = HashMap<DateTime<Utc>, OhlcvBar>;

pub fn discover_contract_csvs(path: &Path) -> Result<Vec<ContractFile>> {
    let csv_dir = if path.is_dir() && path.join("csv").is_dir() {
        path.join("csv")
    } else {
        path.to_path_buf()
    };
    if !csv_dir.is_dir() {
        return Err(anyhow!(
            "{} is not a Databento CSV directory",
            csv_dir.display()
        ));
    }

    let mut contracts = Vec::new();
    for entry in std::fs::read_dir(&csv_dir)
        .with_context(|| format!("failed to read {}", csv_dir.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("csv") {
            continue;
        }
        let Some(symbol) = path.file_stem().and_then(|value| value.to_str()) else {
            continue;
        };
        let sort_key = futures_sort_key(symbol)?;
        contracts.push(ContractFile {
            symbol: symbol.to_string(),
            path,
            sort_key,
        });
    }
    contracts.sort_by_key(|contract| contract.sort_key);
    if contracts.is_empty() {
        return Err(anyhow!(
            "no contract CSVs found under {}",
            csv_dir.display()
        ));
    }
    Ok(contracts)
}

pub fn maps_from_resampled(
    resampled: impl IntoIterator<Item = (String, Vec<OhlcvBar>)>,
) -> HashMap<String, BarMap> {
    resampled
        .into_iter()
        .map(|(symbol, bars)| {
            let map = bars
                .into_iter()
                .map(|bar| (bar.timestamp, bar))
                .collect::<BarMap>();
            (symbol, map)
        })
        .collect()
}

pub fn select_contracts_by_tv_match(
    schedule: &RollSchedule,
    tv_raw: &[OhlcvBar],
    contract_bars: &HashMap<String, BarMap>,
) -> (ContractMap, ValidationReport) {
    let mut report = ValidationReport::new("validate-raw", "Databento contract selection");
    let mut segments = Vec::new();

    for segment in &schedule.segments {
        let tv_segment = tv_raw
            .iter()
            .filter(|bar| bar.timestamp >= segment.start && bar.timestamp <= segment.end);
        let mut best: Option<SegmentContract> = None;

        for (symbol, bars) in contract_bars {
            let mut overlap_rows = 0;
            let mut exact_ohlc_rows = 0;
            let mut exact_volume_rows = 0;
            for tv_bar in tv_segment.clone() {
                if let Some(candidate) = bars.get(&tv_bar.timestamp) {
                    overlap_rows += 1;
                    if candidate.same_ohlc(tv_bar) {
                        exact_ohlc_rows += 1;
                    }
                    if candidate.volume == tv_bar.volume {
                        exact_volume_rows += 1;
                    }
                }
            }

            let candidate = SegmentContract {
                segment_index: segment.index,
                start: segment.start,
                end: segment.end,
                delta_ticks: segment.delta_ticks,
                contract: symbol.clone(),
                overlap_rows,
                exact_ohlc_rows,
                exact_volume_rows,
            };
            if best.as_ref().is_none_or(|current| {
                candidate.exact_ohlc_rows > current.exact_ohlc_rows
                    || (candidate.exact_ohlc_rows == current.exact_ohlc_rows
                        && candidate.overlap_rows > current.overlap_rows)
                    || (candidate.exact_ohlc_rows == current.exact_ohlc_rows
                        && candidate.overlap_rows == current.overlap_rows
                        && candidate.contract < current.contract)
            }) {
                best = Some(candidate);
            }
        }

        let Some(best) = best else {
            report.push(ValidationFinding::error(
                "no-contract-candidates",
                format!("no contracts were available for segment {}", segment.index),
            ));
            continue;
        };
        if best.overlap_rows == 0 {
            report.push(ValidationFinding::warning(
                "segment-no-overlap",
                format!(
                    "segment {} has no overlapping Databento rows; selected {} by deterministic order",
                    segment.index, best.contract
                ),
            ));
        }
        segments.push(best);
    }

    (
        ContractMap {
            schema_version: 1,
            source: "tv-raw-match".to_string(),
            segments,
        },
        report,
    )
}

pub fn select_contracts_by_coverage(
    schedule: &RollSchedule,
    contract_bars: &HashMap<String, BarMap>,
) -> ContractMap {
    let mut segments = Vec::new();
    for segment in &schedule.segments {
        let mut best_symbol = None;
        let mut best_overlap = 0;
        for (symbol, bars) in contract_bars {
            let overlap = bars
                .keys()
                .filter(|timestamp| **timestamp >= segment.start && **timestamp <= segment.end)
                .count();
            if best_symbol.as_ref().is_none_or(|current: &String| {
                overlap > best_overlap || (overlap == best_overlap && symbol < current)
            }) {
                best_symbol = Some(symbol.clone());
                best_overlap = overlap;
            }
        }
        segments.push(SegmentContract {
            segment_index: segment.index,
            start: segment.start,
            end: segment.end,
            delta_ticks: segment.delta_ticks,
            contract: best_symbol.unwrap_or_else(|| "unknown".to_string()),
            overlap_rows: best_overlap,
            exact_ohlc_rows: 0,
            exact_volume_rows: 0,
        });
    }
    ContractMap {
        schema_version: 1,
        source: "coverage".to_string(),
        segments,
    }
}

pub fn read_contract_map(path: &Path) -> Result<ContractMap> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    let map: ContractMap = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse {}", path.display()))?;
    if map.schema_version != 1 {
        return Err(anyhow!(
            "{} uses unsupported contract map schema {}",
            path.display(),
            map.schema_version
        ));
    }
    Ok(map)
}

fn futures_sort_key(symbol: &str) -> Result<i32> {
    let chars = symbol.chars().collect::<Vec<_>>();
    if chars.len() < 3 {
        return Err(anyhow!("contract symbol '{symbol}' is too short"));
    }
    let digit_start = chars
        .iter()
        .rposition(|ch| !ch.is_ascii_digit())
        .map(|index| index + 1)
        .ok_or_else(|| anyhow!("contract symbol '{symbol}' has no month code"))?;
    if digit_start == 0 || digit_start >= chars.len() {
        return Err(anyhow!(
            "contract symbol '{symbol}' is missing month or year"
        ));
    }
    let month_code = chars[digit_start - 1];
    let year_text = chars[digit_start..].iter().collect::<String>();
    let mut year = year_text
        .parse::<i32>()
        .with_context(|| format!("contract symbol '{symbol}' has invalid year"))?;
    if year < 100 {
        year += 2000;
    }
    let month = month_number(month_code)
        .ok_or_else(|| anyhow!("contract symbol '{symbol}' has invalid month code"))?;
    Ok(year * 12 + month)
}

fn month_number(code: char) -> Option<i32> {
    match code {
        'F' => Some(1),
        'G' => Some(2),
        'H' => Some(3),
        'J' => Some(4),
        'K' => Some(5),
        'M' => Some(6),
        'N' => Some(7),
        'Q' => Some(8),
        'U' => Some(9),
        'V' => Some(10),
        'X' => Some(11),
        'Z' => Some(12),
        _ => None,
    }
}
