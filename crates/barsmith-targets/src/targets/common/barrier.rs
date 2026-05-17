#![allow(
    // Target geometry functions use parallel OHLCV slices to avoid allocating
    // structs in hot feature-engineering paths.
    clippy::too_many_arguments,
    clippy::type_complexity
)]

mod highlow;
mod resolution;
mod tick;

pub(crate) use highlow::compute_atr_tp_atr_stop_target_resolution;
pub(crate) use resolution::TargetResolution;
#[cfg(test)]
pub(crate) use tick::{TickRoundMode, quantize_price_to_tick};

const SMALL_DIVISOR: f64 = 1e-9;
