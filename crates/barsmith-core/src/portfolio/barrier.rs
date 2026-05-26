#![allow(
    // Target geometry functions use parallel OHLCV slices to avoid allocating
    // structs in hot feature-engineering paths.
    clippy::too_many_arguments,
    clippy::type_complexity
)]

mod highlow;
mod resolution;
mod tick;

#[cfg(test)]
mod tests;

pub use highlow::{
    compute_atr_bracket_target_resolution, compute_atr_multiple_bracket_target_resolution,
};
pub use resolution::TargetResolution;
pub use tick::{TickRoundMode, quantize_price_to_tick};

const SMALL_DIVISOR: f64 = 1e-9;
