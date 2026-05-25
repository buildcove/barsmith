use std::collections::{HashMap, HashSet};

use anyhow::{Result, anyhow};
use tracing::info;

use crate::config::Config;
use crate::feature::{ComparisonSpec, FeatureDescriptor};
use crate::run_policy::{ActiveRunPolicySet, formula_references_any_feature};
use crate::storage::ResultRow;

use super::telemetry::format_int;

#[derive(Default)]
pub(super) struct RunPolicyMetadata {
    excluded_feature_meta: Vec<bool>,
}

impl RunPolicyMetadata {
    pub(super) fn from_policy(
        descriptors: &[FeatureDescriptor],
        comparison_specs: &HashMap<String, ComparisonSpec>,
        policy: Option<&ActiveRunPolicySet>,
    ) -> Self {
        let Some(policy) = policy else {
            return Self::default();
        };
        let excluded = policy.excluded_feature_set();
        if excluded.is_empty() {
            return Self::default();
        }

        let excluded_feature_meta = descriptors
            .iter()
            .map(|descriptor| descriptor_matches_exclusion(descriptor, comparison_specs, &excluded))
            .collect();

        Self {
            excluded_feature_meta,
        }
    }

    pub(super) fn has_exclusions(&self) -> bool {
        !self.excluded_feature_meta.is_empty()
    }

    pub(super) fn respects_combination(&self, indices: &[usize]) -> bool {
        if self.excluded_feature_meta.is_empty() {
            return true;
        }
        !indices.iter().any(|&idx| {
            self.excluded_feature_meta
                .get(idx)
                .copied()
                .unwrap_or(false)
        })
    }

    pub(super) fn matching_catalog_descriptors(&self) -> usize {
        self.excluded_feature_meta
            .iter()
            .filter(|&&value| value)
            .count()
    }
}

pub(super) fn missing_policy_exclusions(
    policy: &ActiveRunPolicySet,
    descriptors: &[FeatureDescriptor],
    comparison_specs: &HashMap<String, ComparisonSpec>,
) -> Vec<String> {
    let excluded = policy.excluded_feature_set();
    if excluded.is_empty() {
        return Vec::new();
    }

    let mut matched = HashSet::new();
    for descriptor in descriptors {
        if excluded.contains(&descriptor.name) {
            matched.insert(descriptor.name.clone());
        }
        if let Some(spec) = comparison_specs.get(&descriptor.name) {
            if excluded.contains(&spec.base_feature) {
                matched.insert(spec.base_feature.clone());
            }
            if let Some(rhs) = spec.rhs_feature.as_ref() {
                if excluded.contains(rhs) {
                    matched.insert(rhs.clone());
                }
            }
        }
    }

    policy
        .excluded_features
        .iter()
        .filter(|name| !matched.contains(*name))
        .cloned()
        .collect()
}

pub(super) fn conflicting_required_features(
    config: &Config,
    policy: &ActiveRunPolicySet,
) -> Vec<String> {
    let excluded = policy.excluded_feature_set();
    config
        .require_any_features
        .iter()
        .filter(|name| excluded.contains(*name))
        .cloned()
        .collect()
}

pub(super) fn build_required_feature_mask(
    config: &Config,
    descriptors: &[FeatureDescriptor],
    verbose: bool,
) -> Result<Option<Vec<bool>>> {
    if config.require_any_features.is_empty() {
        return Ok(None);
    }

    let mut indices = HashSet::new();
    let mut missing: Vec<String> = Vec::new();
    for name in &config.require_any_features {
        match descriptors.iter().position(|d| d.name == *name) {
            Some(idx) => {
                indices.insert(idx);
            }
            None => missing.push(name.clone()),
        }
    }
    if !missing.is_empty() {
        return Err(anyhow!(
            "Unknown required feature name(s) for --require-any-features: {:?}. \
             These must exist in the effective catalog after pruning.",
            missing
        ));
    }

    let mut mask = vec![false; descriptors.len()];
    for idx in indices {
        if idx < mask.len() {
            mask[idx] = true;
        }
    }

    if verbose {
        info!(
            required_count = %format_int(config.require_any_features.len() as u64),
            "Gating evaluation to combinations containing at least one required feature"
        );
    }

    Ok(Some(mask))
}

pub(super) fn filter_rows_by_run_policy(
    rows: Vec<ResultRow>,
    policy: Option<&ActiveRunPolicySet>,
) -> Vec<ResultRow> {
    let Some(policy) = policy else {
        return rows;
    };
    let excluded = policy.excluded_feature_set();
    if excluded.is_empty() {
        return rows;
    }

    let before = rows.len();
    let filtered: Vec<ResultRow> = rows
        .into_iter()
        .filter(|row| !formula_references_any_feature(&row.combination, &excluded))
        .collect();
    let removed = before.saturating_sub(filtered.len());
    if removed > 0 {
        info!(
            filtered_existing_rows = %format_int(removed as u64),
            remaining_rows = %format_int(filtered.len() as u64),
            excluded_features = ?policy.excluded_features,
            "Run policy filtered existing cumulative result rows"
        );
    }
    filtered
}

fn descriptor_matches_exclusion(
    descriptor: &FeatureDescriptor,
    comparison_specs: &HashMap<String, ComparisonSpec>,
    excluded: &HashSet<String>,
) -> bool {
    if excluded.contains(&descriptor.name) {
        return true;
    }
    comparison_specs.get(&descriptor.name).is_some_and(|spec| {
        excluded.contains(&spec.base_feature)
            || spec
                .rhs_feature
                .as_ref()
                .is_some_and(|rhs| excluded.contains(rhs))
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::config::{Direction, EvalProfileMode, ReportMetricsMode, StackingMode, StatsDetail};
    use crate::feature::{ComparisonOperator, FeatureCategory};

    use super::*;

    fn dummy_config() -> Config {
        Config {
            input_csv: PathBuf::from("dummy.csv"),
            source_csv: None,
            direction: Direction::Long,
            target: "target".to_string(),
            output_dir: PathBuf::from("dummy_out"),
            max_depth: 1,
            min_sample_size: 1,
            min_sample_size_report: 1,
            include_date_start: None,
            include_date_end: None,
            batch_size: 10,
            n_workers: 1,
            auto_batch: false,
            resume_offset: 0,
            explicit_resume_offset: false,
            max_combos: None,
            dry_run: false,
            quiet: true,
            report_metrics: ReportMetricsMode::Off,
            report_top: 5,
            force_recompute: false,
            max_drawdown: 50.0,
            max_drawdown_report: None,
            min_calmar_report: None,
            strict_min_pruning: true,
            enable_feature_pairs: false,
            feature_pairs_limit: None,
            enable_subset_pruning: false,
            catalog_hash: None,
            stats_detail: StatsDetail::Full,
            eval_profile: EvalProfileMode::Off,
            eval_device: crate::config::EvalDevice::Cpu,
            eval_profile_sample_rate: 1,
            s3_output: None,
            s3_upload_each_batch: false,
            capital_dollar: None,
            risk_pct_per_trade: None,
            equity_time_years: None,
            asset: None,
            risk_per_trade_dollar: None,
            cost_per_trade_dollar: None,
            cost_per_trade_r: None,
            dollars_per_r: None,
            tick_size: None,
            stacking_mode: StackingMode::Stacking,
            position_sizing: crate::config::PositionSizingMode::Fractional,
            stop_distance_column: None,
            stop_distance_unit: crate::config::StopDistanceUnit::Points,
            min_contracts: 1,
            max_contracts: None,
            point_value: None,
            tick_value: None,
            margin_per_contract_dollar: None,
            require_any_features: Vec::new(),
        }
    }

    fn active_policy(excluded_features: Vec<&str>) -> ActiveRunPolicySet {
        ActiveRunPolicySet {
            policy_ids: vec!["test".to_string()],
            excluded_features: excluded_features
                .into_iter()
                .map(|name| name.to_string())
                .collect(),
            enumeration_compat_features: Vec::new(),
        }
    }

    #[test]
    fn policy_metadata_matches_descriptor_and_comparison_operands() {
        let descriptors = vec![
            FeatureDescriptor::new("is_green", FeatureCategory::Boolean, "bool"),
            FeatureDescriptor::feature_vs_constant("rsi_14>30", "scalar"),
            FeatureDescriptor::feature_vs_feature("close>200sma", "pair"),
        ];
        let comparison_specs = HashMap::from([
            (
                "rsi_14>30".to_string(),
                ComparisonSpec::threshold("rsi_14", ComparisonOperator::GreaterThan, 30.0),
            ),
            (
                "close>200sma".to_string(),
                ComparisonSpec::pair("close", ComparisonOperator::GreaterThan, "200sma"),
            ),
        ]);
        let policy = active_policy(vec!["rsi_14", "200sma"]);

        let metadata =
            RunPolicyMetadata::from_policy(&descriptors, &comparison_specs, Some(&policy));

        assert!(metadata.has_exclusions());
        assert_eq!(metadata.matching_catalog_descriptors(), 2);
        assert!(metadata.respects_combination(&[0]));
        assert!(!metadata.respects_combination(&[1]));
        assert!(!metadata.respects_combination(&[0, 2]));
        assert!(missing_policy_exclusions(&policy, &descriptors, &comparison_specs).is_empty());
    }

    #[test]
    fn required_feature_mask_rejects_unknown_names() {
        let mut config = dummy_config();
        config.require_any_features = vec!["missing".to_string()];
        let descriptors = vec![FeatureDescriptor::boolean("is_green", "bool")];

        let error = build_required_feature_mask(&config, &descriptors, false)
            .expect_err("unknown required feature should fail closed");

        assert!(error.to_string().contains("Unknown required feature"));
    }

    #[test]
    fn required_feature_mask_marks_requested_descriptors() {
        let mut config = dummy_config();
        config.require_any_features = vec!["is_green".to_string()];
        let descriptors = vec![
            FeatureDescriptor::boolean("is_green", "bool"),
            FeatureDescriptor::boolean("is_red", "bool"),
        ];

        let mask = build_required_feature_mask(&config, &descriptors, false)
            .expect("mask should build")
            .expect("mask should be present");

        assert_eq!(mask, vec![true, false]);
    }
}
