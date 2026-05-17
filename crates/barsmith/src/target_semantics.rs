use anyhow::Result;
use barsmith_core::config::Direction;
use barsmith_targets::TargetRegistry;

pub(crate) use barsmith_targets::targets::registry::normalize_target;

pub(crate) fn inferred_stop_distance_column_with_registry(
    target: &str,
    registry: TargetRegistry,
) -> Option<String> {
    registry.inferred_stop_distance_column(target)
}

pub(crate) fn reject_ambiguous_direction_with_registry(
    target: &str,
    direction: Direction,
    registry: TargetRegistry,
) -> Result<()> {
    registry.reject_ambiguous_direction(target, direction)
}

pub(crate) fn reject_ambiguous_direction_label_with_registry(
    target: &str,
    direction: Option<&str>,
    registry: TargetRegistry,
) -> Result<()> {
    registry.reject_ambiguous_direction_label(target, direction)
}
