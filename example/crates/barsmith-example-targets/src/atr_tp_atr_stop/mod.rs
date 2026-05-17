use anyhow::Result;
use barsmith_core::config::Config;
use barsmith_target_kit::{
    TargetFrame, TargetMetadata,
    targets::common::{attach::attach_atr_stop, barrier::compute_atr_bracket_target_resolution},
};

use crate::features::demo_blocks::DEMO_FEATURE_BLOCKS;

pub mod features;

pub const ID: &str = "atr_tp_atr_stop";
pub const SUPPORTS_BOTH_CANONICAL: bool = false;
pub const DEFAULT_STOP_DISTANCE_COLUMN: Option<&str> = Some("atr_tp_atr_stop_risk");
pub const FEATURE_RANGES_JSON: &str = include_str!("feature_ranges.json");

pub const METADATA: TargetMetadata = TargetMetadata::new(
    ID,
    SUPPORTS_BOTH_CANONICAL,
    DEFAULT_STOP_DISTANCE_COLUMN,
    FEATURE_RANGES_JSON,
    features::FEATURE_SPEC,
    DEMO_FEATURE_BLOCKS,
    attach,
);

pub fn attach(frame: &mut TargetFrame<'_>, config: &Config) -> Result<()> {
    attach_atr_stop(frame, config, ID, compute_atr_bracket_target_resolution)
}
