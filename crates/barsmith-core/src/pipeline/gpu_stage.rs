use std::sync::mpsc;
use std::thread;
use std::time::Instant;

use anyhow::{Context, Result, anyhow};
use tracing::{info, warn};

use crate::bitset::BitsetCatalog;
use crate::combinator::IndexCombination;
use crate::config::EvalDevice;
use crate::device::{GpuCountBatch, GpuCountFirstEngine};
use crate::stats::{EvaluationContext, StatSummary};

use super::batch_stage::PreparedCombinationBatch;
use super::telemetry::GpuCountFirstTelemetryAccumulator;
use super::telemetry::format_int;

#[derive(Debug, Clone)]
pub(super) struct GpuCountFirstEngineInfo {
    pub(super) adapter_name: String,
    pub(super) backend: String,
    pub(super) chunk_combos: usize,
    pub(super) workgroup_size: u32,
}

impl GpuCountFirstEngineInfo {
    pub(super) fn from_engine(engine: &GpuCountFirstEngine) -> Self {
        Self {
            adapter_name: engine.adapter_name().to_string(),
            backend: engine.backend().to_string(),
            chunk_combos: engine.chunk_combos(),
            workgroup_size: engine.workgroup_size(),
        }
    }
}

pub(super) struct GpuCountFirstInitialization {
    pub(super) engine: Option<GpuCountFirstEngine>,
    pub(super) initialization_ms: Option<u64>,
}

pub(super) fn initialize_gpu_count_first(
    eval_device: EvalDevice,
    bitset_catalog: &BitsetCatalog,
    eval_ctx: &EvaluationContext,
) -> Result<GpuCountFirstInitialization> {
    match eval_device {
        EvalDevice::Cpu => {
            info!("Eval device: CPU reference path");
            Ok(GpuCountFirstInitialization {
                engine: None,
                initialization_ms: None,
            })
        }
        EvalDevice::Gpu | EvalDevice::Auto if bitset_catalog.masks().is_empty() => {
            info!("GPU count-first pruning skipped because the effective catalog is empty");
            Ok(GpuCountFirstInitialization {
                engine: None,
                initialization_ms: None,
            })
        }
        EvalDevice::Gpu | EvalDevice::Auto => {
            let init_start = Instant::now();
            match GpuCountFirstEngine::new(
                bitset_catalog,
                eval_ctx.trade_gate_bitset(),
                eval_ctx.target().len(),
            ) {
                Ok(engine) => {
                    let init_ms = (init_start.elapsed().as_secs_f32() * 1000.0).round() as u64;
                    info!(
                        adapter = %engine.adapter_name(),
                        backend = %engine.backend(),
                        chunk_combos = %format_int(engine.chunk_combos() as u64),
                        workgroup_size = engine.workgroup_size(),
                        initialization_ms = %format_int(init_ms as u128),
                        "GPU count-first pruning initialized"
                    );
                    Ok(GpuCountFirstInitialization {
                        engine: Some(engine),
                        initialization_ms: Some(init_ms),
                    })
                }
                Err(error) if eval_device == EvalDevice::Gpu => Err(error)
                    .context("--eval-device gpu requires a compatible GPU count-first backend"),
                Err(error) => {
                    let init_ms = (init_start.elapsed().as_secs_f32() * 1000.0).round() as u64;
                    warn!(
                        ?error,
                        initialization_ms = %format_int(init_ms as u128),
                        "GPU count-first pruning unavailable; auto mode will use the CPU path"
                    );
                    Ok(GpuCountFirstInitialization {
                        engine: None,
                        initialization_ms: None,
                    })
                }
            }
        }
    }
}

pub(super) struct GpuCountFirstResponse {
    pub(super) batch: PreparedCombinationBatch,
    pub(super) result: std::result::Result<GpuCountBatch, String>,
    pub(super) elapsed_secs: f32,
}

pub(super) struct GpuCountFirstApplyContext<'a> {
    pub(super) engine_info: &'a GpuCountFirstEngineInfo,
    pub(super) verbose: bool,
    pub(super) telemetry: &'a mut GpuCountFirstTelemetryAccumulator,
}

#[derive(Debug, Clone)]
pub(super) struct GpuUnderMinProof {
    position: usize,
    stat: StatSummary,
}

impl GpuUnderMinProof {
    pub(super) fn position(&self) -> usize {
        self.position
    }

    pub(super) fn stat(&self) -> &StatSummary {
        &self.stat
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct GpuUnderMinProofs {
    batch_len: Option<usize>,
    proofs: Vec<GpuUnderMinProof>,
}

impl GpuUnderMinProofs {
    pub(super) fn clear(&mut self) {
        self.batch_len = None;
        self.proofs.clear();
    }

    pub(super) fn reset_for_batch(&mut self, batch_len: usize) {
        self.batch_len = Some(batch_len);
        self.proofs.clear();
    }

    pub(super) fn push(&mut self, position: usize, stat: StatSummary) {
        debug_assert!(
            self.proofs
                .last()
                .is_none_or(|previous| previous.position < position),
            "GPU under-min proofs must be appended in ascending batch order"
        );
        self.proofs.push(GpuUnderMinProof { position, stat });
    }

    pub(super) fn is_counted_for(&self, batch_len: usize) -> bool {
        self.batch_len == Some(batch_len)
    }

    pub(super) fn len(&self) -> usize {
        self.proofs.len()
    }

    pub(super) fn proofs_in_range(&self, start: usize, end: usize) -> &[GpuUnderMinProof] {
        if start >= end || self.proofs.is_empty() {
            return &[];
        }
        let lower = self.proofs.partition_point(|proof| proof.position < start);
        let upper = self.proofs[lower..].partition_point(|proof| proof.position < end) + lower;
        &self.proofs[lower..upper]
    }

    #[cfg(test)]
    fn get(&self, position: usize) -> Option<&StatSummary> {
        self.proofs
            .binary_search_by_key(&position, |proof| proof.position)
            .ok()
            .map(|idx| &self.proofs[idx].stat)
    }
}

pub(super) fn apply_gpu_count_first_result(
    batch: &[IndexCombination],
    result: &GpuCountBatch,
    elapsed_secs: f32,
    min_sample_size: usize,
    gpu_under_min: &mut GpuUnderMinProofs,
    context: GpuCountFirstApplyContext<'_>,
) {
    let GpuCountFirstApplyContext {
        engine_info,
        verbose,
        telemetry,
    } = context;
    let gpu_total_ms = (elapsed_secs * 1000.0).round() as u64;
    gpu_under_min.reset_for_batch(batch.len());
    let mut rejected = 0usize;
    for (position, count) in result.positions.iter().zip(result.counts.iter()) {
        if count.gated_hits < min_sample_size {
            let position = *position as usize;
            let mut stat = StatSummary::under_min(batch[position].len(), count.gated_hits);
            stat.mask_hits = count.mask_hits;
            gpu_under_min.push(position, stat);
            rejected += 1;
        }
    }
    telemetry.record_with_info(engine_info, &result.metrics, rejected, gpu_total_ms);
    if verbose {
        info!(
            device = "gpu",
            adapter = %engine_info.adapter_name,
            backend = %engine_info.backend,
            checked = %format_int(result.metrics.device_combos as u64),
            under_min = %format_int(rejected as u64),
            chunks = %format_int(result.metrics.chunks as u64),
            chunk_combos = %format_int(engine_info.chunk_combos as u64),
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
            total_ms = %format_int(gpu_total_ms),
            "GPU count-first batch completed"
        );
    }
}

pub(super) struct GpuCountFirstWorker {
    request_tx: Option<mpsc::SyncSender<PreparedCombinationBatch>>,
    response_rx: mpsc::Receiver<GpuCountFirstResponse>,
    handle: Option<thread::JoinHandle<()>>,
    pub(super) info: GpuCountFirstEngineInfo,
}

impl GpuCountFirstWorker {
    pub(super) fn start(mut engine: GpuCountFirstEngine) -> Result<Self> {
        let info = GpuCountFirstEngineInfo::from_engine(&engine);
        let (request_tx, request_rx) = mpsc::sync_channel::<PreparedCombinationBatch>(1);
        let (response_tx, response_rx) = mpsc::sync_channel::<GpuCountFirstResponse>(1);
        let handle = thread::Builder::new()
            .name("gpu-count-first".to_string())
            .spawn(move || {
                while let Ok(batch) = request_rx.recv() {
                    let started = Instant::now();
                    let result = engine
                        .count_batch(batch.batch(), batch.prune_flags())
                        .map_err(|error| format!("{error:#}"));
                    let response = GpuCountFirstResponse {
                        batch,
                        result,
                        elapsed_secs: started.elapsed().as_secs_f32(),
                    };
                    if response_tx.send(response).is_err() {
                        break;
                    }
                }
            })
            .context("failed to spawn gpu-count-first worker")?;
        Ok(Self {
            request_tx: Some(request_tx),
            response_rx,
            handle: Some(handle),
            info,
        })
    }

    pub(super) fn submit(&self, batch: PreparedCombinationBatch) -> Result<()> {
        let tx = self
            .request_tx
            .as_ref()
            .context("GPU count-first worker has already stopped")?;
        tx.send(batch)
            .map_err(|_| anyhow!("GPU count-first worker stopped before accepting a batch"))
    }

    pub(super) fn receive(&self) -> Result<GpuCountFirstResponse> {
        self.response_rx
            .recv()
            .context("GPU count-first worker stopped before returning a batch")
    }

    pub(super) fn finish(&mut self) -> Result<()> {
        self.request_tx.take();
        if let Some(handle) = self.handle.take() {
            handle
                .join()
                .map_err(|_| anyhow!("GPU count-first worker panicked"))?;
        }
        Ok(())
    }
}

impl Drop for GpuCountFirstWorker {
    fn drop(&mut self) {
        self.request_tx.take();
        // `finish` is the checked shutdown path once the orchestrator has
        // drained all responses. Drop can run during error unwinding with a
        // response still buffered; joining here could block forever while the
        // worker waits for the receiver to be dropped. Detaching lets the
        // channel close and the worker exit naturally.
        drop(self.handle.take());
    }
}

#[cfg(test)]
mod tests {
    use smallvec::smallvec;

    use crate::device::{DeviceCount, GpuBatchMetrics, GpuCountBatch};

    use super::*;

    #[test]
    fn gpu_result_application_records_under_min_stats_and_telemetry() {
        let batch = vec![smallvec![1usize, 2], smallvec![3], smallvec![4, 5, 6]];
        let result = GpuCountBatch {
            positions: vec![0, 2],
            counts: vec![
                DeviceCount {
                    mask_hits: 11,
                    gated_hits: 3,
                },
                DeviceCount {
                    mask_hits: 29,
                    gated_hits: 8,
                },
            ],
            metrics: GpuBatchMetrics {
                chunks: 1,
                device_combos: 2,
                workgroups: 4,
                invocations: 512,
                words_per_mask: 2,
                upload_bytes: 128,
                output_bytes: 64,
                buffer_reuse_hits: 1,
                buffer_reallocations: 0,
                pack_ms: 2,
                upload_ms: 3,
                gpu_ms: 5,
                readback_ms: 7,
            },
        };
        let engine_info = GpuCountFirstEngineInfo {
            adapter_name: "test-adapter".to_string(),
            backend: "test-backend".to_string(),
            chunk_combos: 1024,
            workgroup_size: 128,
        };
        let mut telemetry = GpuCountFirstTelemetryAccumulator::default();
        let mut gpu_under_min = GpuUnderMinProofs::default();

        apply_gpu_count_first_result(
            &batch,
            &result,
            0.017,
            5,
            &mut gpu_under_min,
            GpuCountFirstApplyContext {
                engine_info: &engine_info,
                verbose: false,
                telemetry: &mut telemetry,
            },
        );

        assert!(gpu_under_min.is_counted_for(batch.len()));
        assert_eq!(gpu_under_min.len(), 1);
        let rejected = gpu_under_min
            .get(0)
            .expect("position 0 should be rejected by GPU count-first");
        assert_eq!(rejected.total_bars, 3);
        assert_eq!(rejected.mask_hits, 11);
        assert!(gpu_under_min.get(1).is_none());
        assert!(gpu_under_min.get(2).is_none());

        let summary = telemetry.summary();
        assert!(summary.active);
        assert_eq!(summary.completed_batches, 1);
        assert_eq!(summary.device_combos, 2);
        assert_eq!(summary.under_min_rejections, 1);
        assert_eq!(summary.total_ms, 17);
    }
}
