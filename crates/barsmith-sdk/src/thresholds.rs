use std::collections::{BTreeSet, HashMap};
#[cfg(test)]
use std::path::Path;

use crate::feature_policy::{EnabledNumericFeature, FeaturePolicy};
#[cfg(test)]
use crate::targets::registry::PUBLIC_TARGET_REGISTRY;
use crate::targets::registry::{TargetFeatureSpec, TargetRegistry};
#[cfg(test)]
use anyhow::Context;
use anyhow::{Result, anyhow};
use barsmith_core::feature::{ComparisonOperator, ComparisonSpec, FeatureDescriptor};
use polars::prelude::*;
#[cfg(test)]
use polars_io::prelude::CsvReadOptions;
use tracing::info;

pub struct ThresholdCatalog {
    pub descriptors: Vec<FeatureDescriptor>,
    pub specs: HashMap<String, ComparisonSpec>,
}

pub fn generate_threshold_catalog_from_frame_with_registry(
    df: &DataFrame,
    dataset_label: &str,
    target: &str,
    registry: TargetRegistry,
    feature_spec: TargetFeatureSpec,
    enumeration_compat_features: &BTreeSet<String>,
) -> Result<ThresholdCatalog> {
    let policy = registry.feature_policy(target)?;
    generate_threshold_catalog_from_frame_and_policy(
        df,
        dataset_label,
        &policy,
        registry,
        feature_spec,
        enumeration_compat_features,
    )
}

#[cfg(test)]
fn generate_threshold_catalog_from_policy_json(
    dataset_path: &Path,
    policy_json: &str,
) -> Result<ThresholdCatalog> {
    generate_threshold_catalog_from_policy_json_with_registry(
        dataset_path,
        policy_json,
        PUBLIC_TARGET_REGISTRY,
        TargetFeatureSpec::new("", "", &[], &[], &[], &[], &[]),
        &BTreeSet::new(),
    )
}

#[cfg(test)]
fn generate_threshold_catalog_from_policy_json_with_registry(
    dataset_path: &Path,
    policy_json: &str,
    registry: TargetRegistry,
    feature_spec: TargetFeatureSpec,
    enumeration_compat_features: &BTreeSet<String>,
) -> Result<ThresholdCatalog> {
    let dataset_display = dataset_path.display().to_string();
    let df = CsvReadOptions::default()
        .with_has_header(true)
        .with_ignore_errors(false)
        .try_into_reader_with_file_path(Some(dataset_path.to_path_buf()))
        .with_context(|| format!("unable to initialize CSV reader for {dataset_display}"))?
        .finish()
        .context("unable to read engineered dataset for threshold generation")?;

    let policy = FeaturePolicy::parse(policy_json, "sample_target")?;
    generate_threshold_catalog_from_frame_and_policy(
        &df,
        &dataset_display,
        &policy,
        registry,
        feature_spec,
        enumeration_compat_features,
    )
}

fn generate_threshold_catalog_from_frame_and_policy(
    df: &DataFrame,
    dataset_display: &str,
    policy: &FeaturePolicy,
    registry: TargetRegistry,
    feature_spec: TargetFeatureSpec,
    enumeration_compat_features: &BTreeSet<String>,
) -> Result<ThresholdCatalog> {
    let numeric_features = policy.enabled_numeric_features(enumeration_compat_features)?;

    audit_feature_policy_vs_continuous(policy, &numeric_features, registry, feature_spec);
    info!(
        dataset = %dataset_display,
        rows = df.height(),
        "Generating scalar threshold catalog"
    );

    let mut descriptors = Vec::new();
    let mut specs = HashMap::new();

    // These summaries make threshold generation auditable from Rust logs.
    struct ThresholdSummary {
        feature: String,
        count: usize,
        data_min: f64,
        data_max: f64,
        unique_values: usize,
    }
    let mut summaries: Vec<ThresholdSummary> = Vec::new();

    for config in numeric_features.iter() {
        if registry.is_target_output_column(&config.name) {
            continue;
        }
        let Ok(series) = df.column(&config.name) else {
            continue;
        };
        let Ok(values) = series.f64() else {
            continue;
        };
        let mut samples: Vec<f64> = values
            .into_iter()
            .flatten()
            .filter(|value| value.is_finite())
            .collect();
        if samples.len() < 2 {
            continue;
        }
        samples.sort_by(f64::total_cmp);
        let data_min = samples[0];
        let data_max = samples[samples.len() - 1];
        let unique_values = samples.windows(2).filter(|w| w[0] != w[1]).count() + 1;
        let p1 = percentile(&samples, 0.01);
        let p99 = percentile(&samples, 0.99);
        let min_override = round_to_nice_multiple(p1, true);
        let max_override = round_to_nice_multiple(p99, false);

        let min_val = resolve_bound(&config.min, min_override);
        let max_val = resolve_bound(&config.max, max_override);
        let (Some(min_val), Some(max_val)) = (min_val, max_val) else {
            continue;
        };
        if !min_val.is_finite() || !max_val.is_finite() || min_val >= max_val {
            continue;
        }

        let increment =
            resolve_increment(&config.increment, min_val, max_val, config.operators.len());
        if increment <= 0.0 {
            continue;
        }

        let mut feature_threshold_count = 0usize;

        for operator in &config.operators {
            let cmp_operator = parse_operator(operator)?;
            let thresholds = generate_threshold_values(min_val, max_val, increment, operator);
            for threshold in thresholds {
                let descriptor_name = format!(
                    "{}{}{}",
                    config.name,
                    operator,
                    format_threshold_value(threshold)
                );
                if specs.contains_key(&descriptor_name) {
                    continue;
                }
                let descriptor = FeatureDescriptor::feature_vs_constant(
                    descriptor_name.clone(),
                    config.description.clone(),
                );
                descriptors.push(descriptor);
                specs.insert(
                    descriptor_name,
                    ComparisonSpec::threshold(&config.name, cmp_operator, threshold),
                );
                feature_threshold_count += 1;
            }
        }

        if feature_threshold_count > 0 {
            summaries.push(ThresholdSummary {
                feature: config.name.clone(),
                count: feature_threshold_count,
                data_min,
                data_max,
                unique_values,
            });
        }
    }

    // Threshold generation should be inspectable from the Rust run log.
    if !summaries.is_empty() {
        info!("Derived scalar thresholds:");
        // Show a short headline first, then the full per-feature range summary.
        for summary in summaries.iter().take(5) {
            info!("   {}: {} thresholds", summary.feature, summary.count);
        }
        if summaries.len() > 5 {
            info!("   ... and {} more features", summaries.len() - 5);
        }
        info!("   Analyzed {} features", summaries.len());
        for summary in &summaries {
            info!(
                "   - {}: [{:.2}, {:.2}] ({} unique values)",
                summary.feature, summary.data_min, summary.data_max, summary.unique_values
            );
        }
    } else {
        // Tiny synthetic fixtures may not have enough data for configured
        // thresholds. Emit one generic predicate so downstream code can still
        // exercise FeatureVsConstant behavior.
        if let Some(series) = df.columns().iter().find(|s| {
            !registry.is_target_output_column(s.name().as_str())
                && matches!(s.dtype(), DataType::Float32 | DataType::Float64)
        }) {
            if let Ok(values) = series.f64() {
                let mut samples: Vec<f64> = values
                    .into_iter()
                    .flatten()
                    .filter(|value| value.is_finite())
                    .collect();
                if samples.len() >= 2 {
                    samples.sort_by(f64::total_cmp);
                    let data_min = samples[0];
                    let data_max = samples[samples.len() - 1];
                    let mid = (data_min + data_max) / 2.0;
                    let feature_name = series.name().to_string();
                    let descriptor_name =
                        format!("{}>{}", feature_name, format_threshold_value(mid));
                    if let std::collections::hash_map::Entry::Vacant(entry) =
                        specs.entry(descriptor_name.clone())
                    {
                        let descriptor = FeatureDescriptor::feature_vs_constant(
                            descriptor_name.clone(),
                            "Fallback auto-threshold for tiny dataset".to_string(),
                        );
                        descriptors.push(descriptor);
                        entry.insert(ComparisonSpec::threshold(
                            &feature_name,
                            ComparisonOperator::GreaterThan,
                            mid,
                        ));
                        info!(
                            feature = %feature_name,
                            "Generated fallback feature-vs-constant threshold for tiny dataset"
                        );
                    }
                }
            }
        }
    }

    Ok(ThresholdCatalog { descriptors, specs })
}

/// Emit non-fatal warnings when feature_policy.json and CONTINUOUS_FEATURES
/// drift out of sync. This helps catch catalog skew during normal Rust runs.
fn audit_feature_policy_vs_continuous(
    policy: &FeaturePolicy,
    numeric_features: &[EnabledNumericFeature],
    registry: TargetRegistry,
    feature_spec: TargetFeatureSpec,
) {
    let disabled = policy.hard_disabled_features();

    let mut target_outputs: Vec<&str> = policy
        .features
        .keys()
        .map(|name| name.as_str())
        .filter(|name| registry.is_target_output_column(name))
        .collect();
    target_outputs.sort_unstable();

    let policy_keys: Vec<&str> = numeric_features
        .iter()
        .map(|feature| feature.name.as_str())
        .collect();
    let continuous: Vec<&str> = feature_spec.continuous_features.to_vec();

    let mut in_json_not_continuous: Vec<&str> = policy_keys
        .iter()
        .copied()
        .filter(|name| !continuous.contains(name) && !target_outputs.contains(name))
        .collect();
    let mut in_continuous_not_json: Vec<&str> = continuous
        .iter()
        .copied()
        .filter(|name| {
            !policy_keys.contains(name) && !disabled.iter().any(|disabled| disabled == name)
        })
        .collect();

    if !disabled.is_empty() {
        info!("feature_policy.json entries hard-disabled from default search:");
        for name in &disabled {
            info!("   - {}", name);
        }
    }

    if !target_outputs.is_empty() {
        info!(
            "feature_policy.json target-output entries ignored (target, RR, exit, eligibility, and risk columns are not research features):"
        );
        for name in &target_outputs {
            info!("   - {}", name);
        }
    }

    if !in_json_not_continuous.is_empty() {
        in_json_not_continuous.sort_unstable();
        in_json_not_continuous.dedup();
        info!(
            "feature_policy.json entries missing from CONTINUOUS_FEATURES (these features will have thresholds but are not in the Rust continuous catalog):"
        );
        for name in &in_json_not_continuous {
            info!("   - {}", name);
        }
        info!("Add these to the target feature spec or drop them from feature_policy.json");
    }

    if !in_continuous_not_json.is_empty() {
        in_continuous_not_json.sort_unstable();
        in_continuous_not_json.dedup();
        info!(
            "CONTINUOUS_FEATURES entries missing from feature_policy.json (no scalar thresholds will be generated for these):"
        );
        for name in &in_continuous_not_json {
            info!("   - {}", name);
        }
        info!(
            "Add matching entries to feature_policy.json if you want these features in feature-vs-constant permutations"
        );
    }
}

fn resolve_bound(value: &serde_json::Value, auto_value: f64) -> Option<f64> {
    if value == "auto" {
        Some(auto_value)
    } else {
        value.as_f64()
    }
}

fn resolve_increment(
    value: &serde_json::Value,
    min_val: f64,
    max_val: f64,
    operator_count: usize,
) -> f64 {
    if value == "auto" {
        calculate_optimal_increment(min_val, max_val, operator_count, 10)
    } else {
        value.as_f64().unwrap_or(0.0)
    }
}

fn percentile(sorted: &[f64], quantile: f64) -> f64 {
    let n = sorted.len();
    if n == 0 {
        return f64::NAN;
    }
    let rank = quantile * (n - 1) as f64;
    let lower = rank.floor() as usize;
    let upper = rank.ceil() as usize;
    if lower == upper {
        return sorted[lower];
    }
    let weight = rank - lower as f64;
    sorted[lower] + weight * (sorted[upper] - sorted[lower])
}

fn round_to_nice_multiple(value: f64, down: bool) -> f64 {
    if value == 0.0 {
        return 0.0;
    }

    let magnitude = 10f64.powf(value.abs().log10().floor());
    let candidates = [
        magnitude,
        2.0 * magnitude,
        5.0 * magnitude,
        10.0 * magnitude,
    ];

    if down {
        if value > 0.0 {
            candidates
                .iter()
                .copied()
                .filter(|candidate| *candidate <= value)
                .max_by(|a, b| a.total_cmp(b))
                .unwrap_or(0.0)
        } else {
            -candidates
                .iter()
                .copied()
                .filter(|candidate| *candidate <= value.abs())
                .min_by(|a, b| a.total_cmp(b))
                .unwrap_or(magnitude * 10.0)
        }
    } else if value > 0.0 {
        candidates
            .iter()
            .copied()
            .filter(|candidate| *candidate >= value)
            .min_by(|a, b| a.total_cmp(b))
            .unwrap_or(candidates[candidates.len() - 1])
    } else {
        -candidates
            .iter()
            .copied()
            .filter(|candidate| *candidate >= value.abs())
            .max_by(|a, b| a.total_cmp(b))
            .unwrap_or(0.0)
    }
}

fn calculate_optimal_increment(
    min_val: f64,
    max_val: f64,
    operator_count: usize,
    target_values: usize,
) -> f64 {
    let range_size = max_val - min_val;
    if range_size <= 0.0 {
        return 0.0;
    }
    let target_per_operator = (target_values + operator_count) as f64 / operator_count as f64;
    let ideal_increment = range_size / target_per_operator;
    let standard_increments = [
        0.00001, 0.00002, 0.00005, 0.0001, 0.0002, 0.0005, 0.001, 0.002, 0.005, 0.01, 0.02, 0.05,
        0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0,
        5000.0,
    ];

    let mut best_increment = None;
    let mut best_diff = f64::MAX;
    for increment in standard_increments {
        if increment <= 0.0 {
            continue;
        }
        let values_per_op = ((max_val - min_val) / increment).floor() as usize + 1;
        let total_conditions = values_per_op * operator_count - operator_count;
        if (5..=15).contains(&total_conditions) {
            let diff = (total_conditions as f64 - target_values as f64).abs();
            if diff < best_diff {
                best_diff = diff;
                best_increment = Some(increment);
            }
        }
    }

    best_increment.unwrap_or_else(|| {
        standard_increments
            .iter()
            .copied()
            .min_by(|a, b| {
                (a - ideal_increment)
                    .abs()
                    .total_cmp(&(b - ideal_increment).abs())
            })
            .unwrap_or(ideal_increment)
    })
}

fn generate_threshold_values(
    min_val: f64,
    max_val: f64,
    increment: f64,
    operator: &str,
) -> Vec<f64> {
    let mut thresholds = Vec::new();
    let mut current = min_val;
    while current <= max_val + f64::EPSILON {
        let impossible = match operator {
            ">" => current >= max_val,
            "<" => current <= min_val,
            ">=" => current > max_val,
            "<=" => current < min_val,
            _ => false,
        };
        if !impossible {
            thresholds.push(current);
        }
        current += increment;
    }
    thresholds
}

fn parse_operator(value: &str) -> Result<ComparisonOperator> {
    match value {
        ">" => Ok(ComparisonOperator::GreaterThan),
        "<" => Ok(ComparisonOperator::LessThan),
        ">=" => Ok(ComparisonOperator::GreaterEqual),
        "<=" => Ok(ComparisonOperator::LessEqual),
        _ => Err(anyhow!("unsupported operator '{value}'")),
    }
}

fn format_threshold_value(value: f64) -> String {
    let mut formatted = format!("{value:.2}");
    if let Some(idx) = formatted.find('.') {
        let mut trimmed = formatted.trim_end_matches('0').to_string();
        if trimmed.ends_with('.') {
            trimmed.push('0');
        }
        if trimmed.len() > idx && trimmed[idx + 1..].len() <= 2 {
            formatted = trimmed;
        }
    }
    formatted
}

#[cfg(test)]
mod tests {
    use super::{
        calculate_optimal_increment, generate_threshold_catalog_from_policy_json,
        generate_threshold_catalog_from_policy_json_with_registry,
    };
    use crate::targets::TargetFrame;
    use crate::targets::registry::{TargetFeatureSpec, TargetMetadata, TargetRegistry};
    use anyhow::Result;
    use barsmith_core::Config;
    use std::fs;
    use std::path::PathBuf;

    const TEST_FEATURE_SPEC: TargetFeatureSpec = TargetFeatureSpec::new(
        "test boolean feature",
        "test continuous feature",
        &[],
        &["feature_ok"],
        &[],
        &[],
        &[],
    );

    static TEST_TARGETS: [TargetMetadata; 1] = [TargetMetadata::new(
        "atr_tp_atr_stop",
        false,
        Some("atr_tp_atr_stop_risk"),
        "{}",
        TEST_FEATURE_SPEC,
        &[],
        noop_attach,
    )];

    fn noop_attach(_frame: &mut TargetFrame<'_>, _config: &Config) -> Result<()> {
        Ok(())
    }

    fn test_registry() -> TargetRegistry {
        TargetRegistry::new(&TEST_TARGETS, Some("atr_tp_atr_stop"))
    }

    #[test]
    fn increment_uses_expected_nice_step() {
        let inc = calculate_optimal_increment(-0.1, 2.0, 2, 10);
        assert!((inc - 0.5).abs() < f64::EPSILON);
    }

    #[test]
    fn hard_disabled_features_do_not_generate_thresholds() {
        let tmp_dir = std::env::temp_dir();
        let csv_path: PathBuf = tmp_dir.join(format!(
            "barsmith_thresholds_enabled_test_{}.csv",
            std::process::id()
        ));
        fs::write(&csv_path, "a,b\n0.0,0.0\n1.0,1.0\n2.0,2.0\n").expect("failed to write temp csv");

        let policy_json = r#"
        {
          "schema_version": 1,
          "kind": "barsmith_feature_policy",
          "target": "sample_target",
          "features": {
            "a": {
              "kind": "numeric",
              "description": "a",
              "disabled_reason": "test hard-disable",
              "search": { "state": "hard_disabled", "min": 0, "max": 2, "increment": 1, "operators": [">"] }
            },
            "b": {
              "kind": "numeric",
              "description": "b",
              "search": { "min": 0, "max": 2, "increment": 1, "operators": [">"] }
            }
          }
        }
        "#;

        let catalog = generate_threshold_catalog_from_policy_json(&csv_path, policy_json)
            .expect("failed to generate catalog");
        let names: Vec<String> = catalog.descriptors.iter().map(|d| d.name.clone()).collect();
        assert!(names.iter().all(|n| !n.starts_with("a>")));
        assert!(names.iter().any(|n| n == "b>0.0"));
        assert!(names.iter().any(|n| n == "b>1.0"));

        let _ = fs::remove_file(&csv_path);
    }

    #[test]
    fn target_output_ranges_do_not_generate_thresholds() {
        let tmp_dir = std::env::temp_dir();
        let csv_path: PathBuf = tmp_dir.join(format!(
            "barsmith_thresholds_target_output_test_{}.csv",
            std::process::id()
        ));
        fs::write(
            &csv_path,
            "atr_tp_atr_stop_risk,feature_ok\n0.25,0.0\n0.50,1.0\n0.75,2.0\n",
        )
        .expect("failed to write temp csv");

        let policy_json = r#"
        {
          "schema_version": 1,
          "kind": "barsmith_feature_policy",
          "target": "sample_target",
          "features": {
            "atr_tp_atr_stop_risk": {
              "kind": "numeric",
              "description": "target risk",
              "search": { "min": 0, "max": 1, "increment": 0.25, "operators": [">"] }
            },
            "feature_ok": {
              "kind": "numeric",
              "description": "feature",
              "search": { "min": 0, "max": 2, "increment": 1, "operators": [">"] }
            }
          }
        }
        "#;

        let catalog = generate_threshold_catalog_from_policy_json_with_registry(
            &csv_path,
            policy_json,
            test_registry(),
            TEST_FEATURE_SPEC,
            &std::collections::BTreeSet::new(),
        )
        .expect("failed to generate catalog");
        let names: Vec<String> = catalog.descriptors.iter().map(|d| d.name.clone()).collect();
        assert!(
            names
                .iter()
                .all(|name| !name.starts_with("atr_tp_atr_stop_risk")),
            "target-output risk columns should not become scalar predicates"
        );
        assert!(
            names.iter().any(|name| name.starts_with("feature_ok>")),
            "normal configured features should still generate predicates"
        );

        let _ = fs::remove_file(&csv_path);
    }
}
