use std::collections::HashMap;
use std::path::Path;

use anyhow::{Result, anyhow};

use crate::ohlcv::{OhlcvBar, TickSpec};

pub fn is_dbn_path(path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|value| value.to_str()) else {
        return false;
    };
    file_name.ends_with(".dbn") || file_name.ends_with(".dbn.zst")
}

#[cfg(feature = "databento-dbn")]
pub fn read_ohlcv_by_symbol(
    path: &Path,
    tick_spec: TickSpec,
) -> Result<HashMap<String, Vec<OhlcvBar>>> {
    use dbn::decode::DbnDecoder;

    if path
        .file_name()
        .and_then(|value| value.to_str())
        .is_some_and(|name| name.ends_with(".zst"))
    {
        collect_ohlcv(DbnDecoder::from_zstd_file(path)?, tick_spec)
    } else {
        collect_ohlcv(DbnDecoder::from_file(path)?, tick_spec)
    }
}

#[cfg(feature = "databento-dbn")]
fn collect_ohlcv<D>(decoder: D, tick_spec: TickSpec) -> Result<HashMap<String, Vec<OhlcvBar>>>
where
    D: dbn::decode::DbnMetadata + dbn::decode::DecodeStream,
{
    use crate::ohlcv::TickPrice;
    use chrono::{TimeZone, Utc};
    use dbn::record::OhlcvMsg;
    use dbn::symbol_map::SymbolIndex;
    use fallible_streaming_iterator::FallibleStreamingIterator;

    let symbol_map = decoder.metadata().symbol_map()?;
    let mut stream = decoder.decode_stream::<OhlcvMsg>();
    let mut output: HashMap<String, Vec<OhlcvBar>> = HashMap::new();

    while let Some(record) = stream.next()? {
        let symbol = symbol_map
            .get_for_rec(record)
            .map(|value| value.to_string())
            .unwrap_or_else(|| record.hd.instrument_id.to_string());
        let seconds = i64::try_from(record.hd.ts_event / 1_000_000_000)
            .map_err(|_| anyhow!("DBN timestamp {} is outside i64 range", record.hd.ts_event))?;
        let nanos = (record.hd.ts_event % 1_000_000_000) as u32;
        let timestamp = Utc
            .timestamp_opt(seconds, nanos)
            .single()
            .ok_or_else(|| anyhow!("invalid DBN timestamp {}", record.hd.ts_event))?;
        output.entry(symbol).or_default().push(OhlcvBar {
            timestamp,
            open: TickPrice::from_fixed_nano(record.open, tick_spec)?,
            high: TickPrice::from_fixed_nano(record.high, tick_spec)?,
            low: TickPrice::from_fixed_nano(record.low, tick_spec)?,
            close: TickPrice::from_fixed_nano(record.close, tick_spec)?,
            volume: record.volume,
        });
    }

    for bars in output.values_mut() {
        bars.sort_by_key(|bar| bar.timestamp);
    }
    Ok(output)
}

#[cfg(not(feature = "databento-dbn"))]
pub fn read_ohlcv_by_symbol(
    path: &Path,
    _tick_spec: TickSpec,
) -> Result<HashMap<String, Vec<OhlcvBar>>> {
    Err(anyhow!(
        "{} is a DBN file. Rebuild with --features databento-dbn or use the Databento CSV export directory.",
        path.display()
    ))
}
