use std::collections::HashMap;

use sha2::{Digest, Sha256};

use crate::feature::{ComparisonOperator, ComparisonSpec, FeatureCategory, FeatureDescriptor};

/// Hash the effective feature catalog for resume identity.
pub(super) fn compute_catalog_hash(
    descriptors: &[FeatureDescriptor],
    comparison_specs: &HashMap<String, ComparisonSpec>,
) -> String {
    let mut parts: Vec<String> = Vec::new();

    for descriptor in descriptors {
        let category = match descriptor.category {
            FeatureCategory::Boolean => "B",
            FeatureCategory::Continuous => "N",
            FeatureCategory::FeatureVsConstant => "S",
            FeatureCategory::FeatureVsFeature => "P",
        };
        parts.push(format!("F|{category}|{}", descriptor.name));
    }

    for (name, spec) in comparison_specs {
        let operator = match spec.operator {
            ComparisonOperator::GreaterThan => ">",
            ComparisonOperator::LessThan => "<",
            ComparisonOperator::GreaterEqual => ">=",
            ComparisonOperator::LessEqual => "<=",
        };
        let rhs = spec.rhs_feature.as_deref().unwrap_or("");
        let threshold = spec
            .threshold
            .map(|value| format!("{value:.10}"))
            .unwrap_or_else(|| "".to_string());
        parts.push(format!(
            "S|{name}|{}|{operator}|{rhs}|{threshold}",
            spec.base_feature
        ));
    }

    parts.sort();
    let joined = parts.join("\n");
    let digest = Sha256::digest(joined.as_bytes());
    hex::encode(digest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_hash_is_order_independent() {
        let descriptors_a = vec![
            FeatureDescriptor::boolean("is_green", "bool"),
            FeatureDescriptor::feature_vs_constant("rsi_14>30", "scalar"),
        ];
        let descriptors_b = vec![
            FeatureDescriptor::feature_vs_constant("rsi_14>30", "scalar"),
            FeatureDescriptor::boolean("is_green", "bool"),
        ];
        let specs = HashMap::from([(
            "rsi_14>30".to_string(),
            ComparisonSpec::threshold("rsi_14", ComparisonOperator::GreaterThan, 30.0),
        )]);

        assert_eq!(
            compute_catalog_hash(&descriptors_a, &specs),
            compute_catalog_hash(&descriptors_b, &specs)
        );
    }

    #[test]
    fn catalog_hash_changes_when_threshold_changes() {
        let descriptors = vec![FeatureDescriptor::feature_vs_constant(
            "rsi_14>30",
            "scalar",
        )];
        let specs_a = HashMap::from([(
            "rsi_14>30".to_string(),
            ComparisonSpec::threshold("rsi_14", ComparisonOperator::GreaterThan, 30.0),
        )]);
        let specs_b = HashMap::from([(
            "rsi_14>30".to_string(),
            ComparisonSpec::threshold("rsi_14", ComparisonOperator::GreaterThan, 40.0),
        )]);

        assert_ne!(
            compute_catalog_hash(&descriptors, &specs_a),
            compute_catalog_hash(&descriptors, &specs_b)
        );
    }
}
