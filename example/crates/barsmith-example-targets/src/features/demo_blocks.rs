use anyhow::Result;
use barsmith_target_kit::{FeatureBlock, FeatureFrame};

use crate::indicators::{candle_patterns, moving_average, rsi, volatility};

pub const DEMO_FEATURE_OUTPUTS: &[&str] = &[
    "9ema",
    "20ema",
    "50ema",
    "200sma",
    "price_vs_9ema_dev",
    "price_vs_200sma_dev",
    "9ema_to_200sma",
    "rsi_7",
    "rsi_14",
    "rsi_21",
    "is_hammer",
    "is_shooting_star",
    "bullish_engulfing",
    "bearish_engulfing",
    "atr",
];

pub const DEMO_FEATURE_BLOCKS: &[FeatureBlock] = &[FeatureBlock::new(
    "atr_tp_atr_stop_demo_features",
    DEMO_FEATURE_OUTPUTS,
    200,
    compute_demo_features,
)];

fn compute_demo_features(frame: &mut FeatureFrame<'_>) -> Result<()> {
    let open = frame.f64_column("open")?;
    let high = frame.f64_column("high")?;
    let low = frame.f64_column("low")?;
    let close = frame.f64_column("close")?;

    let ema9 = moving_average::ema(&close, 9);
    let ema20 = moving_average::ema(&close, 20);
    let ema50 = moving_average::ema(&close, 50);
    let sma200 = moving_average::sma(&close, 200);

    frame.add_numeric_feature("price_vs_9ema_dev", deviation(&close, &ema9))?;
    frame.add_numeric_feature("price_vs_200sma_dev", deviation(&close, &sma200))?;
    frame.add_numeric_feature("9ema_to_200sma", deviation(&ema9, &sma200))?;
    frame.add_numeric_feature("9ema", ema9)?;
    frame.add_numeric_feature("20ema", ema20)?;
    frame.add_numeric_feature("50ema", ema50)?;
    frame.add_numeric_feature("200sma", sma200)?;
    frame.add_numeric_feature("rsi_7", rsi::rsi(&close, 7))?;
    frame.add_numeric_feature("rsi_14", rsi::rsi(&close, 14))?;
    frame.add_numeric_feature("rsi_21", rsi::rsi(&close, 21))?;
    frame.add_numeric_feature("atr", volatility::atr(&high, &low, &close, 14))?;

    frame.add_boolean_feature(
        "is_hammer",
        candle_patterns::hammer(&open, &high, &low, &close),
    )?;
    frame.add_boolean_feature(
        "is_shooting_star",
        candle_patterns::shooting_star(&open, &high, &low, &close),
    )?;
    frame.add_boolean_feature(
        "bullish_engulfing",
        candle_patterns::bullish_engulfing(&open, &close),
    )?;
    frame.add_boolean_feature(
        "bearish_engulfing",
        candle_patterns::bearish_engulfing(&open, &close),
    )?;

    Ok(())
}

fn deviation(values: &[f64], reference: &[f64]) -> Vec<f64> {
    values
        .iter()
        .zip(reference.iter())
        .map(|(value, reference)| {
            if !value.is_finite() || !reference.is_finite() || reference.abs() < f64::EPSILON {
                f64::NAN
            } else {
                (value - reference) / reference
            }
        })
        .collect()
}
