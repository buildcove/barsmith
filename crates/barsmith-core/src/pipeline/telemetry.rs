use std::fmt::Write;
use std::path::Path;
use std::thread;
use std::time::Instant;

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::{Value, json};
use tracing::info;

use crate::comb::{CombRunIdentity, CombRuntimeSummary, infer_dataset_and_run_id_from_run_dir};
use crate::config::Config;
use crate::device::GpuBatchMetrics;

use super::gpu_stage::GpuCountFirstEngineInfo;
use super::writer_stage::WriterTelemetrySnapshot;

const RUN_SUMMARY_FILE: &str = "run_summary.json";

#[derive(Clone, Copy, Debug)]
pub(super) struct ResourceSnapshot {
    pub(super) process_cpu_seconds: f64,
    pub(super) peak_rss_bytes: Option<u64>,
}

impl ResourceSnapshot {
    #[cfg(unix)]
    pub(super) fn sample() -> Option<Self> {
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
    pub(super) fn sample() -> Option<Self> {
        None
    }
}

#[derive(Serialize)]
pub(super) struct PipelineRunSummary {
    pub(super) schema_version: u32,
    pub(super) totals: PipelineRunSummaryTotals,
    pub(super) resume_window: PipelineRunSummaryResumeWindow,
    pub(super) phase_timing_seconds: PipelineRunSummaryPhaseTiming,
    pub(super) throughput_per_second: PipelineRunSummaryThroughput,
    pub(super) batch_telemetry: PipelineRunSummaryBatchTelemetry,
    pub(super) gpu_count_first: PipelineRunSummaryGpuCountFirst,
    pub(super) writer: PipelineRunSummaryWriter,
    pub(super) resources: PipelineRunSummaryResources,
}

#[derive(Serialize)]
pub(super) struct PipelineRunSummaryTotals {
    pub(super) enumerated: u64,
    pub(super) evaluated: u64,
    pub(super) stored: u64,
    pub(super) policy_skipped: u64,
    pub(super) drawdown_stopped: u64,
}

#[derive(Serialize)]
pub(super) struct PipelineRunSummaryResumeWindow {
    pub(super) start_offset: u64,
    pub(super) end_offset: u64,
    pub(super) processed_this_run: u64,
    pub(super) explicit_resume_offset: bool,
}

#[derive(Serialize)]
pub(super) struct PipelineRunSummaryPhaseTiming {
    pub(super) wall_clock: f64,
    pub(super) enumeration: f64,
    pub(super) filter: f64,
    pub(super) gpu_count: f64,
    pub(super) evaluation: f64,
    pub(super) writer_send: f64,
    pub(super) subset_save: f64,
}

#[derive(Serialize)]
pub(super) struct PipelineRunSummaryThroughput {
    pub(super) enumerated: Option<f64>,
    pub(super) evaluated: Option<f64>,
    pub(super) stored: Option<f64>,
}

#[derive(Serialize)]
pub(super) struct PipelineRunSummaryBatchTelemetry {
    pub(super) requested_batch_size: usize,
    pub(super) auto_batch_enabled: bool,
    pub(super) batch_size_adjustments: u64,
    pub(super) min_effective_batch_size: usize,
    pub(super) max_effective_batch_size: usize,
    pub(super) final_effective_batch_size: usize,
    pub(super) processed_batches: u64,
    pub(super) min_enumerated_batch_size: Option<u64>,
    pub(super) max_enumerated_batch_size: Option<u64>,
    pub(super) avg_enumerated_batch_size: Option<f64>,
    pub(super) pruned_by_flags_pct: Option<f64>,
    pub(super) evaluated_pct_of_enumerated: Option<f64>,
    pub(super) stored_pct_of_enumerated: Option<f64>,
    pub(super) stored_pct_of_evaluated: Option<f64>,
    pub(super) gpu_under_min_pct_of_enumerated: Option<f64>,
    pub(super) gpu_counted_batches: u64,
}

#[derive(Serialize)]
pub(super) struct PipelineRunSummaryGpuCountFirst {
    pub(super) active: bool,
    pub(super) adapter_name: Option<String>,
    pub(super) backend: Option<String>,
    pub(super) chunk_combos: Option<usize>,
    pub(super) workgroup_size: Option<u32>,
    pub(super) initialization_ms: Option<u64>,
    pub(super) queue_capacity_batches: u64,
    pub(super) submitted_batches: u64,
    pub(super) completed_batches: u64,
    pub(super) prefetch_batches: u64,
    pub(super) wait_ms: u64,
    pub(super) cpu_eval_with_prefetch_in_flight_ms: u64,
    pub(super) max_in_flight_batches: u64,
    pub(super) avg_in_flight_batches: Option<f64>,
    pub(super) in_flight_batch_samples: u64,
    pub(super) batches: u64,
    pub(super) device_combos: u64,
    pub(super) under_min_rejections: u64,
    pub(super) chunks: u64,
    pub(super) workgroups: u64,
    pub(super) invocations: u64,
    pub(super) upload_bytes: u64,
    pub(super) output_bytes: u64,
    pub(super) buffer_reuse_hits: u64,
    pub(super) buffer_reallocations: u64,
    pub(super) pack_ms: u64,
    pub(super) upload_ms: u64,
    pub(super) gpu_ms: u64,
    pub(super) readback_ms: u64,
    pub(super) total_ms: u64,
}

#[derive(Serialize)]
pub(super) struct PipelineRunSummaryWriter {
    pub(super) batches: u64,
    pub(super) queued_results: u64,
    pub(super) channel_capacity_batches: u64,
    pub(super) max_pending_batches: u64,
    pub(super) avg_pending_batches: Option<f64>,
    pub(super) pending_batch_samples: u64,
    pub(super) pending_batches_at_finish: u64,
    pub(super) time_to_first_batch_persist_ms: Option<u64>,
    pub(super) queue_wait_ms: u64,
    pub(super) persist_ms: u64,
    pub(super) s3_uploaded_files: u64,
    pub(super) s3_upload_ms: u64,
}

#[derive(Serialize)]
pub(super) struct PipelineRunSummaryResources {
    pub(super) configured_worker_threads: usize,
    pub(super) effective_rayon_threads: usize,
    pub(super) available_parallelism_threads: Option<usize>,
    pub(super) process_cpu_seconds: Option<f64>,
    pub(super) process_cpu_utilization_pct: Option<f64>,
    pub(super) worker_pool_utilization_pct: Option<f64>,
    pub(super) peak_rss_bytes: Option<u64>,
    pub(super) gpu_count_wall_share_pct: Option<f64>,
}

#[derive(Default)]
pub(super) struct BatchTelemetryAccumulator {
    processed_batches: u64,
    total_enumerated: u64,
    total_pruned_by_flags: u64,
    total_evaluated: u64,
    total_stored: u64,
    total_gpu_under_min: u64,
    gpu_counted_batches: u64,
    min_enumerated_batch_size: Option<u64>,
    max_enumerated_batch_size: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct BatchSizingTelemetry {
    pub(super) requested_batch_size: usize,
    pub(super) auto_batch_enabled: bool,
    pub(super) batch_size_adjustments: u64,
    pub(super) min_effective_batch_size: usize,
    pub(super) max_effective_batch_size: usize,
    pub(super) final_effective_batch_size: usize,
}

impl BatchSizingTelemetry {
    pub(super) fn fixed(batch_size: usize, auto_batch_enabled: bool) -> Self {
        let batch_size = batch_size.max(1);
        Self {
            requested_batch_size: batch_size,
            auto_batch_enabled,
            batch_size_adjustments: 0,
            min_effective_batch_size: batch_size,
            max_effective_batch_size: batch_size,
            final_effective_batch_size: batch_size,
        }
    }

    pub(super) fn record_effective_size(&mut self, batch_size: usize) {
        let batch_size = batch_size.max(1);
        self.min_effective_batch_size = self.min_effective_batch_size.min(batch_size);
        self.max_effective_batch_size = self.max_effective_batch_size.max(batch_size);
        self.final_effective_batch_size = batch_size;
    }

    pub(super) fn record_adjustment(&mut self, batch_size: usize) {
        self.batch_size_adjustments += 1;
        self.record_effective_size(batch_size);
    }
}

#[derive(Default)]
pub(super) struct GpuCountFirstTelemetryAccumulator {
    adapter_name: Option<String>,
    backend: Option<String>,
    chunk_combos: Option<usize>,
    workgroup_size: Option<u32>,
    initialization_ms: Option<u64>,
    queue_capacity_batches: u64,
    submitted_batches: u64,
    completed_batches: u64,
    prefetch_batches: u64,
    wait_ms: u64,
    cpu_eval_with_prefetch_in_flight_ms: u64,
    max_in_flight_batches: u64,
    in_flight_batches: u64,
    in_flight_batch_sample_sum: u64,
    in_flight_batch_samples: u64,
    batches: u64,
    device_combos: u64,
    under_min_rejections: u64,
    chunks: u64,
    workgroups: u64,
    invocations: u64,
    upload_bytes: u64,
    output_bytes: u64,
    buffer_reuse_hits: u64,
    buffer_reallocations: u64,
    pack_ms: u64,
    upload_ms: u64,
    gpu_ms: u64,
    readback_ms: u64,
    total_ms: u64,
}

struct GpuCountFirstBatchTelemetry<'a> {
    adapter_name: &'a str,
    backend: &'a str,
    chunk_combos: usize,
    workgroup_size: u32,
    metrics: &'a GpuBatchMetrics,
    under_min_rejections: usize,
    total_ms: u64,
}

impl GpuCountFirstTelemetryAccumulator {
    pub(super) fn configure_queue(&mut self, capacity_batches: u64) {
        self.queue_capacity_batches = capacity_batches;
    }

    pub(super) fn record_initialization_ms(&mut self, initialization_ms: u64) {
        self.initialization_ms = Some(initialization_ms);
    }

    pub(super) fn record_submission(&mut self, prefetch: bool) {
        self.submitted_batches += 1;
        self.in_flight_batches += 1;
        self.record_in_flight_depth_sample();
        if prefetch {
            self.prefetch_batches += 1;
        }
    }

    pub(super) fn record_response_finished(&mut self) {
        self.in_flight_batches = self.in_flight_batches.saturating_sub(1);
        self.record_in_flight_depth_sample();
    }

    pub(super) fn record_wait_ms(&mut self, wait_ms: u64) {
        self.wait_ms += wait_ms;
    }

    pub(super) fn record_cpu_eval_with_prefetch_in_flight_ms(&mut self, overlap_ms: u64) {
        self.cpu_eval_with_prefetch_in_flight_ms += overlap_ms;
    }

    pub(super) fn record_with_info(
        &mut self,
        info: &GpuCountFirstEngineInfo,
        metrics: &GpuBatchMetrics,
        under_min_rejections: usize,
        total_ms: u64,
    ) {
        self.record_metrics(GpuCountFirstBatchTelemetry {
            adapter_name: &info.adapter_name,
            backend: &info.backend,
            chunk_combos: info.chunk_combos,
            workgroup_size: info.workgroup_size,
            metrics,
            under_min_rejections,
            total_ms,
        });
    }

    fn record_metrics(&mut self, sample: GpuCountFirstBatchTelemetry<'_>) {
        self.record_response_finished();
        self.adapter_name
            .get_or_insert_with(|| sample.adapter_name.to_string());
        self.backend
            .get_or_insert_with(|| sample.backend.to_string());
        self.chunk_combos.get_or_insert(sample.chunk_combos);
        self.workgroup_size.get_or_insert(sample.workgroup_size);
        self.batches += 1;
        self.completed_batches += 1;
        self.device_combos += sample.metrics.device_combos as u64;
        self.under_min_rejections += sample.under_min_rejections as u64;
        self.chunks += sample.metrics.chunks as u64;
        self.workgroups += sample.metrics.workgroups as u64;
        self.invocations += sample.metrics.invocations as u64;
        self.upload_bytes += sample.metrics.upload_bytes;
        self.output_bytes += sample.metrics.output_bytes;
        self.buffer_reuse_hits += sample.metrics.buffer_reuse_hits as u64;
        self.buffer_reallocations += sample.metrics.buffer_reallocations as u64;
        self.pack_ms += sample.metrics.pack_ms;
        self.upload_ms += sample.metrics.upload_ms;
        self.gpu_ms += sample.metrics.gpu_ms;
        self.readback_ms += sample.metrics.readback_ms;
        self.total_ms += sample.total_ms;
    }

    fn record_in_flight_depth_sample(&mut self) {
        self.max_in_flight_batches = self.max_in_flight_batches.max(self.in_flight_batches);
        self.in_flight_batch_sample_sum += self.in_flight_batches;
        self.in_flight_batch_samples += 1;
    }

    pub(super) fn summary(&self) -> PipelineRunSummaryGpuCountFirst {
        PipelineRunSummaryGpuCountFirst {
            active: self.batches > 0,
            adapter_name: self.adapter_name.clone(),
            backend: self.backend.clone(),
            chunk_combos: self.chunk_combos,
            workgroup_size: self.workgroup_size,
            initialization_ms: self.initialization_ms,
            queue_capacity_batches: self.queue_capacity_batches,
            submitted_batches: self.submitted_batches,
            completed_batches: self.completed_batches,
            prefetch_batches: self.prefetch_batches,
            wait_ms: self.wait_ms,
            cpu_eval_with_prefetch_in_flight_ms: self.cpu_eval_with_prefetch_in_flight_ms,
            max_in_flight_batches: self.max_in_flight_batches,
            avg_in_flight_batches: average(
                self.in_flight_batch_sample_sum,
                self.in_flight_batch_samples,
            ),
            in_flight_batch_samples: self.in_flight_batch_samples,
            batches: self.batches,
            device_combos: self.device_combos,
            under_min_rejections: self.under_min_rejections,
            chunks: self.chunks,
            workgroups: self.workgroups,
            invocations: self.invocations,
            upload_bytes: self.upload_bytes,
            output_bytes: self.output_bytes,
            buffer_reuse_hits: self.buffer_reuse_hits,
            buffer_reallocations: self.buffer_reallocations,
            pack_ms: self.pack_ms,
            upload_ms: self.upload_ms,
            gpu_ms: self.gpu_ms,
            readback_ms: self.readback_ms,
            total_ms: self.total_ms,
        }
    }
}

impl BatchTelemetryAccumulator {
    pub(super) fn record(
        &mut self,
        enumerated: u64,
        pruned_by_flags: u64,
        evaluated: u64,
        stored: u64,
        gpu_under_min: Option<u64>,
    ) {
        self.processed_batches += 1;
        self.total_enumerated += enumerated;
        self.total_pruned_by_flags += pruned_by_flags;
        self.total_evaluated += evaluated;
        self.total_stored += stored;
        self.min_enumerated_batch_size = Some(
            self.min_enumerated_batch_size
                .map_or(enumerated, |current| current.min(enumerated)),
        );
        self.max_enumerated_batch_size = self.max_enumerated_batch_size.max(enumerated);
        if let Some(gpu_under_min) = gpu_under_min {
            self.gpu_counted_batches += 1;
            self.total_gpu_under_min += gpu_under_min;
        }
    }

    pub(super) fn summary(&self, sizing: BatchSizingTelemetry) -> PipelineRunSummaryBatchTelemetry {
        PipelineRunSummaryBatchTelemetry {
            requested_batch_size: sizing.requested_batch_size,
            auto_batch_enabled: sizing.auto_batch_enabled,
            batch_size_adjustments: sizing.batch_size_adjustments,
            min_effective_batch_size: sizing.min_effective_batch_size,
            max_effective_batch_size: sizing.max_effective_batch_size,
            final_effective_batch_size: sizing.final_effective_batch_size,
            processed_batches: self.processed_batches,
            min_enumerated_batch_size: self.min_enumerated_batch_size,
            max_enumerated_batch_size: if self.processed_batches == 0 {
                None
            } else {
                Some(self.max_enumerated_batch_size)
            },
            avg_enumerated_batch_size: ratio(self.total_enumerated, self.processed_batches),
            pruned_by_flags_pct: percent_ratio(self.total_pruned_by_flags, self.total_enumerated),
            evaluated_pct_of_enumerated: percent_ratio(self.total_evaluated, self.total_enumerated),
            stored_pct_of_enumerated: percent_ratio(self.total_stored, self.total_enumerated),
            stored_pct_of_evaluated: percent_ratio(self.total_stored, self.total_evaluated),
            gpu_under_min_pct_of_enumerated: if self.gpu_counted_batches > 0 {
                percent_ratio(self.total_gpu_under_min, self.total_enumerated)
            } else {
                None
            },
            gpu_counted_batches: self.gpu_counted_batches,
        }
    }
}

fn ratio(numerator: u64, denominator: u64) -> Option<f64> {
    if denominator == 0 {
        return None;
    }
    let ratio = numerator as f64 / denominator as f64;
    if ratio.is_finite() && ratio >= 0.0 {
        Some(ratio)
    } else {
        None
    }
}

fn percent_ratio(numerator: u64, denominator: u64) -> Option<f64> {
    ratio(numerator, denominator).map(|value| value * 100.0)
}

pub(super) fn available_parallelism_threads() -> Option<usize> {
    thread::available_parallelism()
        .ok()
        .map(|threads| threads.get())
}

pub(super) fn format_optional_usize(value: Option<usize>) -> String {
    value
        .map(|value| format_int(value as u128))
        .unwrap_or_else(|| "unknown".to_string())
}

pub(super) fn process_cpu_delta_seconds(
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

pub(super) fn process_cpu_utilization(
    process_cpu_seconds: Option<f64>,
    elapsed_secs: f32,
) -> Option<f64> {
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

pub(super) fn worker_pool_utilization(
    process_cpu_utilization_pct: Option<f64>,
    effective_worker_threads: usize,
) -> Option<f64> {
    let process_cpu_utilization_pct = process_cpu_utilization_pct?;
    if effective_worker_threads == 0 || !process_cpu_utilization_pct.is_finite() {
        return None;
    }
    let utilization = process_cpu_utilization_pct / effective_worker_threads as f64;
    if utilization.is_finite() && utilization >= 0.0 {
        Some(utilization)
    } else {
        None
    }
}

pub(super) fn wall_time_share(stage_secs: f32, elapsed_secs: f32) -> Option<f64> {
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

pub(super) fn format_optional_seconds(seconds: Option<f64>) -> String {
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

pub(super) fn format_optional_percent(percent: Option<f64>) -> String {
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

pub(super) fn format_optional_bytes(bytes: Option<u64>) -> String {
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

pub(super) fn format_int<T: Into<u128>>(value: T) -> String {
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

pub(super) fn format_duration(seconds: f32) -> String {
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

pub(super) fn format_rate_per_sec(rate: Option<f64>) -> String {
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

pub(super) struct RunSummaryTelemetryInput<'a> {
    pub(super) output_dir: &'a Path,
    pub(super) config: &'a Config,
    pub(super) verbose: bool,
    pub(super) start_time: Instant,
    pub(super) start_resource_snapshot: Option<ResourceSnapshot>,
    pub(super) resume_start_offset: u64,
    pub(super) resume_end_offset: u64,
    pub(super) explicit_resume_offset: bool,
    pub(super) total_enumerated: u64,
    pub(super) total_evaluated: u64,
    pub(super) total_policy_skipped: u64,
    pub(super) total_drawdown_stopped: u64,
    pub(super) total_enum_secs: f32,
    pub(super) total_filter_secs: f32,
    pub(super) total_gpu_count_secs: f32,
    pub(super) total_eval_secs: f32,
    pub(super) total_ingest_secs: f32,
    pub(super) total_subset_save_secs: f32,
    pub(super) configured_worker_threads: usize,
    pub(super) writer_channel_capacity_batches: u64,
    pub(super) batch_sizing: BatchSizingTelemetry,
    pub(super) batch_telemetry: &'a BatchTelemetryAccumulator,
    pub(super) gpu_count_first_telemetry: &'a GpuCountFirstTelemetryAccumulator,
    pub(super) writer_snapshot: WriterTelemetrySnapshot,
}

pub(super) fn write_run_summary(input: RunSummaryTelemetryInput<'_>) -> Result<()> {
    let RunSummaryTelemetryInput {
        output_dir,
        config,
        verbose,
        start_time,
        start_resource_snapshot,
        resume_start_offset,
        resume_end_offset,
        explicit_resume_offset,
        total_enumerated,
        total_evaluated,
        total_policy_skipped,
        total_drawdown_stopped,
        total_enum_secs,
        total_filter_secs,
        total_gpu_count_secs,
        total_eval_secs,
        total_ingest_secs,
        total_subset_save_secs,
        configured_worker_threads,
        writer_channel_capacity_batches,
        batch_sizing,
        batch_telemetry,
        gpu_count_first_telemetry,
        writer_snapshot,
    } = input;

    let summary_elapsed_secs = start_time.elapsed().as_secs_f32();
    let enumerated_rate_per_sec = rate_per_sec(total_enumerated, summary_elapsed_secs);
    let evaluated_rate_per_sec = rate_per_sec(total_evaluated, summary_elapsed_secs);
    let stored_rate_per_sec = rate_per_sec(writer_snapshot.queued_results, summary_elapsed_secs);
    let enumerated_per_sec = format_rate_per_sec(enumerated_rate_per_sec);
    let evaluated_per_sec = format_rate_per_sec(evaluated_rate_per_sec);
    let stored_per_sec = format_rate_per_sec(stored_rate_per_sec);
    let end_resource_snapshot = ResourceSnapshot::sample();
    let process_cpu_seconds =
        process_cpu_delta_seconds(start_resource_snapshot, end_resource_snapshot);
    let process_cpu_utilization_pct =
        process_cpu_utilization(process_cpu_seconds, summary_elapsed_secs);
    let peak_rss_bytes = end_resource_snapshot.and_then(|snapshot| snapshot.peak_rss_bytes);
    let gpu_count_wall_share_pct = wall_time_share(total_gpu_count_secs, summary_elapsed_secs);
    let effective_rayon_threads = configured_worker_threads;
    let available_parallelism_threads = available_parallelism_threads();
    let worker_pool_utilization_pct =
        worker_pool_utilization(process_cpu_utilization_pct, effective_rayon_threads);
    let gpu_count_first_summary = gpu_count_first_telemetry.summary();
    let process_cpu_time = format_optional_seconds(process_cpu_seconds);
    let process_cpu_utilization = format_optional_percent(process_cpu_utilization_pct);
    let worker_pool_utilization = format_optional_percent(worker_pool_utilization_pct);
    let peak_rss = format_optional_bytes(peak_rss_bytes);
    let gpu_count_wall_share = format_optional_percent(gpu_count_wall_share_pct);
    let processed_this_run = resume_end_offset.saturating_sub(resume_start_offset);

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
            "   Resume window: start_offset={}, end_offset={}, processed_this_run={}, explicit_resume_offset={}",
            format_int(resume_start_offset as u128),
            format_int(resume_end_offset as u128),
            format_int(processed_this_run as u128),
            explicit_resume_offset,
        );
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
        if writer_snapshot.batches > 0 {
            let _ = writeln!(
                buffer,
                "   Writer timing: batches={}, queued_results={}, channel_capacity_batches={}, max_pending_batches={}, avg_pending_batches={}, pending_batch_samples={}, pending_batches_at_finish={}, time_to_first_batch_persist_ms={}, writer_queue_wait_ms={}, writer_persist_ms={}, writer_s3_upload_ms={} (files={})",
                format_int(writer_snapshot.batches as u128),
                format_int(writer_snapshot.queued_results as u128),
                format_int(writer_channel_capacity_batches as u128),
                format_int(writer_snapshot.max_pending_batches as u128),
                format_optional_ratio(writer_snapshot.avg_pending_batches),
                format_int(writer_snapshot.pending_batch_samples as u128),
                format_int(writer_snapshot.pending_batches_at_finish as u128),
                writer_snapshot
                    .time_to_first_batch_persist_ms
                    .map(|value| format_int(value as u128))
                    .unwrap_or_else(|| "n/a".to_string()),
                format_int(writer_snapshot.queue_wait_ms as u128),
                format_int(writer_snapshot.persist_ms as u128),
                format_int(writer_snapshot.s3_upload_ms as u128),
                format_int(writer_snapshot.s3_uploaded_files as u128),
            );
        }
        if gpu_count_first_summary.active {
            let _ = writeln!(
                buffer,
                "   GPU count-first: batches={}, submitted_batches={}, completed_batches={}, prefetch_batches={}, queue_capacity_batches={}, max_in_flight_batches={}, avg_in_flight_batches={}, in_flight_batch_samples={}, wait_ms={}, cpu_eval_with_prefetch_in_flight_ms={}, device_combos={}, under_min_rejections={}, chunks={}, chunk_combos={}, workgroups={}, invocations={}, upload_bytes={}, output_bytes={}, buffer_reuse_hits={}, buffer_reallocations={}, pack_ms={}, upload_ms={}, gpu_ms={}, readback_ms={}, total_ms={}",
                format_int(gpu_count_first_summary.batches as u128),
                format_int(gpu_count_first_summary.submitted_batches as u128),
                format_int(gpu_count_first_summary.completed_batches as u128),
                format_int(gpu_count_first_summary.prefetch_batches as u128),
                format_int(gpu_count_first_summary.queue_capacity_batches as u128),
                format_int(gpu_count_first_summary.max_in_flight_batches as u128),
                format_optional_ratio(gpu_count_first_summary.avg_in_flight_batches),
                format_int(gpu_count_first_summary.in_flight_batch_samples as u128),
                format_int(gpu_count_first_summary.wait_ms as u128),
                format_int(gpu_count_first_summary.cpu_eval_with_prefetch_in_flight_ms as u128),
                format_int(gpu_count_first_summary.device_combos as u128),
                format_int(gpu_count_first_summary.under_min_rejections as u128),
                format_int(gpu_count_first_summary.chunks as u128),
                gpu_count_first_summary
                    .chunk_combos
                    .map(|value| format_int(value as u128))
                    .unwrap_or_else(|| "unavailable".to_string()),
                format_int(gpu_count_first_summary.workgroups as u128),
                format_int(gpu_count_first_summary.invocations as u128),
                format_int(gpu_count_first_summary.upload_bytes as u128),
                format_int(gpu_count_first_summary.output_bytes as u128),
                format_int(gpu_count_first_summary.buffer_reuse_hits as u128),
                format_int(gpu_count_first_summary.buffer_reallocations as u128),
                format_int(gpu_count_first_summary.pack_ms as u128),
                format_int(gpu_count_first_summary.upload_ms as u128),
                format_int(gpu_count_first_summary.gpu_ms as u128),
                format_int(gpu_count_first_summary.readback_ms as u128),
                format_int(gpu_count_first_summary.total_ms as u128),
            );
        }
        let _ = writeln!(
            buffer,
            "   Resource telemetry: configured_worker_threads={}, effective_rayon_threads={}, available_parallelism_threads={}, process_cpu_time={}, process_cpu_utilization={}, worker_pool_utilization={}, peak_rss={}, gpu_count_wall_share={}",
            format_int(configured_worker_threads as u128),
            format_int(effective_rayon_threads as u128),
            format_optional_usize(available_parallelism_threads),
            process_cpu_time,
            process_cpu_utilization,
            worker_pool_utilization,
            peak_rss,
            gpu_count_wall_share,
        );
        info!("{}", buffer);
    } else {
        info!(
            enumerated = %format_int(total_enumerated as u128),
            total_evaluated = %format_int(total_evaluated as u128),
            resume_start_offset = %format_int(resume_start_offset as u128),
            resume_end_offset = %format_int(resume_end_offset as u128),
            resume_processed_this_run = %format_int(processed_this_run as u128),
            explicit_resume_offset,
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
            writer_batches = %format_int(writer_snapshot.batches as u128),
            writer_queued_results = %format_int(writer_snapshot.queued_results as u128),
            writer_channel_capacity_batches = %format_int(writer_channel_capacity_batches as u128),
            writer_max_pending_batches = %format_int(writer_snapshot.max_pending_batches as u128),
            writer_avg_pending_batches = %format_optional_ratio(writer_snapshot.avg_pending_batches),
            writer_pending_batch_samples = %format_int(writer_snapshot.pending_batch_samples as u128),
            writer_pending_batches_at_finish = %format_int(writer_snapshot.pending_batches_at_finish as u128),
            writer_time_to_first_batch_persist_ms = writer_snapshot
                .time_to_first_batch_persist_ms
                .map(|value| format_int(value as u128))
                .unwrap_or_else(|| "n/a".to_string()),
            writer_queue_wait_ms = %format_int(writer_snapshot.queue_wait_ms as u128),
            writer_persist_ms = %format_int(writer_snapshot.persist_ms as u128),
            writer_s3_upload_ms = %format_int(writer_snapshot.s3_upload_ms as u128),
            writer_s3_uploaded_files = %format_int(writer_snapshot.s3_uploaded_files as u128),
            configured_worker_threads = %format_int(configured_worker_threads as u128),
            effective_rayon_threads = %format_int(effective_rayon_threads as u128),
            available_parallelism_threads = %format_optional_usize(available_parallelism_threads),
            process_cpu_time = %process_cpu_time,
            process_cpu_utilization = %process_cpu_utilization,
            worker_pool_utilization = %worker_pool_utilization,
            peak_rss = %peak_rss,
            gpu_count_wall_share = %gpu_count_wall_share,
            gpu_count_first_active = gpu_count_first_summary.active,
            gpu_count_first_batches = %format_int(gpu_count_first_summary.batches as u128),
            gpu_count_first_submitted_batches = %format_int(gpu_count_first_summary.submitted_batches as u128),
            gpu_count_first_completed_batches = %format_int(gpu_count_first_summary.completed_batches as u128),
            gpu_count_first_prefetch_batches = %format_int(gpu_count_first_summary.prefetch_batches as u128),
            gpu_count_first_queue_capacity_batches = %format_int(gpu_count_first_summary.queue_capacity_batches as u128),
            gpu_count_first_max_in_flight_batches = %format_int(gpu_count_first_summary.max_in_flight_batches as u128),
            gpu_count_first_avg_in_flight_batches = %format_optional_ratio(gpu_count_first_summary.avg_in_flight_batches),
            gpu_count_first_in_flight_batch_samples = %format_int(gpu_count_first_summary.in_flight_batch_samples as u128),
            gpu_count_first_wait_ms = %format_int(gpu_count_first_summary.wait_ms as u128),
            gpu_count_first_cpu_eval_with_prefetch_in_flight_ms = %format_int(gpu_count_first_summary.cpu_eval_with_prefetch_in_flight_ms as u128),
            gpu_count_first_device_combos = %format_int(gpu_count_first_summary.device_combos as u128),
            gpu_count_first_under_min_rejections = %format_int(gpu_count_first_summary.under_min_rejections as u128),
            gpu_count_first_total_ms = %format_int(gpu_count_first_summary.total_ms as u128),
            "Evaluation summary"
        );
    }

    let run_summary = PipelineRunSummary {
        schema_version: 11,
        totals: PipelineRunSummaryTotals {
            enumerated: total_enumerated,
            evaluated: total_evaluated,
            stored: writer_snapshot.queued_results,
            policy_skipped: total_policy_skipped,
            drawdown_stopped: total_drawdown_stopped,
        },
        resume_window: PipelineRunSummaryResumeWindow {
            start_offset: resume_start_offset,
            end_offset: resume_end_offset,
            processed_this_run,
            explicit_resume_offset,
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
        batch_telemetry: batch_telemetry.summary(batch_sizing),
        gpu_count_first: gpu_count_first_summary,
        writer: PipelineRunSummaryWriter {
            batches: writer_snapshot.batches,
            queued_results: writer_snapshot.queued_results,
            channel_capacity_batches: writer_channel_capacity_batches,
            max_pending_batches: writer_snapshot.max_pending_batches,
            avg_pending_batches: writer_snapshot.avg_pending_batches,
            pending_batch_samples: writer_snapshot.pending_batch_samples,
            pending_batches_at_finish: writer_snapshot.pending_batches_at_finish,
            time_to_first_batch_persist_ms: writer_snapshot.time_to_first_batch_persist_ms,
            queue_wait_ms: writer_snapshot.queue_wait_ms,
            persist_ms: writer_snapshot.persist_ms,
            s3_uploaded_files: writer_snapshot.s3_uploaded_files,
            s3_upload_ms: writer_snapshot.s3_upload_ms,
        },
        resources: PipelineRunSummaryResources {
            configured_worker_threads,
            effective_rayon_threads,
            available_parallelism_threads,
            process_cpu_seconds,
            process_cpu_utilization_pct,
            worker_pool_utilization_pct,
            peak_rss_bytes,
            gpu_count_wall_share_pct,
        },
    };
    let run_summary_path = output_dir.join(RUN_SUMMARY_FILE);
    crate::artifact_io::write_json_pretty(&run_summary_path, &run_summary)
        .with_context(|| format!("failed to write {}", run_summary_path.display()))?;
    info!(
        path = %run_summary_path.display(),
        "Run summary artifact written"
    );
    let runtime_summary = build_comb_runtime_summary(config, output_dir, &run_summary)?;
    let runtime_summary_path = output_dir.join("runtime/summary.json");
    crate::artifact_io::write_json_pretty(&runtime_summary_path, &runtime_summary)
        .with_context(|| format!("failed to write {}", runtime_summary_path.display()))?;
    info!(
        path = %runtime_summary_path.display(),
        "Shared comb runtime summary artifact written"
    );

    Ok(())
}

fn build_comb_runtime_summary(
    config: &Config,
    output_dir: &Path,
    run_summary: &PipelineRunSummary,
) -> Result<CombRuntimeSummary> {
    let (dataset_id, run_id) = infer_dataset_and_run_id_from_run_dir(output_dir);
    let mut run_identity = CombRunIdentity::new("bars", config.target.clone(), dataset_id, run_id);
    if let Some(catalog_hash) = config.catalog_hash.as_ref() {
        run_identity = run_identity.with_catalog_hash(catalog_hash.clone());
    }

    let mut summary = CombRuntimeSummary::new(run_identity);
    let source_csv = config
        .source_csv
        .as_ref()
        .unwrap_or(&config.input_csv)
        .display()
        .to_string();
    summary.source_identity = json!({
        "source_id": "bars",
        "csv": source_csv,
        "manifest_hash": Value::Null,
    });
    summary.target_identity = json!({
        "target_id": config.target,
        "direction": config.direction,
        "catalog_hash": config.catalog_hash,
    });
    summary.search_surface = json!({
        "max_depth": config.max_depth,
        "min_samples": config.min_sample_size,
        "min_samples_report": config.min_sample_size_report,
        "batch_size": config.batch_size,
        "workers": config.n_workers.max(1),
        "report": config.report_metrics,
        "top_k": config.report_top,
        "max_drawdown": config.max_drawdown,
        "max_drawdown_report": config.max_drawdown_report,
        "min_calmar_report": config.min_calmar_report,
        "eval_device": config.eval_device,
        "subset_pruning": config.enable_subset_pruning,
        "feature_pairs": config.enable_feature_pairs,
        "feature_pairs_limit": config.feature_pairs_limit,
        "position_sizing": config.position_sizing,
        "asset": config.asset,
    });
    summary.resume_window = serde_json::to_value(&run_summary.resume_window)
        .context("failed to serialize pipeline resume summary")?;
    summary.depth_frontier = json!({
        "committed_offset": run_summary.resume_window.end_offset,
        "explicit_resume_offset": run_summary.resume_window.explicit_resume_offset,
    });
    summary.batch_telemetry = serde_json::to_value(&run_summary.batch_telemetry)
        .context("failed to serialize pipeline batch summary")?;
    summary.phase_timings = serde_json::to_value(&run_summary.phase_timing_seconds)
        .context("failed to serialize pipeline phase summary")?;
    summary.throughput = serde_json::to_value(&run_summary.throughput_per_second)
        .context("failed to serialize pipeline throughput summary")?;
    summary.support_pruning = json!({
        "policy_skipped": run_summary.totals.policy_skipped,
        "drawdown_stopped": run_summary.totals.drawdown_stopped,
    });
    summary.subset_pruning = json!({
        "enabled": config.enable_subset_pruning,
    });
    summary.structural_pruning = json!({
        "strict_min_pruning": config.strict_min_pruning,
    });
    summary.gpu_telemetry = serde_json::to_value(&run_summary.gpu_count_first)
        .context("failed to serialize pipeline GPU summary")?;
    summary.cpu_evaluation_telemetry = json!({
        "evaluated": run_summary.totals.evaluated,
        "evaluation_seconds": run_summary.phase_timing_seconds.evaluation,
    });
    summary.writer_telemetry = serde_json::to_value(&run_summary.writer)
        .context("failed to serialize pipeline writer summary")?;
    summary.resource_telemetry = serde_json::to_value(&run_summary.resources)
        .context("failed to serialize pipeline resource summary")?;
    summary.report_output_telemetry = json!({
        "report": config.report_metrics,
        "top_k": config.report_top,
    });
    summary.validation_report_filter_counts = json!({
        "stored": run_summary.totals.stored,
        "evaluated": run_summary.totals.evaluated,
    });
    summary.domain_summary = Some(
        serde_json::to_value(run_summary).context("failed to serialize pipeline run summary")?,
    );
    Ok(summary)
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

fn format_optional_ratio(value: Option<f64>) -> String {
    value
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| format!("{value:.2}"))
        .unwrap_or_else(|| "n/a".to_string())
}

fn average(numerator: u64, denominator: u64) -> Option<f64> {
    if denominator == 0 {
        return None;
    }
    let value = numerator as f64 / denominator as f64;
    value.is_finite().then_some(value)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_telemetry_accumulator_reports_weighted_ratios() {
        let mut telemetry = BatchTelemetryAccumulator::default();
        telemetry.record(100, 10, 90, 9, Some(7));
        telemetry.record(50, 25, 25, 5, Some(3));

        let sizing = BatchSizingTelemetry {
            requested_batch_size: 100,
            auto_batch_enabled: true,
            batch_size_adjustments: 1,
            min_effective_batch_size: 100,
            max_effective_batch_size: 200,
            final_effective_batch_size: 200,
        };
        let summary = telemetry.summary(sizing);
        assert_eq!(summary.requested_batch_size, 100);
        assert!(summary.auto_batch_enabled);
        assert_eq!(summary.batch_size_adjustments, 1);
        assert_eq!(summary.min_effective_batch_size, 100);
        assert_eq!(summary.max_effective_batch_size, 200);
        assert_eq!(summary.final_effective_batch_size, 200);
        assert_eq!(summary.processed_batches, 2);
        assert_eq!(summary.min_enumerated_batch_size, Some(50));
        assert_eq!(summary.max_enumerated_batch_size, Some(100));
        assert_eq!(summary.avg_enumerated_batch_size, Some(75.0));
        assert_eq!(summary.pruned_by_flags_pct, Some(35.0 / 150.0 * 100.0));
        assert_eq!(
            summary.evaluated_pct_of_enumerated,
            Some(115.0 / 150.0 * 100.0)
        );
        assert_eq!(summary.stored_pct_of_enumerated, Some(14.0 / 150.0 * 100.0));
        assert_eq!(summary.stored_pct_of_evaluated, Some(14.0 / 115.0 * 100.0));
        assert_eq!(
            summary.gpu_under_min_pct_of_enumerated,
            Some(10.0 / 150.0 * 100.0)
        );
        assert_eq!(summary.gpu_counted_batches, 2);
    }

    #[test]
    fn batch_sizing_telemetry_tracks_effective_batch_adjustments() {
        let mut sizing = BatchSizingTelemetry::fixed(50, true);
        sizing.record_effective_size(50);
        sizing.record_adjustment(100);
        sizing.record_adjustment(25);

        assert_eq!(sizing.requested_batch_size, 50);
        assert!(sizing.auto_batch_enabled);
        assert_eq!(sizing.batch_size_adjustments, 2);
        assert_eq!(sizing.min_effective_batch_size, 25);
        assert_eq!(sizing.max_effective_batch_size, 100);
        assert_eq!(sizing.final_effective_batch_size, 25);
    }

    #[test]
    fn gpu_count_first_telemetry_accumulates_device_metrics() {
        let mut telemetry = GpuCountFirstTelemetryAccumulator::default();
        telemetry.configure_queue(1);
        telemetry.record_initialization_ms(42);
        telemetry.record_submission(false);
        telemetry.record_wait_ms(6);
        let first_metrics = GpuBatchMetrics {
            chunks: 2,
            device_combos: 30,
            workgroups: 4,
            invocations: 512,
            words_per_mask: 8,
            upload_bytes: 1024,
            output_bytes: 256,
            buffer_reuse_hits: 1,
            buffer_reallocations: 1,
            pack_ms: 2,
            upload_ms: 3,
            gpu_ms: 4,
            readback_ms: 5,
        };
        telemetry.record_metrics(GpuCountFirstBatchTelemetry {
            adapter_name: "Apple M4",
            backend: "Metal",
            chunk_combos: 1_000_000,
            workgroup_size: 128,
            metrics: &first_metrics,
            under_min_rejections: 7,
            total_ms: 20,
        });
        let second_metrics = GpuBatchMetrics {
            chunks: 1,
            device_combos: 10,
            workgroups: 2,
            invocations: 256,
            words_per_mask: 8,
            upload_bytes: 512,
            output_bytes: 128,
            buffer_reuse_hits: 2,
            buffer_reallocations: 0,
            pack_ms: 1,
            upload_ms: 1,
            gpu_ms: 2,
            readback_ms: 3,
        };
        telemetry.record_submission(true);
        telemetry.record_wait_ms(4);
        telemetry.record_cpu_eval_with_prefetch_in_flight_ms(17);
        telemetry.record_metrics(GpuCountFirstBatchTelemetry {
            adapter_name: "Apple M4",
            backend: "Metal",
            chunk_combos: 1_000_000,
            workgroup_size: 128,
            metrics: &second_metrics,
            under_min_rejections: 3,
            total_ms: 10,
        });

        let summary = telemetry.summary();
        assert!(summary.active);
        assert_eq!(summary.adapter_name.as_deref(), Some("Apple M4"));
        assert_eq!(summary.backend.as_deref(), Some("Metal"));
        assert_eq!(summary.chunk_combos, Some(1_000_000));
        assert_eq!(summary.workgroup_size, Some(128));
        assert_eq!(summary.initialization_ms, Some(42));
        assert_eq!(summary.queue_capacity_batches, 1);
        assert_eq!(summary.submitted_batches, 2);
        assert_eq!(summary.completed_batches, 2);
        assert_eq!(summary.prefetch_batches, 1);
        assert_eq!(summary.wait_ms, 10);
        assert_eq!(summary.cpu_eval_with_prefetch_in_flight_ms, 17);
        assert_eq!(summary.max_in_flight_batches, 1);
        assert_eq!(summary.avg_in_flight_batches, Some(0.5));
        assert_eq!(summary.in_flight_batch_samples, 4);
        assert_eq!(summary.batches, 2);
        assert_eq!(summary.device_combos, 40);
        assert_eq!(summary.under_min_rejections, 10);
        assert_eq!(summary.chunks, 3);
        assert_eq!(summary.workgroups, 6);
        assert_eq!(summary.invocations, 768);
        assert_eq!(summary.upload_bytes, 1536);
        assert_eq!(summary.output_bytes, 384);
        assert_eq!(summary.buffer_reuse_hits, 3);
        assert_eq!(summary.buffer_reallocations, 1);
        assert_eq!(summary.pack_ms, 3);
        assert_eq!(summary.upload_ms, 4);
        assert_eq!(summary.gpu_ms, 6);
        assert_eq!(summary.readback_ms, 8);
        assert_eq!(summary.total_ms, 30);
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
            format_optional_percent(worker_pool_utilization(
                process_cpu_utilization(cpu_delta, 2.0),
                4
            )),
            "68.75%"
        );
        assert_eq!(worker_pool_utilization(Some(100.0), 0), None);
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
}
