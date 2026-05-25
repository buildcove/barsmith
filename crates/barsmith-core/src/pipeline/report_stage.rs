use std::collections::HashMap;
use std::sync::Arc;

use anyhow::Result;
use tracing::{info, warn};

use crate::config::{Config, StatsDetail};
use crate::data::ColumnarData;
use crate::feature::{ComparisonSpec, FeatureDescriptor};
use crate::mask::MaskCache;
use crate::run_policy::ActiveRunPolicySet;
use crate::stats::{self, EvaluationContext};
use crate::storage::{CumulativeStore, ResultRow};

use super::feature_stage::report_min_sample_size;
use super::reporting::{log_top_formulas, log_top_results};
use super::run_policy_stage::filter_rows_by_run_policy;

pub(super) struct ReportStageContext<'a> {
    pub(super) config: &'a Config,
    pub(super) feature_descriptors: &'a [FeatureDescriptor],
    pub(super) comparison_specs: &'a Arc<HashMap<String, ComparisonSpec>>,
    pub(super) data: &'a Arc<ColumnarData>,
    pub(super) bitsets: &'a stats::BitsetCatalog,
    pub(super) row_count: usize,
}

pub(super) fn log_existing_cumulative_results(
    context: &ReportStageContext<'_>,
    store: &CumulativeStore,
    active_run_policy: Option<&ActiveRunPolicySet>,
) {
    if !context.config.report_metrics.should_report() {
        return;
    }

    match top_results(context, store) {
        Ok(rows) => {
            info!("Existing cumulative results before this run (partial catalog)");
            let rows = filter_rows_by_run_policy(rows, active_run_policy);
            log_report_rows(
                context,
                rows,
                "existing cumulative results",
                "Failed to recompute full statistics for existing cumulative results; falling back to stored metrics",
            );
        }
        Err(error) => {
            warn!(
                ?error,
                "Failed to summarize existing cumulative results before resume"
            );
        }
    }
}

pub(super) fn log_final_cumulative_results(
    context: &ReportStageContext<'_>,
    prior_results_retained: bool,
    had_existing_results: bool,
) {
    if !context.config.report_metrics.should_report() {
        return;
    }

    match CumulativeStore::new(context.config).and_then(|(store, _)| top_results(context, &store)) {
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
            log_report_rows(
                context,
                rows,
                "final top results",
                "Failed to recompute full statistics for final top results; falling back to stored metrics",
            );
        }
        Err(error) => warn!(?error, "Failed to summarize cumulative results"),
    }
}

fn top_results(
    context: &ReportStageContext<'_>,
    store: &CumulativeStore,
) -> Result<Vec<ResultRow>> {
    store.top_results(
        context.config.report_top.max(1),
        report_min_sample_size(context.config),
        context
            .config
            .max_drawdown_report
            .unwrap_or(context.config.max_drawdown),
        context.config.min_calmar_report,
    )
}

fn log_report_rows(
    context: &ReportStageContext<'_>,
    rows: Vec<ResultRow>,
    label: &str,
    recompute_error_message: &'static str,
) {
    if context.config.report_metrics.is_full() {
        let rows = if context.config.stats_detail == StatsDetail::Core {
            match recompute_full_stats_for_rows(context, &rows) {
                Ok(updated) => updated,
                Err(error) => {
                    warn!(?error, "{recompute_error_message}");
                    rows
                }
            }
        } else {
            rows
        };
        log_top_results(
            &rows,
            context.row_count,
            context.config.position_sizing,
            context.config.dollars_per_r,
            context.config.cost_per_trade_r,
            context.config.cost_per_trade_dollar,
        );
    } else if context.config.report_metrics.is_formulas_only() {
        log_top_formulas(&rows);
    } else {
        info!(report = label, "Report mode did not require row output");
    }
}

/// Recompute full statistics for top-ranked rows in core-stats mode so the
/// printed report has complete metrics without mutating stored cumulative rows.
fn recompute_full_stats_for_rows(
    context: &ReportStageContext<'_>,
    rows: &[ResultRow],
) -> Result<Vec<ResultRow>> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }

    let feature_capacity = context.feature_descriptors.len();
    let mask_cache_capacity = (feature_capacity.saturating_mul(4)).max(8_192);
    let mask_cache = Arc::new(MaskCache::with_max_entries(mask_cache_capacity));
    let mut full_config = context.config.clone();
    full_config.stats_detail = StatsDetail::Full;
    let eval_ctx = EvaluationContext::new(
        Arc::clone(context.data),
        mask_cache,
        &full_config,
        Arc::clone(context.comparison_specs),
    )?;

    let mut name_to_index: HashMap<&str, usize> = HashMap::new();
    for (idx, desc) in context.feature_descriptors.iter().enumerate() {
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
            updated_rows.push(row.clone());
            continue;
        }

        match stats::evaluate_combination_indices(
            &indices,
            &eval_ctx,
            context.bitsets,
            context.config.min_sample_size,
        ) {
            Ok(stat) => {
                let mut row = row.clone();
                row.depth = stat.depth as u32;
                row.mask_hits = stat.mask_hits as u64;
                row.total_bars = stat.total_bars as u64;
                row.profitable_bars = stat.profitable_bars as u64;
                row.label_hit_rate = stat.label_hit_rate;
                row.label_hits = stat.label_hits as u64;
                row.label_misses = stat.label_misses as u64;
                row.win_rate = stat.win_rate;
                row.expectancy = stat.expectancy;
                row.total_return = stat.total_return;
                row.max_drawdown = stat.max_drawdown;
                row.profit_factor = stat.profit_factor;
                row.calmar_ratio = stat.calmar_ratio;
                row.win_loss_ratio = stat.win_loss_ratio;
                row.ulcer_index = stat.ulcer_index;
                row.pain_ratio = stat.pain_ratio;
                row.max_consecutive_wins = stat.max_consecutive_wins as u64;
                row.max_consecutive_losses = stat.max_consecutive_losses as u64;
                row.avg_winning_rr = stat.avg_winning_rr;
                row.avg_win_streak = stat.avg_win_streak;
                row.avg_loss_streak = stat.avg_loss_streak;
                row.median_rr = stat.median_rr;
                row.avg_losing_rr = stat.avg_losing_rr;
                row.p05_rr = stat.p05_rr;
                row.p95_rr = stat.p95_rr;
                row.largest_win = stat.largest_win;
                row.largest_loss = stat.largest_loss;
                row.final_capital = stat.final_capital;
                row.total_return_pct = stat.total_return_pct;
                row.cagr_pct = stat.cagr_pct;
                row.max_drawdown_pct_equity = stat.max_drawdown_pct_equity;
                row.calmar_equity = stat.calmar_equity;
                row.sharpe_equity = stat.sharpe_equity;
                row.sortino_equity = stat.sortino_equity;
                updated_rows.push(row);
            }
            Err(_) => updated_rows.push(row.clone()),
        }
    }

    Ok(updated_rows)
}
