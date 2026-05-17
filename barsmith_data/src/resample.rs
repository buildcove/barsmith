use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, TimeZone, Utc};
use csv::ReaderBuilder;

use crate::csv_io::{CsvColumns, parse_bar};
use crate::ohlcv::{OhlcvBar, TickPrice, TickSpec};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timeframe {
    seconds: i64,
}

impl Timeframe {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "30m" | "30min" | "30-min" => Ok(Self { seconds: 30 * 60 }),
            other => Err(anyhow!(
                "unsupported timeframe '{other}'. barsmith_data currently supports 30m"
            )),
        }
    }

    pub fn bucket_start(self, timestamp: DateTime<Utc>) -> Result<DateTime<Utc>> {
        let seconds = timestamp.timestamp();
        let bucket = seconds.div_euclid(self.seconds) * self.seconds;
        Utc.timestamp_opt(bucket, 0)
            .single()
            .ok_or_else(|| anyhow!("failed to build bucket timestamp for {timestamp}"))
    }
}

#[derive(Debug, Clone)]
struct AggregateBar {
    timestamp: DateTime<Utc>,
    open: TickPrice,
    high: TickPrice,
    low: TickPrice,
    close: TickPrice,
    volume: u64,
}

impl AggregateBar {
    fn new(timestamp: DateTime<Utc>, bar: &OhlcvBar) -> Self {
        Self {
            timestamp,
            open: bar.open,
            high: bar.high,
            low: bar.low,
            close: bar.close,
            volume: bar.volume,
        }
    }

    fn push(&mut self, bar: &OhlcvBar) -> Result<()> {
        self.high = self.high.max(bar.high);
        self.low = self.low.min(bar.low);
        self.close = bar.close;
        self.volume = self
            .volume
            .checked_add(bar.volume)
            .ok_or_else(|| anyhow!("volume overflow while resampling {}", self.timestamp))?;
        Ok(())
    }

    fn finish(self) -> OhlcvBar {
        OhlcvBar {
            timestamp: self.timestamp,
            open: self.open,
            high: self.high,
            low: self.low,
            close: self.close,
            volume: self.volume,
        }
    }
}

pub fn resample_csv(
    path: &Path,
    tick_spec: TickSpec,
    timeframe: Timeframe,
) -> Result<Vec<OhlcvBar>> {
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let mut reader = ReaderBuilder::new()
        .has_headers(true)
        .from_reader(BufReader::new(file));
    let columns = CsvColumns::from_headers(reader.headers()?)?;
    let mut output = Vec::new();
    let mut current: Option<AggregateBar> = None;
    let mut previous_source_timestamp = None;

    for (row_number, record) in reader.records().enumerate() {
        let record = record.with_context(|| format!("failed to read row {}", row_number + 2))?;
        let bar = parse_bar(&record, &columns, tick_spec).with_context(|| {
            format!("failed to parse {} row {}", path.display(), row_number + 2)
        })?;
        if previous_source_timestamp.is_some_and(|previous| bar.timestamp < previous) {
            return Err(anyhow!(
                "{} is not sorted at source row {}",
                path.display(),
                row_number + 2
            ));
        }
        previous_source_timestamp = Some(bar.timestamp);

        let bucket = timeframe.bucket_start(bar.timestamp)?;
        if current
            .as_ref()
            .is_some_and(|active| active.timestamp != bucket)
        {
            if let Some(active) = current.take() {
                output.push(active.finish());
            }
        }
        if let Some(active) = current.as_mut() {
            active.push(&bar)?;
        } else {
            current = Some(AggregateBar::new(bucket, &bar));
        }
    }

    if let Some(active) = current {
        output.push(active.finish());
    }
    Ok(output)
}

pub fn resample_bars(bars: &[OhlcvBar], timeframe: Timeframe) -> Result<Vec<OhlcvBar>> {
    let mut output = Vec::new();
    let mut current: Option<AggregateBar> = None;
    let mut previous_source_timestamp = None;

    for bar in bars {
        if previous_source_timestamp.is_some_and(|previous| bar.timestamp < previous) {
            return Err(anyhow!("input bars are not sorted at {}", bar.timestamp));
        }
        previous_source_timestamp = Some(bar.timestamp);

        let bucket = timeframe.bucket_start(bar.timestamp)?;
        if current
            .as_ref()
            .is_some_and(|active| active.timestamp != bucket)
        {
            if let Some(active) = current.take() {
                output.push(active.finish());
            }
        }
        if let Some(active) = current.as_mut() {
            active.push(bar)?;
        } else {
            current = Some(AggregateBar::new(bucket, bar));
        }
    }

    if let Some(active) = current {
        output.push(active.finish());
    }
    Ok(output)
}
