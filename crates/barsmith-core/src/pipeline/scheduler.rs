use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use rayon::ThreadPoolBuilder;
use tracing::{info, warn};

use crate::batch_tuning::{BatchTimingSnapshot, BatchTuner};
use crate::bitset::BitsetCatalog;
use crate::combinator::{FeaturePools, IndexCombinationBatcher};
use crate::config::{Config, EvalDevice};
use crate::device::GpuCountFirstEngine;
use crate::progress::{PlannedProgressCursor, ProgressTracker};
use crate::stats::EvaluationContext;
use crate::storage::CumulativeStore;

use super::batch_stage::{
    BatchPreparationContext, BatchPreparationRules, BatchPreparationStorage,
    prepare_owned_combination_batch,
};
use super::cpu_eval_stage::{
    PreparedBatchEvaluationInput, PreparedBatchProcessingContext, PreparedBatchProcessingState,
    process_prepared_batch,
};
use super::gpu_stage::{GpuCountFirstApplyContext, GpuCountFirstWorker, GpuUnderMinProofs};
use super::progress_event_stage::{
    BatchHeartbeatState, BatchHeartbeatThread, BatchStartedEvent, CombProgressEventWriter,
    EvaluationCompletedEvent,
};
use super::progress_log_stage::{BatchProgressLogInput, log_processed_batch};
use super::subset_cache_stage::SubsetCacheStage;
use super::telemetry::{
    BatchSizingTelemetry, BatchTelemetryAccumulator, GpuCountFirstTelemetryAccumulator,
    ResourceSnapshot, RunSummaryTelemetryInput, format_int, write_run_summary,
};
use super::writer_stage::{
    StoreMsg, WRITER_CHANNEL_CAPACITY_BATCHES, WriterStageOptions, WriterTelemetry,
    start_cumulative_writer,
};

pub(super) struct EvaluationSchedulerInput<'a, R>
where
    R: BatchPreparationRules + ?Sized,
{
    pub(super) config: &'a Config,
    pub(super) rules: &'a R,
    pub(super) feature_pools: &'a FeaturePools,
    pub(super) bitset_catalog: &'a BitsetCatalog,
    pub(super) eval_ctx: &'a EvaluationContext,
    pub(super) store: CumulativeStore,
    pub(super) required_feature_mask: Option<&'a [bool]>,
    pub(super) subset_cache_stage: &'a mut SubsetCacheStage,
    pub(super) gpu_count_first: Option<GpuCountFirstEngine>,
    pub(super) gpu_initialization_ms: Option<u64>,
    pub(super) total_to_process: Option<u64>,
    pub(super) start_time: Instant,
    pub(super) start_resource_snapshot: Option<ResourceSnapshot>,
    pub(super) verbose: bool,
}

pub(super) struct EvaluationSchedulerOutput {
    pub(super) batches_processed: usize,
    pub(super) tracker: ProgressTracker,
}

pub(super) fn run_evaluation_scheduler<R>(
    input: EvaluationSchedulerInput<'_, R>,
) -> Result<EvaluationSchedulerOutput>
where
    R: BatchPreparationRules + ?Sized,
{
    let EvaluationSchedulerInput {
        config,
        rules,
        feature_pools,
        bitset_catalog,
        eval_ctx,
        store,
        required_feature_mask,
        subset_cache_stage,
        gpu_count_first,
        gpu_initialization_ms,
        total_to_process,
        start_time,
        start_resource_snapshot,
        verbose,
    } = input;

    let (tx, rx) = mpsc::sync_channel::<StoreMsg>(WRITER_CHANNEL_CAPACITY_BATCHES as usize);
    let writer_telemetry = Arc::new(WriterTelemetry::default());
    let writer_options = WriterStageOptions::from_config(config, start_time)?;
    let writer_handle =
        start_cumulative_writer(store, rx, Arc::clone(&writer_telemetry), writer_options)?;

    let pool = ThreadPoolBuilder::new()
        .num_threads(config.n_workers.max(1))
        .build()
        .context("Failed to build worker pool")?;
    let mut tracker = ProgressTracker::new(config);
    let mut planned_progress = PlannedProgressCursor::from_committed(&tracker);
    let progress_events = CombProgressEventWriter::from_config(config, start_time);
    progress_events.write_evaluation_started(config, total_to_process)?;
    let batch_heartbeat =
        BatchHeartbeatThread::start(progress_events.clone(), Duration::from_secs(30))?;
    let mut batcher =
        IndexCombinationBatcher::new(feature_pools, config.max_depth, config.resume_offset);

    let mut batches_processed = 0usize;
    let mut total_enumerated: u64 = 0;
    let mut total_pruned: u64 = 0;
    let mut total_evaluated: u64 = 0;
    let mut total_stored: u64 = 0;
    let mut total_gpu_under_min: u64 = 0;
    let mut total_enum_secs: f32 = 0.0;
    let mut total_filter_secs: f32 = 0.0;
    let mut total_eval_secs: f32 = 0.0;
    let mut total_ingest_secs: f32 = 0.0;
    let mut total_subset_save_secs: f32 = 0.0;
    let mut total_gpu_count_secs: f32 = 0.0;
    let mut total_policy_skipped: u64 = 0;
    let mut total_drawdown_stopped: u64 = 0;
    let mut batch_telemetry = BatchTelemetryAccumulator::default();
    let mut batch_sizing = BatchSizingTelemetry::fixed(config.batch_size, config.auto_batch);
    let mut gpu_count_first_telemetry = GpuCountFirstTelemetryAccumulator::default();
    if let Some(initialization_ms) = gpu_initialization_ms {
        gpu_count_first_telemetry.record_initialization_ms(initialization_ms);
    }
    let mut timing_history: Vec<BatchTimingSnapshot> = Vec::new();
    let mut effective_batch_size = config.batch_size.max(1);
    let batch_tuner = if config.auto_batch {
        Some(BatchTuner::new(effective_batch_size))
    } else {
        None
    };

    let mut spare_storage = Some(BatchPreparationStorage::with_capacity(effective_batch_size));
    let mut gpu_under_min = GpuUnderMinProofs::default();
    let mut gpu_count_worker = gpu_count_first
        .map(GpuCountFirstWorker::start)
        .transpose()?;
    let mut gpu_worker_in_flight = false;
    if let Some(worker) = gpu_count_worker.as_ref() {
        gpu_count_first_telemetry.configure_queue(1);
        let storage = spare_storage
            .take()
            .unwrap_or_else(|| BatchPreparationStorage::with_capacity(effective_batch_size));
        if let Some(first_batch) = prepare_owned_combination_batch(
            rules,
            &mut batcher,
            &mut planned_progress,
            effective_batch_size,
            BatchPreparationContext {
                pool: &pool,
                subset_cache: subset_cache_stage.cache(),
                required_feature_mask,
            },
            storage,
        ) {
            total_enumerated += first_batch.metadata.enumerated_count as u64;
            total_policy_skipped += first_batch.metadata.policy_skipped as u64;
            worker.submit(first_batch)?;
            gpu_count_first_telemetry.record_submission(false);
            gpu_worker_in_flight = true;
        }
        spare_storage = Some(BatchPreparationStorage::with_capacity(effective_batch_size));
        info!(
            adapter = %worker.info.adapter_name,
            backend = %worker.info.backend,
            queue_capacity_batches = 1,
            "GPU count-first lookahead worker initialized"
        );
    }

    loop {
        let mut stop_gpu_worker_after_batch = false;
        let (current_batch, gpu_count_secs) = if let Some(worker) = gpu_count_worker.as_mut() {
            if !gpu_worker_in_flight {
                break;
            }
            let gpu_wait_start = Instant::now();
            let response = worker.receive()?;
            gpu_count_first_telemetry
                .record_wait_ms((gpu_wait_start.elapsed().as_secs_f32() * 1000.0).round() as u64);
            let current_batch = response.batch;
            let gpu_count_secs = response.elapsed_secs;
            match response.result {
                Ok(output) => {
                    super::gpu_stage::apply_gpu_count_first_result(
                        current_batch.batch(),
                        &output,
                        gpu_count_secs,
                        config.min_sample_size,
                        &mut gpu_under_min,
                        GpuCountFirstApplyContext {
                            engine_info: &worker.info,
                            verbose,
                            telemetry: &mut gpu_count_first_telemetry,
                        },
                    );

                    let storage = spare_storage.take().unwrap_or_else(|| {
                        BatchPreparationStorage::with_capacity(effective_batch_size)
                    });
                    gpu_worker_in_flight = if let Some(next_batch) = prepare_owned_combination_batch(
                        rules,
                        &mut batcher,
                        &mut planned_progress,
                        effective_batch_size,
                        BatchPreparationContext {
                            pool: &pool,
                            subset_cache: subset_cache_stage.cache(),
                            required_feature_mask,
                        },
                        storage,
                    ) {
                        total_enumerated += next_batch.metadata.enumerated_count as u64;
                        total_policy_skipped += next_batch.metadata.policy_skipped as u64;
                        worker.submit(next_batch)?;
                        gpu_count_first_telemetry.record_submission(true);
                        true
                    } else {
                        false
                    };
                }
                Err(error) if config.eval_device == EvalDevice::Auto => {
                    gpu_count_first_telemetry.record_response_finished();
                    progress_events.write_gpu_count_first_disabled(
                        tracker.processed() as u64,
                        planned_progress.planned() as u64,
                        &error.to_string(),
                    )?;
                    warn!(
                        ?error,
                        "GPU count-first batch failed; auto mode will continue on CPU"
                    );
                    gpu_under_min.clear();
                    gpu_worker_in_flight = false;
                    stop_gpu_worker_after_batch = true;
                }
                Err(error) => {
                    gpu_count_first_telemetry.record_response_finished();
                    return Err(anyhow!(error)).context("GPU count-first batch failed");
                }
            }
            (current_batch, gpu_count_secs)
        } else {
            let storage = spare_storage
                .take()
                .unwrap_or_else(|| BatchPreparationStorage::with_capacity(effective_batch_size));
            let Some(current_batch) = prepare_owned_combination_batch(
                rules,
                &mut batcher,
                &mut planned_progress,
                effective_batch_size,
                BatchPreparationContext {
                    pool: &pool,
                    subset_cache: subset_cache_stage.cache(),
                    required_feature_mask,
                },
                storage,
            ) else {
                break;
            };
            total_enumerated += current_batch.metadata.enumerated_count as u64;
            total_policy_skipped += current_batch.metadata.policy_skipped as u64;

            gpu_under_min.clear();
            (current_batch, 0.0)
        };
        if stop_gpu_worker_after_batch {
            if let Some(worker) = gpu_count_worker.as_mut() {
                worker.finish()?;
            }
            gpu_count_worker = None;
        }
        let prepared_batch = current_batch.metadata;
        let batch = current_batch.batch();
        let prune_flags = current_batch.prune_flags();
        let enum_secs = prepared_batch.enum_secs;
        let subset_secs = prepared_batch.subset_secs;
        let struct_secs = prepared_batch.struct_secs;
        let filter_secs = prepared_batch.filter_secs;
        let batch_pruned = prepared_batch.pruned_count;
        let batch_policy_skipped = prepared_batch.policy_skipped;

        let (subset_cache_path, subset_cache_saver, subset_cache) =
            subset_cache_stage.processing_parts();
        let cpu_eval_started_with_gpu_prefetch =
            gpu_count_worker.is_some() && gpu_worker_in_flight && !stop_gpu_worker_after_batch;
        let batch_started_number = batches_processed + 1;
        let batch_started_depth = batch.first().map(|combo| combo.len()).unwrap_or(0);
        progress_events.write_batch_started(BatchStartedEvent {
            batch_number: batch_started_number,
            committed_offset: tracker.processed() as u64,
            planned_offset: planned_progress.planned() as u64,
            current_depth: batch_started_depth,
            batch_size: batch.len(),
            enumerated_this_run: tracker.processed_since_start() as u64,
            batch_pruned,
            batch_policy_skipped,
        })?;
        batch_heartbeat.start_batch(BatchHeartbeatState {
            batch_number: batch_started_number,
            committed_offset: tracker.processed() as u64,
            planned_offset: planned_progress.planned() as u64,
            current_depth: batch_started_depth,
            batch_size: batch.len(),
            enumerated_this_run: tracker.processed_since_start() as u64,
            batch_pruned,
            batch_policy_skipped,
            started_at: Instant::now(),
        });
        let processed_batch = process_prepared_batch(
            PreparedBatchEvaluationInput {
                metadata: prepared_batch,
                batch,
                prune_flags,
                gpu_under_min: &gpu_under_min,
                gpu_count_secs,
                cpu_eval_started_with_gpu_prefetch,
            },
            PreparedBatchProcessingContext {
                pool: &pool,
                feature_descriptors: feature_pools.descriptors(),
                bitset_catalog,
                eval_ctx,
                tx: &tx,
                writer_telemetry: &writer_telemetry,
                subset_cache_saver,
                subset_cache_path,
                min_sample_size: config.min_sample_size,
                max_drawdown: config.max_drawdown,
                eval_profile_mode: config.eval_profile,
                eval_profile_sample_rate: config.eval_profile_sample_rate,
            },
            PreparedBatchProcessingState {
                subset_cache,
                tracker: &mut tracker,
                batch_telemetry: &mut batch_telemetry,
                planned_progress: &planned_progress,
            },
        )?;
        batch_heartbeat.clear_batch();
        debug_assert_eq!(
            processed_batch.metadata.start_offset,
            prepared_batch.start_offset
        );
        debug_assert_eq!(
            processed_batch.offset_end,
            prepared_batch.start_offset + prepared_batch.enumerated_count as u64
        );
        debug_assert_eq!(processed_batch.prune_flags_len, prune_flags.len());
        let gpu_count_secs = processed_batch.gpu_count_secs;
        let eval_secs = processed_batch.eval_secs;
        if processed_batch.cpu_eval_started_with_gpu_prefetch {
            gpu_count_first_telemetry
                .record_cpu_eval_with_prefetch_in_flight_ms((eval_secs * 1000.0).round() as u64);
        }
        let ingest_secs = processed_batch.ingest_secs;
        let subset_save_secs = processed_batch.subset_save_secs;
        let batch_evaluated = processed_batch.evaluated;
        let batch_stored = processed_batch.stored;
        let batch_gpu_under_min = processed_batch.gpu_under_min;
        let batch_drawdown_stopped = processed_batch.drawdown_stopped;
        let eval_profile_totals = processed_batch.eval_profile_totals;
        let continue_running = processed_batch.continue_running;
        let batch_len = processed_batch.batch_len;
        let current_depth = processed_batch.current_depth;
        total_pruned += batch_pruned as u64;
        total_evaluated += batch_evaluated;
        total_stored += batch_stored;
        total_gpu_under_min += batch_gpu_under_min.unwrap_or(0);
        total_drawdown_stopped += batch_drawdown_stopped;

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
                    let recommended = tuner.recommend(effective_batch_size, &timing_history);
                    if recommended != effective_batch_size {
                        if verbose {
                            info!(
                                old_batch_size = %format_int(effective_batch_size as u64),
                                new_batch_size = %format_int(recommended as u64),
                                "Auto-batch adjusted effective batch size based on recent timings"
                            );
                        }
                        effective_batch_size = recommended.max(1);
                        batch_sizing.record_adjustment(effective_batch_size);
                    }
                }
            }
        }

        batches_processed += 1;

        let writer_snapshot = writer_telemetry.snapshot();
        let progress_input = BatchProgressLogInput {
            elapsed_secs: start_time.elapsed().as_secs_f32(),
            enumerated: tracker.processed_since_start() as u64,
            resume_offset: tracker.processed() as u64,
            total_to_process,
            eval_profile_mode: config.eval_profile,
            eval_profile_sample_rate: config.eval_profile_sample_rate.max(1),
            eval_profile_totals,
            enum_secs,
            filter_secs,
            gpu_count_secs,
            eval_secs,
            ingest_secs,
            subset_save_secs,
            subset_secs,
            struct_secs,
            batch_pruned,
            batch_policy_skipped,
            batch_drawdown_stopped,
            batch_evaluated,
            batch_stored,
            batch_gpu_under_min,
            writer_pending_batches: writer_snapshot.pending_batches_at_finish,
            writer_max_pending_batches: writer_snapshot.max_pending_batches,
            batch_len,
            batches_processed,
            current_depth,
        };
        progress_events
            .write_batch_completed(&progress_input, planned_progress.planned() as u64)?;
        if verbose {
            log_processed_batch(progress_input);
        }
        spare_storage = Some(current_batch.into_storage());
        if !continue_running {
            warn!("Reached configured limit; stopping early");
            break;
        }
    }
    if let Some(worker) = gpu_count_worker.as_mut() {
        worker.finish()?;
    }

    // The writer is the durable checkpoint owner. Wait for the flush before
    // summaries or reports read cumulative state.
    if tx.send(StoreMsg::Flush).is_ok() {
        drop(tx);
    }
    let writer_result = writer_handle
        .join()
        .map_err(|_| anyhow!("writer thread panicked"))?;
    writer_result?;

    write_run_summary(RunSummaryTelemetryInput {
        output_dir: &config.output_dir,
        config,
        verbose,
        start_time,
        start_resource_snapshot,
        resume_start_offset: tracker.start_offset() as u64,
        resume_end_offset: tracker.processed() as u64,
        explicit_resume_offset: config.explicit_resume_offset,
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
        configured_worker_threads: config.n_workers.max(1),
        writer_channel_capacity_batches: WRITER_CHANNEL_CAPACITY_BATCHES,
        batch_sizing,
        batch_telemetry: &batch_telemetry,
        gpu_count_first_telemetry: &gpu_count_first_telemetry,
        writer_snapshot: writer_telemetry.snapshot(),
    })?;
    progress_events.write_summary_written(
        tracker.processed() as u64,
        planned_progress.planned() as u64,
    )?;
    progress_events.write_evaluation_completed(EvaluationCompletedEvent {
        committed_offset: tracker.processed() as u64,
        planned_offset: planned_progress.planned() as u64,
        batches_processed,
        total_enumerated,
        total_pruned,
        total_evaluated,
        total_stored,
        total_gpu_under_min,
        total_policy_skipped,
        total_drawdown_stopped,
    })?;

    Ok(EvaluationSchedulerOutput {
        batches_processed,
        tracker,
    })
}
