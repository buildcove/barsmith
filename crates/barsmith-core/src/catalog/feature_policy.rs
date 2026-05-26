use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

const FEATURE_POLICY_SCHEMA_VERSION: u32 = 1;
const FEATURE_POLICY_KIND: &str = "barsmith_feature_policy";

#[derive(Debug, Clone, Deserialize)]
pub struct FeaturePolicy {
    pub schema_version: u32,
    pub kind: String,
    pub target: String,
    #[serde(default)]
    pub features: BTreeMap<String, PolicyFeature>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PolicyFeature {
    pub kind: FeatureKind,
    #[serde(default)]
    pub search: SearchPolicy,
    #[serde(default)]
    pub formula_policy: FormulaPolicy,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub disabled_reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeatureKind {
    Boolean,
    Numeric,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchState {
    Enabled,
    HardDisabled,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FormulaPolicy {
    #[default]
    Allowed,
    Banned,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SearchPolicy {
    #[serde(default = "enabled_state")]
    pub state: SearchState,
    #[serde(default)]
    pub min: Option<serde_json::Value>,
    #[serde(default)]
    pub max: Option<serde_json::Value>,
    #[serde(default)]
    pub increment: Option<serde_json::Value>,
    #[serde(default)]
    pub operators: Vec<String>,
}

impl Default for SearchPolicy {
    fn default() -> Self {
        Self {
            state: SearchState::Enabled,
            min: None,
            max: None,
            increment: None,
            operators: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct EnabledBooleanFeature {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone)]
pub struct EnabledNumericFeature {
    pub name: String,
    pub description: String,
    pub min: serde_json::Value,
    pub max: serde_json::Value,
    pub increment: serde_json::Value,
    pub operators: Vec<String>,
}

impl FeaturePolicy {
    pub fn parse(policy_json: &str, expected_target: &str) -> Result<Self> {
        let policy: Self =
            serde_json::from_str(policy_json).context("failed to parse feature_policy.json")?;
        policy.validate(expected_target)?;
        Ok(policy)
    }

    pub fn enabled_boolean_features(&self) -> Vec<EnabledBooleanFeature> {
        self.features
            .iter()
            .filter(|(_, feature)| {
                feature.kind == FeatureKind::Boolean && feature.search.state == SearchState::Enabled
            })
            .map(|(name, feature)| EnabledBooleanFeature {
                name: name.clone(),
                description: feature
                    .description
                    .clone()
                    .unwrap_or_else(|| "Target boolean feature".to_string()),
            })
            .collect()
    }

    pub fn enabled_numeric_features(
        &self,
        enumeration_compat_features: &BTreeSet<String>,
    ) -> Result<Vec<EnabledNumericFeature>> {
        for name in enumeration_compat_features {
            let Some(feature) = self.features.get(name) else {
                bail!(
                    "run policy asks to rehydrate unknown feature '{}' for enumeration compatibility",
                    name
                );
            };
            if feature.kind != FeatureKind::Numeric {
                bail!(
                    "run policy asks to rehydrate non-numeric feature '{}' for scalar threshold compatibility",
                    name
                );
            }
        }

        let mut out = Vec::new();
        for (name, feature) in &self.features {
            if feature.kind != FeatureKind::Numeric {
                continue;
            }
            let enabled = feature.search.state == SearchState::Enabled
                || enumeration_compat_features.contains(name);
            if !enabled {
                continue;
            }
            out.push(EnabledNumericFeature {
                name: name.clone(),
                description: feature
                    .description
                    .clone()
                    .unwrap_or_else(|| "Target numeric feature".to_string()),
                min: feature
                    .search
                    .min
                    .clone()
                    .ok_or_else(|| missing_numeric_field(name, "min"))?,
                max: feature
                    .search
                    .max
                    .clone()
                    .ok_or_else(|| missing_numeric_field(name, "max"))?,
                increment: feature
                    .search
                    .increment
                    .clone()
                    .ok_or_else(|| missing_numeric_field(name, "increment"))?,
                operators: feature.search.operators.clone(),
            });
        }
        Ok(out)
    }

    pub fn hard_disabled_features(&self) -> Vec<String> {
        self.features
            .iter()
            .filter(|(_, feature)| feature.search.state == SearchState::HardDisabled)
            .map(|(name, _)| name.clone())
            .collect()
    }

    pub fn banned_formula_features(&self) -> Vec<String> {
        self.features
            .iter()
            .filter(|(_, feature)| feature.formula_policy == FormulaPolicy::Banned)
            .map(|(name, _)| name.clone())
            .collect()
    }

    fn validate(&self, expected_target: &str) -> Result<()> {
        if self.schema_version != FEATURE_POLICY_SCHEMA_VERSION {
            bail!(
                "feature_policy.json for target '{}' uses unsupported schema_version {}",
                expected_target,
                self.schema_version
            );
        }
        if self.kind != FEATURE_POLICY_KIND {
            bail!(
                "feature_policy.json for target '{}' has kind '{}', expected '{}'",
                expected_target,
                self.kind,
                FEATURE_POLICY_KIND
            );
        }
        if self.target != expected_target {
            bail!(
                "feature_policy.json target '{}' does not match registry target '{}'",
                self.target,
                expected_target
            );
        }

        for (name, feature) in &self.features {
            if name.trim().is_empty() {
                bail!("feature_policy.json contains an empty feature name");
            }
            if feature.search.state == SearchState::HardDisabled
                && feature
                    .disabled_reason
                    .as_ref()
                    .is_none_or(|reason| reason.trim().is_empty())
            {
                bail!(
                    "feature_policy.json hard-disables '{}' but does not explain why",
                    name
                );
            }
            if feature.kind == FeatureKind::Numeric
                && feature.search.state == SearchState::Enabled
                && (feature.search.min.is_none()
                    || feature.search.max.is_none()
                    || feature.search.increment.is_none()
                    || feature.search.operators.is_empty())
            {
                bail!(
                    "feature_policy.json numeric feature '{}' is enabled but has incomplete threshold settings",
                    name
                );
            }
        }

        Ok(())
    }
}

fn enabled_state() -> SearchState {
    SearchState::Enabled
}

fn missing_numeric_field(name: &str, field: &str) -> anyhow::Error {
    anyhow::anyhow!("feature_policy.json numeric feature '{name}' is missing '{field}'")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hard_disabled_numeric_can_be_rehydrated_for_resume_compatibility() {
        let policy = FeaturePolicy::parse(
            r#"
            {
              "schema_version": 1,
              "kind": "barsmith_feature_policy",
              "target": "sample",
              "features": {
                "flag": {
                  "kind": "boolean",
                  "description": "Flag"
                },
                "rank_score": {
                  "kind": "numeric",
                  "description": "Historical rank score",
                  "disabled_reason": "Full-window diagnostic",
                  "formula_policy": "banned",
                  "search": {
                    "state": "hard_disabled",
                    "min": 0.0,
                    "max": 1.0,
                    "increment": 0.1,
                    "operators": [">="]
                  }
                }
              }
            }
            "#,
            "sample",
        )
        .unwrap();

        assert_eq!(policy.enabled_boolean_features()[0].name, "flag");
        assert!(
            policy
                .enabled_numeric_features(&BTreeSet::new())
                .unwrap()
                .is_empty()
        );

        let compat = BTreeSet::from(["rank_score".to_string()]);
        let numeric = policy.enabled_numeric_features(&compat).unwrap();
        assert_eq!(numeric[0].name, "rank_score");
        assert_eq!(policy.banned_formula_features(), vec!["rank_score"]);
    }

    #[test]
    fn enumeration_compat_rejects_unknown_features() {
        let policy = FeaturePolicy::parse(
            r#"
            {
              "schema_version": 1,
              "kind": "barsmith_feature_policy",
              "target": "sample",
              "features": {}
            }
            "#,
            "sample",
        )
        .unwrap();

        let err = policy
            .enabled_numeric_features(&BTreeSet::from(["missing".to_string()]))
            .unwrap_err()
            .to_string();
        assert!(err.contains("unknown feature 'missing'"));
    }

    #[test]
    fn validation_rejects_schema_kind_and_target_mismatches() {
        let invalid_schema = FeaturePolicy::parse(
            r#"
            {
              "schema_version": 2,
              "kind": "barsmith_feature_policy",
              "target": "sample",
              "features": {}
            }
            "#,
            "sample",
        )
        .unwrap_err()
        .to_string();
        assert!(invalid_schema.contains("unsupported schema_version 2"));

        let invalid_kind = FeaturePolicy::parse(
            r#"
            {
              "schema_version": 1,
              "kind": "other_policy",
              "target": "sample",
              "features": {}
            }
            "#,
            "sample",
        )
        .unwrap_err()
        .to_string();
        assert!(invalid_kind.contains("has kind 'other_policy'"));

        let invalid_target = FeaturePolicy::parse(
            r#"
            {
              "schema_version": 1,
              "kind": "barsmith_feature_policy",
              "target": "wrong",
              "features": {}
            }
            "#,
            "sample",
        )
        .unwrap_err()
        .to_string();
        assert!(invalid_target.contains("target 'wrong' does not match registry target 'sample'"));
    }

    #[test]
    fn validation_rejects_incomplete_enabled_numeric_feature() {
        let err = FeaturePolicy::parse(
            r#"
            {
              "schema_version": 1,
              "kind": "barsmith_feature_policy",
              "target": "sample",
              "features": {
                "rank_score": {
                  "kind": "numeric",
                  "search": {
                    "operators": [">="]
                  }
                }
              }
            }
            "#,
            "sample",
        )
        .unwrap_err()
        .to_string();

        assert!(err.contains("numeric feature 'rank_score' is enabled"));
        assert!(err.contains("incomplete threshold settings"));
    }

    #[test]
    fn validation_rejects_hard_disabled_features_without_reason() {
        let err = FeaturePolicy::parse(
            r#"
            {
              "schema_version": 1,
              "kind": "barsmith_feature_policy",
              "target": "sample",
              "features": {
                "rank_score": {
                  "kind": "numeric",
                  "search": {
                    "state": "hard_disabled",
                    "min": 0.0,
                    "max": 1.0,
                    "increment": 0.1,
                    "operators": [">="]
                  }
                }
              }
            }
            "#,
            "sample",
        )
        .unwrap_err()
        .to_string();

        assert!(err.contains("hard-disables 'rank_score'"));
        assert!(err.contains("does not explain why"));
    }
}
