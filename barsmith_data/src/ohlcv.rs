use std::fmt;
use std::str::FromStr;

use anyhow::{Context, Result, anyhow};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TickSpec {
    scale: i64,
    tick_units: i64,
    precision: usize,
}

impl TickSpec {
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(anyhow!("tick size cannot be empty"));
        }
        let (units, precision) = parse_decimal_units(trimmed, None)
            .with_context(|| format!("invalid tick size '{trimmed}'"))?;
        if units <= 0 {
            return Err(anyhow!("tick size must be positive"));
        }
        let scale = 10_i64
            .checked_pow(precision as u32)
            .ok_or_else(|| anyhow!("tick size has too much precision"))?;
        Ok(Self {
            scale,
            tick_units: units,
            precision,
        })
    }

    pub fn tick_size_label(self) -> String {
        format_units(self.tick_units, self.scale, self.precision)
    }

    fn price_units(self, raw: &str) -> Result<i64> {
        let (units, _) = parse_decimal_units(raw, Some(self.precision))
            .with_context(|| format!("invalid price '{raw}'"))?;
        Ok(units)
    }
}

impl FromStr for TickSpec {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        Self::parse(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TickPrice(pub i64);

impl TickPrice {
    pub fn parse(raw: &str, spec: TickSpec) -> Result<Self> {
        let units = spec.price_units(raw)?;
        if units % spec.tick_units != 0 {
            return Err(anyhow!(
                "price '{raw}' is not aligned to tick size {}",
                spec.tick_size_label()
            ));
        }
        Ok(Self(units / spec.tick_units))
    }

    pub fn from_fixed_nano(value: i64, spec: TickSpec) -> Result<Self> {
        if 1_000_000_000_i64 % spec.scale != 0 {
            return Err(anyhow!(
                "tick scale {} cannot exactly represent DBN fixed prices",
                spec.scale
            ));
        }
        let nanos_per_unit = 1_000_000_000_i64
            .checked_div(spec.scale)
            .ok_or_else(|| anyhow!("tick scale is too large for DBN fixed prices"))?;
        if value % nanos_per_unit != 0 {
            return Err(anyhow!(
                "DBN price {value} is not representable at the configured scale"
            ));
        }
        let units = value / nanos_per_unit;
        if units % spec.tick_units != 0 {
            return Err(anyhow!(
                "DBN price {value} is not aligned to tick size {}",
                spec.tick_size_label()
            ));
        }
        Ok(Self(units / spec.tick_units))
    }

    pub fn add_ticks(self, delta_ticks: i64) -> Self {
        Self(self.0 + delta_ticks)
    }

    pub fn format(self, spec: TickSpec) -> String {
        let units = self.0 * spec.tick_units;
        format_units(units, spec.scale, spec.precision)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OhlcvBar {
    pub timestamp: DateTime<Utc>,
    pub open: TickPrice,
    pub high: TickPrice,
    pub low: TickPrice,
    pub close: TickPrice,
    pub volume: u64,
}

impl OhlcvBar {
    pub fn adjusted(&self, delta_ticks: i64) -> Self {
        Self {
            timestamp: self.timestamp,
            open: self.open.add_ticks(delta_ticks),
            high: self.high.add_ticks(delta_ticks),
            low: self.low.add_ticks(delta_ticks),
            close: self.close.add_ticks(delta_ticks),
            volume: self.volume,
        }
    }

    pub fn same_ohlc(&self, other: &Self) -> bool {
        self.open == other.open
            && self.high == other.high
            && self.low == other.low
            && self.close == other.close
    }
}

pub fn parse_timestamp(raw: &str) -> Result<DateTime<Utc>> {
    let trimmed = raw.trim();
    if let Ok(value) = DateTime::parse_from_rfc3339(trimmed) {
        return Ok(value.with_timezone(&Utc));
    }

    for fmt in [
        "%Y-%m-%d %H:%M:%S%:z",
        "%Y-%m-%d %H:%M:%S%.f%:z",
        "%Y-%m-%dT%H:%M:%S%:z",
        "%Y-%m-%dT%H:%M:%S%.f%:z",
    ] {
        if let Ok(value) = DateTime::parse_from_str(trimmed, fmt) {
            return Ok(value.with_timezone(&Utc));
        }
    }

    Err(anyhow!("invalid UTC timestamp '{raw}'"))
}

pub fn parse_volume(raw: &str) -> Result<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("volume cannot be empty"));
    }
    let (whole, fractional) = trimmed
        .split_once('.')
        .map_or((trimmed, ""), |(whole, fractional)| (whole, fractional));
    if !fractional.chars().all(|ch| ch == '0') {
        return Err(anyhow!("fractional volume '{raw}' is not supported"));
    }
    whole
        .parse::<u64>()
        .with_context(|| format!("invalid volume '{raw}'"))
}

pub fn format_volume(value: u64) -> String {
    value.to_string()
}

fn parse_decimal_units(raw: &str, precision_override: Option<usize>) -> Result<(i64, usize)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("decimal cannot be empty"));
    }

    let negative = trimmed.starts_with('-');
    let unsigned = trimmed.strip_prefix(['-', '+']).unwrap_or(trimmed).trim();
    let (whole, fractional) = unsigned
        .split_once('.')
        .map_or((unsigned, ""), |(whole, fractional)| (whole, fractional));

    if whole.is_empty() && fractional.is_empty() {
        return Err(anyhow!("decimal has no digits"));
    }
    if !whole.chars().all(|ch| ch.is_ascii_digit())
        || !fractional.chars().all(|ch| ch.is_ascii_digit())
    {
        return Err(anyhow!("decimal contains non-digits"));
    }

    let precision = precision_override.unwrap_or(fractional.len());
    if fractional.len() > precision {
        return Err(anyhow!("decimal has more precision than allowed"));
    }

    let scale = 10_i64
        .checked_pow(precision as u32)
        .ok_or_else(|| anyhow!("decimal precision is too large"))?;
    let whole_value = if whole.is_empty() {
        0
    } else {
        whole.parse::<i64>()?
    };
    let mut fractional_string = fractional.to_string();
    while fractional_string.len() < precision {
        fractional_string.push('0');
    }
    let fractional_value = if fractional_string.is_empty() {
        0
    } else {
        fractional_string.parse::<i64>()?
    };
    let units = whole_value
        .checked_mul(scale)
        .and_then(|value| value.checked_add(fractional_value))
        .ok_or_else(|| anyhow!("decimal is too large"))?;

    Ok((if negative { -units } else { units }, precision))
}

fn format_units(units: i64, scale: i64, precision: usize) -> String {
    let negative = units < 0;
    let abs = units.abs();
    let whole = abs / scale;
    let fractional = abs % scale;
    if precision == 0 || fractional == 0 {
        return format!("{}{}", if negative { "-" } else { "" }, whole);
    }

    let mut fractional_text = format!("{fractional:0precision$}");
    while fractional_text.ends_with('0') {
        fractional_text.pop();
    }
    format!(
        "{}{}.{}",
        if negative { "-" } else { "" },
        whole,
        fractional_text
    )
}

impl fmt::Display for TickPrice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}
