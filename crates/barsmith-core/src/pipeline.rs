use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering as AtomicOrdering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Instant;

use anyhow::{Context, Result, anyhow};
use rayon::prelude::*;
use rayon::{ThreadPool, ThreadPoolBuilder};
use serde::Serialize;
use tracing::{info, warn};

use std::fs;

use crate::batch_tuning::{BatchTimingSnapshot, BatchTuner};
use crate::combinator::{
    FeaturePools, IndexCombination, IndexCombinationBatcher, total_combinations,
};
use crate::config::{Config, EvalDevice, EvalProfileMode, PositionSizingMode, StatsDetail};
use crate::data::ColumnarData;
use crate::device::GpuCountFirstEngine;
use crate::feature::{ComparisonOperator, ComparisonSpec, FeatureCategory, FeatureDescriptor};
use crate::mask::MaskCache;
use crate::progress::ProgressTracker;
use crate::run_policy::{ActiveRunPolicySet, formula_references_any_feature};
use crate::s3::S3Destination;
use crate::stats::{self, EvaluationContext, StatSummary};
use crate::storage::{CumulativeStore, ResultRow};
use crate::subset_pruning::{SUBSET_CACHE_CAPACITY, SubsetCacheSaver, SubsetPruningCache};
use sha2::{Digest, Sha256};

mod reporting;
use reporting::{log_top_formulas, log_top_results};

const RUN_SUMMARY_FILE: &str = "run_summary.json";

fn required_columns_for_catalog(
    config: &Config,
    data: &ColumnarData,
    feature_pools: &FeaturePools,
    comparison_specs: &HashMap<String, ComparisonSpec>,
    reward_col: Option<&str>,
) -> Vec<String> {
    let mut keep_columns: Vec<String> = Vec::new();
    keep_columns.push(config.target.clone());
    if let Some(col) = reward_col {
        keep_columns.push(col.to_string());
    }

    // Eligibility masks define trade denominators; pruning must not drop them.
    let eligible = format!("{}_eligible", config.target);
    if data.has_column(&eligible) {
        keep_columns.push(eligible);
    }
    let eligible_long = format!("{}_eligible_long", config.target);
    if data.has_column(&eligible_long) {
        keep_columns.push(eligible_long);
    }
    let eligible_short = format!("{}_eligible_short", config.target);
    if data.has_column(&eligible_short) {
        keep_columns.push(eligible_short);
    }

    // No-stacking needs target-provided exit indices to avoid overlap.
    let exit_i = format!("{}_exit_i", config.target);
    if data.has_column(&exit_i) {
        keep_columns.push(exit_i);
    }
    let exit_i_long = format!("{}_exit_i_long", config.target);
    if data.has_column(&exit_i_long) {
        keep_columns.push(exit_i_long);
    }
    let exit_i_short = format!("{}_exit_i_short", config.target);
    if data.has_column(&exit_i_short) {
        keep_columns.push(exit_i_short);
    }

    if matches!(config.position_sizing, PositionSizingMode::Contracts) {
        if let Some(col) = config.stop_distance_column.as_deref() {
            if data.has_column(col) {
                keep_columns.push(col.to_string());
            }
        }
    }

    for desc in feature_pools.descriptors() {
        match desc.category {
            FeatureCategory::Boolean => keep_columns.push(desc.name.clone()),
            FeatureCategory::FeatureVsConstant | FeatureCategory::FeatureVsFeature => {
                if let Some(spec) = comparison_specs.get(&desc.name) {
                    keep_columns.push(spec.base_feature.clone());
                    if let Some(rhs) = spec.rhs_feature.as_ref() {
                        keep_columns.push(rhs.clone());
                    }
                }
            }
            FeatureCategory::Continuous => {}
        }
    }

    // Deduplicate while preserving first-seen order.
    let mut seen_cols = HashSet::new();
    keep_columns.retain(|name| seen_cols.insert(name.clone()));
    keep_columns
}

fn infer_years_from_dataset(data: &ColumnarData) -> Option<f64> {
    let df = data.data_frame();
    let frame = df.as_ref();

    // Prefer a literal timestamp column, then fall back to the first datetime
    // column Polars inferred.
    let mut candidate = if data.has_column("timestamp") {
        frame.column("timestamp").ok()
    } else {
        None
    };

    if candidate.is_none() {
        for series in frame.columns() {
            if matches!(series.dtype(), polars::prelude::DataType::Datetime(_, _)) {
                candidate = Some(series);
                break;
            }
        }
    }

    let series = candidate?;
    let (unit, _) = match series.dtype() {
        polars::prelude::DataType::Datetime(unit, tz) => (*unit, tz.clone()),
        _ => return None,
    };

    let ca = series.datetime().ok()?;
    if ca.is_empty() {
        return None;
    }

    let first = ca.physical().get(0)?;
    let last = ca.physical().get(ca.len().saturating_sub(1))?;
    let delta_raw = (last - first).abs() as f64;
    if !delta_raw.is_finite() || delta_raw <= 0.0 {
        return None;
    }

    use polars::prelude::TimeUnit;
    let seconds = match unit {
        TimeUnit::Nanoseconds => delta_raw / 1e9,
        TimeUnit::Microseconds => delta_raw / 1e6,
        TimeUnit::Milliseconds => delta_raw / 1e3,
    };
    let years = seconds / (365.25 * 24.0 * 3600.0);
    if years > 0.0 && years.is_finite() {
        Some(years)
    } else {
        None
    }
}

fn filter_rows_by_run_policy(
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

pub struct PermutationPipeline {
    config: Config,
    feature_pools: FeaturePools,
    comparison_specs: Arc<HashMap<String, ComparisonSpec>>,
    /// Scalar-bound metadata by feature index.
    ///
    /// Threshold predicates carry `(base_id, bound_kind)`; booleans and
    /// feature-vs-feature predicates stay as `None`.
    scalar_bound_meta: Vec<Option<(u16, BoundKind)>>,
    /// Number of base features that can appear in scalar-bound constraints.
    scalar_base_count: u16,
    excluded_feature_meta: Vec<bool>,
}

/// Direction of a scalar threshold bound for structural constraints.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum BoundKind {
    Lower,
    Upper,
}

fn bound_kind_for_operator(op: ComparisonOperator) -> Option<BoundKind> {
    match op {
        ComparisonOperator::GreaterThan | ComparisonOperator::GreaterEqual => {
            Some(BoundKind::Lower)
        }
        ComparisonOperator::LessThan | ComparisonOperator::LessEqual => Some(BoundKind::Upper),
    }
}

/// Messages sent from the evaluation loop to the writer thread to decouple
/// Parquet/DuckDB I/O from combination evaluation. This allows the evaluator
/// to start working on the next batch while the previous batch is being
/// ingested.
enum StoreMsg {
    Ingest {
        queued_at: Instant,
        combinations: Vec<String>,
        stats: Vec<StatSummary>,
        resume_offsets: Vec<u64>,
        enumerated_count: usize,
    },
    Flush,
}

#[derive(Default)]
struct WriterTelemetry {
    batches: AtomicU64,
    queued_results: AtomicU64,
    queue_wait_ms: AtomicU64,
    persist_ms: AtomicU64,
    s3_uploaded_files: AtomicU64,
    s3_upload_ms: AtomicU64,
}

#[derive(Serialize)]
struct PipelineRunSummary {
    schema_version: u32,
    totals: PipelineRunSummaryTotals,
    phase_timing_seconds: PipelineRunSummaryPhaseTiming,
    throughput_per_second: PipelineRunSummaryThroughput,
    writer: PipelineRunSummaryWriter,
    resources: PipelineRunSummaryResources,
}

#[derive(Serialize)]
struct PipelineRunSummaryTotals {
    enumerated: u64,
    evaluated: u64,
    stored: u64,
    policy_skipped: u64,
    drawdown_stopped: u64,
}

#[derive(Serialize)]
struct PipelineRunSummaryPhaseTiming {
    wall_clock: f64,
    enumeration: f64,
    filter: f64,
    gpu_count: f64,
    evaluation: f64,
    writer_send: f64,
    subset_save: f64,
}

#[derive(Serialize)]
struct PipelineRunSummaryThroughput {
    enumerated: Option<f64>,
    evaluated: Option<f64>,
    stored: Option<f64>,
}

#[derive(Serialize)]
struct PipelineRunSummaryWriter {
    batches: u64,
    queued_results: u64,
    queue_wait_ms: u64,
    persist_ms: u64,
    s3_uploaded_files: u64,
    s3_upload_ms: u64,
}

#[derive(Serialize)]
struct PipelineRunSummaryResources {
    process_cpu_seconds: Option<f64>,
    process_cpu_utilization_pct: Option<f64>,
    peak_rss_bytes: Option<u64>,
    gpu_count_wall_share_pct: Option<f64>,
}

#[derive(Clone, Copy, Debug)]
struct ResourceSnapshot {
    process_cpu_seconds: f64,
    peak_rss_bytes: Option<u64>,
}

impl ResourceSnapshot {
    #[cfg(unix)]
    fn sample() -> Option<Self> {
        let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
        let result = unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
        if result != 0 {
            return None;
        }
        let usage = unsafe { usage.assume_init() };
        Some(Self {
            process_cpu_seconds: timeval_seconds(usage.ru_utime) + timeval_seconds(usage.ru_stime),
            peak_rss_bytes: peak_rss_bytes(usage.ru_maxrss),
        })
    }

    #[cfg(not(unix))]
    fn sample() -> Option<Self> {
        None
    }
}

struct EvaluatedCombination {
    local_idx: usize,
    stat: StatSummary,
    // Count-first and full scans can prove a combination is safely under the
    // sample floor. Drawdown-stopped scans cannot, even though they are safe to
    // reject for storage.
    under_min_evidence_safe: bool,
}

struct ProfiledEvaluatedCombination {
    local_idx: usize,
    stat: StatSummary,
    profile: stats::EvalProfileTotals,
}

const PRUNED_EVAL_CHUNK_SIZE: usize = 4_096;

fn evaluate_pruned_batch<T, F>(
    pool: &ThreadPool,
    batch: &[IndexCombination],
    prune_flags: &[u8],
    evaluate_one: F,
) -> Result<Vec<T>>
where
    T: Send,
    F: Fn(usize, &[usize]) -> Result<T> + Sync,
{
    debug_assert_eq!(batch.len(), prune_flags.len());
    let chunks = pool.install(|| {
        batch
            .par_chunks(PRUNED_EVAL_CHUNK_SIZE)
            .zip(prune_flags.par_chunks(PRUNED_EVAL_CHUNK_SIZE))
            .enumerate()
            .map(|(chunk_idx, (combo_chunk, prune_chunk))| {
                let chunk_start = chunk_idx * PRUNED_EVAL_CHUNK_SIZE;
                let survivor_count = prune_chunk.iter().filter(|&&prune| prune == 0).count();
                let mut out = Vec::with_capacity(survivor_count);
                for (offset, (indices, &prune)) in
                    combo_chunk.iter().zip(prune_chunk.iter()).enumerate()
                {
                    if prune == 0 {
                        out.push(evaluate_one(chunk_start + offset, indices.as_slice())?);
                    }
                }
                Ok(out)
            })
            .collect::<Result<Vec<_>>>()
    })?;

    let total_len = chunks.iter().map(Vec::len).sum();
    let mut out = Vec::with_capacity(total_len);
    for mut chunk in chunks {
        out.append(&mut chunk);
    }
    Ok(out)
}

impl PermutationPipeline {
    pub fn new(
        config: Config,
        features: Vec<FeatureDescriptor>,
        comparison_specs: HashMap<String, ComparisonSpec>,
    ) -> Self {
        let mut config = config;
        let catalog_hash = Self::compute_catalog_hash(&features, &comparison_specs);
        config.catalog_hash = Some(catalog_hash);

        let feature_pools = FeaturePools::new(features);
        let (scalar_bound_meta, scalar_base_count) =
            Self::build_scalar_bound_metadata(&feature_pools, &comparison_specs);
        let excluded_feature_meta = Vec::new();
        Self {
            config,
            feature_pools,
            comparison_specs: Arc::new(comparison_specs),
            scalar_bound_meta,
            scalar_base_count,
            excluded_feature_meta,
        }
    }

    /// Precompute scalar-bound metadata for allocation-free structural checks.
    fn build_scalar_bound_metadata(
        feature_pools: &FeaturePools,
        comparison_specs: &HashMap<String, ComparisonSpec>,
    ) -> (Vec<Option<(u16, BoundKind)>>, u16) {
        use std::collections::HashMap;

        let descriptors = feature_pools.descriptors();
        let mut meta: Vec<Option<(u16, BoundKind)>> = vec![None; descriptors.len()];

        let mut base_ids: HashMap<&str, u16> = HashMap::new();
        let mut next_base_id: u16 = 0;

        for (idx, desc) in descriptors.iter().enumerate() {
            if desc.category != FeatureCategory::FeatureVsConstant {
                continue;
            }
            let spec = match comparison_specs.get(&desc.name) {
                Some(s) => s,
                None => continue,
            };
            // Skip feature-to-feature predicates; we only care about
            // scalar thresholds on a single numeric base.
            if spec.rhs_feature.is_some() {
                continue;
            }
            let kind = match bound_kind_for_operator(spec.operator) {
                Some(k) => k,
                None => continue,
            };
            let base = spec.base_feature.as_str();
            let base_id = *base_ids.entry(base).or_insert_with(|| {
                let id = next_base_id;
                next_base_id = next_base_id.saturating_add(1);
                id
            });
            meta[idx] = Some((base_id, kind));
        }

        (meta, next_base_id)
    }

    fn subset_cache_path(&self) -> Option<PathBuf> {
        let mut path = self.config.output_dir.clone();
        let hash = self.config.catalog_hash.as_deref()?;
        path.push(format!("subset_pruning_cache_{hash}.bin"));
        Some(path)
    }

    /// Allow one lower and one upper scalar bound per numeric base feature.
    ///
    /// This keeps useful brackets such as `adx>20 && adx<50` while rejecting
    /// same-direction ladders such as `adx>20 && adx>40`.
    fn combo_respects_scalar_bounds(&self, indices: &[usize]) -> bool {
        if indices.len() < 2 || self.scalar_base_count == 0 {
            return true;
        }

        // Depth is small in normal runs, so a pairwise scan beats allocating
        // scratch storage in the hot filter path.
        for (pos_a, &feature_a) in indices.iter().enumerate() {
            let meta_a = match self.scalar_bound_meta.get(feature_a).and_then(|v| *v) {
                Some(tuple) => tuple,
                None => continue,
            };
            for &feature_b in indices.iter().skip(pos_a + 1) {
                let meta_b = match self.scalar_bound_meta.get(feature_b).and_then(|v| *v) {
                    Some(tuple) => tuple,
                    None => continue,
                };
                if meta_a.0 == meta_b.0 && meta_a.1 == meta_b.1 {
                    return false;
                }
            }
        }

        true
    }

    fn combo_respects_run_policy(&self, indices: &[usize]) -> bool {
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

    fn rebuild_excluded_feature_metadata(&mut self, policy: Option<&ActiveRunPolicySet>) {
        let Some(policy) = policy else {
            self.excluded_feature_meta.clear();
            return;
        };
        let excluded = policy.excluded_feature_set();
        if excluded.is_empty() {
            self.excluded_feature_meta.clear();
            return;
        }

        self.excluded_feature_meta = self
            .feature_pools
            .descriptors()
            .iter()
            .map(|descriptor| {
                if excluded.contains(&descriptor.name) {
                    return true;
                }
                self.comparison_specs
                    .get(&descriptor.name)
                    .is_some_and(|spec| {
                        excluded.contains(&spec.base_feature)
                            || spec
                                .rhs_feature
                                .as_ref()
                                .is_some_and(|rhs| excluded.contains(rhs))
                    })
            })
            .collect();
    }

    fn missing_policy_exclusions(&self, policy: &ActiveRunPolicySet) -> Vec<String> {
        let excluded = policy.excluded_feature_set();
        if excluded.is_empty() {
            return Vec::new();
        }

        let mut matched = HashSet::new();
        for descriptor in self.feature_pools.descriptors() {
            if excluded.contains(&descriptor.name) {
                matched.insert(descriptor.name.clone());
            }
            if let Some(spec) = self.comparison_specs.get(&descriptor.name) {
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

    /// Render feature indices as the stored `a && b && c` combination label.
    fn combination_label_from_indices(&self, indices: &[usize]) -> String {
        let descriptors = self.feature_pools.descriptors();
        let mut parts = Vec::with_capacity(indices.len());
        for &idx in indices {
            if let Some(desc) = descriptors.get(idx) {
                parts.push(desc.name.as_str());
            }
        }
        parts.join(" && ")
    }

    /// Hash the effective feature catalog for resume identity.
    fn compute_catalog_hash(
        descriptors: &[FeatureDescriptor],
        comparison_specs: &HashMap<String, ComparisonSpec>,
    ) -> String {
        let mut parts: Vec<String> = Vec::new();

        for d in descriptors {
            let cat = match d.category {
                FeatureCategory::Boolean => "B",
                FeatureCategory::Continuous => "N",
                FeatureCategory::FeatureVsConstant => "S",
                FeatureCategory::FeatureVsFeature => "P",
            };
            parts.push(format!("F|{cat}|{}", d.name));
        }

        for (name, spec) in comparison_specs {
            let op = match spec.operator {
                crate::feature::ComparisonOperator::GreaterThan => ">",
                crate::feature::ComparisonOperator::LessThan => "<",
                crate::feature::ComparisonOperator::GreaterEqual => ">=",
                crate::feature::ComparisonOperator::LessEqual => "<=",
            };
            let rhs = spec.rhs_feature.as_deref().unwrap_or("");
            let thr = spec
                .threshold
                .map(|t| format!("{:.10}", t))
                .unwrap_or_else(|| "".to_string());
            parts.push(format!("S|{name}|{}|{op}|{rhs}|{thr}", spec.base_feature));
        }

        parts.sort();
        let joined = parts.join("\n");
        let digest = Sha256::digest(joined.as_bytes());
        hex::encode(digest)
    }

    pub fn run(&mut self) -> Result<()> {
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

        let pruned_data = {
            let raw_data = ColumnarData::load(&self.config.input_csv)
                .with_context(|| "Failed to load dataset in columnar form")?;

            // Evaluation and reporting use the filtered window; the prepared
            // CSV remains the full engineered history.
            let filtered_data = raw_data
                .filter_by_date_range(self.config.include_date_start, self.config.include_date_end)
                .with_context(|| "Failed to apply date filters to dataset")?;
            drop(raw_data);

            // Infer the effective time horizon in years from the timestamp
            // range of the filtered engineered dataset so equity-based metrics
            // (CAGR, equity Sharpe/Sortino, Calmar) can be annualized
            // consistently.
            if self.config.equity_time_years.is_none() {
                if let Some(years) = infer_years_from_dataset(&filtered_data) {
                    self.config.equity_time_years = Some(years);
                }
            }

            let reward_col = stats::detect_reward_column(&filtered_data, &self.config)?;
            let keep_columns = required_columns_for_catalog(
                &self.config,
                &filtered_data,
                &self.feature_pools,
                self.comparison_specs.as_ref(),
                reward_col.as_deref(),
            );

            let pruned_data = filtered_data
                .prune_to_columns(&keep_columns)
                .with_context(|| "Failed to prune dataset to required columns")?;
            // filtered_data is not needed after we build the pruned frame; drop
            // it so that only the pruned dataset remains in memory.
            drop(filtered_data);
            pruned_data
        };
        let data = Arc::new(pruned_data);

        info!(
            columns = %format_int(data.column_names().len() as u64),
            approx_rows = %format_int(data.approx_rows() as u64),
            "Dataset loaded"
        );

        if self.config.dry_run {
            let feature_stats = summarize_features(self.feature_pools.descriptors());
            let theoretical = total_combinations(feature_stats.total, self.config.max_depth);
            if verbose {
                info!(
                    boolean_features = %format_int(feature_stats.boolean as u64),
                    feature_vs_constant = %format_int(feature_stats.scalar_comparisons as u64),
                    feature_vs_feature = %format_int(feature_stats.pair_comparisons as u64),
                    catalog_total = %format_int(feature_stats.total as u64),
                    theoretical_combos = %format_int(theoretical),
                    "Feature catalog detected"
                );
                info!(
                    batch_size = %format_int(self.config.batch_size as u64),
                    "Batch streaming parameters"
                );
            }
            info!(
                max_depth = %format_int(self.config.max_depth as u64),
                batch_size = %format_int(self.config.batch_size as u64),
                "Dry run: configuration summarized"
            );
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
        let mut gpu_count_first = match self.config.eval_device {
            EvalDevice::Cpu => {
                info!("Eval device: CPU reference path");
                None
            }
            EvalDevice::Gpu | EvalDevice::Auto if bitset_catalog.masks().is_empty() => {
                info!("GPU count-first pruning skipped because the effective catalog is empty");
                None
            }
            EvalDevice::Gpu | EvalDevice::Auto => match GpuCountFirstEngine::new(
                &bitset_catalog,
                eval_ctx.trade_gate_bitset(),
                eval_ctx.target().len(),
            ) {
                Ok(engine) => {
                    info!(
                        adapter = %engine.adapter_name(),
                        backend = %engine.backend(),
                        chunk_combos = %format_int(engine.chunk_combos() as u64),
                        workgroup_size = engine.workgroup_size(),
                        "GPU count-first pruning initialized"
                    );
                    Some(engine)
                }
                Err(error) if self.config.eval_device == EvalDevice::Gpu => {
                    return Err(error).context(
                        "--eval-device gpu requires a compatible GPU count-first backend",
                    );
                }
                Err(error) => {
                    warn!(
                        ?error,
                        "GPU count-first pruning unavailable; auto mode will use the CPU path"
                    );
                    None
                }
            },
        };

        let feature_stats = summarize_features(self.feature_pools.descriptors());
        let theoretical = total_combinations(feature_stats.total, self.config.max_depth);
        if verbose {
            log_target_stats(&self.config.target, &eval_ctx);
            if comparison_pruning.total_dropped() > 0 {
                comparison_pruning.log_summary();
            }
            info!(
                boolean_features = %format_int(feature_stats.boolean as u64),
                feature_vs_constant = %format_int(feature_stats.scalar_comparisons as u64),
                feature_vs_feature = %format_int(feature_stats.pair_comparisons as u64),
                catalog_total = %format_int(feature_stats.total as u64),
                theoretical_combos = %format_int(theoretical),
                "Feature catalog detected"
            );
            info!(
                batch_size = %format_int(self.config.batch_size as u64),
                "Batch streaming parameters"
            );
            log_analysis_overview(self.feature_pools.descriptors(), &eval_ctx, &self.config);
            info!("Analysis overview logged; inspecting existing cumulative results...");
        }

        // Inspect result parts before opening DuckDB so logs can say whether
        // this run is extending an existing surface.
        let mut prior_parquet_batches: usize = 0;
        let results_dir = self.config.output_dir.join("results_parquet");
        if results_dir.exists() {
            if let Ok(entries) = fs::read_dir(&results_dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.starts_with("part-") && name.ends_with(".parquet") {
                        prior_parquet_batches += 1;
                    }
                }
            }
        }
        let had_existing_results = prior_parquet_batches > 0;
        if verbose {
            if had_existing_results {
                if self.config.force_recompute {
                    info!(
                        prior_batches = %format_int(prior_parquet_batches as u64),
                        "Found existing results_parquet batches; force_recompute=true will clear prior results for this run"
                    );
                } else {
                    info!(
                        prior_batches = %format_int(prior_parquet_batches as u64),
                        "Found existing results_parquet batches; this run will extend the cumulative surface"
                    );
                }
            } else {
                info!("No existing results_parquet batches; starting fresh cumulative surface");
            }
        }
        let prior_results_retained = had_existing_results && !self.config.force_recompute;

        let (store, resume_offset) = CumulativeStore::new(&self.config)?;
        let active_run_policy =
            crate::run_policy::load_active_run_policies(&self.config.output_dir)?;
        self.rebuild_excluded_feature_metadata(active_run_policy.as_ref());
        if let Some(policy) = active_run_policy.as_ref() {
            let missing_policy_exclusions = self.missing_policy_exclusions(policy);
            if !missing_policy_exclusions.is_empty() {
                return Err(anyhow!(
                    "Active run policy excludes feature(s) that do not exist in the effective catalog: {:?}",
                    missing_policy_exclusions
                ));
            }
            if verbose && !policy.excluded_features.is_empty() {
                info!(
                    excluded_features = ?policy.excluded_features,
                    matching_catalog_descriptors = self
                        .excluded_feature_meta
                        .iter()
                        .filter(|&&value| value)
                        .count(),
                    "Run policy will skip future combinations containing excluded features"
                );
            }
            let excluded = policy.excluded_feature_set();
            let conflicting_required = self
                .config
                .require_any_features
                .iter()
                .filter(|name| excluded.contains(*name))
                .cloned()
                .collect::<Vec<_>>();
            if !conflicting_required.is_empty() {
                return Err(anyhow!(
                    "--require-any-features cannot require feature(s) excluded by active run policy: {:?}",
                    conflicting_required
                ));
            }
        }
        // Only the first store open should honor force_recompute.
        self.config.force_recompute = false;
        let skip_evaluation = false;

        // Optional gating: only evaluate combinations that include at least one
        // of the provided feature names. This does not change enumeration, only
        // whether a given enumerated combination is evaluated.
        let required_feature_mask: Option<Vec<bool>> =
            if self.config.require_any_features.is_empty() {
                None
            } else {
                let descriptors = self.feature_pools.descriptors();
                let mut indices = HashSet::new();
                let mut missing: Vec<String> = Vec::new();
                for name in &self.config.require_any_features {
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
                        required_count = %format_int(self.config.require_any_features.len() as u64),
                        "Gating evaluation to combinations containing at least one required feature"
                    );
                }
                Some(mask)
            };

        // If there is config-specific resume metadata and the caller has not
        // explicitly provided a resume offset (via CLI or other means),
        // apply the stored offset so that evaluation extends the existing
        // combination stream instead of restarting from zero.
        if !self.config.explicit_resume_offset
            && self.config.resume_offset == 0
            && resume_offset > 0
        {
            self.config.resume_offset = resume_offset;
            if verbose {
                info!(resume_offset, "Resuming from cumulative metadata");
            }
        }

        let total_to_process = {
            let total = theoretical;
            if self.config.resume_offset as u128 > total {
                warn!(
                    resume_offset = %format_int(self.config.resume_offset),
                    theoretical_total = %format_int(total),
                    "Resume offset exceeds theoretical combination count; no new combinations will be enumerated this run"
                );
            }
            let remaining = total.saturating_sub(self.config.resume_offset as u128);
            if verbose {
                info!(
                    resume_offset = %format_int(self.config.resume_offset),
                    remaining_combos = %format_int(remaining),
                    "Combination window prepared"
                );
            }
            if remaining == 0 && self.config.resume_offset > 0 {
                info!(
                    resume_offset = %format_int(self.config.resume_offset),
                    "All theoretical combinations have already been enumerated for this configuration"
                );
            }
            if remaining > u64::MAX as u128 {
                return Err(anyhow!(
                    "Remaining combination count ({}) exceeds u64::MAX. \
                     Consider running depths separately or reducing catalog size.",
                    remaining
                ));
            }
            Some(remaining as u64)
        };

        // When resuming, print the existing surface before adding new batches.
        if self.config.report_metrics.should_report() && prior_results_retained {
            let report_top = self.config.report_top.max(1);
            let dd_report = self
                .config
                .max_drawdown_report
                .unwrap_or(self.config.max_drawdown);
            let min_calmar = self.config.min_calmar_report;
            match store.top_results(
                report_top,
                report_min_sample_size(&self.config),
                dd_report,
                min_calmar,
            ) {
                Ok(rows) => {
                    info!("Existing cumulative results before this run (partial catalog)");
                    let rows = filter_rows_by_run_policy(rows, active_run_policy.as_ref());
                    if self.config.report_metrics.is_full() {
                        let rows = if self.config.stats_detail == StatsDetail::Core {
                            match self.recompute_full_stats_for_rows(&rows, &data, &bitset_catalog)
                            {
                                Ok(updated) => updated,
                                Err(error) => {
                                    warn!(
                                        ?error,
                                        "Failed to recompute full statistics for existing cumulative results; falling back to stored metrics"
                                    );
                                    rows
                                }
                            }
                        } else {
                            rows
                        };
                        log_top_results(
                            &rows,
                            eval_ctx.row_count(),
                            self.config.position_sizing,
                            self.config.dollars_per_r,
                            self.config.cost_per_trade_r,
                            self.config.cost_per_trade_dollar,
                        );
                    } else if self.config.report_metrics.is_formulas_only() {
                        log_top_formulas(&rows);
                    }
                }
                Err(error) => {
                    warn!(
                        ?error,
                        "Failed to summarize existing cumulative results before resume"
                    );
                }
            }
        }

        let start_time = Instant::now();
        let start_resource_snapshot = ResourceSnapshot::sample();
        let mut batches_processed = 0usize;
        let mut tracker = ProgressTracker::new(&self.config);
        let mut total_enumerated: u64 = 0;
        let mut total_evaluated: u64 = 0;
        let mut total_enum_secs: f32 = 0.0;
        let mut total_filter_secs: f32 = 0.0;
        let mut total_eval_secs: f32 = 0.0;
        let mut total_ingest_secs: f32 = 0.0;
        let mut total_subset_save_secs: f32 = 0.0;
        let mut total_gpu_count_secs: f32 = 0.0;
        let mut total_policy_skipped: u64 = 0;
        let mut total_drawdown_stopped: u64 = 0;
        let writer_telemetry = Arc::new(WriterTelemetry::default());
        let mut timing_history: Vec<BatchTimingSnapshot> = Vec::new();
        let mut effective_batch_size = self.config.batch_size.max(1);
        let batch_tuner = if self.config.auto_batch {
            Some(BatchTuner::new(effective_batch_size))
        } else {
            None
        };

        let subset_cache_path = if self.config.enable_subset_pruning {
            self.subset_cache_path()
        } else {
            None
        };
        let mut subset_cache = if self.config.enable_subset_pruning {
            if let Some(path) = &subset_cache_path {
                let load_start = Instant::now();
                match SubsetPruningCache::load_from_file(path, SUBSET_CACHE_CAPACITY) {
                    Ok(cache) => {
                        let load_ms = (load_start.elapsed().as_secs_f32() * 1000.0).round() as u64;
                        info!(
                            entries = cache.len(),
                            load_ms = %format_int(load_ms),
                            path = %path.display(),
                            "Subset pruning cache loaded"
                        );
                        Some(cache)
                    }
                    Err(error) => {
                        let load_ms = (load_start.elapsed().as_secs_f32() * 1000.0).round() as u64;
                        warn!(
                            ?error,
                            load_ms = %format_int(load_ms),
                            path = %path.display(),
                            "Failed to load subset pruning cache; starting empty"
                        );
                        Some(SubsetPruningCache::new(SUBSET_CACHE_CAPACITY))
                    }
                }
            } else {
                Some(SubsetPruningCache::new(SUBSET_CACHE_CAPACITY))
            }
        } else {
            None
        };
        let mut subset_cache_saver: Option<SubsetCacheSaver> = None;
        let mut subset_cache_handle: Option<thread::JoinHandle<()>> = None;
        if self.config.enable_subset_pruning {
            if let Some(path) = subset_cache_path.clone() {
                let (saver, handle) = SubsetCacheSaver::new(path)?;
                subset_cache_saver = Some(saver);
                subset_cache_handle = Some(handle);
            }
        }

        if !skip_evaluation {
            // Spawn a dedicated writer thread that owns the CumulativeStore and
            // ingests evaluated batches. This lets the evaluator overlap Parquet
            // / DuckDB I/O for batch N with enumeration and evaluation of batch
            // N+1.
            let (tx, rx) = mpsc::sync_channel::<StoreMsg>(2);

            let writer_handle = {
                let mut store = store;
                let s3_destination = if self.config.s3_upload_each_batch {
                    self.config
                        .s3_output
                        .as_deref()
                        .map(S3Destination::parse)
                        .transpose()?
                } else {
                    None
                };
                let output_dir = self.config.output_dir.clone();
                let catalog_hash = self.config.catalog_hash.clone();
                let mut s3_uploaded_prepared = false;
                let writer_telemetry = Arc::clone(&writer_telemetry);
                let builder = thread::Builder::new()
                    .name("cumulative-writer".to_string())
                    // Writer owns Polars/DuckDB work; give it a generous stack.
                    .stack_size(16 * 1024 * 1024);
                builder
                    .spawn(move || -> Result<()> {
                        for msg in rx {
                            match msg {
                                StoreMsg::Ingest {
                                    queued_at,
                                    combinations,
                                    stats,
                                    resume_offsets,
                                    enumerated_count,
                                } => {
                                    let queue_wait_ms =
                                        (queued_at.elapsed().as_secs_f32() * 1000.0).round() as u64;
                                    let writer_start = Instant::now();
                                    let parquet_path = store.ingest_with_enumerated_offsets(
                                        &combinations,
                                        &stats,
                                        &resume_offsets,
                                        enumerated_count,
                                    )?;
                                    let writer_ingest_ms =
                                        (writer_start.elapsed().as_secs_f32() * 1000.0).round()
                                            as u64;
                                    writer_telemetry
                                        .batches
                                        .fetch_add(1, AtomicOrdering::Relaxed);
                                    writer_telemetry.queued_results.fetch_add(
                                        combinations.len() as u64,
                                        AtomicOrdering::Relaxed,
                                    );
                                    writer_telemetry
                                        .queue_wait_ms
                                        .fetch_add(queue_wait_ms, AtomicOrdering::Relaxed);
                                    writer_telemetry
                                        .persist_ms
                                        .fetch_add(writer_ingest_ms, AtomicOrdering::Relaxed);
                                    info!(
                                        queued_results = %format_int(combinations.len() as u64),
                                        enumerated_count = %format_int(enumerated_count as u64),
                                        writer_queue_wait_ms = %format_int(queue_wait_ms),
                                        writer_ingest_ms = %format_int(writer_ingest_ms),
                                        "Writer batch persisted"
                                    );
                                    if let Some(dest) = &s3_destination {
                                        let start = Instant::now();
                                        let mut uploaded = 0usize;
                                        let mut upload_ms: u64 = 0;

                                        let prepared_path =
                                            output_dir.join("barsmith_prepared.csv");
                                        if !s3_uploaded_prepared && prepared_path.exists() {
                                            upload_ms +=
                                                dest.cp(&prepared_path, "barsmith_prepared.csv")?;
                                            uploaded += 1;
                                            s3_uploaded_prepared = true;
                                        }

                                        if let Some(path) = parquet_path.as_ref() {
                                            let filename = path
                                                .file_name()
                                                .and_then(|v| v.to_str())
                                                .unwrap_or("part.parquet");
                                            upload_ms += dest
                                                .cp(path, &format!("results_parquet/{filename}"))?;
                                            uploaded += 1;
                                        }

                                        let duckdb_path = output_dir.join("cumulative.duckdb");
                                        if duckdb_path.exists() {
                                            // Persist a consistent snapshot before uploading.
                                            store.flush()?;
                                            let tmp_path =
                                                output_dir.join("cumulative.duckdb.s3tmp");
                                            fs::copy(&duckdb_path, &tmp_path).with_context(
                                                || {
                                                    format!(
                                                        "Failed to copy DuckDB store from {} to {}",
                                                        duckdb_path.display(),
                                                        tmp_path.display()
                                                    )
                                                },
                                            )?;
                                            upload_ms += dest.cp(&tmp_path, "cumulative.duckdb")?;
                                            let _ = fs::remove_file(&tmp_path);
                                            uploaded += 1;
                                        }

                                        if let Some(hash) = catalog_hash.as_deref() {
                                            let filename =
                                                format!("subset_pruning_cache_{hash}.bin");
                                            let cache_path = output_dir.join(&filename);
                                            if cache_path.exists() {
                                                upload_ms += dest.cp(&cache_path, &filename)?;
                                                uploaded += 1;
                                            }
                                        }

                                        let total_ms =
                                            (start.elapsed().as_secs_f32() * 1000.0).round() as u64;
                                        writer_telemetry
                                            .s3_uploaded_files
                                            .fetch_add(uploaded as u64, AtomicOrdering::Relaxed);
                                        writer_telemetry
                                            .s3_upload_ms
                                            .fetch_add(upload_ms, AtomicOrdering::Relaxed);
                                        info!(
                                            uploaded = %format_int(uploaded as u64),
                                            s3_upload_ms = %format_int(upload_ms),
                                            total_ms = %format_int(total_ms),
                                            "S3 upload completed"
                                        );
                                    }
                                }
                                StoreMsg::Flush => {
                                    store.flush()?;
                                    if let Some(dest) = &s3_destination {
                                        let duckdb_path = output_dir.join("cumulative.duckdb");
                                        if duckdb_path.exists() {
                                            dest.cp(&duckdb_path, "cumulative.duckdb")?;
                                        }
                                    }
                                    break;
                                }
                            }
                        }
                        Ok(())
                    })
                    .context("failed to spawn cumulative-writer thread")?
            };

            let mut batcher = IndexCombinationBatcher::new(
                &self.feature_pools,
                self.config.max_depth,
                self.config.resume_offset,
            );
            let pool = ThreadPoolBuilder::new()
                .num_threads(self.config.n_workers.max(1))
                .build()
                .context("Failed to build worker pool")?;
            let mut batch_buffer = Vec::with_capacity(effective_batch_size);
            let mut prune_flags: Vec<u8> = Vec::with_capacity(effective_batch_size);
            let mut gpu_under_min: Vec<Option<StatSummary>> =
                Vec::with_capacity(effective_batch_size);

            loop {
                // Global enumeration cursor at the start of this batch,
                // including any non-zero resume offset.
                let batch_start_offset = tracker.processed() as u64;
                let next_batch_size = tracker.next_batch_size(effective_batch_size);
                if next_batch_size == 0 {
                    break;
                }
                let enum_start = Instant::now();
                if !batcher.fill_batch(&mut batch_buffer, next_batch_size) {
                    break;
                }
                let batch = &batch_buffer;
                let enum_secs = enum_start.elapsed().as_secs_f32();

                let enumerated_count = batch.len();
                // Split pruning timings so filter regressions are easier to isolate.
                let filter_start = Instant::now();
                let subset_start = filter_start;
                // Use bytes rather than Vec<bool> here; avoiding bit packing
                // matters in this hot filter loop.
                prune_flags.clear();
                prune_flags.resize(batch.len(), 0);

                // Subset-based pruning only applies for depth >= 3.
                if let Some(cache) = &subset_cache {
                    let snapshot = cache.view();
                    // Parallel subset-based pruning over the current batch, writing into
                    // the shared prune_flags vector (no intermediate flag allocations).
                    pool.install(|| {
                        prune_flags.par_iter_mut().zip(batch.par_iter()).for_each(
                            |(flag, indices)| {
                                let depth = indices.len();
                                if depth < 3 {
                                    return;
                                }
                                // Generate all depth-2 subsets (i,j) and check membership.
                                for a in 0..depth {
                                    for b in (a + 1)..depth {
                                        let i = indices[a];
                                        let j = indices[b];
                                        let key = SubsetPruningCache::encode_pair(i, j);
                                        if snapshot.contains(&key) {
                                            *flag = 1;
                                            return;
                                        }
                                    }
                                }
                            },
                        )
                    });
                }

                let subset_secs = subset_start.elapsed().as_secs_f32();
                let struct_start = Instant::now();

                // Structural pruning: reject combinations that contain more
                // than one lower bound or more than one upper bound on the
                // same base feature (e.g., adx>20 && adx>40).
                let policy_skip_count = AtomicUsize::new(0);
                if !batch.is_empty() {
                    let required_mask = required_feature_mask.as_deref();
                    let track_policy_skips = !self.excluded_feature_meta.is_empty();
                    pool.install(|| {
                        prune_flags.par_iter_mut().zip(batch.par_iter()).for_each(
                            |(flag, indices)| {
                                let respects_run_policy = if track_policy_skips {
                                    let respects = self.combo_respects_run_policy(indices);
                                    if !respects {
                                        policy_skip_count.fetch_add(1, AtomicOrdering::Relaxed);
                                    }
                                    respects
                                } else {
                                    true
                                };
                                if *flag != 0 {
                                    return;
                                }
                                if let Some(mask) = required_mask {
                                    // Optional gating: skip combos that do not include any required feature.
                                    if !indices.iter().any(|&idx| idx < mask.len() && mask[idx]) {
                                        *flag = 1;
                                        return;
                                    }
                                }
                                if !respects_run_policy {
                                    *flag = 1;
                                    return;
                                }
                                if !self.combo_respects_scalar_bounds(indices) {
                                    *flag = 1;
                                }
                            },
                        )
                    });
                }
                let struct_secs = struct_start.elapsed().as_secs_f32();
                let filter_secs = subset_secs + struct_secs;
                let batch_pruned = prune_flags.iter().filter(|&&v| v != 0).count();
                let batch_policy_skipped = policy_skip_count.load(AtomicOrdering::Relaxed);

                total_enumerated += enumerated_count as u64;
                total_policy_skipped += batch_policy_skipped as u64;
                // total_evaluated is updated after we know how many combinations
                // we actually evaluated.

                gpu_under_min.clear();
                let mut gpu_count_secs: f32 = 0.0;
                if let Some(engine) = gpu_count_first.as_mut() {
                    let gpu_start = Instant::now();
                    match engine.count_batch(batch, &prune_flags) {
                        Ok(result) => {
                            gpu_under_min.resize(batch.len(), None);
                            let mut rejected = 0usize;
                            for (position, count) in
                                result.positions.iter().zip(result.counts.iter())
                            {
                                if count.gated_hits < self.config.min_sample_size {
                                    let mut stat = StatSummary::under_min(
                                        batch[*position as usize].len(),
                                        count.gated_hits,
                                    );
                                    stat.mask_hits = count.mask_hits;
                                    gpu_under_min[*position as usize] = Some(stat);
                                    rejected += 1;
                                }
                            }
                            if verbose {
                                info!(
                                    device = "gpu",
                                    adapter = %engine.adapter_name(),
                                    backend = %engine.backend(),
                                    checked = %format_int(result.metrics.device_combos as u64),
                                    under_min = %format_int(rejected as u64),
                                    chunks = %format_int(result.metrics.chunks as u64),
                                    chunk_combos = %format_int(engine.chunk_combos() as u64),
                                    workgroups = %format_int(result.metrics.workgroups as u64),
                                    invocations = %format_int(result.metrics.invocations as u64),
                                    words_per_mask = result.metrics.words_per_mask,
                                    upload_bytes = %format_int(result.metrics.upload_bytes),
                                    output_bytes = %format_int(result.metrics.output_bytes),
                                    buffer_reuse_hits = %format_int(result.metrics.buffer_reuse_hits as u64),
                                    buffer_reallocations = %format_int(result.metrics.buffer_reallocations as u64),
                                    pack_ms = %format_int(result.metrics.pack_ms),
                                    upload_ms = %format_int(result.metrics.upload_ms),
                                    gpu_ms = %format_int(result.metrics.gpu_ms),
                                    readback_ms = %format_int(result.metrics.readback_ms),
                                    total_ms = %format_int((gpu_start.elapsed().as_secs_f32() * 1000.0).round() as u64),
                                    "GPU count-first batch completed"
                                );
                            }
                            gpu_count_secs = gpu_start.elapsed().as_secs_f32();
                        }
                        Err(error) if self.config.eval_device == EvalDevice::Gpu => {
                            return Err(error).context("GPU count-first batch failed");
                        }
                        Err(error) => {
                            warn!(
                                ?error,
                                "GPU count-first batch failed; auto mode will continue on CPU"
                            );
                            gpu_count_first = None;
                        }
                    }
                }

                let eval_profile_mode = self.config.eval_profile;
                let eval_profile_sample_rate = self.config.eval_profile_sample_rate.max(1);
                let eval_start = Instant::now();
                let (evaluated, eval_profile_totals): (
                    Vec<EvaluatedCombination>,
                    Option<stats::EvalProfileTotals>,
                ) = if batch.is_empty() {
                    (Vec::new(), None)
                } else if matches!(eval_profile_mode, EvalProfileMode::Off) {
                    // Share the precomputed bitset catalog across all worker
                    // threads; combinations reference bitsets by index via
                    // this catalog without additional locking.
                    let bitsets = &bitset_catalog;
                    let min_sample_size = self.config.min_sample_size;
                    let max_drawdown_gate = self.config.max_drawdown;
                    let gpu_under_min_ref = &gpu_under_min;
                    let gpu_counted = gpu_under_min_ref.len() == batch.len();
                    let evaluate_one = |idx: usize, indices: &[usize]| {
                        if let Some(stat) =
                            gpu_under_min_ref.get(idx).and_then(|value| value.as_ref())
                        {
                            Ok(EvaluatedCombination {
                                local_idx: idx,
                                stat: stat.clone(),
                                under_min_evidence_safe: true,
                            })
                        } else if gpu_counted {
                            stats::evaluate_combination_indices_search_after_count_first(
                                indices,
                                &eval_ctx,
                                bitsets,
                                min_sample_size,
                                Some(max_drawdown_gate),
                            )
                            .map(|evaluation| EvaluatedCombination {
                                local_idx: idx,
                                stat: evaluation.stat,
                                under_min_evidence_safe: evaluation.under_min_evidence_safe,
                            })
                        } else {
                            stats::evaluate_combination_indices_search(
                                indices,
                                &eval_ctx,
                                bitsets,
                                min_sample_size,
                                Some(max_drawdown_gate),
                            )
                            .map(|evaluation| EvaluatedCombination {
                                local_idx: idx,
                                stat: evaluation.stat,
                                under_min_evidence_safe: evaluation.under_min_evidence_safe,
                            })
                        }
                    };
                    let evaluated = if batch_pruned == 0 {
                        pool.install(|| {
                            batch
                                .par_iter()
                                .enumerate()
                                .map(|(idx, indices)| evaluate_one(idx, indices))
                                .collect::<Result<Vec<_>>>()
                        })?
                    } else {
                        evaluate_pruned_batch(&pool, batch, &prune_flags, evaluate_one)?
                    };
                    (evaluated, None)
                } else {
                    let bitsets = &bitset_catalog;
                    let min_sample_size = self.config.min_sample_size;
                    let gpu_under_min_ref = &gpu_under_min;
                    let gpu_counted = gpu_under_min_ref.len() == batch.len();
                    let evaluate_one = |idx: usize, indices: &[usize]| {
                        if let Some(stat) =
                            gpu_under_min_ref.get(idx).and_then(|value| value.as_ref())
                        {
                            Ok(ProfiledEvaluatedCombination {
                                local_idx: idx,
                                stat: stat.clone(),
                                profile: stats::EvalProfileTotals::default(),
                            })
                        } else if gpu_counted {
                            stats::evaluate_combination_indices_profiled_after_count_first(
                                indices,
                                &eval_ctx,
                                bitsets,
                                min_sample_size,
                                eval_profile_mode,
                                eval_profile_sample_rate,
                            )
                            .map(|(stat, profile)| {
                                ProfiledEvaluatedCombination {
                                    local_idx: idx,
                                    stat,
                                    profile,
                                }
                            })
                        } else {
                            stats::evaluate_combination_indices_profiled(
                                indices,
                                &eval_ctx,
                                bitsets,
                                min_sample_size,
                                eval_profile_mode,
                                eval_profile_sample_rate,
                            )
                            .map(|(stat, profile)| {
                                ProfiledEvaluatedCombination {
                                    local_idx: idx,
                                    stat,
                                    profile,
                                }
                            })
                        }
                    };
                    let profiled = if batch_pruned == 0 {
                        pool.install(|| {
                            batch
                                .par_iter()
                                .enumerate()
                                .map(|(idx, indices)| evaluate_one(idx, indices))
                                .collect::<Result<Vec<_>>>()
                        })?
                    } else {
                        evaluate_pruned_batch(&pool, batch, &prune_flags, evaluate_one)?
                    };

                    let mut evaluated = Vec::with_capacity(profiled.len());
                    let mut totals = stats::EvalProfileTotals::default();
                    for item in profiled {
                        totals.add_assign(item.profile);
                        evaluated.push(EvaluatedCombination {
                            local_idx: item.local_idx,
                            stat: item.stat,
                            under_min_evidence_safe: true,
                        });
                    }

                    (evaluated, Some(totals))
                };
                let eval_secs = eval_start.elapsed().as_secs_f32();

                // Split evaluated combinations into stored candidates and
                // rejected candidates. Rejections still count as evaluated for
                // timing/logging, but only full under-min proofs are safe for
                // subset-pruning evidence.
                let mut store_combinations: Vec<String> = Vec::new();
                let mut store_stats: Vec<stats::StatSummary> = Vec::new();
                let mut store_offsets: Vec<u64> = Vec::new();
                let mut batch_evaluated: u64 = 0;
                let mut batch_drawdown_stopped: u64 = 0;
                let mut subset_save_secs: f32 = 0.0;
                if let Some(cache) = &mut subset_cache {
                    // Insert new under-min depth-2 pairs into the cache so
                    // higher-depth supersets can be pruned cheaply.
                    let min_sample_size = self.config.min_sample_size;
                    for item in &evaluated {
                        let indices = &batch[item.local_idx];
                        if item.under_min_evidence_safe
                            && indices.len() == 2
                            && item.stat.total_bars < min_sample_size
                        {
                            let i = indices[0];
                            let j = indices[1];
                            cache.insert_pair(i, j);
                        }
                    }

                    // Save the dead-pair cache after each batch so interrupted
                    // runs can resume with the latest pruning knowledge.
                    if cache.len() > 0 {
                        let save_start = Instant::now();
                        if let Some(saver) = subset_cache_saver.as_ref() {
                            let snapshot = cache.keys_snapshot();
                            saver.enqueue_blocking(snapshot);
                        } else if let Some(path) = &subset_cache_path {
                            // Without a saver thread, persist inline.
                            if let Err(error) = cache.save_to_file(path) {
                                warn!(
                                    ?error,
                                    path = %path.display(),
                                    "Failed to persist subset pruning cache after batch"
                                );
                            }
                        }
                        subset_save_secs = save_start.elapsed().as_secs_f32();
                    }
                }

                let dd_store = self.config.max_drawdown;
                for item in evaluated {
                    batch_evaluated += 1;
                    if !item.under_min_evidence_safe {
                        batch_drawdown_stopped += 1;
                    }
                    let indices = &batch[item.local_idx];
                    if item.stat.total_bars >= self.config.min_sample_size
                        && item.stat.max_drawdown <= dd_store
                    {
                        let label = self.combination_label_from_indices(indices);
                        store_combinations.push(label);
                        store_stats.push(item.stat);
                        store_offsets.push(batch_start_offset + item.local_idx as u64);
                    }
                }

                total_evaluated += batch_evaluated;
                total_drawdown_stopped += batch_drawdown_stopped;

                let ingest_start = Instant::now();
                tx.send(StoreMsg::Ingest {
                    queued_at: Instant::now(),
                    combinations: store_combinations,
                    stats: store_stats,
                    resume_offsets: store_offsets,
                    enumerated_count,
                })
                .map_err(|_| anyhow::anyhow!("writer thread dropped before ingest completed"))?;
                let continue_running = tracker.record_batch(enumerated_count);
                let ingest_secs = ingest_start.elapsed().as_secs_f32();

                total_enum_secs += enum_secs;
                total_filter_secs += filter_secs;
                total_eval_secs += eval_secs;
                total_ingest_secs += ingest_secs;
                total_subset_save_secs += subset_save_secs;
                total_gpu_count_secs += gpu_count_secs;

                if total_to_process.is_some() {
                    timing_history.push(BatchTimingSnapshot {
                        enumeration_ms: (enum_secs * 1000.0).round() as u64,
                        filter_ms: (filter_secs * 1000.0).round() as u64,
                        eval_ms: (eval_secs * 1000.0).round() as u64,
                        ingest_ms: (ingest_secs * 1000.0).round() as u64,
                        prune_subset_ms: (subset_secs * 1000.0).round() as u64,
                        prune_struct_ms: (struct_secs * 1000.0).round() as u64,
                    });
                    if timing_history.len() > 32 {
                        let excess = timing_history.len() - 32;
                        timing_history.drain(0..excess);
                    }

                    if let Some(tuner) = &batch_tuner {
                        if batches_processed > 0 && batches_processed % 10 == 0 {
                            let recommended =
                                tuner.recommend(effective_batch_size, &timing_history);
                            if recommended != effective_batch_size {
                                if verbose {
                                    info!(
                                        old_batch_size = %format_int(effective_batch_size as u64),
                                        new_batch_size = %format_int(recommended as u64),
                                        "Auto-batch adjusted effective batch size based on recent timings"
                                    );
                                }
                                effective_batch_size = recommended.max(1);
                            }
                        }
                    }
                }

                batches_processed += 1;

                if verbose {
                    let elapsed_secs = start_time.elapsed().as_secs_f32();
                    let elapsed_human = format_duration(elapsed_secs);
                    let enumerated = tracker.processed_since_start() as u64;
                    let resume_offset = tracker.processed() as u64;
                    let current_depth = batch.first().map(|c| c.len()).unwrap_or(0);
                    let total_secs = enum_secs
                        + filter_secs
                        + gpu_count_secs
                        + eval_secs
                        + ingest_secs
                        + subset_save_secs;
                    let (
                        eval_profile_build_ms,
                        eval_profile_scan_ms,
                        eval_profile_on_hit_ms,
                        eval_profile_finalize_ms,
                    ) = eval_profile_totals.unwrap_or_default().ms();
                    let eval_profile_combos =
                        eval_profile_totals.map(|p| p.combos_profiled).unwrap_or(0);
                    let eval_profile_mask_hits =
                        eval_profile_totals.map(|p| p.mask_hits).unwrap_or(0);
                    let eval_profile_trades = eval_profile_totals.map(|p| p.trades).unwrap_or(0);
                    let eval_profile_enabled = eval_profile_totals.is_some();

                    let (remaining_opt, eta_secs) =
                        total_to_process.map_or((None, None), |total| {
                            if enumerated > 0 && total > enumerated {
                                let remaining = total.saturating_sub(enumerated);
                                let ratio = total as f32 / enumerated as f32;
                                let eta = elapsed_secs * (ratio - 1.0);
                                (Some(remaining), Some(eta))
                            } else {
                                (None, None)
                            }
                        });

                    match (remaining_opt, eta_secs) {
                        (Some(remaining), Some(eta)) => {
                            let eta_human = format_duration(eta);
                            if eval_profile_enabled {
                                info!(
                                    resume_offset = %format_int(resume_offset),
                                    enumerated = %format_int(enumerated),
                                    eta = %eta_human,
                                    elapsed = %elapsed_human,
                                    eval_ms = %format_int((eval_secs * 1000.0).round() as u64),
                                    gpu_count_ms = %format_int((gpu_count_secs * 1000.0).round() as u64),
                                    eval_profile = ?eval_profile_mode,
                                    eval_profile_sample_rate = %format_int(eval_profile_sample_rate as u64),
                                    eval_profiled_combos = %format_int(eval_profile_combos),
                                    eval_profile_mask_hits = %format_int(eval_profile_mask_hits),
                                    eval_profile_trades = %format_int(eval_profile_trades),
                                    eval_build_ms = %format_int(eval_profile_build_ms),
                                    eval_scan_ms = %format_int(eval_profile_scan_ms),
                                    eval_on_hit_ms = %format_int(eval_profile_on_hit_ms),
                                    eval_finalize_ms = %format_int(eval_profile_finalize_ms),
                                    enumeration_ms = %format_int((enum_secs * 1000.0).round() as u64),
                                    prune = %format_int(batch_pruned as u64),
                                    policy_skip = %format_int(batch_policy_skipped as u64),
                                    drawdown_stop = %format_int(batch_drawdown_stopped),
                                    prune_ms = %format_int((filter_secs * 1000.0).round() as u64),
                                    prune_subset_ms = %format_int((subset_secs * 1000.0).round() as u64),
                                    prune_struct_ms = %format_int((struct_secs * 1000.0).round() as u64),
                                    subset_save_ms = %format_int((subset_save_secs * 1000.0).round() as u64),
                                    ingest_ms = %format_int((ingest_secs * 1000.0).round() as u64),
                                    total_ms = %format_int((total_secs * 1000.0).round() as u64),
                                    remaining = %format_int(remaining as u128),
                                    last_batch = %format_int(batch.len() as u64),
                                    batches_processed = %format_int(batches_processed as u64),
                                    current_depth = %format_int(current_depth as u64),
                                    "Processed batch"
                                );
                            } else {
                                info!(
                                    resume_offset = %format_int(resume_offset),
                                    enumerated = %format_int(enumerated),
                                    eta = %eta_human,
                                    elapsed = %elapsed_human,
                                    eval_ms = %format_int((eval_secs * 1000.0).round() as u64),
                                    gpu_count_ms = %format_int((gpu_count_secs * 1000.0).round() as u64),
                                    enumeration_ms = %format_int((enum_secs * 1000.0).round() as u64),
                                    prune = %format_int(batch_pruned as u64),
                                    policy_skip = %format_int(batch_policy_skipped as u64),
                                    drawdown_stop = %format_int(batch_drawdown_stopped),
                                    prune_ms = %format_int((filter_secs * 1000.0).round() as u64),
                                    prune_subset_ms = %format_int((subset_secs * 1000.0).round() as u64),
                                    prune_struct_ms = %format_int((struct_secs * 1000.0).round() as u64),
                                    subset_save_ms = %format_int((subset_save_secs * 1000.0).round() as u64),
                                    ingest_ms = %format_int((ingest_secs * 1000.0).round() as u64),
                                    total_ms = %format_int((total_secs * 1000.0).round() as u64),
                                    remaining = %format_int(remaining as u128),
                                    last_batch = %format_int(batch.len() as u64),
                                    batches_processed = %format_int(batches_processed as u64),
                                    current_depth = %format_int(current_depth as u64),
                                    "Processed batch"
                                );
                            }
                        }
                        (Some(remaining), None) => {
                            if eval_profile_enabled {
                                info!(
                                    resume_offset = %format_int(resume_offset),
                                    enumerated = %format_int(enumerated),
                                    elapsed = %elapsed_human,
                                    eval_ms = %format_int((eval_secs * 1000.0).round() as u64),
                                    gpu_count_ms = %format_int((gpu_count_secs * 1000.0).round() as u64),
                                    eval_profile = ?eval_profile_mode,
                                    eval_profile_sample_rate = %format_int(eval_profile_sample_rate as u64),
                                    eval_profiled_combos = %format_int(eval_profile_combos),
                                    eval_profile_mask_hits = %format_int(eval_profile_mask_hits),
                                    eval_profile_trades = %format_int(eval_profile_trades),
                                    eval_build_ms = %format_int(eval_profile_build_ms),
                                    eval_scan_ms = %format_int(eval_profile_scan_ms),
                                    eval_on_hit_ms = %format_int(eval_profile_on_hit_ms),
                                    eval_finalize_ms = %format_int(eval_profile_finalize_ms),
                                    enumeration_ms = %format_int((enum_secs * 1000.0).round() as u64),
                                    prune = %format_int(batch_pruned as u64),
                                    policy_skip = %format_int(batch_policy_skipped as u64),
                                    drawdown_stop = %format_int(batch_drawdown_stopped),
                                    prune_ms = %format_int((filter_secs * 1000.0).round() as u64),
                                    prune_subset_ms = %format_int((subset_secs * 1000.0).round() as u64),
                                    prune_struct_ms = %format_int((struct_secs * 1000.0).round() as u64),
                                    subset_save_ms = %format_int((subset_save_secs * 1000.0).round() as u64),
                                    ingest_ms = %format_int((ingest_secs * 1000.0).round() as u64),
                                    total_ms = %format_int((total_secs * 1000.0).round() as u64),
                                    remaining = %format_int(remaining as u128),
                                    last_batch = %format_int(batch.len() as u64),
                                    batches_processed = %format_int(batches_processed as u64),
                                    current_depth = %format_int(current_depth as u64),
                                    "Processed batch"
                                );
                            } else {
                                info!(
                                    resume_offset = %format_int(resume_offset),
                                    enumerated = %format_int(enumerated),
                                    elapsed = %elapsed_human,
                                    eval_ms = %format_int((eval_secs * 1000.0).round() as u64),
                                    gpu_count_ms = %format_int((gpu_count_secs * 1000.0).round() as u64),
                                    enumeration_ms = %format_int((enum_secs * 1000.0).round() as u64),
                                    prune = %format_int(batch_pruned as u64),
                                    policy_skip = %format_int(batch_policy_skipped as u64),
                                    drawdown_stop = %format_int(batch_drawdown_stopped),
                                    prune_ms = %format_int((filter_secs * 1000.0).round() as u64),
                                    prune_subset_ms = %format_int((subset_secs * 1000.0).round() as u64),
                                    prune_struct_ms = %format_int((struct_secs * 1000.0).round() as u64),
                                    subset_save_ms = %format_int((subset_save_secs * 1000.0).round() as u64),
                                    ingest_ms = %format_int((ingest_secs * 1000.0).round() as u64),
                                    total_ms = %format_int((total_secs * 1000.0).round() as u64),
                                    remaining = %format_int(remaining as u128),
                                    last_batch = %format_int(batch.len() as u64),
                                    batches_processed = %format_int(batches_processed as u64),
                                    current_depth = %format_int(current_depth as u64),
                                    "Processed batch"
                                );
                            }
                        }
                        (None, _) => {
                            if eval_profile_enabled {
                                info!(
                                    resume_offset = %format_int(resume_offset),
                                    enumerated = %format_int(enumerated),
                                    elapsed = %elapsed_human,
                                    eval_ms = %format_int((eval_secs * 1000.0).round() as u64),
                                    gpu_count_ms = %format_int((gpu_count_secs * 1000.0).round() as u64),
                                    eval_profile = ?eval_profile_mode,
                                    eval_profile_sample_rate = %format_int(eval_profile_sample_rate as u64),
                                    eval_profiled_combos = %format_int(eval_profile_combos),
                                    eval_profile_mask_hits = %format_int(eval_profile_mask_hits),
                                    eval_profile_trades = %format_int(eval_profile_trades),
                                    eval_build_ms = %format_int(eval_profile_build_ms),
                                    eval_scan_ms = %format_int(eval_profile_scan_ms),
                                    eval_on_hit_ms = %format_int(eval_profile_on_hit_ms),
                                    eval_finalize_ms = %format_int(eval_profile_finalize_ms),
                                    enumeration_ms = %format_int((enum_secs * 1000.0).round() as u64),
                                    prune = %format_int(batch_pruned as u64),
                                    policy_skip = %format_int(batch_policy_skipped as u64),
                                    drawdown_stop = %format_int(batch_drawdown_stopped),
                                    prune_ms = %format_int((filter_secs * 1000.0).round() as u64),
                                    prune_subset_ms = %format_int((subset_secs * 1000.0).round() as u64),
                                    prune_struct_ms = %format_int((struct_secs * 1000.0).round() as u64),
                                    subset_save_ms = %format_int((subset_save_secs * 1000.0).round() as u64),
                                    ingest_ms = %format_int((ingest_secs * 1000.0).round() as u64),
                                    total_ms = %format_int((total_secs * 1000.0).round() as u64),
                                    last_batch = %format_int(batch.len() as u64),
                                    batches_processed = %format_int(batches_processed as u64),
                                    current_depth = %format_int(current_depth as u64),
                                    "Processed batch"
                                );
                            } else {
                                info!(
                                    resume_offset = %format_int(resume_offset),
                                    enumerated = %format_int(enumerated),
                                    elapsed = %elapsed_human,
                                    eval_ms = %format_int((eval_secs * 1000.0).round() as u64),
                                    gpu_count_ms = %format_int((gpu_count_secs * 1000.0).round() as u64),
                                    enumeration_ms = %format_int((enum_secs * 1000.0).round() as u64),
                                    prune = %format_int(batch_pruned as u64),
                                    policy_skip = %format_int(batch_policy_skipped as u64),
                                    drawdown_stop = %format_int(batch_drawdown_stopped),
                                    prune_ms = %format_int((filter_secs * 1000.0).round() as u64),
                                    prune_subset_ms = %format_int((subset_secs * 1000.0).round() as u64),
                                    prune_struct_ms = %format_int((struct_secs * 1000.0).round() as u64),
                                    subset_save_ms = %format_int((subset_save_secs * 1000.0).round() as u64),
                                    ingest_ms = %format_int((ingest_secs * 1000.0).round() as u64),
                                    total_ms = %format_int((total_secs * 1000.0).round() as u64),
                                    last_batch = %format_int(batch.len() as u64),
                                    batches_processed = %format_int(batches_processed as u64),
                                    current_depth = %format_int(current_depth as u64),
                                    "Processed batch"
                                );
                            }
                        }
                    }
                }
                if !continue_running {
                    warn!("Reached configured limit; stopping early");
                    break;
                }
            }

            // Signal the writer to flush and wait for it to finish so that
            // all results are durable before we compute the final report.
            if tx.send(StoreMsg::Flush).is_ok() {
                drop(tx);
            }
            let writer_result = writer_handle
                .join()
                .map_err(|_| anyhow::anyhow!("writer thread panicked"))?;
            writer_result?;
        }

        if !skip_evaluation {
            let writer_batches = writer_telemetry.batches.load(AtomicOrdering::Relaxed);
            let writer_queued_results = writer_telemetry
                .queued_results
                .load(AtomicOrdering::Relaxed);
            let writer_queue_wait_ms = writer_telemetry.queue_wait_ms.load(AtomicOrdering::Relaxed);
            let writer_persist_ms = writer_telemetry.persist_ms.load(AtomicOrdering::Relaxed);
            let writer_s3_uploaded_files = writer_telemetry
                .s3_uploaded_files
                .load(AtomicOrdering::Relaxed);
            let writer_s3_upload_ms = writer_telemetry.s3_upload_ms.load(AtomicOrdering::Relaxed);
            let summary_elapsed_secs = start_time.elapsed().as_secs_f32();
            let enumerated_rate_per_sec = rate_per_sec(total_enumerated, summary_elapsed_secs);
            let evaluated_rate_per_sec = rate_per_sec(total_evaluated, summary_elapsed_secs);
            let stored_rate_per_sec = rate_per_sec(writer_queued_results, summary_elapsed_secs);
            let enumerated_per_sec = format_rate_per_sec(enumerated_rate_per_sec);
            let evaluated_per_sec = format_rate_per_sec(evaluated_rate_per_sec);
            let stored_per_sec = format_rate_per_sec(stored_rate_per_sec);
            let end_resource_snapshot = ResourceSnapshot::sample();
            let process_cpu_seconds =
                process_cpu_delta_seconds(start_resource_snapshot, end_resource_snapshot);
            let process_cpu_utilization_pct =
                process_cpu_utilization(process_cpu_seconds, summary_elapsed_secs);
            let peak_rss_bytes = end_resource_snapshot.and_then(|snapshot| snapshot.peak_rss_bytes);
            let gpu_count_wall_share_pct =
                wall_time_share(total_gpu_count_secs, summary_elapsed_secs);
            let process_cpu_time = format_optional_seconds(process_cpu_seconds);
            let process_cpu_utilization = format_optional_percent(process_cpu_utilization_pct);
            let peak_rss = format_optional_bytes(peak_rss_bytes);
            let gpu_count_wall_share = format_optional_percent(gpu_count_wall_share_pct);
            if verbose {
                let mut buffer = String::new();
                let _ = writeln!(buffer, "Evaluation summary (this run):");
                let _ = writeln!(
                    buffer,
                    "   Enumerated: {}",
                    format_int(total_enumerated as u128)
                );
                let _ = writeln!(
                    buffer,
                    "   Evaluated:  {}",
                    format_int(total_evaluated as u128)
                );
                if total_policy_skipped > 0 {
                    let _ = writeln!(
                        buffer,
                        "   Policy-skip candidates: {}",
                        format_int(total_policy_skipped as u128)
                    );
                }
                if total_drawdown_stopped > 0 {
                    let _ = writeln!(
                        buffer,
                        "   Drawdown-stopped candidates: {}",
                        format_int(total_drawdown_stopped as u128)
                    );
                }
                let _ = writeln!(
                    buffer,
                    "   Phase timing (approx): enum={}, filter={}, gpu_count={}, eval={}, ingest={}, subset_save={}",
                    format_duration(total_enum_secs),
                    format_duration(total_filter_secs),
                    format_duration(total_gpu_count_secs),
                    format_duration(total_eval_secs),
                    format_duration(total_ingest_secs),
                    format_duration(total_subset_save_secs),
                );
                let _ = writeln!(
                    buffer,
                    "   Throughput: enumerated={}, evaluated={}, stored={}",
                    enumerated_per_sec, evaluated_per_sec, stored_per_sec,
                );
                if writer_batches > 0 {
                    let _ = writeln!(
                        buffer,
                        "   Writer timing: batches={}, queued_results={}, writer_queue_wait_ms={}, writer_persist_ms={}, writer_s3_upload_ms={} (files={})",
                        format_int(writer_batches as u128),
                        format_int(writer_queued_results as u128),
                        format_int(writer_queue_wait_ms as u128),
                        format_int(writer_persist_ms as u128),
                        format_int(writer_s3_upload_ms as u128),
                        format_int(writer_s3_uploaded_files as u128),
                    );
                }
                let _ = writeln!(
                    buffer,
                    "   Resource telemetry: process_cpu_time={}, process_cpu_utilization={}, peak_rss={}, gpu_count_wall_share={}",
                    process_cpu_time, process_cpu_utilization, peak_rss, gpu_count_wall_share,
                );
                info!("{}", buffer);
            } else {
                info!(
                    enumerated = %format_int(total_enumerated as u128),
                    total_evaluated = %format_int(total_evaluated as u128),
                    policy_skip = %format_int(total_policy_skipped as u128),
                    drawdown_stop = %format_int(total_drawdown_stopped as u128),
                    enum_secs = %format_duration(total_enum_secs),
                    filter_secs = %format_duration(total_filter_secs),
                    gpu_count_secs = %format_duration(total_gpu_count_secs),
                    eval_secs = %format_duration(total_eval_secs),
                    ingest_secs = %format_duration(total_ingest_secs),
                    enumerated_per_sec = %enumerated_per_sec,
                    evaluated_per_sec = %evaluated_per_sec,
                    stored_per_sec = %stored_per_sec,
                    writer_batches = %format_int(writer_batches as u128),
                    writer_queued_results = %format_int(writer_queued_results as u128),
                    writer_queue_wait_ms = %format_int(writer_queue_wait_ms as u128),
                    writer_persist_ms = %format_int(writer_persist_ms as u128),
                    writer_s3_upload_ms = %format_int(writer_s3_upload_ms as u128),
                    writer_s3_uploaded_files = %format_int(writer_s3_uploaded_files as u128),
                    process_cpu_time = %process_cpu_time,
                    process_cpu_utilization = %process_cpu_utilization,
                    peak_rss = %peak_rss,
                    gpu_count_wall_share = %gpu_count_wall_share,
                    "Evaluation summary"
                );
            }
            let run_summary = PipelineRunSummary {
                schema_version: 1,
                totals: PipelineRunSummaryTotals {
                    enumerated: total_enumerated,
                    evaluated: total_evaluated,
                    stored: writer_queued_results,
                    policy_skipped: total_policy_skipped,
                    drawdown_stopped: total_drawdown_stopped,
                },
                phase_timing_seconds: PipelineRunSummaryPhaseTiming {
                    wall_clock: summary_elapsed_secs as f64,
                    enumeration: total_enum_secs as f64,
                    filter: total_filter_secs as f64,
                    gpu_count: total_gpu_count_secs as f64,
                    evaluation: total_eval_secs as f64,
                    writer_send: total_ingest_secs as f64,
                    subset_save: total_subset_save_secs as f64,
                },
                throughput_per_second: PipelineRunSummaryThroughput {
                    enumerated: enumerated_rate_per_sec,
                    evaluated: evaluated_rate_per_sec,
                    stored: stored_rate_per_sec,
                },
                writer: PipelineRunSummaryWriter {
                    batches: writer_batches,
                    queued_results: writer_queued_results,
                    queue_wait_ms: writer_queue_wait_ms,
                    persist_ms: writer_persist_ms,
                    s3_uploaded_files: writer_s3_uploaded_files,
                    s3_upload_ms: writer_s3_upload_ms,
                },
                resources: PipelineRunSummaryResources {
                    process_cpu_seconds,
                    process_cpu_utilization_pct,
                    peak_rss_bytes,
                    gpu_count_wall_share_pct,
                },
            };
            let run_summary_path = self.config.output_dir.join(RUN_SUMMARY_FILE);
            crate::artifact_io::write_json_pretty(&run_summary_path, &run_summary)
                .with_context(|| format!("failed to write {}", run_summary_path.display()))?;
            info!(
                path = %run_summary_path.display(),
                "Run summary artifact written"
            );
        }

        let total_elapsed = start_time.elapsed().as_secs_f32();
        let total_elapsed_human = format_duration(total_elapsed);

        if self.config.enable_subset_pruning {
            // Force a final snapshot and wait for the background saver to
            // flush it so that the latest state is durable before exit.
            if let Some(cache) = subset_cache.as_ref() {
                if let Some(saver) = subset_cache_saver.take() {
                    let snapshot = cache.keys_snapshot();
                    saver.enqueue_blocking(snapshot);
                    // Dropping `saver` here closes the channel, allowing the
                    // saver thread to observe EOF and exit cleanly.
                }
            } else {
                // No cache snapshot to persist, but still drop the saver so
                // that the background thread can exit.
                let _ = subset_cache_saver.take();
            }
            if let Some(handle) = subset_cache_handle.take() {
                let _ = handle.join();
            }
        }

        info!(
            elapsed = %total_elapsed_human,
            total_batches = %format_int(batches_processed as u64),
            total_combos = %format_int(tracker.processed_since_start() as u128),
            resume_offset = %format_int(tracker.start_offset() as u64),
            "Permutation run complete"
        );

        if self.config.report_metrics.should_report() {
            let report_top = self.config.report_top.max(1);
            let dd_report = self
                .config
                .max_drawdown_report
                .unwrap_or(self.config.max_drawdown);
            let min_calmar = self.config.min_calmar_report;
            match CumulativeStore::new(&self.config).and_then(|(store, _)| {
                store.top_results(
                    report_top,
                    report_min_sample_size(&self.config),
                    dd_report,
                    min_calmar,
                )
            }) {
                Ok(rows) => {
                    if prior_results_retained {
                        info!(
                            "Final top results include combinations from previous runs (cumulative surface)"
                        );
                    } else if had_existing_results {
                        info!(
                            "Previous Parquet batches were cleared for this run; top results reflect only this run"
                        );
                    } else {
                        info!("Top results reflect only this run");
                    }
                    if self.config.report_metrics.is_full() {
                        let rows = match self.recompute_full_stats_for_rows(
                            &rows,
                            &data,
                            &bitset_catalog,
                        ) {
                            Ok(updated) => updated,
                            Err(error) => {
                                warn!(
                                    ?error,
                                    "Failed to recompute full statistics for final top results; falling back to stored metrics"
                                );
                                rows
                            }
                        };
                        log_top_results(
                            &rows,
                            eval_ctx.row_count(),
                            self.config.position_sizing,
                            self.config.dollars_per_r,
                            self.config.cost_per_trade_r,
                            self.config.cost_per_trade_dollar,
                        );
                    } else if self.config.report_metrics.is_formulas_only() {
                        log_top_formulas(&rows);
                    }
                }
                Err(error) => warn!(?error, "Failed to summarize cumulative results"),
            }
        }

        Ok(())
    }
}

impl PermutationPipeline {
    /// When running in core-stats mode, recompute full statistics for a small
    /// set of top-ranked combinations prior to reporting so that the printed
    /// table includes the complete metric set. This never mutates stored
    /// results; it is a read-only, in-process refinement for display.
    fn recompute_full_stats_for_rows(
        &self,
        rows: &[ResultRow],
        data: &Arc<ColumnarData>,
        bitsets: &stats::BitsetCatalog,
    ) -> Result<Vec<ResultRow>> {
        if rows.is_empty() {
            return Ok(Vec::new());
        }

        let feature_capacity = self.feature_pools.descriptors().len();
        let mask_cache_capacity = (feature_capacity.saturating_mul(4)).max(8_192);
        let mask_cache = Arc::new(MaskCache::with_max_entries(mask_cache_capacity));
        let mut full_config = self.config.clone();
        full_config.stats_detail = StatsDetail::Full;
        let eval_ctx = EvaluationContext::new(
            Arc::clone(data),
            mask_cache,
            &full_config,
            Arc::clone(&self.comparison_specs),
        )?;

        let descriptors = self.feature_pools.descriptors();
        let mut name_to_index: HashMap<&str, usize> = HashMap::new();
        for (idx, desc) in descriptors.iter().enumerate() {
            name_to_index.insert(desc.name.as_str(), idx);
        }

        let mut updated_rows = Vec::with_capacity(rows.len());
        for row in rows {
            let mut indices: Vec<usize> = Vec::new();
            for name in row.combination.split(" && ") {
                if let Some(&idx) = name_to_index.get(name) {
                    indices.push(idx);
                } else {
                    indices.clear();
                    break;
                }
            }

            if indices.is_empty() {
                // If we cannot map the combination back to indices, fall back
                // to the stored row without modification.
                updated_rows.push(row.clone());
                continue;
            }

            match stats::evaluate_combination_indices(
                &indices,
                &eval_ctx,
                bitsets,
                self.config.min_sample_size,
            ) {
                Ok(stat) => {
                    let mut r = row.clone();
                    r.depth = stat.depth as u32;
                    r.mask_hits = stat.mask_hits as u64;
                    r.total_bars = stat.total_bars as u64;
                    r.profitable_bars = stat.profitable_bars as u64;
                    r.label_hit_rate = stat.label_hit_rate;
                    r.label_hits = stat.label_hits as u64;
                    r.label_misses = stat.label_misses as u64;
                    r.win_rate = stat.win_rate;
                    r.expectancy = stat.expectancy;
                    r.total_return = stat.total_return;
                    r.max_drawdown = stat.max_drawdown;
                    r.profit_factor = stat.profit_factor;
                    r.calmar_ratio = stat.calmar_ratio;
                    r.win_loss_ratio = stat.win_loss_ratio;
                    r.ulcer_index = stat.ulcer_index;
                    r.pain_ratio = stat.pain_ratio;
                    r.max_consecutive_wins = stat.max_consecutive_wins as u64;
                    r.max_consecutive_losses = stat.max_consecutive_losses as u64;
                    r.avg_winning_rr = stat.avg_winning_rr;
                    r.avg_win_streak = stat.avg_win_streak;
                    r.avg_loss_streak = stat.avg_loss_streak;
                    r.median_rr = stat.median_rr;
                    r.avg_losing_rr = stat.avg_losing_rr;
                    r.p05_rr = stat.p05_rr;
                    r.p95_rr = stat.p95_rr;
                    r.largest_win = stat.largest_win;
                    r.largest_loss = stat.largest_loss;
                    r.final_capital = stat.final_capital;
                    r.total_return_pct = stat.total_return_pct;
                    r.cagr_pct = stat.cagr_pct;
                    r.max_drawdown_pct_equity = stat.max_drawdown_pct_equity;
                    r.calmar_equity = stat.calmar_equity;
                    r.sharpe_equity = stat.sharpe_equity;
                    r.sortino_equity = stat.sortino_equity;
                    updated_rows.push(r);
                }
                Err(_) => {
                    // On any evaluation error, fall back to stored metrics for this row.
                    updated_rows.push(row.clone());
                }
            }
        }

        Ok(updated_rows)
    }
}

struct FeatureStatsSummary {
    boolean: usize,
    scalar_comparisons: usize,
    pair_comparisons: usize,
    total: usize,
}

fn summarize_features(features: &[FeatureDescriptor]) -> FeatureStatsSummary {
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

fn format_int<T: Into<u128>>(value: T) -> String {
    let s = value.into().to_string();
    let len = s.len();
    if len <= 3 {
        return s;
    }
    let mut out = String::with_capacity(len + len / 3);
    let mut count = 0usize;
    for ch in s.chars().rev() {
        if count == 3 {
            out.push(',');
            count = 0;
        }
        out.push(ch);
        count += 1;
    }
    out.chars().rev().collect()
}

fn format_duration(seconds: f32) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "unknown".to_string();
    }
    let total = seconds.round() as u64;
    let days = total / 86_400;
    let hours = (total % 86_400) / 3_600;
    let minutes = (total % 3_600) / 60;
    let secs = total % 60;

    if days > 0 {
        format!("{d}d {h:02}h {m:02}m", d = days, h = hours, m = minutes)
    } else if hours > 0 {
        format!("{h}h {m:02}m", h = hours, m = minutes)
    } else if minutes > 0 {
        format!("{m}m {s:02}s", m = minutes, s = secs)
    } else {
        format!("{s}s", s = secs)
    }
}

fn rate_per_sec(count: u64, elapsed_secs: f32) -> Option<f64> {
    if !elapsed_secs.is_finite() || elapsed_secs <= 0.0 {
        return None;
    }
    let rate = count as f64 / elapsed_secs as f64;
    if !rate.is_finite() || rate < 0.0 {
        None
    } else {
        Some(rate)
    }
}

fn format_rate_per_sec(rate: Option<f64>) -> String {
    let Some(rate) = rate else {
        return "unknown/s".to_string();
    };
    if rate >= 100.0 {
        format!("{}/s", format_int(rate.round() as u128))
    } else if rate >= 10.0 {
        format!("{rate:.1}/s")
    } else {
        format!("{rate:.2}/s")
    }
}

fn process_cpu_delta_seconds(
    start: Option<ResourceSnapshot>,
    end: Option<ResourceSnapshot>,
) -> Option<f64> {
    let start = start?;
    let end = end?;
    let delta = end.process_cpu_seconds - start.process_cpu_seconds;
    if delta.is_finite() && delta >= 0.0 {
        Some(delta)
    } else {
        None
    }
}

fn process_cpu_utilization(process_cpu_seconds: Option<f64>, elapsed_secs: f32) -> Option<f64> {
    let elapsed_secs = elapsed_secs as f64;
    let process_cpu_seconds = process_cpu_seconds?;
    if !elapsed_secs.is_finite() || elapsed_secs <= 0.0 {
        return None;
    }
    let utilization = process_cpu_seconds / elapsed_secs * 100.0;
    if utilization.is_finite() && utilization >= 0.0 {
        Some(utilization)
    } else {
        None
    }
}

fn wall_time_share(stage_secs: f32, elapsed_secs: f32) -> Option<f64> {
    if !stage_secs.is_finite() || stage_secs < 0.0 {
        return None;
    }
    let elapsed_secs = elapsed_secs as f64;
    if !elapsed_secs.is_finite() || elapsed_secs <= 0.0 {
        return None;
    }
    let share = stage_secs as f64 / elapsed_secs * 100.0;
    if share.is_finite() && share >= 0.0 {
        Some(share)
    } else {
        None
    }
}

fn format_optional_seconds(seconds: Option<f64>) -> String {
    let Some(seconds) = seconds else {
        return "unavailable".to_string();
    };
    if !seconds.is_finite() || seconds < 0.0 {
        return "unavailable".to_string();
    }
    if seconds >= 100.0 {
        format!("{}s", seconds.round() as u64)
    } else {
        format!("{seconds:.3}s")
    }
}

fn format_optional_percent(percent: Option<f64>) -> String {
    let Some(percent) = percent else {
        return "unavailable".to_string();
    };
    if !percent.is_finite() || percent < 0.0 {
        return "unavailable".to_string();
    }
    if percent >= 100.0 {
        format!("{percent:.1}%")
    } else {
        format!("{percent:.2}%")
    }
}

fn format_optional_bytes(bytes: Option<u64>) -> String {
    let Some(bytes) = bytes else {
        return "unavailable".to_string();
    };
    const KIB: f64 = 1024.0;
    const MIB: f64 = KIB * 1024.0;
    const GIB: f64 = MIB * 1024.0;
    let bytes = bytes as f64;
    if bytes >= GIB {
        format!("{:.2} GiB", bytes / GIB)
    } else if bytes >= MIB {
        format!("{:.1} MiB", bytes / MIB)
    } else if bytes >= KIB {
        format!("{:.1} KiB", bytes / KIB)
    } else {
        format!("{} B", bytes as u64)
    }
}

#[cfg(unix)]
fn timeval_seconds(value: libc::timeval) -> f64 {
    value.tv_sec as f64 + value.tv_usec as f64 / 1_000_000.0
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn peak_rss_bytes(raw_max_rss: libc::c_long) -> Option<u64> {
    u64::try_from(raw_max_rss).ok()?.checked_mul(1024)
}

#[cfg(target_os = "macos")]
fn peak_rss_bytes(raw_max_rss: libc::c_long) -> Option<u64> {
    u64::try_from(raw_max_rss).ok()
}

#[cfg(all(
    unix,
    not(any(target_os = "linux", target_os = "android", target_os = "macos"))
))]
fn peak_rss_bytes(_raw_max_rss: libc::c_long) -> Option<u64> {
    None
}

fn log_target_stats(target_name: &str, ctx: &EvaluationContext) {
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

fn report_min_sample_size(config: &Config) -> usize {
    config.min_sample_size_report.max(1)
}

struct ComparisonPruningSummary {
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
    fn total_dropped(&self) -> usize {
        self.constants_dropped + self.under_min_dropped + self.duplicates_dropped
    }

    fn log_summary(&self) {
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

fn prune_comparison_features(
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

fn log_analysis_overview(features: &[FeatureDescriptor], ctx: &EvaluationContext, config: &Config) {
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
    use super::*;
    use crate::config::{Direction, EvalProfileMode, ReportMetricsMode, StackingMode};
    use crate::feature::{FeatureCategory, FeatureDescriptor};
    use std::path::PathBuf;
    use tempfile::tempdir;

    #[test]
    fn pruned_batch_evaluation_preserves_batch_order_without_sorting() -> Result<()> {
        let pool = ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .context("test worker pool")?;
        let batch = vec![
            IndexCombination::from_vec(vec![0]),
            IndexCombination::from_vec(vec![1]),
            IndexCombination::from_vec(vec![2]),
            IndexCombination::from_vec(vec![3]),
            IndexCombination::from_vec(vec![4]),
            IndexCombination::from_vec(vec![5]),
        ];
        let prune_flags = vec![0, 1, 0, 0, 1, 0];

        let evaluated = evaluate_pruned_batch(&pool, &batch, &prune_flags, |idx, indices| {
            Ok((idx, indices[0]))
        })?;

        assert_eq!(evaluated, vec![(0, 0), (2, 2), (3, 3), (5, 5)]);
        Ok(())
    }

    #[test]
    fn resource_summary_helpers_handle_valid_and_unavailable_values() {
        let start = ResourceSnapshot {
            process_cpu_seconds: 10.0,
            peak_rss_bytes: Some(128 * 1024 * 1024),
        };
        let end = ResourceSnapshot {
            process_cpu_seconds: 15.5,
            peak_rss_bytes: Some(256 * 1024 * 1024),
        };

        let cpu_delta = process_cpu_delta_seconds(Some(start), Some(end));
        assert_eq!(format_optional_seconds(cpu_delta), "5.500s");
        assert_eq!(
            format_optional_percent(process_cpu_utilization(cpu_delta, 2.0)),
            "275.0%"
        );
        assert_eq!(
            format_optional_percent(wall_time_share(0.25, 2.0)),
            "12.50%"
        );
        assert_eq!(format_optional_bytes(end.peak_rss_bytes), "256.0 MiB");

        assert_eq!(
            process_cpu_delta_seconds(Some(end), Some(start)),
            None,
            "resource counters should fail closed when samples move backward"
        );
        assert_eq!(
            format_optional_percent(wall_time_share(1.0, 0.0)),
            "unavailable"
        );
        assert_eq!(format_optional_seconds(None), "unavailable");
        assert_eq!(format_optional_bytes(None), "unavailable");
    }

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
            report_min_sample_size(&config),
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
            report_min_sample_size(&config),
            1,
            "report queries should never ask storage for a zero sample threshold"
        );
    }

    #[test]
    fn required_columns_preserve_target_eligibility_masks_when_present() -> Result<()> {
        let dir = tempdir()?;
        let csv_path = dir.path().join("eligible_prune.csv");
        std::fs::write(
            &csv_path,
            "timestamp,atr_tp_atr_stop,rr_atr_tp_atr_stop,atr_tp_atr_stop_eligible,atr_tp_atr_stop_eligible_long,atr_tp_atr_stop_eligible_short,extra\n\
             2024-01-01T00:00:00Z,true,1.0,true,true,false,1\n\
             2024-01-02T00:00:00Z,false,0.0,false,false,true,2\n",
        )?;

        let data = ColumnarData::load(&csv_path)?;
        let config = dummy_config("atr_tp_atr_stop", Direction::Long);
        let feature_pools = FeaturePools::new(Vec::<FeatureDescriptor>::new());
        let comparison_specs: HashMap<String, ComparisonSpec> = HashMap::new();

        let keep = required_columns_for_catalog(
            &config,
            &data,
            &feature_pools,
            &comparison_specs,
            Some("rr_atr_tp_atr_stop"),
        );
        let pruned = data.prune_to_columns(&keep)?;

        assert!(pruned.has_column("atr_tp_atr_stop"));
        assert!(pruned.has_column("rr_atr_tp_atr_stop"));
        assert!(pruned.has_column("atr_tp_atr_stop_eligible"));
        assert!(pruned.has_column("atr_tp_atr_stop_eligible_long"));
        assert!(pruned.has_column("atr_tp_atr_stop_eligible_short"));
        assert!(
            !pruned.has_column("extra"),
            "unrequired columns should be pruned away"
        );
        Ok(())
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

        log_top_results(
            &rows,
            1_000,
            PositionSizingMode::Fractional,
            None,
            None,
            None,
        );
    }
}
