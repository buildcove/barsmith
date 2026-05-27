use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result, anyhow};
use serde_json::json;
use tracing::info;

use crate::comb::{
    CombCatalogIdentity, CombEvaluator, CombPipelineOptions, CombReportMode, CombRuntimeKnobs,
    CombSourceAdapter, CombTargetAdapter, PreparedCombSource, PreparedCombTarget,
    run_comb_pipeline,
};
use crate::combinator::{FeaturePools, total_combinations};
use crate::config::{Config, ReportMetricsMode};
use crate::feature::{ComparisonSpec, FeatureDescriptor};
use crate::mask::MaskCache;
use crate::stats::{self, EvaluationContext};
use crate::storage::CumulativeStore;

mod batch_stage;
mod catalog_identity;
mod cpu_eval_stage;
mod data_stage;
mod feature_stage;
mod gpu_stage;
mod progress_event_stage;
mod progress_log_stage;
mod report_stage;
mod reporting;
mod resume_stage;
mod run_policy_stage;
mod scalar_bounds;
mod scheduler;
mod subset_cache_stage;
mod telemetry;
mod writer_stage;
use batch_stage::BatchPreparationRules;
use catalog_identity::compute_catalog_hash;
use data_stage::load_pruned_dataset;
use feature_stage::{
    log_analysis_overview, log_dry_run_summary, log_feature_catalog_summary, log_target_stats,
    prune_comparison_features, summarize_features,
};
use gpu_stage::initialize_gpu_count_first;
use report_stage::{
    ReportStageContext, log_existing_cumulative_results, log_final_cumulative_results,
};
use resume_stage::{apply_resume_metadata, inspect_existing_results, prepare_combination_window};
use run_policy_stage::{
    RunPolicyMetadata, build_required_feature_mask, conflicting_required_features,
    missing_policy_exclusions,
};
use scalar_bounds::ScalarBoundCatalog;
use scheduler::{EvaluationSchedulerInput, run_evaluation_scheduler};
use subset_cache_stage::SubsetCacheStage;
use telemetry::{ResourceSnapshot, format_duration, format_int};

pub struct PermutationPipeline {
    config: Config,
    feature_pools: FeaturePools,
    comparison_specs: Arc<HashMap<String, ComparisonSpec>>,
    scalar_bounds: ScalarBoundCatalog,
    run_policy: RunPolicyMetadata,
}

impl BatchPreparationRules for PermutationPipeline {
    fn has_run_policy_exclusions(&self) -> bool {
        self.run_policy.has_exclusions()
    }

    fn respects_run_policy(&self, indices: &[usize]) -> bool {
        self.run_policy.respects_combination(indices)
    }

    fn respects_scalar_bounds(&self, indices: &[usize]) -> bool {
        self.scalar_bounds.respects_combination(indices)
    }
}

impl PermutationPipeline {
    pub fn new(
        config: Config,
        features: Vec<FeatureDescriptor>,
        comparison_specs: HashMap<String, ComparisonSpec>,
    ) -> Self {
        let mut config = config;
        let catalog_hash = compute_catalog_hash(&features, &comparison_specs);
        config.catalog_hash = Some(catalog_hash);

        let feature_pools = FeaturePools::new(features);
        let scalar_bounds = ScalarBoundCatalog::build(&feature_pools, &comparison_specs);
        let run_policy = RunPolicyMetadata::default();
        Self {
            config,
            feature_pools,
            comparison_specs: Arc::new(comparison_specs),
            scalar_bounds,
            run_policy,
        }
    }

    pub fn run(&mut self) -> Result<()> {
        self.run_via_comb_pipeline()
    }

    fn run_via_comb_pipeline(&mut self) -> Result<()> {
        let source_adapter = BarsPipelineSourceAdapter::from_config(&self.config);
        let target_adapter = BarsPipelineTargetAdapter::from_pipeline(self);
        let knobs = bars_comb_runtime_knobs(&self.config);
        let evaluator = BarsPipelineEvaluator {
            pipeline: std::cell::RefCell::new(self),
        };
        run_comb_pipeline(
            &source_adapter,
            &target_adapter,
            &evaluator,
            &knobs,
            CombPipelineOptions::default(),
        )
        .map(|_| ())
    }

    fn run_direct(&mut self) -> Result<()> {
        let verbose = !self.config.quiet;

        if self.config.s3_upload_each_batch && self.config.s3_output.is_none() {
            return Err(anyhow!(
                "s3_upload_each_batch=true requires s3_output to be set"
            ));
        }

        if verbose {
            info!(
                target = %self.config.target,
                direction = ?self.config.direction,
                max_depth = %format_int(self.config.max_depth as u64),
                min_sample = %format_int(self.config.min_sample_size as u64),
                n_workers = %format_int(self.config.n_workers as u64),
                batch_size = %format_int(self.config.batch_size as u64),
                eval_device = ?self.config.eval_device,
                resume_offset = %format_int(self.config.resume_offset),
                limit = ?self.config.max_combos,
                output = %self.config.output_dir.display(),
                "Initialized permutation pipeline configuration"
            );
        } else {
            info!(
                target = %self.config.target,
                direction = ?self.config.direction,
                output = %self.config.output_dir.display(),
                "Starting permutation pipeline"
            );
        }

        let pruned_data = load_pruned_dataset(
            &mut self.config,
            &self.feature_pools,
            self.comparison_specs.as_ref(),
        )?;
        let data = Arc::new(pruned_data);

        info!(
            columns = %format_int(data.column_names().len() as u64),
            approx_rows = %format_int(data.approx_rows() as u64),
            "Dataset loaded"
        );

        if self.config.dry_run {
            log_dry_run_summary(&self.config, self.feature_pools.descriptors(), verbose);
            return Ok(());
        }

        // Give large catalogs enough mask-cache headroom without letting the
        // cache grow without bound.
        let feature_capacity = self.feature_pools.descriptors().len();
        let mask_cache_capacity = (feature_capacity.saturating_mul(4)).max(8_192);
        let mask_cache = Arc::new(MaskCache::with_max_entries(mask_cache_capacity));
        let eval_ctx = EvaluationContext::new(
            Arc::clone(&data),
            mask_cache,
            &self.config,
            Arc::clone(&self.comparison_specs),
        )
        .with_context(|| "Failed to initialize evaluation context")?;

        // Prune comparison predicates (feature-vs-constant and feature-vs-feature)
        // that are constant over this dataset, strictly below min_sample when
        // configured to do so, or duplicates of an earlier predicate.
        let original_features = self.feature_pools.descriptors().to_vec();
        let (pruned_features, comparison_pruning) = prune_comparison_features(
            &original_features,
            &eval_ctx,
            &self.config,
            self.comparison_specs.as_ref(),
        );
        self.feature_pools = FeaturePools::new(pruned_features);

        let bitset_catalog =
            stats::build_bitset_catalog(&eval_ctx, self.feature_pools.descriptors())
                .with_context(|| "Failed to build bitset catalog for evaluation")?;
        let gpu_initialization =
            initialize_gpu_count_first(self.config.eval_device, &bitset_catalog, &eval_ctx)?;
        let gpu_count_first_initialization_ms = gpu_initialization.initialization_ms;
        let gpu_count_first = gpu_initialization.engine;

        let feature_stats = summarize_features(self.feature_pools.descriptors());
        let theoretical = total_combinations(feature_stats.total, self.config.max_depth);
        if verbose {
            log_target_stats(&self.config.target, &eval_ctx);
            if comparison_pruning.total_dropped() > 0 {
                comparison_pruning.log_summary();
            }
            log_feature_catalog_summary(&feature_stats, theoretical, self.config.batch_size);
            log_analysis_overview(self.feature_pools.descriptors(), &eval_ctx, &self.config);
            info!("Analysis overview logged; inspecting existing cumulative results...");
        }

        let existing_surface = inspect_existing_results(&self.config, verbose);
        let (store, resume_offset) = CumulativeStore::new(&self.config)?;
        let active_run_policy =
            crate::run_policy::load_active_run_policies(&self.config.output_dir)?;
        self.run_policy = RunPolicyMetadata::from_policy(
            self.feature_pools.descriptors(),
            self.comparison_specs.as_ref(),
            active_run_policy.as_ref(),
        );
        if let Some(policy) = active_run_policy.as_ref() {
            let missing_policy_exclusions = missing_policy_exclusions(
                policy,
                self.feature_pools.descriptors(),
                self.comparison_specs.as_ref(),
            );
            if !missing_policy_exclusions.is_empty() {
                return Err(anyhow!(
                    "Active run policy excludes feature(s) that do not exist in the effective catalog: {:?}",
                    missing_policy_exclusions
                ));
            }
            if verbose && !policy.excluded_features.is_empty() {
                info!(
                    excluded_features = ?policy.excluded_features,
                    matching_catalog_descriptors = self.run_policy.matching_catalog_descriptors(),
                    "Run policy will skip future combinations containing excluded features"
                );
            }
            let conflicting_required = conflicting_required_features(&self.config, policy);
            if !conflicting_required.is_empty() {
                return Err(anyhow!(
                    "--require-any-features cannot require feature(s) excluded by active run policy: {:?}",
                    conflicting_required
                ));
            }
        }
        // Only the first store open should honor force_recompute.
        self.config.force_recompute = false;
        let required_feature_mask =
            build_required_feature_mask(&self.config, self.feature_pools.descriptors(), verbose)?;

        apply_resume_metadata(&mut self.config, resume_offset, verbose);
        let total_to_process = prepare_combination_window(&self.config, theoretical, verbose)?;

        // When resuming, print the existing surface before adding new batches.
        if self.config.report_metrics.should_report() && existing_surface.prior_results_retained {
            let report_context = ReportStageContext {
                config: &self.config,
                feature_descriptors: self.feature_pools.descriptors(),
                comparison_specs: &self.comparison_specs,
                data: &data,
                bitsets: &bitset_catalog,
                row_count: eval_ctx.row_count(),
            };
            log_existing_cumulative_results(&report_context, &store, active_run_policy.as_ref());
        }

        let start_time = Instant::now();
        let start_resource_snapshot = ResourceSnapshot::sample();
        let mut subset_cache_stage = SubsetCacheStage::new(&self.config)?;
        let scheduler_output = run_evaluation_scheduler(EvaluationSchedulerInput {
            config: &self.config,
            rules: self,
            feature_pools: &self.feature_pools,
            bitset_catalog: &bitset_catalog,
            eval_ctx: &eval_ctx,
            store,
            required_feature_mask: required_feature_mask.as_deref(),
            subset_cache_stage: &mut subset_cache_stage,
            gpu_count_first,
            gpu_initialization_ms: gpu_count_first_initialization_ms,
            total_to_process,
            start_time,
            start_resource_snapshot,
            verbose,
        })?;

        let total_elapsed = start_time.elapsed().as_secs_f32();
        let total_elapsed_human = format_duration(total_elapsed);

        subset_cache_stage.finish();

        info!(
            elapsed = %total_elapsed_human,
            total_batches = %format_int(scheduler_output.batches_processed as u64),
            total_combos = %format_int(scheduler_output.tracker.processed_since_start() as u128),
            resume_offset = %format_int(scheduler_output.tracker.start_offset() as u64),
            "Permutation run complete"
        );

        let report_context = ReportStageContext {
            config: &self.config,
            feature_descriptors: self.feature_pools.descriptors(),
            comparison_specs: &self.comparison_specs,
            data: &data,
            bitsets: &bitset_catalog,
            row_count: eval_ctx.row_count(),
        };
        log_final_cumulative_results(
            &report_context,
            existing_surface.prior_results_retained,
            existing_surface.had_existing_results,
        );

        Ok(())
    }
}

struct BarsPipelineSourceAdapter {
    source_csv: String,
    output_dir: String,
}

impl BarsPipelineSourceAdapter {
    fn from_config(config: &Config) -> Self {
        Self {
            source_csv: config
                .source_csv
                .as_ref()
                .unwrap_or(&config.input_csv)
                .display()
                .to_string(),
            output_dir: config.output_dir.display().to_string(),
        }
    }
}

impl CombSourceAdapter for BarsPipelineSourceAdapter {
    type Prepared = PreparedCombSource;

    fn source_id(&self) -> &str {
        "bars"
    }

    fn prepare_source(&self) -> Result<Self::Prepared> {
        Ok(PreparedCombSource {
            source_id: "bars".to_string(),
            manifest_hash: "deferred_to_bars_pipeline".to_string(),
            row_count: 0,
            metadata: [
                ("csv".to_string(), json!(self.source_csv)),
                ("output_dir".to_string(), json!(self.output_dir)),
            ]
            .into_iter()
            .collect(),
        })
    }
}

struct BarsPipelineTargetAdapter {
    target_id: String,
    catalog_hash: String,
    predicate_count: usize,
}

impl BarsPipelineTargetAdapter {
    fn from_pipeline(pipeline: &PermutationPipeline) -> Self {
        Self {
            target_id: pipeline.config.target.clone(),
            catalog_hash: pipeline
                .config
                .catalog_hash
                .clone()
                .unwrap_or_else(|| "unknown".to_string()),
            predicate_count: pipeline.feature_pools.descriptors().len(),
        }
    }
}

impl CombTargetAdapter<PreparedCombSource> for BarsPipelineTargetAdapter {
    type Prepared = PreparedCombTarget;

    fn target_id(&self) -> &str {
        &self.target_id
    }

    fn prepare_target(&self, _source: &PreparedCombSource) -> Result<Self::Prepared> {
        Ok(PreparedCombTarget {
            target_id: self.target_id.clone(),
            catalog_identity: CombCatalogIdentity {
                predicate_catalog_hash: self.catalog_hash.clone(),
                rank_key_catalog_hash: None,
                feature_pair_policy_hash: None,
                subset_pruning_policy_hash: None,
            },
            predicate_count: self.predicate_count,
            rank_key_count: 0,
            metadata: [("workflow".to_string(), json!("bars"))]
                .into_iter()
                .collect(),
        })
    }
}

struct BarsPipelineEvaluator<'a> {
    pipeline: std::cell::RefCell<&'a mut PermutationPipeline>,
}

impl CombEvaluator<PreparedCombSource, PreparedCombTarget> for BarsPipelineEvaluator<'_> {
    type Output = ();

    fn evaluate(
        &self,
        _source: &PreparedCombSource,
        _target: &PreparedCombTarget,
        _knobs: &CombRuntimeKnobs,
    ) -> Result<Self::Output> {
        self.pipeline.borrow_mut().run_direct()
    }
}

fn bars_comb_runtime_knobs(config: &Config) -> CombRuntimeKnobs {
    CombRuntimeKnobs {
        max_depth: config.max_depth,
        min_samples: config.min_sample_size,
        batch_size: config.batch_size,
        workers: Some(config.n_workers.max(1)),
        report: match config.report_metrics {
            ReportMetricsMode::Full => CombReportMode::Full,
            ReportMetricsMode::FormulasOnly | ReportMetricsMode::Off => CombReportMode::Formula,
        },
        top_k: config.report_top.max(1),
        max_drawdown: Some(config.max_drawdown),
        max_drawdown_report: config.max_drawdown_report,
        min_calmar_report: config.min_calmar_report,
        eval_device: config.eval_device,
        subset_pruning: config.enable_subset_pruning,
        feature_pairs: config.enable_feature_pairs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        Direction, EvalProfileMode, PositionSizingMode, ReportMetricsMode, StackingMode,
        StatsDetail,
    };
    use crate::feature::{FeatureCategory, FeatureDescriptor};
    use crate::storage::ResultRow;
    use std::path::PathBuf;

    fn dummy_config(target: &str, direction: Direction) -> Config {
        Config {
            input_csv: PathBuf::from("dummy.csv"),
            source_csv: None,
            direction,
            target: target.to_string(),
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

    #[test]
    fn report_min_sample_size_uses_reporting_threshold() {
        let mut config = dummy_config("target", Direction::Long);
        config.min_sample_size = 100;
        config.min_sample_size_report = 25;

        assert_eq!(
            feature_stage::report_min_sample_size(&config),
            25,
            "report queries should honor the reporting-specific sample threshold"
        );
    }

    #[test]
    fn report_min_sample_size_clamps_to_one() {
        let mut config = dummy_config("target", Direction::Long);
        config.min_sample_size = 100;
        config.min_sample_size_report = 0;

        assert_eq!(
            feature_stage::report_min_sample_size(&config),
            1,
            "report queries should never ask storage for a zero sample threshold"
        );
    }

    #[test]
    fn summarize_features_splits_scalar_and_pair_comparisons() {
        // One boolean feature.
        let bool_feature = FeatureDescriptor {
            name: "is_green".to_string(),
            category: FeatureCategory::Boolean,
            note: "test".to_string(),
        };
        // Scalar comparison: rsi_14 > 20.
        let scalar_name = "rsi_14>20".to_string();
        let scalar_desc = FeatureDescriptor {
            name: scalar_name.clone(),
            category: FeatureCategory::FeatureVsConstant,
            note: "scalar".to_string(),
        };
        // Pair comparison: 9ema > 200sma.
        let pair_name = "9ema>200sma".to_string();
        let pair_desc = FeatureDescriptor {
            name: pair_name.clone(),
            category: FeatureCategory::FeatureVsFeature,
            note: "pair".to_string(),
        };
        let features = vec![bool_feature, scalar_desc, pair_desc];
        let stats = summarize_features(&features);

        assert_eq!(stats.boolean, 1);
        assert_eq!(stats.scalar_comparisons, 1);
        assert_eq!(stats.pair_comparisons, 1);
        assert_eq!(stats.total, 3);
    }

    #[test]
    fn require_any_features_mask_gates_combinations() {
        let required_mask = [false, true, false, false];
        let includes_required = vec![0usize, 1usize];
        let excludes_required = vec![0usize, 2usize, 3usize];

        let has_any = |indices: &[usize]| {
            indices
                .iter()
                .any(|&idx| idx < required_mask.len() && required_mask[idx])
        };

        assert!(has_any(&includes_required));
        assert!(!has_any(&excludes_required));
    }

    #[test]
    fn log_top_results_handles_sample_percentage() {
        let rows = vec![ResultRow {
            direction: "long".to_string(),
            target: "is_green".to_string(),
            combination: "a && b".to_string(),
            resume_offset: 0,
            depth: 2,
            mask_hits: 100,
            total_bars: 100,
            profitable_bars: 60,
            win_rate: 60.0,
            label_hit_rate: 65.0,
            label_hits: 65,
            label_misses: 35,
            expectancy: 0.1,
            total_return: 10.0,
            max_drawdown: 5.0,
            profit_factor: 1.5,
            calmar_ratio: 2.0,
            win_loss_ratio: 1.8,
            ulcer_index: 10.0,
            pain_ratio: 5.0,
            max_consecutive_wins: 3,
            max_consecutive_losses: 2,
            avg_winning_rr: 1.0,
            avg_win_streak: 2.0,
            avg_loss_streak: 1.0,
            median_rr: 0.1,
            avg_losing_rr: -0.5,
            p05_rr: -1.0,
            p95_rr: 2.0,
            largest_win: 2.0,
            largest_loss: 1.0,
            final_capital: 0.0,
            total_return_pct: 0.0,
            cagr_pct: 0.0,
            max_drawdown_pct_equity: 0.0,
            calmar_equity: 0.0,
            sharpe_equity: 0.0,
            sortino_equity: 0.0,
        }];

        reporting::log_top_results(
            &rows,
            1_000,
            PositionSizingMode::Fractional,
            None,
            None,
            None,
        );
    }
}
