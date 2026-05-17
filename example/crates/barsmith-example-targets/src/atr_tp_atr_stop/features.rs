use barsmith_target_kit::{PairwiseRule, TargetFeatureSpec};

pub const BOOLEAN_NOTE: &str = "Example candle-pattern feature for atr_tp_atr_stop";
pub const CONTINUOUS_NOTE: &str =
    "Example numeric feature for atr_tp_atr_stop; thresholds come from the target range file";

pub const BOOLEAN_FEATURES: &[&str] = &[
    "is_hammer",
    "is_shooting_star",
    "bullish_engulfing",
    "bearish_engulfing",
];

pub const CONTINUOUS_FEATURES: &[&str] = &[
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
];

pub const PAIRWISE_BASE_NUMERIC_FEATURES: &[&str] = CONTINUOUS_FEATURES;
pub const PAIRWISE_EXTRA_NUMERIC_FEATURES: &[&str] = &[];

pub const PAIRWISE_NUMERIC_RULES: &[PairwiseRule] = &[];

pub const FEATURE_SPEC: TargetFeatureSpec = TargetFeatureSpec::new(
    BOOLEAN_NOTE,
    CONTINUOUS_NOTE,
    BOOLEAN_FEATURES,
    CONTINUOUS_FEATURES,
    PAIRWISE_BASE_NUMERIC_FEATURES,
    PAIRWISE_EXTRA_NUMERIC_FEATURES,
    PAIRWISE_NUMERIC_RULES,
);
