use std::collections::HashSet;
use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::Path;

use anyhow::{Context, Result, anyhow};
use csv::{ReaderBuilder, StringRecord, WriterBuilder};
use serde::Serialize;

use crate::ohlcv::{OhlcvBar, TickSpec, format_volume, parse_timestamp, parse_volume};

#[derive(Debug, Clone, Serialize)]
pub struct CsvSummary {
    pub rows: usize,
    pub first_timestamp: Option<chrono::DateTime<chrono::Utc>>,
    pub last_timestamp: Option<chrono::DateTime<chrono::Utc>>,
    pub duplicate_timestamps: usize,
    pub non_monotonic_rows: usize,
}

#[derive(Debug, Clone)]
pub struct CsvColumns {
    pub(crate) timestamp: usize,
    pub(crate) open: usize,
    pub(crate) high: usize,
    pub(crate) low: usize,
    pub(crate) close: usize,
    pub(crate) volume: usize,
}

impl CsvColumns {
    pub fn from_headers(headers: &StringRecord) -> Result<Self> {
        let timestamp = find_header(headers, &["timestamp", "time"])?;
        let open = find_header(headers, &["open"])?;
        let high = find_header(headers, &["high"])?;
        let low = find_header(headers, &["low"])?;
        let close = find_header(headers, &["close"])?;
        let volume = find_header(headers, &["volume"])?;
        Ok(Self {
            timestamp,
            open,
            high,
            low,
            close,
            volume,
        })
    }
}

pub fn read_ohlcv_csv(path: &Path, tick_spec: TickSpec) -> Result<Vec<OhlcvBar>> {
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let mut reader = ReaderBuilder::new()
        .has_headers(true)
        .from_reader(BufReader::new(file));
    let columns = CsvColumns::from_headers(reader.headers()?)?;
    let mut bars = Vec::new();
    for (row_number, record) in reader.records().enumerate() {
        let record = record.with_context(|| format!("failed to read row {}", row_number + 2))?;
        bars.push(parse_bar(&record, &columns, tick_spec).with_context(|| {
            format!("failed to parse {} row {}", path.display(), row_number + 2)
        })?);
    }
    Ok(bars)
}

pub fn summarize_csv(path: &Path, tick_spec: TickSpec) -> Result<CsvSummary> {
    let bars = read_ohlcv_csv(path, tick_spec)?;
    Ok(summarize_bars(&bars))
}

pub fn summarize_bars(bars: &[OhlcvBar]) -> CsvSummary {
    let mut duplicate_timestamps = 0;
    let mut non_monotonic_rows = 0;
    let mut seen = HashSet::with_capacity(bars.len());
    let mut previous = None;

    for bar in bars {
        if !seen.insert(bar.timestamp) {
            duplicate_timestamps += 1;
        }
        if previous.is_some_and(|previous| bar.timestamp <= previous) {
            non_monotonic_rows += 1;
        }
        previous = Some(bar.timestamp);
    }

    CsvSummary {
        rows: bars.len(),
        first_timestamp: bars.first().map(|bar| bar.timestamp),
        last_timestamp: bars.last().map(|bar| bar.timestamp),
        duplicate_timestamps,
        non_monotonic_rows,
    }
}

pub fn write_ohlcv_csv(path: &Path, bars: &[OhlcvBar], tick_spec: TickSpec) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create {}", parent.display()))?;
    }
    let tmp_path = path.with_extension("csv.tmp");
    let file = File::create(&tmp_path)
        .with_context(|| format!("failed to create {}", tmp_path.display()))?;
    let mut writer = WriterBuilder::new()
        .has_headers(true)
        .from_writer(BufWriter::new(file));
    writer.write_record(["timestamp", "open", "high", "low", "close", "volume"])?;
    for bar in bars {
        writer.write_record([
            bar.timestamp.format("%Y-%m-%d %H:%M:%S+00:00").to_string(),
            bar.open.format(tick_spec),
            bar.high.format(tick_spec),
            bar.low.format(tick_spec),
            bar.close.format(tick_spec),
            format_volume(bar.volume),
        ])?;
    }
    writer.flush()?;
    std::fs::rename(&tmp_path, path)
        .with_context(|| format!("failed to replace {}", path.display()))
}

pub fn parse_bar(
    record: &StringRecord,
    columns: &CsvColumns,
    tick_spec: TickSpec,
) -> Result<OhlcvBar> {
    let timestamp = parse_timestamp(field(record, columns.timestamp, "timestamp")?)?;
    let open = crate::ohlcv::TickPrice::parse(field(record, columns.open, "open")?, tick_spec)?;
    let high = crate::ohlcv::TickPrice::parse(field(record, columns.high, "high")?, tick_spec)?;
    let low = crate::ohlcv::TickPrice::parse(field(record, columns.low, "low")?, tick_spec)?;
    let close = crate::ohlcv::TickPrice::parse(field(record, columns.close, "close")?, tick_spec)?;
    let volume = parse_volume(field(record, columns.volume, "volume")?)?;
    if high < low {
        return Err(anyhow!("high is below low at {timestamp}"));
    }
    if open > high || close > high || open < low || close < low {
        return Err(anyhow!(
            "open/close is outside the high-low range at {timestamp}"
        ));
    }
    Ok(OhlcvBar {
        timestamp,
        open,
        high,
        low,
        close,
        volume,
    })
}

fn field<'a>(record: &'a StringRecord, index: usize, name: &str) -> Result<&'a str> {
    record
        .get(index)
        .ok_or_else(|| anyhow!("missing {name} column value"))
}

fn find_header(headers: &StringRecord, candidates: &[&str]) -> Result<usize> {
    headers
        .iter()
        .position(|header| {
            candidates
                .iter()
                .any(|candidate| header.trim().eq_ignore_ascii_case(candidate))
        })
        .ok_or_else(|| anyhow!("missing required column {}", candidates.join("/")))
}
