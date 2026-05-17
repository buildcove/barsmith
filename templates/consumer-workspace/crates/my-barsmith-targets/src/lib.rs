pub mod features;
pub mod indicators;
pub mod targets;

use barsmith_target_kit::{TargetMetadata, TargetRegistry};

pub const TARGETS: &[TargetMetadata] = &[targets::my_target::METADATA];
pub const TARGET_REGISTRY: TargetRegistry =
    TargetRegistry::new(TARGETS, Some(targets::my_target::ID));

