use crate::combinator::IndexCombination;
use smallvec::SmallVec;

/// Compact bitset mask for one runtime predicate.
///
/// Bits map directly to the adapter's row order. The runtime never interprets
/// rows; it only intersects masks and returns row indexes back to the adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeBitsetMask {
    words: Vec<u64>,
    len: usize,
    support: usize,
}

impl RuntimeBitsetMask {
    pub fn from_bools(values: &[bool]) -> Self {
        Self::from_bool_iter(values.iter().copied())
    }

    /// Build a mask from an iterator without requiring a temporary `Vec<bool>`.
    pub fn from_bool_iter(values: impl IntoIterator<Item = bool>) -> Self {
        let mut words = Vec::new();
        let mut len = 0_usize;
        let mut support = 0_usize;
        for (idx, value) in values.into_iter().enumerate() {
            len = idx + 1;
            if idx / 64 == words.len() {
                words.push(0_u64);
            }
            if value {
                words[idx / 64] |= 1_u64 << (idx % 64);
                support += 1;
            }
        }
        Self {
            words,
            len,
            support,
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn support(&self) -> usize {
        self.support
    }

    pub fn words(&self) -> &[u64] {
        &self.words
    }
}

/// Predicate masks for count-first filtering and selected-row lookup.
#[derive(Clone, Debug)]
pub struct RuntimeMaskSet {
    masks: Vec<RuntimeBitsetMask>,
    row_count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuntimeIntersectionCount {
    /// Count observed before the gate decision was known.
    ///
    /// This is exact for full scans, but early-exit helpers may return a
    /// threshold count or a safe upper bound when that is enough to decide
    /// whether the support floor passed. Callers should use `reached_min` for
    /// gating and only treat `count` as exact when they chose a full-count API.
    pub count: usize,
    pub reached_min: bool,
}

impl RuntimeMaskSet {
    pub fn new(masks: Vec<RuntimeBitsetMask>, row_count: usize) -> anyhow::Result<Self> {
        for (idx, mask) in masks.iter().enumerate() {
            if mask.len() != row_count {
                anyhow::bail!(
                    "runtime mask {idx} has {} rows but catalog row count is {row_count}",
                    mask.len()
                );
            }
        }
        Ok(Self { masks, row_count })
    }

    pub fn masks(&self) -> &[RuntimeBitsetMask] {
        &self.masks
    }

    pub fn row_count(&self) -> usize {
        self.row_count
    }

    pub fn intersection_count(&self, combo: &IndexCombination) -> usize {
        self.intersection_count_for_indexes(combo.as_slice())
    }

    pub fn intersection_count_until_min(
        &self,
        combo: &IndexCombination,
        min_count: usize,
    ) -> RuntimeIntersectionCount {
        self.intersection_count_until_min_for_indexes(combo.as_slice(), min_count)
    }

    pub fn intersection_count_for_indexes(&self, indexes: &[usize]) -> usize {
        if indexes.is_empty() || self.row_count == 0 {
            return 0;
        }
        self.scan_indexes(indexes, None)
    }

    pub fn intersection_count_until_min_for_indexes(
        &self,
        indexes: &[usize],
        min_count: usize,
    ) -> RuntimeIntersectionCount {
        if min_count == 0 {
            return RuntimeIntersectionCount {
                count: 0,
                reached_min: true,
            };
        }
        if indexes.is_empty() || self.row_count == 0 {
            return RuntimeIntersectionCount {
                count: 0,
                reached_min: false,
            };
        }
        self.scan_indexes_until_min(indexes, min_count)
    }

    pub fn intersection_indices(
        &self,
        combo: &IndexCombination,
        scratch: &mut Vec<usize>,
    ) -> usize {
        self.intersection_indices_for_indexes(combo.as_slice(), scratch)
    }

    pub fn intersection_indices_for_indexes(
        &self,
        indexes: &[usize],
        scratch: &mut Vec<usize>,
    ) -> usize {
        scratch.clear();
        if indexes.is_empty() || self.row_count == 0 {
            return 0;
        }
        self.scan_indexes(indexes, Some(scratch))
    }

    pub fn intersection_indices_if_min(
        &self,
        combo: &IndexCombination,
        min_count: usize,
        scratch: &mut Vec<usize>,
    ) -> RuntimeIntersectionCount {
        self.intersection_indices_if_min_for_indexes(combo.as_slice(), min_count, scratch)
    }

    pub fn intersection_indices_if_min_for_indexes(
        &self,
        indexes: &[usize],
        min_count: usize,
        scratch: &mut Vec<usize>,
    ) -> RuntimeIntersectionCount {
        scratch.clear();
        let gate = self.intersection_count_until_min_for_indexes(indexes, min_count);
        if !gate.reached_min {
            return gate;
        }
        let count = self.intersection_indices_for_indexes(indexes, scratch);
        RuntimeIntersectionCount {
            count,
            reached_min: true,
        }
    }

    pub fn intersection_indices_with_support_floor(
        &self,
        combo: &IndexCombination,
        min_count: usize,
        scratch: &mut Vec<usize>,
    ) -> RuntimeIntersectionCount {
        self.intersection_indices_with_support_floor_for_indexes(
            combo.as_slice(),
            min_count,
            scratch,
        )
    }

    pub fn intersection_indices_with_support_floor_for_indexes(
        &self,
        indexes: &[usize],
        min_count: usize,
        scratch: &mut Vec<usize>,
    ) -> RuntimeIntersectionCount {
        scratch.clear();
        if indexes.is_empty() || self.row_count == 0 {
            return RuntimeIntersectionCount {
                count: 0,
                reached_min: min_count == 0,
            };
        }
        let Some(masks) = self.sorted_masks(indexes) else {
            return RuntimeIntersectionCount {
                count: 0,
                reached_min: false,
            };
        };
        let smallest_support = masks.first().map(|mask| mask.support()).unwrap_or(0);
        if smallest_support < min_count {
            return RuntimeIntersectionCount {
                count: smallest_support,
                reached_min: false,
            };
        }
        let count = self.scan_sorted_masks(&masks, Some(scratch));
        RuntimeIntersectionCount {
            count,
            reached_min: count >= min_count,
        }
    }

    fn scan_indexes(&self, indexes: &[usize], hits: Option<&mut Vec<usize>>) -> usize {
        let Some(masks) = self.sorted_masks(indexes) else {
            return 0;
        };
        self.scan_sorted_masks(&masks, hits)
    }

    fn scan_sorted_masks(
        &self,
        masks: &[&RuntimeBitsetMask],
        mut hits: Option<&mut Vec<usize>>,
    ) -> usize {
        let word_len = self.row_count.div_ceil(64);
        let mut total = 0_usize;
        for word_idx in 0..word_len {
            let mut word = u64::MAX;
            for mask in masks {
                word &= mask.words()[word_idx];
            }
            if word_idx + 1 == word_len {
                word &= trailing_mask(self.row_count);
            }
            total += word.count_ones() as usize;
            if let Some(output) = hits.as_deref_mut() {
                let mut remaining = word;
                while remaining != 0 {
                    let bit = remaining.trailing_zeros() as usize;
                    output.push(word_idx * 64 + bit);
                    remaining &= remaining - 1;
                }
            }
        }
        total
    }

    fn scan_indexes_until_min(
        &self,
        indexes: &[usize],
        min_count: usize,
    ) -> RuntimeIntersectionCount {
        let Some(masks) = self.sorted_masks(indexes) else {
            return RuntimeIntersectionCount {
                count: 0,
                reached_min: false,
            };
        };

        let word_len = self.row_count.div_ceil(64);
        let mut total = 0_usize;
        for word_idx in 0..word_len {
            let mut word = u64::MAX;
            for mask in &masks {
                word &= mask.words()[word_idx];
            }
            if word_idx + 1 == word_len {
                word &= trailing_mask(self.row_count);
            }
            total += word.count_ones() as usize;
            if total >= min_count {
                return RuntimeIntersectionCount {
                    count: total,
                    reached_min: true,
                };
            }
        }
        RuntimeIntersectionCount {
            count: total,
            reached_min: false,
        }
    }

    fn sorted_masks(&self, indexes: &[usize]) -> Option<SmallVec<[&RuntimeBitsetMask; 8]>> {
        let mut masks = SmallVec::<[&RuntimeBitsetMask; 8]>::new();
        for idx in indexes {
            masks.push(self.masks.get(*idx)?);
        }
        masks.sort_by_key(|mask| mask.support());
        Some(masks)
    }
}

fn trailing_mask(len: usize) -> u64 {
    let rem = len % 64;
    if rem == 0 {
        u64::MAX
    } else {
        (1_u64 << rem) - 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_masks_count_and_emit_intersection_hits() {
        let masks = RuntimeMaskSet::new(
            vec![
                RuntimeBitsetMask::from_bools(&[true, true, false, true, false]),
                RuntimeBitsetMask::from_bools(&[true, false, true, true, false]),
            ],
            5,
        )
        .expect("valid masks");
        let combo = IndexCombination::from_vec(vec![0, 1]);
        let mut hits = Vec::new();

        assert_eq!(masks.intersection_count(&combo), 2);
        assert_eq!(masks.intersection_indices(&combo, &mut hits), 2);
        assert_eq!(hits, vec![0, 3]);
    }

    #[test]
    fn runtime_masks_scan_plain_index_slices() {
        let masks = RuntimeMaskSet::new(
            vec![
                RuntimeBitsetMask::from_bools(&[true, true, true, false]),
                RuntimeBitsetMask::from_bools(&[false, true, true, false]),
                RuntimeBitsetMask::from_bools(&[true, false, true, true]),
            ],
            4,
        )
        .expect("valid masks");
        let mut hits = Vec::new();

        assert_eq!(masks.intersection_count_for_indexes(&[0, 1, 2]), 1);
        assert_eq!(
            masks.intersection_indices_for_indexes(&[0, 1, 2], &mut hits),
            1
        );
        assert_eq!(hits, vec![2]);
    }

    #[test]
    fn runtime_masks_count_until_min_and_collect_only_when_reached() {
        let masks = RuntimeMaskSet::new(
            vec![
                RuntimeBitsetMask::from_bools(&[true, true, true, false, true]),
                RuntimeBitsetMask::from_bools(&[false, true, true, false, true]),
            ],
            5,
        )
        .expect("valid masks");
        let combo = IndexCombination::from_vec(vec![0, 1]);
        let mut hits = vec![99];

        let under_min = masks.intersection_indices_if_min(&combo, 4, &mut hits);
        assert_eq!(
            under_min,
            RuntimeIntersectionCount {
                count: 3,
                reached_min: false,
            }
        );
        assert!(hits.is_empty());

        let reached = masks.intersection_indices_if_min(&combo, 3, &mut hits);
        assert_eq!(
            reached,
            RuntimeIntersectionCount {
                count: 3,
                reached_min: true,
            }
        );
        assert_eq!(hits, vec![1, 2, 4]);
    }

    #[test]
    fn runtime_masks_support_floor_collects_in_one_materialization_pass() {
        let masks = RuntimeMaskSet::new(
            vec![
                RuntimeBitsetMask::from_bools(&[true, true, true, false, true]),
                RuntimeBitsetMask::from_bools(&[false, true, true, false, true]),
            ],
            5,
        )
        .expect("valid masks");
        let combo = IndexCombination::from_vec(vec![0, 1]);
        let mut hits = Vec::new();

        let reached = masks.intersection_indices_with_support_floor(&combo, 3, &mut hits);
        assert_eq!(
            reached,
            RuntimeIntersectionCount {
                count: 3,
                reached_min: true,
            }
        );
        assert_eq!(hits, vec![1, 2, 4]);

        let under_min = masks.intersection_indices_with_support_floor(&combo, 4, &mut hits);
        assert_eq!(
            under_min,
            RuntimeIntersectionCount {
                count: 3,
                reached_min: false,
            }
        );
        assert!(hits.is_empty());
    }

    #[test]
    fn runtime_masks_support_floor_rejects_on_single_mask_support_before_intersection() {
        let masks = RuntimeMaskSet::new(
            vec![
                RuntimeBitsetMask::from_bools(&[true, true, false, false, false]),
                RuntimeBitsetMask::from_bools(&[false, false, true, true, true]),
            ],
            5,
        )
        .expect("valid masks");
        let combo = IndexCombination::from_vec(vec![0, 1]);
        let mut hits = vec![99];

        let under_min = masks.intersection_indices_with_support_floor(&combo, 3, &mut hits);
        assert_eq!(
            under_min,
            RuntimeIntersectionCount {
                count: 2,
                reached_min: false,
            }
        );
        assert!(hits.is_empty());
    }

    #[test]
    fn runtime_mask_builds_from_iter_without_temp_slice() {
        let mask = RuntimeBitsetMask::from_bool_iter((0..130).map(|idx| idx % 10 == 0));

        assert_eq!(mask.len(), 130);
        assert_eq!(mask.support(), 13);
        assert_eq!(mask.words().len(), 3);
    }
}
