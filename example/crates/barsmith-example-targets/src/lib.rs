pub mod atr_tp_atr_stop;
pub mod features;
pub mod indicators;

use barsmith_target_kit::{TargetMetadata, TargetRegistry};

pub const TARGETS: &[TargetMetadata] = &[atr_tp_atr_stop::METADATA];

pub const EXAMPLE_TARGET_REGISTRY: TargetRegistry =
    TargetRegistry::new(TARGETS, Some(atr_tp_atr_stop::ID));
