use anyhow::Result;
use barsmith_target_kit::{FeatureBlock, FeatureFrame};

use crate::indicators::gaps::gap_from_previous_close_pct;

pub const CUSTOM_FEATURE_BLOCKS: &[FeatureBlock] = &[FeatureBlock::new(
    "gap_features",
    &["user_gap_from_prev_close_pct", "user_large_gap_up"],
    1,
    compute_gap_features,
)];

fn compute_gap_features(frame: &mut FeatureFrame<'_>) -> Result<()> {
    let open = frame.f64_column("open")?;
    let close = frame.f64_column("close")?;
    let gap = gap_from_previous_close_pct(&open, &close);
    let large_gap_up = gap
        .iter()
        .map(|value| value.is_finite() && *value >= 0.0025)
        .collect();

    frame.add_numeric_feature("user_gap_from_prev_close_pct", gap)?;
    frame.add_boolean_feature("user_large_gap_up", large_gap_up)?;
    Ok(())
}

