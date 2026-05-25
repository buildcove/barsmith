use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Instant;

use anyhow::Result;
use anyhow::anyhow;
use rayon::ThreadPool;
use rayon::prelude::*;
use tracing::warn;

use crate::bitset::BitsetCatalog;
use crate::combinator::IndexCombination;
use crate::config::EvalProfileMode;
use crate::feature::FeatureDescriptor;
use crate::progress::{PlannedProgressCursor, ProgressTracker};
use crate::stats::{self, EvaluationContext, StatSummary};
use crate::subset_pruning::{SubsetCacheSaver, SubsetPruningCache};

use super::batch_stage::PreparedBatchMetadata;
use super::gpu_stage::{GpuUnderMinProof, GpuUnderMinProofs};
use super::telemetry::BatchTelemetryAccumulator;
use super::writer_stage::{StoreMsg, WriterTelemetry};

const PRUNED_EVAL_CHUNK_SIZE: usize = 4_096;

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

pub(super) struct PreparedBatchProcessingContext<'a> {
    pub(super) pool: &'a ThreadPool,
    pub(super) feature_descriptors: &'a [FeatureDescriptor],
    pub(super) bitset_catalog: &'a BitsetCatalog,
    pub(super) eval_ctx: &'a EvaluationContext,
    pub(super) tx: &'a mpsc::SyncSender<StoreMsg>,
    pub(super) writer_telemetry: &'a WriterTelemetry,
    pub(super) subset_cache_saver: Option<&'a SubsetCacheSaver>,
    pub(super) subset_cache_path: Option<&'a PathBuf>,
    pub(super) min_sample_size: usize,
    pub(super) max_drawdown: f64,
    pub(super) eval_profile_mode: EvalProfileMode,
    pub(super) eval_profile_sample_rate: usize,
}

pub(super) struct PreparedBatchProcessingState<'a> {
    pub(super) subset_cache: &'a mut Option<SubsetPruningCache>,
    pub(super) tracker: &'a mut ProgressTracker,
    pub(super) batch_telemetry: &'a mut BatchTelemetryAccumulator,
    pub(super) planned_progress: &'a PlannedProgressCursor,
}

pub(super) struct PreparedBatchEvaluationInput<'a> {
    pub(super) metadata: PreparedBatchMetadata,
    pub(super) batch: &'a [IndexCombination],
    pub(super) prune_flags: &'a [u8],
    pub(super) gpu_under_min: &'a GpuUnderMinProofs,
    pub(super) gpu_count_secs: f32,
    pub(super) cpu_eval_started_with_gpu_prefetch: bool,
}

pub(super) struct BatchResultEnvelope {
    pub(super) metadata: PreparedBatchMetadata,
    pub(super) offset_end: u64,
    pub(super) batch_len: usize,
    pub(super) current_depth: usize,
    pub(super) prune_flags_len: usize,
    pub(super) gpu_count_secs: f32,
    pub(super) cpu_eval_started_with_gpu_prefetch: bool,
    pub(super) eval_secs: f32,
    pub(super) ingest_secs: f32,
    pub(super) subset_save_secs: f32,
    pub(super) evaluated: u64,
    pub(super) stored: u64,
    pub(super) gpu_under_min: Option<u64>,
    pub(super) drawdown_stopped: u64,
    pub(super) eval_profile_totals: Option<stats::EvalProfileTotals>,
    pub(super) continue_running: bool,
}

pub(super) fn evaluate_pruned_batch<T, F>(
    pool: &ThreadPool,
    batch: &[IndexCombination],
    prune_flags: &[u8],
    pruned_count: usize,
    evaluate_one: F,
) -> Result<Vec<T>>
where
    T: Send,
    F: Fn(usize, &[usize]) -> Result<T> + Sync,
{
    debug_assert_eq!(batch.len(), prune_flags.len());
    if batch.is_empty() || pruned_count >= batch.len() {
        return Ok(Vec::new());
    }
    let survivor_count = batch.len() - pruned_count;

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

    let mut out = Vec::with_capacity(survivor_count);
    for mut chunk in chunks {
        out.append(&mut chunk);
    }
    debug_assert_eq!(out.len(), survivor_count);
    Ok(out)
}

fn evaluate_batch_with_gpu_proofs<T, FGpu, FCpu>(
    pool: &ThreadPool,
    batch: &[IndexCombination],
    prune_flags: &[u8],
    pruned_count: usize,
    gpu_under_min: &GpuUnderMinProofs,
    from_gpu_proof: FGpu,
    evaluate_cpu: FCpu,
) -> Result<Vec<T>>
where
    T: Send,
    FGpu: Fn(usize, &StatSummary) -> T + Sync,
    FCpu: Fn(usize, &[usize]) -> Result<T> + Sync,
{
    debug_assert_eq!(batch.len(), prune_flags.len());
    if batch.is_empty() || pruned_count >= batch.len() {
        return Ok(Vec::new());
    }
    let survivor_count = batch.len() - pruned_count;

    let chunks = pool.install(|| {
        batch
            .par_chunks(PRUNED_EVAL_CHUNK_SIZE)
            .zip(prune_flags.par_chunks(PRUNED_EVAL_CHUNK_SIZE))
            .enumerate()
            .map(|(chunk_idx, (combo_chunk, prune_chunk))| {
                let chunk_start = chunk_idx * PRUNED_EVAL_CHUNK_SIZE;
                let chunk_end = chunk_start + combo_chunk.len();
                let gpu_proofs = gpu_under_min.proofs_in_range(chunk_start, chunk_end);
                evaluate_gpu_counted_chunk(
                    chunk_start,
                    combo_chunk,
                    prune_chunk,
                    gpu_proofs,
                    &from_gpu_proof,
                    &evaluate_cpu,
                )
            })
            .collect::<Result<Vec<_>>>()
    })?;

    let mut out = Vec::with_capacity(survivor_count);
    for mut chunk in chunks {
        out.append(&mut chunk);
    }
    debug_assert_eq!(out.len(), survivor_count);
    Ok(out)
}

fn evaluate_gpu_counted_chunk<T, FGpu, FCpu>(
    chunk_start: usize,
    combo_chunk: &[IndexCombination],
    prune_chunk: &[u8],
    gpu_proofs: &[GpuUnderMinProof],
    from_gpu_proof: &FGpu,
    evaluate_cpu: &FCpu,
) -> Result<Vec<T>>
where
    FGpu: Fn(usize, &StatSummary) -> T + Sync,
    FCpu: Fn(usize, &[usize]) -> Result<T> + Sync,
{
    let survivor_count = prune_chunk.iter().filter(|&&prune| prune == 0).count();
    let mut out = Vec::with_capacity(survivor_count);
    let mut gpu_proof_idx = 0usize;

    for (offset, (indices, &prune)) in combo_chunk.iter().zip(prune_chunk.iter()).enumerate() {
        if prune != 0 {
            continue;
        }
        let local_idx = chunk_start + offset;
        while gpu_proof_idx < gpu_proofs.len() && gpu_proofs[gpu_proof_idx].position() < local_idx {
            gpu_proof_idx += 1;
        }
        if gpu_proof_idx < gpu_proofs.len() && gpu_proofs[gpu_proof_idx].position() == local_idx {
            out.push(from_gpu_proof(local_idx, gpu_proofs[gpu_proof_idx].stat()));
        } else {
            out.push(evaluate_cpu(local_idx, indices.as_slice())?);
        }
    }

    Ok(out)
}

pub(super) fn process_prepared_batch(
    input: PreparedBatchEvaluationInput<'_>,
    context: PreparedBatchProcessingContext<'_>,
    state: PreparedBatchProcessingState<'_>,
) -> Result<BatchResultEnvelope> {
    let PreparedBatchEvaluationInput {
        metadata: prepared_batch,
        batch,
        prune_flags,
        gpu_under_min,
        gpu_count_secs,
        cpu_eval_started_with_gpu_prefetch,
    } = input;
    let PreparedBatchProcessingContext {
        pool,
        feature_descriptors,
        bitset_catalog,
        eval_ctx,
        tx,
        writer_telemetry,
        subset_cache_saver,
        subset_cache_path,
        min_sample_size,
        max_drawdown,
        eval_profile_mode,
        eval_profile_sample_rate,
    } = context;
    let PreparedBatchProcessingState {
        subset_cache,
        tracker,
        batch_telemetry,
        planned_progress,
    } = state;

    let eval_profile_sample_rate = eval_profile_sample_rate.max(1);
    let eval_start = Instant::now();
    let (evaluated, eval_profile_totals): (
        Vec<EvaluatedCombination>,
        Option<stats::EvalProfileTotals>,
    ) = if batch.is_empty() {
        (Vec::new(), None)
    } else if matches!(eval_profile_mode, EvalProfileMode::Off) {
        evaluate_batch(
            pool,
            prepared_batch.pruned_count,
            batch,
            prune_flags,
            gpu_under_min,
            bitset_catalog,
            eval_ctx,
            min_sample_size,
            max_drawdown,
        )?
    } else {
        evaluate_profiled_batch(
            pool,
            prepared_batch.pruned_count,
            batch,
            prune_flags,
            gpu_under_min,
            bitset_catalog,
            eval_ctx,
            min_sample_size,
            eval_profile_mode,
            eval_profile_sample_rate,
        )?
    };
    let eval_secs = eval_start.elapsed().as_secs_f32();

    let mut store_combinations: Vec<String> = Vec::new();
    let mut store_stats: Vec<stats::StatSummary> = Vec::new();
    let mut store_offsets: Vec<u64> = Vec::new();
    let mut batch_evaluated: u64 = 0;
    let mut batch_drawdown_stopped: u64 = 0;
    let subset_save_secs = update_subset_cache(
        subset_cache,
        subset_cache_saver,
        subset_cache_path,
        batch,
        &evaluated,
        min_sample_size,
    );

    for item in evaluated {
        batch_evaluated += 1;
        if !item.under_min_evidence_safe {
            batch_drawdown_stopped += 1;
        }
        let indices = &batch[item.local_idx];
        if item.stat.total_bars >= min_sample_size && item.stat.max_drawdown <= max_drawdown {
            let label = combination_label_from_indices(feature_descriptors, indices);
            store_combinations.push(label);
            store_stats.push(item.stat);
            store_offsets.push(prepared_batch.start_offset + item.local_idx as u64);
        }
    }

    let batch_stored = store_stats.len() as u64;
    let batch_gpu_under_min = if gpu_under_min.is_counted_for(batch.len()) {
        Some(gpu_under_min.len() as u64)
    } else {
        None
    };
    batch_telemetry.record(
        prepared_batch.enumerated_count as u64,
        prepared_batch.pruned_count as u64,
        batch_evaluated,
        batch_stored,
        batch_gpu_under_min,
    );

    let ingest_start = Instant::now();
    writer_telemetry.mark_batch_queued();
    let send_result = tx.send(StoreMsg::Ingest {
        queued_at: Instant::now(),
        combinations: store_combinations,
        stats: store_stats,
        resume_offsets: store_offsets,
        enumerated_count: prepared_batch.enumerated_count,
    });
    if send_result.is_err() {
        writer_telemetry.mark_batch_send_failed();
        return Err(anyhow!("writer thread dropped before ingest completed"));
    }
    let continue_running = tracker.record_batch(prepared_batch.enumerated_count);
    debug_assert!(
        tracker.processed() <= planned_progress.planned(),
        "planned enumeration cursor must never lag committed progress"
    );
    let ingest_secs = ingest_start.elapsed().as_secs_f32();

    Ok(BatchResultEnvelope {
        metadata: prepared_batch,
        offset_end: prepared_batch.start_offset + prepared_batch.enumerated_count as u64,
        batch_len: batch.len(),
        current_depth: batch.first().map(|combo| combo.len()).unwrap_or(0),
        prune_flags_len: prune_flags.len(),
        gpu_count_secs,
        cpu_eval_started_with_gpu_prefetch,
        eval_secs,
        ingest_secs,
        subset_save_secs,
        evaluated: batch_evaluated,
        stored: batch_stored,
        gpu_under_min: batch_gpu_under_min,
        drawdown_stopped: batch_drawdown_stopped,
        eval_profile_totals,
        continue_running,
    })
}

#[allow(clippy::too_many_arguments)]
fn evaluate_batch(
    pool: &ThreadPool,
    pruned_count: usize,
    batch: &[IndexCombination],
    prune_flags: &[u8],
    gpu_under_min: &GpuUnderMinProofs,
    bitset_catalog: &BitsetCatalog,
    eval_ctx: &EvaluationContext,
    min_sample_size: usize,
    max_drawdown: f64,
) -> Result<(Vec<EvaluatedCombination>, Option<stats::EvalProfileTotals>)> {
    let gpu_counted = gpu_under_min.is_counted_for(batch.len());
    let evaluate_cpu = |idx: usize, indices: &[usize]| {
        if gpu_counted {
            stats::evaluate_combination_indices_search_after_count_first(
                indices,
                eval_ctx,
                bitset_catalog,
                min_sample_size,
                Some(max_drawdown),
            )
            .map(|evaluation| EvaluatedCombination {
                local_idx: idx,
                stat: evaluation.stat,
                under_min_evidence_safe: evaluation.under_min_evidence_safe,
            })
        } else {
            stats::evaluate_combination_indices_search(
                indices,
                eval_ctx,
                bitset_catalog,
                min_sample_size,
                Some(max_drawdown),
            )
            .map(|evaluation| EvaluatedCombination {
                local_idx: idx,
                stat: evaluation.stat,
                under_min_evidence_safe: evaluation.under_min_evidence_safe,
            })
        }
    };
    let from_gpu_proof = |idx: usize, stat: &StatSummary| EvaluatedCombination {
        local_idx: idx,
        stat: stat.clone(),
        under_min_evidence_safe: true,
    };

    let evaluated = if pruned_count == 0 {
        if gpu_counted {
            evaluate_batch_with_gpu_proofs(
                pool,
                batch,
                prune_flags,
                pruned_count,
                gpu_under_min,
                from_gpu_proof,
                evaluate_cpu,
            )?
        } else {
            pool.install(|| {
                batch
                    .par_iter()
                    .enumerate()
                    .map(|(idx, indices)| evaluate_cpu(idx, indices))
                    .collect::<Result<Vec<_>>>()
            })?
        }
    } else if gpu_counted {
        evaluate_batch_with_gpu_proofs(
            pool,
            batch,
            prune_flags,
            pruned_count,
            gpu_under_min,
            from_gpu_proof,
            evaluate_cpu,
        )?
    } else {
        evaluate_pruned_batch(pool, batch, prune_flags, pruned_count, evaluate_cpu)?
    };
    Ok((evaluated, None))
}

#[allow(clippy::too_many_arguments)]
fn evaluate_profiled_batch(
    pool: &ThreadPool,
    pruned_count: usize,
    batch: &[IndexCombination],
    prune_flags: &[u8],
    gpu_under_min: &GpuUnderMinProofs,
    bitset_catalog: &BitsetCatalog,
    eval_ctx: &EvaluationContext,
    min_sample_size: usize,
    eval_profile_mode: EvalProfileMode,
    eval_profile_sample_rate: usize,
) -> Result<(Vec<EvaluatedCombination>, Option<stats::EvalProfileTotals>)> {
    let gpu_counted = gpu_under_min.is_counted_for(batch.len());
    let evaluate_cpu = |idx: usize, indices: &[usize]| {
        if gpu_counted {
            stats::evaluate_combination_indices_profiled_after_count_first(
                indices,
                eval_ctx,
                bitset_catalog,
                min_sample_size,
                eval_profile_mode,
                eval_profile_sample_rate,
            )
            .map(|(stat, profile)| ProfiledEvaluatedCombination {
                local_idx: idx,
                stat,
                profile,
            })
        } else {
            stats::evaluate_combination_indices_profiled(
                indices,
                eval_ctx,
                bitset_catalog,
                min_sample_size,
                eval_profile_mode,
                eval_profile_sample_rate,
            )
            .map(|(stat, profile)| ProfiledEvaluatedCombination {
                local_idx: idx,
                stat,
                profile,
            })
        }
    };
    let from_gpu_proof = |idx: usize, stat: &StatSummary| ProfiledEvaluatedCombination {
        local_idx: idx,
        stat: stat.clone(),
        profile: stats::EvalProfileTotals::default(),
    };

    let profiled = if pruned_count == 0 {
        if gpu_counted {
            evaluate_batch_with_gpu_proofs(
                pool,
                batch,
                prune_flags,
                pruned_count,
                gpu_under_min,
                from_gpu_proof,
                evaluate_cpu,
            )?
        } else {
            pool.install(|| {
                batch
                    .par_iter()
                    .enumerate()
                    .map(|(idx, indices)| evaluate_cpu(idx, indices))
                    .collect::<Result<Vec<_>>>()
            })?
        }
    } else if gpu_counted {
        evaluate_batch_with_gpu_proofs(
            pool,
            batch,
            prune_flags,
            pruned_count,
            gpu_under_min,
            from_gpu_proof,
            evaluate_cpu,
        )?
    } else {
        evaluate_pruned_batch(pool, batch, prune_flags, pruned_count, evaluate_cpu)?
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

    Ok((evaluated, Some(totals)))
}

fn update_subset_cache(
    subset_cache: &mut Option<SubsetPruningCache>,
    subset_cache_saver: Option<&SubsetCacheSaver>,
    subset_cache_path: Option<&PathBuf>,
    batch: &[IndexCombination],
    evaluated: &[EvaluatedCombination],
    min_sample_size: usize,
) -> f32 {
    let Some(cache) = subset_cache else {
        return 0.0;
    };

    for item in evaluated {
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

    if cache.len() == 0 {
        return 0.0;
    }

    let save_start = Instant::now();
    if let Some(saver) = subset_cache_saver {
        let snapshot = cache.keys_snapshot();
        saver.enqueue_blocking(snapshot);
    } else if let Some(path) = subset_cache_path {
        if let Err(error) = cache.save_to_file(path) {
            warn!(
                ?error,
                path = %path.display(),
                "Failed to persist subset pruning cache after batch"
            );
        }
    }
    save_start.elapsed().as_secs_f32()
}

fn combination_label_from_indices(
    feature_descriptors: &[FeatureDescriptor],
    indices: &[usize],
) -> String {
    let mut label = String::new();
    for &idx in indices {
        if let Some(desc) = feature_descriptors.get(idx) {
            if !label.is_empty() {
                label.push_str(" && ");
            }
            label.push_str(&desc.name);
        }
    }
    label
}

#[cfg(test)]
mod tests {
    use anyhow::Context;
    use rayon::ThreadPoolBuilder;

    use super::*;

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

        let evaluated = evaluate_pruned_batch(&pool, &batch, &prune_flags, 2, |idx, indices| {
            Ok((idx, indices[0]))
        })?;

        assert_eq!(evaluated, vec![(0, 0), (2, 2), (3, 3), (5, 5)]);
        Ok(())
    }

    #[test]
    fn pruned_batch_evaluation_skips_all_pruned_batches() -> Result<()> {
        let pool = ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .context("test worker pool")?;
        let batch = vec![
            IndexCombination::from_vec(vec![0]),
            IndexCombination::from_vec(vec![1]),
            IndexCombination::from_vec(vec![2]),
        ];
        let prune_flags = vec![1, 1, 1];

        let evaluated: Vec<usize> = evaluate_pruned_batch(
            &pool,
            &batch,
            &prune_flags,
            batch.len(),
            |_idx, _indices| {
                panic!("all-pruned batches must not call the evaluator");
            },
        )?;

        assert!(evaluated.is_empty());
        Ok(())
    }

    #[test]
    fn gpu_under_min_proofs_are_sparse_and_preserve_survivor_order() -> Result<()> {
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
        let prune_flags = vec![0, 1, 0, 0, 0, 0];
        let mut gpu_under_min = GpuUnderMinProofs::default();
        gpu_under_min.reset_for_batch(batch.len());
        gpu_under_min.push(2, StatSummary::under_min(1, 2));
        gpu_under_min.push(5, StatSummary::under_min(1, 5));

        let evaluated = evaluate_batch_with_gpu_proofs(
            &pool,
            &batch,
            &prune_flags,
            1,
            &gpu_under_min,
            |idx, stat| format!("gpu:{idx}:{}", stat.total_bars),
            |idx, indices| Ok(format!("cpu:{idx}:{}", indices[0])),
        )?;

        assert_eq!(
            evaluated,
            vec!["cpu:0:0", "gpu:2:2", "cpu:3:3", "cpu:4:4", "gpu:5:5"]
        );
        Ok(())
    }

    #[test]
    fn combination_label_uses_descriptor_order_without_allocating_missing_parts() {
        let descriptors = vec![
            FeatureDescriptor::boolean("is_green", "test boolean"),
            FeatureDescriptor::boolean("higher_low", "test boolean"),
            FeatureDescriptor::boolean("above_sma", "test boolean"),
        ];

        let label = combination_label_from_indices(&descriptors, &[2, 0, 99]);

        assert_eq!(label, "above_sma && is_green");
    }
}
