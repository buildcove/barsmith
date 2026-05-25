use std::collections::HashMap;
use std::fmt::Write;

use tracing::info;

use crate::combinator::total_combinations;
use crate::config::Config;
use crate::feature::{ComparisonSpec, FeatureCategory, FeatureDescriptor};
use crate::stats::EvaluationContext;

use super::telemetry::format_int;

pub(super) struct FeatureStatsSummary {
    pub(super) boolean: usize,
    pub(super) scalar_comparisons: usize,
    pub(super) pair_comparisons: usize,
    pub(super) total: usize,
}

pub(super) fn summarize_features(features: &[FeatureDescriptor]) -> FeatureStatsSummary {
    let mut stats = FeatureStatsSummary {
        boolean: 0,
        scalar_comparisons: 0,
        pair_comparisons: 0,
        total: features.len(),
    };

    for descriptor in features {
        match descriptor.category {
            FeatureCategory::Boolean => {
                stats.boolean += 1;
            }
            FeatureCategory::FeatureVsConstant => {
                stats.scalar_comparisons += 1;
            }
            FeatureCategory::FeatureVsFeature => {
                stats.pair_comparisons += 1;
            }
            // Continuous features are not part of the permutation catalog surface,
            // so we do not include them in the high-level counts to avoid confusion.
            FeatureCategory::Continuous => {}
        }
    }
    stats
}

pub(super) fn log_feature_catalog_summary(
    feature_stats: &FeatureStatsSummary,
    theoretical_combos: u128,
    batch_size: usize,
) {
    info!(
        boolean_features = %format_int(feature_stats.boolean as u64),
        feature_vs_constant = %format_int(feature_stats.scalar_comparisons as u64),
        feature_vs_feature = %format_int(feature_stats.pair_comparisons as u64),
        catalog_total = %format_int(feature_stats.total as u64),
        theoretical_combos = %format_int(theoretical_combos),
        "Feature catalog detected"
    );
    info!(
        batch_size = %format_int(batch_size as u64),
        "Batch streaming parameters"
    );
}

pub(super) fn log_dry_run_summary(config: &Config, features: &[FeatureDescriptor], verbose: bool) {
    let feature_stats = summarize_features(features);
    let theoretical = total_combinations(feature_stats.total, config.max_depth);
    if verbose {
        log_feature_catalog_summary(&feature_stats, theoretical, config.batch_size);
    }
    info!(
        max_depth = %format_int(config.max_depth as u64),
        batch_size = %format_int(config.batch_size as u64),
        "Dry run: configuration summarized"
    );
}

pub(super) fn log_target_stats(target_name: &str, ctx: &EvaluationContext) {
    let target = ctx.target();
    let total = target.len();
    let wins = target.iter().filter(|value| **value).count();
    let losses = total.saturating_sub(wins);
    let win_rate = if total > 0 {
        wins as f64 / total as f64 * 100.0
    } else {
        0.0
    };
    let reward_available = ctx.rewards().is_some();
    let win_rate_fmt = format!("{win_rate:.2}%");
    info!(
        target = %target_name,
        total_bars = total,
        profitable = wins,
        unprofitable = losses,
        win_rate = win_rate_fmt.as_str(),
        reward_column = reward_available,
        "Target statistics ready"
    );

    let mut buffer = String::new();
    let _ = writeln!(buffer, "Target statistics:");
    let _ = writeln!(buffer, "   Total bars: {}", total);
    let _ = writeln!(buffer, "   Profitable: {} ({:.1}%)", wins, win_rate);
    let _ = writeln!(
        buffer,
        "   Unprofitable: {} ({:.1}%)",
        losses,
        100.0 - win_rate
    );
    info!("{}", buffer);
}

fn sample_size_for_mask(ctx: &EvaluationContext, mask: &[bool]) -> usize {
    let target = ctx.target();
    let rewards = ctx.rewards();
    let eligible = ctx.eligible();
    let mut total = 0usize;

    if let Some(reward_series) = rewards {
        for (idx, include) in mask.iter().enumerate() {
            if !*include || idx >= target.len() {
                continue;
            }
            if let Some(eligible_mask) = eligible {
                if idx < eligible_mask.len() && !eligible_mask[idx] {
                    continue;
                }
            }
            let rr_value = match reward_series.get(idx).copied() {
                Some(value) if value.is_finite() => value,
                _ => continue,
            };
            let _ = rr_value; // value is only used to validate finiteness
            total += 1;
        }
    } else {
        for (idx, include) in mask.iter().enumerate() {
            if !*include || idx >= target.len() {
                continue;
            }
            if let Some(eligible_mask) = eligible {
                if idx < eligible_mask.len() && !eligible_mask[idx] {
                    continue;
                }
            }
            if idx < target.len() {
                total += 1;
            }
        }
    }
    total
}

struct SamplingSummary {
    boolean_total: usize,
    comparison_total: usize,
    boolean_dropped: usize,
    comparison_dropped: usize,
    threshold_total: usize,
    threshold_dropped: usize,
    pair_total: usize,
    pair_dropped: usize,
}

impl SamplingSummary {
    fn boolean_eligible(&self) -> usize {
        self.boolean_total.saturating_sub(self.boolean_dropped)
    }
    fn threshold_eligible(&self) -> usize {
        self.threshold_total.saturating_sub(self.threshold_dropped)
    }
    fn pair_eligible(&self) -> usize {
        self.pair_total.saturating_sub(self.pair_dropped)
    }
}

fn compute_sampling_summary(
    features: &[FeatureDescriptor],
    ctx: &EvaluationContext,
    min_sample_size: usize,
) -> SamplingSummary {
    let mut summary = SamplingSummary {
        boolean_total: 0,
        comparison_total: 0,
        boolean_dropped: 0,
        comparison_dropped: 0,
        threshold_total: 0,
        threshold_dropped: 0,
        pair_total: 0,
        pair_dropped: 0,
    };

    for descriptor in features {
        match descriptor.category {
            FeatureCategory::Boolean => {
                summary.boolean_total += 1;
                if let Ok(mask) = ctx.feature_mask(descriptor.name.as_str()) {
                    let sample = sample_size_for_mask(ctx, &mask);
                    if sample < min_sample_size {
                        summary.boolean_dropped += 1;
                    }
                }
            }
            FeatureCategory::FeatureVsConstant | FeatureCategory::FeatureVsFeature => {
                summary.comparison_total += 1;
                let is_pair = ctx.is_feature_pair(descriptor.name.as_str());
                if is_pair {
                    summary.pair_total += 1;
                } else {
                    summary.threshold_total += 1;
                }
                if let Ok(mask) = ctx.feature_mask(descriptor.name.as_str()) {
                    let sample = sample_size_for_mask(ctx, &mask);
                    if sample < min_sample_size {
                        summary.comparison_dropped += 1;
                        if is_pair {
                            summary.pair_dropped += 1;
                        } else {
                            summary.threshold_dropped += 1;
                        }
                    }
                }
            }
            FeatureCategory::Continuous => {}
        }
    }
    summary
}

pub(super) fn report_min_sample_size(config: &Config) -> usize {
    config.min_sample_size_report.max(1)
}

pub(super) struct ComparisonPruningSummary {
    constants_dropped: usize,
    under_min_dropped: usize,
    duplicates_dropped: usize,
    dead_families: usize,
    constant_examples: Vec<String>,
    under_min_examples: Vec<String>,
    duplicate_examples: Vec<String>,
    dead_family_examples: Vec<String>,
}

impl ComparisonPruningSummary {
    pub(super) fn total_dropped(&self) -> usize {
        self.constants_dropped + self.under_min_dropped + self.duplicates_dropped
    }

    pub(super) fn log_summary(&self) {
        let mut buffer = String::new();
        let _ = writeln!(buffer, "Comparison catalog pruning:");
        if self.constants_dropped > 0 {
            let _ = writeln!(
                buffer,
                "   - Dropped {} constant predicates (always true/false for this dataset)",
                format_int(self.constants_dropped as u64)
            );
            if !self.constant_examples.is_empty() {
                let _ = writeln!(
                    buffer,
                    "     Constant examples (up to {}):",
                    self.constant_examples.len()
                );
                for name in &self.constant_examples {
                    let _ = writeln!(buffer, "       - {name}");
                }
            }
        }
        if self.under_min_dropped > 0 {
            let _ = writeln!(
                buffer,
                "   - Dropped {} predicates below min_samples in strict mode",
                format_int(self.under_min_dropped as u64)
            );
            if !self.under_min_examples.is_empty() {
                let _ = writeln!(
                    buffer,
                    "     Under-min examples (up to {}):",
                    self.under_min_examples.len()
                );
                for name in &self.under_min_examples {
                    let _ = writeln!(buffer, "       - {name}");
                }
            }
        }
        if self.duplicates_dropped > 0 {
            let _ = writeln!(
                buffer,
                "   - Dropped {} duplicate predicates with identical masks",
                format_int(self.duplicates_dropped as u64)
            );
            if !self.duplicate_examples.is_empty() {
                let _ = writeln!(
                    buffer,
                    "     Duplicate examples (up to {}):",
                    self.duplicate_examples.len()
                );
                for name in &self.duplicate_examples {
                    let _ = writeln!(buffer, "       - {name}");
                }
            }
        }
        if self.dead_families > 0 {
            let _ = writeln!(
                buffer,
                "   - {} base features have no remaining scalar thresholds (all constant/under-min)",
                format_int(self.dead_families as u64)
            );
            if !self.dead_family_examples.is_empty() {
                let _ = writeln!(
                    buffer,
                    "     Base features with no remaining thresholds (up to {}):",
                    self.dead_family_examples.len()
                );
                for name in &self.dead_family_examples {
                    let _ = writeln!(buffer, "       - {name}");
                }
            }
        }
        info!("{}", buffer);
    }
}

pub(super) fn prune_comparison_features(
    features: &[FeatureDescriptor],
    ctx: &EvaluationContext,
    config: &Config,
    comparison_specs: &HashMap<String, ComparisonSpec>,
) -> (Vec<FeatureDescriptor>, ComparisonPruningSummary) {
    #[derive(Default)]
    struct FamilyStats {
        total: usize,
        keepable: usize,
    }

    let mut kept: Vec<FeatureDescriptor> = Vec::with_capacity(features.len());
    let mut mask_index: HashMap<Vec<bool>, String> = HashMap::new();
    let mut families: HashMap<String, FamilyStats> = HashMap::new();

    let mut constant_examples: Vec<String> = Vec::new();
    let mut under_min_examples: Vec<String> = Vec::new();
    let mut duplicate_examples: Vec<String> = Vec::new();

    let mut constants_dropped = 0usize;
    let mut under_min_dropped = 0usize;
    let mut duplicates_dropped = 0usize;

    for descriptor in features {
        match descriptor.category {
            FeatureCategory::Boolean => {
                // Boolean flags below the storage floor cannot produce
                // persisted combinations on their own.
                let name = descriptor.name.as_str();
                let mask_arc = match ctx.feature_mask(name) {
                    Ok(mask) => mask,
                    Err(_) => {
                        kept.push(descriptor.clone());
                        continue;
                    }
                };
                let mask: Vec<bool> = mask_arc.as_ref().clone();
                if mask.is_empty() {
                    kept.push(descriptor.clone());
                    continue;
                }
                let sample = sample_size_for_mask(ctx, &mask);
                if sample < config.min_sample_size {
                    // Under-min boolean features are pruned from the catalog
                    // so they do not participate in any higher-depth
                    // combinations.
                    continue;
                }
                kept.push(descriptor.clone());
            }
            FeatureCategory::Continuous => kept.push(descriptor.clone()),
            FeatureCategory::FeatureVsConstant | FeatureCategory::FeatureVsFeature => {
                let name = descriptor.name.as_str();
                let spec = match comparison_specs.get(name) {
                    Some(spec) => spec,
                    None => {
                        kept.push(descriptor.clone());
                        continue;
                    }
                };

                let mask_arc = match ctx.feature_mask(name) {
                    Ok(mask) => mask,
                    Err(_) => {
                        kept.push(descriptor.clone());
                        continue;
                    }
                };
                let mask: Vec<bool> = mask_arc.as_ref().clone();
                if mask.is_empty() {
                    kept.push(descriptor.clone());
                    continue;
                }

                let all_true = mask.iter().all(|v| *v);
                let all_false = mask.iter().all(|v| !*v);
                let sample = sample_size_for_mask(ctx, &mask);

                let is_constant = all_true || all_false;
                let is_pair = spec.rhs_feature.is_some();

                if !is_pair {
                    let entry = families.entry(spec.base_feature.clone()).or_default();
                    entry.total += 1;
                    if !is_constant && sample >= config.min_sample_size {
                        entry.keepable += 1;
                    }
                }

                if is_constant {
                    constants_dropped += 1;
                    constant_examples.push(name.to_string());
                    continue;
                }

                if sample < config.min_sample_size {
                    under_min_dropped += 1;
                    under_min_examples.push(name.to_string());
                    continue;
                }

                if let Some(canonical) = mask_index.get(&mask) {
                    duplicates_dropped += 1;
                    duplicate_examples.push(format!("{name} (canonical: {canonical})"));
                    continue;
                } else {
                    mask_index.insert(mask, name.to_string());
                }

                kept.push(descriptor.clone());
            }
        }
    }

    let mut dead_families = 0usize;
    let mut dead_family_examples: Vec<String> = Vec::new();
    for (base, stats) in families.iter() {
        if stats.total > 0 && stats.keepable == 0 {
            dead_families += 1;
            dead_family_examples.push(base.clone());
        }
    }

    (
        kept,
        ComparisonPruningSummary {
            constants_dropped,
            under_min_dropped,
            duplicates_dropped,
            dead_families,
            constant_examples,
            under_min_examples,
            duplicate_examples,
            dead_family_examples,
        },
    )
}

pub(super) fn log_analysis_overview(
    features: &[FeatureDescriptor],
    ctx: &EvaluationContext,
    config: &Config,
) {
    let sampling = compute_sampling_summary(features, ctx, config.min_sample_size);

    info!("Preparing feature lists...");
    info!("Boolean features (catalog): {}", sampling.boolean_total);
    info!(
        "Feature vs constant conditions (catalog): {}",
        sampling.threshold_total
    );
    info!(
        "Feature vs feature predicates (catalog): {}",
        sampling.pair_total
    );
    if sampling.boolean_dropped > 0 {
        info!(
            "   Dropped {} boolean features below min sample size",
            sampling.boolean_dropped
        );
    }
    if sampling.threshold_dropped > 0 {
        info!(
            "   Dropped {} feature-vs-constant conditions below min sample size",
            sampling.threshold_dropped
        );
    }
    if sampling.pair_dropped > 0 {
        info!(
            "   Dropped {} feature-vs-feature predicates below min sample size",
            sampling.pair_dropped
        );
    }

    let mut buffer = String::new();
    let _ = writeln!(buffer, "\nMixed features analysis");
    let _ = writeln!(
        buffer,
        "   Boolean features (eligible): {}",
        sampling.boolean_eligible()
    );
    let _ = writeln!(
        buffer,
        "   Feature vs constant (eligible): {}",
        sampling.threshold_eligible()
    );
    let _ = writeln!(
        buffer,
        "   Feature vs feature (eligible): {}",
        sampling.pair_eligible()
    );
    let _ = writeln!(buffer, "   Max depth: {}", config.max_depth);
    let _ = writeln!(
        buffer,
        "   Min samples (eligibility): {}",
        config.min_sample_size
    );
    let _ = writeln!(buffer, "   Combination logic: AND");
    let _ = writeln!(buffer, "   Reporting mode: {:?}", config.report_metrics);
    info!("{}", buffer);
}

#[cfg(test)]
mod tests {
    use crate::feature::FeatureDescriptor;

    use super::*;

    #[test]
    fn summarize_features_splits_scalar_and_pair_comparisons() {
        let bool_feature = FeatureDescriptor {
            name: "is_green".to_string(),
            category: FeatureCategory::Boolean,
            note: "test".to_string(),
        };
        let scalar_desc = FeatureDescriptor {
            name: "rsi_14>20".to_string(),
            category: FeatureCategory::FeatureVsConstant,
            note: "scalar".to_string(),
        };
        let pair_desc = FeatureDescriptor {
            name: "9ema>200sma".to_string(),
            category: FeatureCategory::FeatureVsFeature,
            note: "pair".to_string(),
        };

        let stats = summarize_features(&[bool_feature, scalar_desc, pair_desc]);

        assert_eq!(stats.boolean, 1);
        assert_eq!(stats.scalar_comparisons, 1);
        assert_eq!(stats.pair_comparisons, 1);
        assert_eq!(stats.total, 3);
    }
}
