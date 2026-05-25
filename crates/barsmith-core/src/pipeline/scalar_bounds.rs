use std::collections::HashMap;

use crate::combinator::FeaturePools;
use crate::feature::{ComparisonOperator, ComparisonSpec, FeatureCategory};

/// Precomputed scalar-threshold metadata for allocation-free structural checks.
pub(super) struct ScalarBoundCatalog {
    meta: Vec<Option<(u16, BoundKind)>>,
    base_count: u16,
}

impl ScalarBoundCatalog {
    pub(super) fn build(
        feature_pools: &FeaturePools,
        comparison_specs: &HashMap<String, ComparisonSpec>,
    ) -> Self {
        let descriptors = feature_pools.descriptors();
        let mut meta: Vec<Option<(u16, BoundKind)>> = vec![None; descriptors.len()];

        let mut base_ids: HashMap<&str, u16> = HashMap::new();
        let mut next_base_id: u16 = 0;

        for (idx, desc) in descriptors.iter().enumerate() {
            if desc.category != FeatureCategory::FeatureVsConstant {
                continue;
            }
            let spec = match comparison_specs.get(&desc.name) {
                Some(s) => s,
                None => continue,
            };
            if spec.rhs_feature.is_some() {
                continue;
            }
            let kind = match bound_kind_for_operator(spec.operator) {
                Some(k) => k,
                None => continue,
            };
            let base = spec.base_feature.as_str();
            let base_id = *base_ids.entry(base).or_insert_with(|| {
                let id = next_base_id;
                next_base_id = next_base_id.saturating_add(1);
                id
            });
            meta[idx] = Some((base_id, kind));
        }

        Self {
            meta,
            base_count: next_base_id,
        }
    }

    /// Allow one lower and one upper scalar bound per numeric base feature.
    ///
    /// This keeps useful brackets such as `adx>20 && adx<50` while rejecting
    /// same-direction ladders such as `adx>20 && adx>40`.
    #[inline]
    pub(super) fn respects_combination(&self, indices: &[usize]) -> bool {
        if indices.len() < 2 || self.base_count == 0 {
            return true;
        }

        // Depth is small in normal runs, so a pairwise scan beats allocating
        // scratch storage in the hot filter path.
        for (pos_a, &feature_a) in indices.iter().enumerate() {
            let meta_a = match self.meta.get(feature_a).and_then(|value| *value) {
                Some(tuple) => tuple,
                None => continue,
            };
            for &feature_b in indices.iter().skip(pos_a + 1) {
                let meta_b = match self.meta.get(feature_b).and_then(|value| *value) {
                    Some(tuple) => tuple,
                    None => continue,
                };
                if meta_a.0 == meta_b.0 && meta_a.1 == meta_b.1 {
                    return false;
                }
            }
        }

        true
    }
}

/// Direction of a scalar threshold bound for structural constraints.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum BoundKind {
    Lower,
    Upper,
}

fn bound_kind_for_operator(op: ComparisonOperator) -> Option<BoundKind> {
    match op {
        ComparisonOperator::GreaterThan | ComparisonOperator::GreaterEqual => {
            Some(BoundKind::Lower)
        }
        ComparisonOperator::LessThan | ComparisonOperator::LessEqual => Some(BoundKind::Upper),
    }
}

#[cfg(test)]
mod tests {
    use crate::feature::FeatureDescriptor;

    use super::*;

    fn scalar_catalog() -> ScalarBoundCatalog {
        let descriptors = vec![
            FeatureDescriptor::feature_vs_constant("adx>20", "lower"),
            FeatureDescriptor::feature_vs_constant("adx>40", "lower"),
            FeatureDescriptor::feature_vs_constant("adx<50", "upper"),
            FeatureDescriptor::boolean("is_green", "boolean"),
        ];
        let feature_pools = FeaturePools::new(descriptors);
        let specs = HashMap::from([
            (
                "adx>20".to_string(),
                ComparisonSpec::threshold("adx", ComparisonOperator::GreaterThan, 20.0),
            ),
            (
                "adx>40".to_string(),
                ComparisonSpec::threshold("adx", ComparisonOperator::GreaterThan, 40.0),
            ),
            (
                "adx<50".to_string(),
                ComparisonSpec::threshold("adx", ComparisonOperator::LessThan, 50.0),
            ),
        ]);
        ScalarBoundCatalog::build(&feature_pools, &specs)
    }

    #[test]
    fn rejects_same_direction_scalar_ladders() {
        let catalog = scalar_catalog();

        assert!(!catalog.respects_combination(&[0, 1]));
    }

    #[test]
    fn allows_single_lower_upper_brackets() {
        let catalog = scalar_catalog();

        assert!(catalog.respects_combination(&[0, 2]));
        assert!(catalog.respects_combination(&[0, 2, 3]));
    }
}
