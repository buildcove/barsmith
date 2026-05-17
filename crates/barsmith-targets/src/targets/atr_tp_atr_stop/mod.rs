use anyhow::Result;
use barsmith_core::config::Config;

use crate::targets::common::{
    attach::{TargetFrame, attach_atr_stop},
    barrier::compute_atr_tp_atr_stop_target_resolution,
};

pub mod features;

pub(crate) const ID: &str = "atr_tp_atr_stop";
pub(crate) const SUPPORTS_BOTH_CANONICAL: bool = false;
pub(crate) const DEFAULT_STOP_DISTANCE_COLUMN: Option<&str> = Some("atr_tp_atr_stop_risk");
pub(crate) const FEATURE_RANGES_JSON: &str = include_str!("feature_ranges.json");

pub(crate) fn attach(frame: &mut TargetFrame<'_>, config: &Config) -> Result<()> {
    attach_atr_stop(frame, config, ID, compute_atr_tp_atr_stop_target_resolution)
}
