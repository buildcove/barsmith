use std::collections::HashSet;

use anyhow::{Result, anyhow};
use barsmith_core::config::{Config, Direction, PositionSizingMode};

use crate::feature_policy::FeaturePolicy;
use crate::targets::{FeatureFrame, TargetFrame};

pub type TargetAttachFn = for<'a> fn(&mut TargetFrame<'a>, &Config) -> Result<()>;
pub type FeatureBlockFn = for<'a> fn(&mut FeatureFrame<'a>) -> Result<()>;

#[derive(Debug, Clone, Copy)]
pub struct FeatureBlock {
    pub name: &'static str,
    pub outputs: &'static [&'static str],
    pub warmup: usize,
    pub compute: FeatureBlockFn,
}

impl FeatureBlock {
    pub const fn new(
        name: &'static str,
        outputs: &'static [&'static str],
        warmup: usize,
        compute: FeatureBlockFn,
    ) -> Self {
        Self {
            name,
            outputs,
            warmup,
            compute,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PairwiseRule {
    pub feature: &'static str,
    pub use_default: bool,
    pub include: &'static [&'static str],
    pub exclude: &'static [&'static str],
}

#[derive(Debug, Clone, Copy)]
pub struct TargetFeatureSpec {
    pub boolean_note: &'static str,
    pub continuous_note: &'static str,
    pub boolean_features: &'static [&'static str],
    pub continuous_features: &'static [&'static str],
    pub pairwise_base_numeric_features: &'static [&'static str],
    pub pairwise_extra_numeric_features: &'static [&'static str],
    pub pairwise_numeric_rules: &'static [PairwiseRule],
}

impl TargetFeatureSpec {
    pub const fn new(
        boolean_note: &'static str,
        continuous_note: &'static str,
        boolean_features: &'static [&'static str],
        continuous_features: &'static [&'static str],
        pairwise_base_numeric_features: &'static [&'static str],
        pairwise_extra_numeric_features: &'static [&'static str],
        pairwise_numeric_rules: &'static [PairwiseRule],
    ) -> Self {
        Self {
            boolean_note,
            continuous_note,
            boolean_features,
            continuous_features,
            pairwise_base_numeric_features,
            pairwise_extra_numeric_features,
            pairwise_numeric_rules,
        }
    }

    pub fn pairwise_declared_feature_names(self) -> Vec<&'static str> {
        let mut names: Vec<&'static str> = Vec::new();
        names.extend_from_slice(self.pairwise_base_numeric_features);
        names.extend_from_slice(self.pairwise_extra_numeric_features);

        for rule in self.pairwise_numeric_rules {
            names.push(rule.feature);
            names.extend_from_slice(rule.include);
        }

        names.sort_unstable();
        names.dedup();
        names
    }

    pub fn searchable_numeric_feature_names(self) -> Vec<&'static str> {
        let mut names = self.pairwise_declared_feature_names();
        names.extend_from_slice(self.continuous_features);
        names.sort_unstable();
        names.dedup();
        names
    }

    pub fn allowed_partners_for(self, feature: &str) -> Vec<&'static str> {
        let rule = self.find_pairwise_rule(feature);
        let mut partners: Vec<&'static str> = Vec::new();

        if rule.map(|r| r.use_default).unwrap_or(true) {
            partners.extend_from_slice(self.pairwise_base_numeric_features);
        }
        if let Some(rule) = rule {
            partners.extend_from_slice(rule.include);
        }

        let mut excluded: HashSet<&str> = HashSet::new();
        if let Some(rule) = rule {
            for &raw in rule.exclude {
                excluded.insert(if raw == "self" { feature } else { raw });
            }
        } else {
            excluded.insert(feature);
        }

        partners
            .into_iter()
            .filter(|partner| !excluded.contains(partner))
            .collect()
    }

    pub fn pair_allowed(self, left: &str, right: &str) -> bool {
        if left == right {
            return false;
        }

        let left_partners = self.allowed_partners_for(left);
        if left_partners.contains(&right) {
            return true;
        }

        let right_partners = self.allowed_partners_for(right);
        right_partners.contains(&left)
    }

    fn find_pairwise_rule(self, name: &str) -> Option<&'static PairwiseRule> {
        self.pairwise_numeric_rules
            .iter()
            .find(|rule| rule.feature == name)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TargetMetadata {
    pub id: &'static str,
    pub supports_both_canonical: bool,
    pub default_stop_distance_column: Option<&'static str>,
    pub feature_policy_json: &'static str,
    pub feature_spec: TargetFeatureSpec,
    pub feature_blocks: &'static [FeatureBlock],
    pub banned_formula_features: &'static [&'static str],
    attach: TargetAttachFn,
}

impl TargetMetadata {
    pub const fn new(
        id: &'static str,
        supports_both_canonical: bool,
        default_stop_distance_column: Option<&'static str>,
        feature_policy_json: &'static str,
        feature_spec: TargetFeatureSpec,
        feature_blocks: &'static [FeatureBlock],
        attach: TargetAttachFn,
    ) -> Self {
        Self {
            id,
            supports_both_canonical,
            default_stop_distance_column,
            feature_policy_json,
            feature_spec,
            feature_blocks,
            banned_formula_features: &[],
            attach,
        }
    }

    pub const fn with_banned_formula_features(mut self, features: &'static [&'static str]) -> Self {
        self.banned_formula_features = features;
        self
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TargetRegistry {
    targets: &'static [TargetMetadata],
    default_target_id: Option<&'static str>,
}

impl TargetRegistry {
    pub const fn new(
        targets: &'static [TargetMetadata],
        default_target_id: Option<&'static str>,
    ) -> Self {
        Self {
            targets,
            default_target_id,
        }
    }

    pub fn default_target_id(self) -> Option<&'static str> {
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
        Err(self.unsupported_target_error(target))
    }

    pub fn attach_target(self, frame: &mut TargetFrame<'_>, config: &Config) -> Result<()> {
        let metadata = self
            .metadata_for(&config.target)
            .ok_or_else(|| self.unsupported_target_error(&config.target))?;
        (metadata.attach)(frame, config)
    }

    pub fn feature_spec(self, target: &str) -> Option<TargetFeatureSpec> {
        self.metadata_for(target)
            .map(|metadata| metadata.feature_spec)
    }

    pub fn feature_blocks(self, target: &str) -> Option<&'static [FeatureBlock]> {
        self.metadata_for(target)
            .map(|metadata| metadata.feature_blocks)
    }

    pub fn inferred_stop_distance_column(self, target: &str) -> Option<String> {
        self.metadata_for(target)
            .and_then(|metadata| metadata.default_stop_distance_column)
            .map(str::to_string)
    }

    pub fn feature_policy_json(self, target: &str) -> Option<&'static str> {
        self.metadata_for(target)
            .map(|metadata| metadata.feature_policy_json)
    }

    pub fn feature_policy(self, target: &str) -> Result<FeaturePolicy> {
        let json = self
            .feature_policy_json(target)
            .ok_or_else(|| anyhow!("unsupported target '{target}' while loading feature policy"))?;
        FeaturePolicy::parse(json, target)
    }

    pub fn banned_formula_features(self, target: &str) -> &'static [&'static str] {
        self.metadata_for(target)
            .map(|metadata| metadata.banned_formula_features)
            .unwrap_or(&[])
    }

    pub fn banned_formula_feature_names(self, target: &str) -> Vec<String> {
        let mut features: Vec<String> = self
            .banned_formula_features(target)
            .iter()
            .map(|feature| (*feature).to_string())
            .collect();

        if let Ok(policy) = self.feature_policy(target) {
            features.extend(policy.banned_formula_features());
        }

        features.sort();
        features.dedup();
        features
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

    fn unsupported_target_error(self, target: &str) -> anyhow::Error {
        if self.targets.is_empty() {
            return anyhow!(
                "Unsupported target '{target}'. This binary has no configured targets. Use a target wrapper binary or call barsmith_bars::run_with_registry(...) with a registry from your target crate."
            );
        }
        anyhow!(
            "Unsupported target '{target}'. Supported targets: {}",
            self.supported_targets().join(", ")
        )
    }
}

pub const TARGETS: &[TargetMetadata] = &[];
pub const EMPTY_TARGET_REGISTRY: TargetRegistry = TargetRegistry::new(TARGETS, None);
pub const PUBLIC_TARGET_REGISTRY: TargetRegistry = EMPTY_TARGET_REGISTRY;

pub fn default_target_id() -> Option<&'static str> {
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

pub fn feature_policy_json(target: &str) -> Option<&'static str> {
    PUBLIC_TARGET_REGISTRY.feature_policy_json(target)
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
    use super::*;

    #[test]
    fn framework_registry_has_no_targets() {
        assert!(supported_targets().is_empty());
        assert!(default_target_id().is_none());
    }

    #[test]
    fn empty_registry_explains_that_a_wrapper_is_required() {
        let err = PUBLIC_TARGET_REGISTRY
            .ensure_supported_target("__unknown_target__")
            .unwrap_err()
            .to_string();
        assert!(err.contains("no configured targets"));
    }
}
