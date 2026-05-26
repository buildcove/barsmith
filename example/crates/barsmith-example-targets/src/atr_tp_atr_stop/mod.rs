use anyhow::{Context, Result};
use barsmith_core::portfolio::barrier::compute_atr_bracket_target_resolution;
use barsmith_sdk::{Config, TargetFrame, TargetMetadata};

use crate::features::demo_blocks::DEMO_FEATURE_BLOCKS;

pub mod features;

pub const ID: &str = "atr_tp_atr_stop";
pub const SUPPORTS_BOTH_CANONICAL: bool = false;
pub const DEFAULT_STOP_DISTANCE_COLUMN: Option<&str> = Some("atr_tp_atr_stop_risk");
pub const FEATURE_POLICY_JSON: &str = include_str!("feature_policy.json");

pub const METADATA: TargetMetadata = TargetMetadata::new(
    ID,
    SUPPORTS_BOTH_CANONICAL,
    DEFAULT_STOP_DISTANCE_COLUMN,
    FEATURE_POLICY_JSON,
    features::FEATURE_SPEC,
    DEMO_FEATURE_BLOCKS,
    attach,
);

pub fn attach(frame: &mut TargetFrame<'_>, config: &Config) -> Result<()> {
    let open = frame.column_with_nans("open")?;
    let high = frame.column_with_nans("high")?;
    let low = frame.column_with_nans("low")?;
    let close = frame.column_with_nans("close")?;
    let atr = frame
        .column_with_nans("atr")
        .with_context(|| missing_atr_context(ID))?;
    let target = compute_atr_bracket_target_resolution(
        &open,
        &high,
        &low,
        &close,
        &atr,
        config.tick_size,
        frame.resolve_end_idx(config)?,
        config.direction,
    );

    frame.write_risk_target_resolution(ID, config.direction, target, &open, &close)
}

fn missing_atr_context(target_name: &str) -> String {
    format!(
        "Missing required 'atr' column for {target_name} target. Re-generate the engineered dataset \
         with --ack-source-change or choose a fresh --run-id so 'atr' is present."
    )
}
