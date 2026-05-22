use std::collections::HashSet;

use crate::combinator::{FeaturePools, IndexCombinationBatcher, total_combinations};
use crate::feature::FeatureDescriptor;

/// Runtime predicate metadata used by domain adapters.
///
/// The shared runtime only needs stable IDs and display labels. Domain crates
/// decide how each predicate is evaluated and what a selected row means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimePredicate {
    pub id: String,
    pub display: String,
}

impl RuntimePredicate {
    pub fn new(id: impl Into<String>, display: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            display: display.into(),
        }
    }
}

/// Ordered predicate catalog with Barsmith's deterministic combination order.
#[derive(Clone, Debug)]
pub struct SearchCatalog {
    predicates: Vec<RuntimePredicate>,
    pools: FeaturePools,
}

impl SearchCatalog {
    /// Build a catalog when the caller has already guaranteed unique IDs.
    ///
    /// Prefer `try_new` at adapter boundaries where user or strategy-owned
    /// feature catalogs may contain accidental duplicates.
    pub fn new(predicates: Vec<RuntimePredicate>) -> Self {
        Self::try_new(predicates).expect("runtime predicate IDs must be unique")
    }

    /// Build a catalog and reject duplicate predicate IDs.
    pub fn try_new(predicates: Vec<RuntimePredicate>) -> anyhow::Result<Self> {
        let mut seen = HashSet::with_capacity(predicates.len());
        for predicate in &predicates {
            if !seen.insert(predicate.id.as_str()) {
                anyhow::bail!("duplicate runtime predicate ID `{}`", predicate.id);
            }
        }
        let descriptors = predicates
            .iter()
            .map(|predicate| FeatureDescriptor::boolean(&predicate.id, &predicate.display))
            .collect();
        Ok(Self {
            predicates,
            pools: FeaturePools::new(descriptors),
        })
    }

    pub fn predicates(&self) -> &[RuntimePredicate] {
        &self.predicates
    }

    pub fn predicate_count(&self) -> usize {
        self.predicates.len()
    }

    pub fn total_combinations(&self, max_depth: usize) -> u128 {
        total_combinations(self.predicates.len(), max_depth)
    }

    pub fn batcher(&self, max_depth: usize, start_offset: u64) -> IndexCombinationBatcher {
        IndexCombinationBatcher::new(&self.pools, max_depth, start_offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_uses_public_combination_batcher() {
        let catalog = SearchCatalog::new(vec![
            RuntimePredicate::new("a", "A"),
            RuntimePredicate::new("b", "B"),
            RuntimePredicate::new("c", "C"),
        ]);
        let mut batcher = catalog.batcher(2, 0);
        let batch = batcher.next_batch(4).expect("batch");

        assert_eq!(catalog.total_combinations(2), 6);
        assert_eq!(batch[0].as_slice(), &[0]);
        assert_eq!(batch[3].as_slice(), &[0, 1]);
    }

    #[test]
    fn catalog_rejects_duplicate_predicate_ids() {
        let error = SearchCatalog::try_new(vec![
            RuntimePredicate::new("a", "A"),
            RuntimePredicate::new("a", "Duplicate A"),
        ])
        .unwrap_err();

        assert!(error.to_string().contains("duplicate runtime predicate ID"));
    }
}
