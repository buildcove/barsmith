use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
use std::time::Instant;

use rayon::ThreadPool;
use rayon::prelude::*;

use crate::combinator::{IndexCombination, IndexCombinationBatcher};
use crate::progress::PlannedProgressCursor;
use crate::subset_pruning::SubsetPruningCache;

const PARALLEL_PRUNE_COUNT_MIN_FLAGS: usize = 65_536;

pub(super) trait BatchPreparationRules: Sync {
    fn has_run_policy_exclusions(&self) -> bool;
    fn respects_run_policy(&self, indices: &[usize]) -> bool;
    fn respects_scalar_bounds(&self, indices: &[usize]) -> bool;
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PreparedBatchMetadata {
    pub(super) start_offset: u64,
    pub(super) enumerated_count: usize,
    pub(super) enum_secs: f32,
    pub(super) subset_secs: f32,
    pub(super) struct_secs: f32,
    pub(super) filter_secs: f32,
    pub(super) pruned_count: usize,
    pub(super) policy_skipped: usize,
}

pub(super) struct BatchPreparationContext<'a> {
    pub(super) pool: &'a ThreadPool,
    pub(super) subset_cache: Option<&'a SubsetPruningCache>,
    pub(super) required_feature_mask: Option<&'a [bool]>,
}

pub(super) struct BatchPreparationBuffers<'a> {
    pub(super) combinations: &'a mut Vec<IndexCombination>,
    pub(super) prune_flags: &'a mut Vec<u8>,
}

pub(super) struct BatchPreparationStorage {
    combinations: Vec<IndexCombination>,
    prune_flags: Vec<u8>,
}

impl BatchPreparationStorage {
    pub(super) fn with_capacity(capacity: usize) -> Self {
        Self {
            combinations: Vec::with_capacity(capacity),
            prune_flags: Vec::with_capacity(capacity),
        }
    }

    pub(super) fn as_buffers(&mut self) -> BatchPreparationBuffers<'_> {
        BatchPreparationBuffers {
            combinations: &mut self.combinations,
            prune_flags: &mut self.prune_flags,
        }
    }
}

pub(super) struct PreparedCombinationBatch {
    pub(super) metadata: PreparedBatchMetadata,
    storage: BatchPreparationStorage,
}

impl PreparedCombinationBatch {
    pub(super) fn new(metadata: PreparedBatchMetadata, storage: BatchPreparationStorage) -> Self {
        Self { metadata, storage }
    }

    pub(super) fn batch(&self) -> &[IndexCombination] {
        &self.storage.combinations
    }

    pub(super) fn prune_flags(&self) -> &[u8] {
        &self.storage.prune_flags
    }

    pub(super) fn into_storage(self) -> BatchPreparationStorage {
        self.storage
    }
}

pub(super) fn prepare_combination_batch<R>(
    rules: &R,
    batcher: &mut IndexCombinationBatcher,
    planned_progress: &mut PlannedProgressCursor,
    requested_batch_size: usize,
    context: BatchPreparationContext<'_>,
    buffers: BatchPreparationBuffers<'_>,
) -> Option<PreparedBatchMetadata>
where
    R: BatchPreparationRules + ?Sized,
{
    let BatchPreparationContext {
        pool,
        subset_cache,
        required_feature_mask,
    } = context;
    let BatchPreparationBuffers {
        combinations: batch_buffer,
        prune_flags,
    } = buffers;

    // Planned enumeration can run ahead of durable progress. The committed
    // tracker advances only after the writer accepts a batch.
    let start_offset = planned_progress.planned() as u64;
    let next_batch_size = planned_progress.next_batch_size(requested_batch_size);
    if next_batch_size == 0 {
        return None;
    }

    let enum_start = Instant::now();
    if !batcher.fill_batch(batch_buffer, next_batch_size) {
        return None;
    }
    let enum_secs = enum_start.elapsed().as_secs_f32();
    let enumerated_count = batch_buffer.len();
    planned_progress.record_planned_batch(enumerated_count);

    // Use bytes rather than Vec<bool> here; avoiding bit packing matters in
    // this hot filter loop.
    prune_flags.clear();
    prune_flags.resize(batch_buffer.len(), 0);

    let subset_start = Instant::now();
    if let Some(cache) = subset_cache {
        let snapshot = cache.view();
        pool.install(|| {
            prune_flags
                .par_iter_mut()
                .zip(batch_buffer.par_iter())
                .for_each(|(flag, indices)| {
                    let depth = indices.len();
                    if depth < 3 {
                        return;
                    }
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
                })
        });
    }
    let subset_secs = subset_start.elapsed().as_secs_f32();

    let struct_start = Instant::now();
    let policy_skip_count = AtomicUsize::new(0);
    if !batch_buffer.is_empty() {
        let track_policy_skips = rules.has_run_policy_exclusions();
        pool.install(|| {
            prune_flags
                .par_iter_mut()
                .zip(batch_buffer.par_iter())
                .for_each(|(flag, indices)| {
                    let respects_run_policy = if track_policy_skips {
                        let respects = rules.respects_run_policy(indices);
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
                    if let Some(mask) = required_feature_mask {
                        if !indices.iter().any(|&idx| idx < mask.len() && mask[idx]) {
                            *flag = 1;
                            return;
                        }
                    }
                    if !respects_run_policy {
                        *flag = 1;
                        return;
                    }
                    if !rules.respects_scalar_bounds(indices) {
                        *flag = 1;
                    }
                })
        });
    }
    let struct_secs = struct_start.elapsed().as_secs_f32();
    let filter_secs = subset_secs + struct_secs;
    let pruned_count = count_pruned_flags(pool, prune_flags);
    let policy_skipped = policy_skip_count.load(AtomicOrdering::Relaxed);

    Some(PreparedBatchMetadata {
        start_offset,
        enumerated_count,
        enum_secs,
        subset_secs,
        struct_secs,
        filter_secs,
        pruned_count,
        policy_skipped,
    })
}

pub(super) fn prepare_owned_combination_batch<R>(
    rules: &R,
    batcher: &mut IndexCombinationBatcher,
    planned_progress: &mut PlannedProgressCursor,
    requested_batch_size: usize,
    context: BatchPreparationContext<'_>,
    mut storage: BatchPreparationStorage,
) -> Option<PreparedCombinationBatch>
where
    R: BatchPreparationRules + ?Sized,
{
    let metadata = prepare_combination_batch(
        rules,
        batcher,
        planned_progress,
        requested_batch_size,
        context,
        storage.as_buffers(),
    )?;
    Some(PreparedCombinationBatch::new(metadata, storage))
}

fn count_pruned_flags(pool: &ThreadPool, prune_flags: &[u8]) -> usize {
    if prune_flags.len() < PARALLEL_PRUNE_COUNT_MIN_FLAGS {
        return count_pruned_flags_serial(prune_flags);
    }

    let worker_count = pool.install(rayon::current_num_threads);
    if worker_count <= 1 {
        return count_pruned_flags_serial(prune_flags);
    }

    pool.install(|| prune_flags.par_iter().filter(|&&value| value != 0).count())
}

fn count_pruned_flags_serial(prune_flags: &[u8]) -> usize {
    prune_flags.iter().filter(|&&value| value != 0).count()
}

#[cfg(test)]
mod tests {
    use rayon::ThreadPoolBuilder;

    use super::*;
    use crate::combinator::{FeaturePools, IndexCombinationBatcher};
    use crate::feature::FeatureDescriptor;
    use crate::progress::PlannedProgressCursor;

    struct TestRules;

    impl BatchPreparationRules for TestRules {
        fn has_run_policy_exclusions(&self) -> bool {
            true
        }

        fn respects_run_policy(&self, indices: &[usize]) -> bool {
            !indices.contains(&3)
        }

        fn respects_scalar_bounds(&self, indices: &[usize]) -> bool {
            !(indices.contains(&0) && indices.contains(&2))
        }
    }

    #[test]
    fn preparation_stage_applies_required_policy_and_structural_pruning() {
        let features = FeaturePools::new(
            (0..4)
                .map(|idx| FeatureDescriptor::boolean(&format!("f{idx}"), "test"))
                .collect(),
        );
        let mut batcher = IndexCombinationBatcher::new(&features, 2, 0);
        let mut planned_progress = PlannedProgressCursor::for_test(0, None);
        let pool = ThreadPoolBuilder::new().num_threads(2).build().unwrap();
        let mut storage = BatchPreparationStorage::with_capacity(10);
        let required_feature_mask = [true, false, false, false];

        let metadata = prepare_combination_batch(
            &TestRules,
            &mut batcher,
            &mut planned_progress,
            10,
            BatchPreparationContext {
                pool: &pool,
                subset_cache: None,
                required_feature_mask: Some(&required_feature_mask),
            },
            storage.as_buffers(),
        )
        .expect("batch should be prepared");

        assert_eq!(metadata.start_offset, 0);
        assert_eq!(metadata.enumerated_count, 10);
        assert_eq!(metadata.policy_skipped, 4);
        assert_eq!(metadata.pruned_count, 8);
        assert_eq!(planned_progress.planned(), 10);
        assert_eq!(
            storage
                .prune_flags
                .iter()
                .filter(|&&flag| flag != 0)
                .count(),
            8
        );
    }

    #[test]
    fn pruned_flag_count_matches_serial_count_for_small_and_large_batches() {
        let pool = ThreadPoolBuilder::new().num_threads(2).build().unwrap();

        let small_flags = [0, 1, 0, 2, 1, 0];
        assert_eq!(count_pruned_flags(&pool, &small_flags), 3);

        let mut large_flags = vec![0; PARALLEL_PRUNE_COUNT_MIN_FLAGS + 17];
        for idx in (0..large_flags.len()).step_by(7) {
            large_flags[idx] = 1;
        }

        let expected = count_pruned_flags_serial(&large_flags);
        assert_eq!(count_pruned_flags(&pool, &large_flags), expected);
    }
}
