use tracing::info;

use crate::config::EvalProfileMode;
use crate::stats::EvalProfileTotals;

use super::telemetry::{format_duration, format_int};

pub(super) struct BatchProgressLogInput {
    pub(super) elapsed_secs: f32,
    pub(super) enumerated: u64,
    pub(super) resume_offset: u64,
    pub(super) total_to_process: Option<u64>,
    pub(super) eval_profile_mode: EvalProfileMode,
    pub(super) eval_profile_sample_rate: usize,
    pub(super) eval_profile_totals: Option<EvalProfileTotals>,
    pub(super) enum_secs: f32,
    pub(super) filter_secs: f32,
    pub(super) gpu_count_secs: f32,
    pub(super) eval_secs: f32,
    pub(super) ingest_secs: f32,
    pub(super) subset_save_secs: f32,
    pub(super) subset_secs: f32,
    pub(super) struct_secs: f32,
    pub(super) batch_pruned: usize,
    pub(super) batch_policy_skipped: usize,
    pub(super) batch_drawdown_stopped: u64,
    pub(super) batch_evaluated: u64,
    pub(super) batch_stored: u64,
    pub(super) batch_gpu_under_min: Option<u64>,
    pub(super) writer_pending_batches: u64,
    pub(super) writer_max_pending_batches: u64,
    pub(super) batch_len: usize,
    pub(super) batches_processed: usize,
    pub(super) current_depth: usize,
}

macro_rules! log_processed_batch_event {
    (
        input = $input:ident,
        elapsed = $elapsed_human:expr,
        total_secs = $total_secs:expr
        $(, eta = $eta_human:expr)?
        $(, remaining = $remaining:expr)?
        $(, profile = $profile:expr)?
        $(,)?
    ) => {
        info!(
            resume_offset = %format_int($input.resume_offset),
            enumerated = %format_int($input.enumerated),
            $(eta = %$eta_human,)?
            elapsed = %$elapsed_human,
            eval_ms = %ms($input.eval_secs),
            gpu_count_ms = %ms($input.gpu_count_secs),
            $(
                eval_profile = ?$input.eval_profile_mode,
                eval_profile_sample_rate = %format_int($input.eval_profile_sample_rate as u64),
                eval_profiled_combos = %format_int($profile.combos),
                eval_profile_mask_hits = %format_int($profile.mask_hits),
                eval_profile_trades = %format_int($profile.trades),
                eval_build_ms = %format_int($profile.build_ms),
                eval_scan_ms = %format_int($profile.scan_ms),
                eval_on_hit_ms = %format_int($profile.on_hit_ms),
                eval_finalize_ms = %format_int($profile.finalize_ms),
            )?
            enumeration_ms = %ms($input.enum_secs),
            prune = %format_int($input.batch_pruned as u64),
            policy_skip = %format_int($input.batch_policy_skipped as u64),
            drawdown_stop = %format_int($input.batch_drawdown_stopped),
            prune_ms = %ms($input.filter_secs),
            prune_subset_ms = %ms($input.subset_secs),
            prune_struct_ms = %ms($input.struct_secs),
            subset_save_ms = %ms($input.subset_save_secs),
            ingest_ms = %ms($input.ingest_secs),
            total_ms = %ms($total_secs),
            $(remaining = %format_int($remaining as u128),)?
            last_batch = %format_int($input.batch_len as u64),
            batches_processed = %format_int($input.batches_processed as u64),
            current_depth = %format_int($input.current_depth as u64),
            "Processed batch"
        );
    };
}

pub(super) fn log_processed_batch(input: BatchProgressLogInput) {
    let elapsed_human = format_duration(input.elapsed_secs);
    let total_secs = input.enum_secs
        + input.filter_secs
        + input.gpu_count_secs
        + input.eval_secs
        + input.ingest_secs
        + input.subset_save_secs;

    let remaining =
        estimate_remaining(input.total_to_process, input.enumerated, input.elapsed_secs);
    let profile = input.eval_profile_totals.map(ProfileFields::from);
    match (remaining, profile) {
        (Some(remaining), Some(profile)) => {
            let eta_human = format_duration(remaining.eta_secs);
            log_processed_batch_event!(
                input = input,
                elapsed = &elapsed_human,
                total_secs = total_secs,
                eta = &eta_human,
                remaining = remaining.remaining,
                profile = profile,
            );
        }
        (Some(remaining), None) => {
            let eta_human = format_duration(remaining.eta_secs);
            log_processed_batch_event!(
                input = input,
                elapsed = &elapsed_human,
                total_secs = total_secs,
                eta = &eta_human,
                remaining = remaining.remaining,
            );
        }
        (None, Some(profile)) => {
            log_processed_batch_event!(
                input = input,
                elapsed = &elapsed_human,
                total_secs = total_secs,
                profile = profile,
            );
        }
        (None, None) => {
            log_processed_batch_event!(
                input = input,
                elapsed = &elapsed_human,
                total_secs = total_secs,
            );
        }
    }
    log_batch_operational_telemetry(&input);
}

#[derive(Clone, Copy, Debug)]
struct RemainingEstimate {
    remaining: u64,
    eta_secs: f32,
}

fn estimate_remaining(
    total_to_process: Option<u64>,
    enumerated: u64,
    elapsed_secs: f32,
) -> Option<RemainingEstimate> {
    let total = total_to_process?;
    if enumerated == 0 || total <= enumerated {
        return None;
    }
    let remaining = total.saturating_sub(enumerated);
    let ratio = total as f32 / enumerated as f32;
    let eta_secs = elapsed_secs * (ratio - 1.0);
    Some(RemainingEstimate {
        remaining,
        eta_secs,
    })
}

#[derive(Clone, Copy)]
struct ProfileFields {
    build_ms: u64,
    scan_ms: u64,
    on_hit_ms: u64,
    finalize_ms: u64,
    combos: u64,
    mask_hits: u64,
    trades: u64,
}

impl From<EvalProfileTotals> for ProfileFields {
    fn from(value: EvalProfileTotals) -> Self {
        let (build_ms, scan_ms, on_hit_ms, finalize_ms) = value.ms();
        Self {
            build_ms,
            scan_ms,
            on_hit_ms,
            finalize_ms,
            combos: value.combos_profiled,
            mask_hits: value.mask_hits,
            trades: value.trades,
        }
    }
}

fn ms(seconds: f32) -> String {
    format_int((seconds * 1000.0).round() as u64)
}

fn log_batch_operational_telemetry(input: &BatchProgressLogInput) {
    let survivors = input.batch_len.saturating_sub(input.batch_pruned);
    info!(
        resume_offset = %format_int(input.resume_offset),
        last_batch = %format_int(input.batch_len as u64),
        survivors = %format_int(survivors as u64),
        survivor_pct = %pct(survivors as u64, input.batch_len as u64),
        evaluated = %format_int(input.batch_evaluated),
        evaluated_pct = %pct(input.batch_evaluated, input.batch_len as u64),
        stored = %format_int(input.batch_stored),
        stored_pct_of_evaluated = %pct(input.batch_stored, input.batch_evaluated),
        gpu_under_min = %input.batch_gpu_under_min
            .map(format_int)
            .unwrap_or_else(|| "n/a".to_string()),
        writer_pending_batches = %format_int(input.writer_pending_batches),
        writer_max_pending_batches = %format_int(input.writer_max_pending_batches),
        "Processed batch operational telemetry"
    );
}

fn pct(numerator: u64, denominator: u64) -> String {
    if denominator == 0 {
        return "n/a".to_string();
    }
    let value = numerator as f64 / denominator as f64 * 100.0;
    if value.is_finite() && value >= 0.0 {
        format!("{value:.2}%")
    } else {
        "n/a".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn estimate_remaining_returns_none_without_a_forward_total() {
        assert!(estimate_remaining(None, 10, 5.0).is_none());
        assert!(estimate_remaining(Some(10), 0, 5.0).is_none());
        assert!(estimate_remaining(Some(10), 10, 5.0).is_none());
        assert!(estimate_remaining(Some(10), 11, 5.0).is_none());
    }

    #[test]
    fn estimate_remaining_projects_eta_from_processed_ratio() {
        let estimate = estimate_remaining(Some(100), 25, 10.0).unwrap();
        assert_eq!(estimate.remaining, 75);
        assert_eq!(estimate.eta_secs, 30.0);
    }

    #[test]
    fn pct_formats_invalid_denominators_as_not_available() {
        assert_eq!(pct(1, 0), "n/a");
        assert_eq!(pct(1, 4), "25.00%");
    }
}
