use anyhow::{Result, anyhow};
use barsmith_core::config::{Config, Direction, PositionSizingMode};

use super::atr_tp_atr_stop;
use crate::targets::TargetFrame;

pub type TargetAttachFn = for<'a> fn(&mut TargetFrame<'a>, &Config) -> Result<()>;

#[derive(Debug, Clone, Copy)]
pub struct TargetMetadata {
    pub id: &'static str,
    pub supports_both_canonical: bool,
    pub default_stop_distance_column: Option<&'static str>,
    pub feature_ranges_json: &'static str,
    attach: TargetAttachFn,
}

impl TargetMetadata {
    pub const fn new(
        id: &'static str,
        supports_both_canonical: bool,
        default_stop_distance_column: Option<&'static str>,
        feature_ranges_json: &'static str,
        attach: TargetAttachFn,
    ) -> Self {
        Self {
            id,
            supports_both_canonical,
            default_stop_distance_column,
            feature_ranges_json,
            attach,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TargetRegistry {
    targets: &'static [TargetMetadata],
    default_target_id: &'static str,
}

impl TargetRegistry {
    pub const fn new(targets: &'static [TargetMetadata], default_target_id: &'static str) -> Self {
        Self {
            targets,
            default_target_id,
        }
    }

    pub fn default_target_id(self) -> &'static str {
        self.default_target_id
    }

    pub fn metadata_for(self, target: &str) -> Option<&'static TargetMetadata> {
        self.targets.iter().find(|metadata| metadata.id == target)
    }

    pub fn supported_targets(self) -> Vec<&'static str> {
        self.targets.iter().map(|metadata| metadata.id).collect()
    }

    pub fn ensure_supported_target(self, target: &str) -> Result<()> {
        if self.metadata_for(target).is_some() {
            return Ok(());
        }
        Err(anyhow!(
            "Unsupported target '{target}'. Supported targets: {}",
            self.supported_targets().join(", ")
        ))
    }

    pub fn attach_target(self, frame: &mut TargetFrame<'_>, config: &Config) -> Result<()> {
        let metadata = self.metadata_for(&config.target).ok_or_else(|| {
            anyhow!(
                "Unsupported target '{}'. Supported targets: {}",
                config.target,
                self.supported_targets().join(", ")
            )
        })?;
        (metadata.attach)(frame, config)
    }

    pub fn inferred_stop_distance_column(self, target: &str) -> Option<String> {
        self.metadata_for(target)
            .and_then(|metadata| metadata.default_stop_distance_column)
            .map(str::to_string)
    }

    pub fn feature_ranges_json(self, target: &str) -> Option<&'static str> {
        self.metadata_for(target)
            .map(|metadata| metadata.feature_ranges_json)
    }

    pub fn reject_ambiguous_direction(self, target: &str, direction: Direction) -> Result<()> {
        if matches!(direction, Direction::Both) {
            if let Some(metadata) = self.metadata_for(target) {
                if !metadata.supports_both_canonical {
                    return Err(anyhow!(
                        "--direction both is not supported for canonical target {}. Run separate long and short searches, or use --direction long / --direction short.",
                        metadata.id
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn reject_ambiguous_direction_label(
        self,
        target: &str,
        direction: Option<&str>,
    ) -> Result<()> {
        if matches!(direction.map(str::trim), Some(label) if label.eq_ignore_ascii_case("both")) {
            if let Some(metadata) = self.metadata_for(target) {
                if !metadata.supports_both_canonical {
                    return Err(anyhow!(
                        "direction 'both' is not supported for canonical target {}. Run separate long and short searches, or use direction 'long' / 'short'.",
                        metadata.id
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn is_target_output_column(self, name: &str) -> bool {
        if name == "rr_long" || name == "rr_short" || name.starts_with("rr_") {
            return true;
        }

        self.targets.iter().any(|metadata| {
            name == metadata.id
                || name
                    .strip_prefix(metadata.id)
                    .is_some_and(|suffix| TARGET_SUFFIXES.contains(&suffix))
        })
    }

    fn canonical_risk_column(self, column: &str) -> Option<&'static str> {
        self.targets
            .iter()
            .find(|metadata| metadata.default_stop_distance_column == Some(column))
            .map(|metadata| metadata.id)
    }

    pub fn risk_model(
        self,
        position_sizing: PositionSizingMode,
        stop_distance_column: Option<&str>,
    ) -> &'static str {
        match position_sizing {
            PositionSizingMode::Fractional => "fractional_r",
            PositionSizingMode::Contracts => match stop_distance_column {
                Some(column) if self.canonical_risk_column(column).is_some() => {
                    "realized_tick_rounded_target_risk"
                }
                _ => "raw_stop_distance_column",
            },
        }
    }
}

pub const TARGETS: &[TargetMetadata] = &[TargetMetadata::new(
    atr_tp_atr_stop::ID,
    atr_tp_atr_stop::SUPPORTS_BOTH_CANONICAL,
    atr_tp_atr_stop::DEFAULT_STOP_DISTANCE_COLUMN,
    atr_tp_atr_stop::FEATURE_RANGES_JSON,
    atr_tp_atr_stop::attach,
)];

pub const PUBLIC_TARGET_REGISTRY: TargetRegistry =
    TargetRegistry::new(TARGETS, atr_tp_atr_stop::ID);

pub fn default_target_id() -> &'static str {
    PUBLIC_TARGET_REGISTRY.default_target_id()
}

pub fn normalize_target(target: &str) -> String {
    target.to_string()
}

pub fn metadata_for(target: &str) -> Option<&'static TargetMetadata> {
    PUBLIC_TARGET_REGISTRY.metadata_for(target)
}

pub fn supported_targets() -> Vec<&'static str> {
    PUBLIC_TARGET_REGISTRY.supported_targets()
}

pub fn ensure_supported_target(target: &str) -> Result<()> {
    PUBLIC_TARGET_REGISTRY.ensure_supported_target(target)
}

pub(crate) fn attach_target(
    frame: &mut TargetFrame<'_>,
    config: &Config,
    registry: TargetRegistry,
) -> Result<()> {
    registry.attach_target(frame, config)
}

pub fn inferred_stop_distance_column(target: &str) -> Option<String> {
    PUBLIC_TARGET_REGISTRY.inferred_stop_distance_column(target)
}

pub fn feature_ranges_json(target: &str) -> Option<&'static str> {
    PUBLIC_TARGET_REGISTRY.feature_ranges_json(target)
}

pub fn reject_ambiguous_direction(target: &str, direction: Direction) -> Result<()> {
    PUBLIC_TARGET_REGISTRY.reject_ambiguous_direction(target, direction)
}

pub fn reject_ambiguous_direction_label(target: &str, direction: Option<&str>) -> Result<()> {
    PUBLIC_TARGET_REGISTRY.reject_ambiguous_direction_label(target, direction)
}

pub fn risk_model(
    position_sizing: PositionSizingMode,
    stop_distance_column: Option<&str>,
) -> &'static str {
    PUBLIC_TARGET_REGISTRY.risk_model(position_sizing, stop_distance_column)
}

pub fn is_target_output_column(name: &str) -> bool {
    PUBLIC_TARGET_REGISTRY.is_target_output_column(name)
}

const TARGET_SUFFIXES: &[&str] = &[
    "_long",
    "_short",
    "_eligible",
    "_eligible_long",
    "_eligible_short",
    "_exit_i",
    "_exit_i_long",
    "_exit_i_short",
    "_risk",
    "_risk_long",
    "_risk_short",
];

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn target_ids_are_unique() {
        let mut seen = HashSet::new();
        for metadata in TARGETS {
            assert!(
                seen.insert(metadata.id),
                "duplicate target id in registry: {}",
                metadata.id
            );
        }
    }

    #[test]
    fn default_risk_columns_are_treated_as_target_outputs() {
        for metadata in TARGETS {
            if let Some(column) = metadata.default_stop_distance_column {
                assert!(
                    is_target_output_column(column),
                    "default risk column should be excluded from the searchable catalog: {column}"
                );
            }
        }
    }

    #[test]
    fn unknown_targets_are_not_supported() {
        assert!(metadata_for("__unknown_target__").is_none());
    }

    #[test]
    fn public_registry_exposes_only_atr_tp_atr_stop() {
        assert_eq!(supported_targets(), vec!["atr_tp_atr_stop"]);
    }
}
