use anyhow::Result;

use crate::bitset::{BitsetCatalog, BitsetMask};
use crate::combinator::IndexCombination;
use crate::device::GpuCountFirstEngine;
use crate::search_runtime::RuntimeMaskSet;

/// Count-first GPU wrapper for adapters that use the domain-neutral runtime.
///
/// The GPU path only decides whether a predicate combination can satisfy a
/// monotonic support floor. Adapters still run their authoritative scoring path
/// on CPU for candidates that survive the count-first gate.
pub struct RuntimeGpuCountFirstEngine {
    inner: GpuCountFirstEngine,
}

#[derive(Debug, Clone)]
pub struct RuntimeGpuCountBatch {
    pub positions: Vec<u32>,
    pub counts: Vec<RuntimeDeviceCount>,
    pub metrics: RuntimeGpuBatchMetrics,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeDeviceCount {
    pub mask_hits: usize,
    pub gated_hits: usize,
}

#[derive(Debug, Clone, Default)]
pub struct RuntimeGpuBatchMetrics {
    pub chunks: usize,
    pub device_combos: usize,
    pub workgroups: usize,
    pub invocations: usize,
    pub words_per_mask: usize,
    pub upload_bytes: u64,
    pub output_bytes: u64,
    pub buffer_reuse_hits: usize,
    pub buffer_reallocations: usize,
    pub pack_ms: u64,
    pub upload_ms: u64,
    pub gpu_ms: u64,
    pub readback_ms: u64,
}

impl RuntimeGpuCountFirstEngine {
    pub fn new(masks: &RuntimeMaskSet) -> Result<Self> {
        let catalog = runtime_catalog(masks);
        let inner = GpuCountFirstEngine::new(&catalog, None, masks.row_count())?;
        Ok(Self { inner })
    }

    pub fn adapter_name(&self) -> &str {
        self.inner.adapter_name()
    }

    pub fn backend(&self) -> &str {
        self.inner.backend()
    }

    pub fn chunk_combos(&self) -> usize {
        self.inner.chunk_combos()
    }

    pub fn workgroup_size(&self) -> u32 {
        self.inner.workgroup_size()
    }

    pub fn count_batch(
        &mut self,
        batch: &[IndexCombination],
        prune_flags: &[u8],
    ) -> Result<RuntimeGpuCountBatch> {
        let output = self.inner.count_batch(batch, prune_flags)?;
        Ok(RuntimeGpuCountBatch {
            positions: output.positions,
            counts: output
                .counts
                .into_iter()
                .map(|count| RuntimeDeviceCount {
                    mask_hits: count.mask_hits,
                    gated_hits: count.gated_hits,
                })
                .collect(),
            metrics: RuntimeGpuBatchMetrics {
                chunks: output.metrics.chunks,
                device_combos: output.metrics.device_combos,
                workgroups: output.metrics.workgroups,
                invocations: output.metrics.invocations,
                words_per_mask: output.metrics.words_per_mask,
                upload_bytes: output.metrics.upload_bytes,
                output_bytes: output.metrics.output_bytes,
                buffer_reuse_hits: output.metrics.buffer_reuse_hits,
                buffer_reallocations: output.metrics.buffer_reallocations,
                pack_ms: output.metrics.pack_ms,
                upload_ms: output.metrics.upload_ms,
                gpu_ms: output.metrics.gpu_ms,
                readback_ms: output.metrics.readback_ms,
            },
        })
    }
}

fn runtime_catalog(masks: &RuntimeMaskSet) -> BitsetCatalog {
    let bitsets = masks
        .masks()
        .iter()
        .map(|mask| {
            BitsetMask::from_runtime_words(mask.words().to_vec(), mask.len(), mask.support())
        })
        .collect::<Vec<_>>();
    let name_to_index = (0..bitsets.len())
        .map(|idx| (idx.to_string(), idx))
        .collect();
    BitsetCatalog::new(bitsets, name_to_index)
}
