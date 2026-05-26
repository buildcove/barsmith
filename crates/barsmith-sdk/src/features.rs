use std::collections::HashMap;
use std::path::Path;

use crate::feature_policy::FeaturePolicy;
use crate::targets::registry::{PUBLIC_TARGET_REGISTRY, TargetFeatureSpec, TargetRegistry};
use crate::thresholds;
use anyhow::Result;
use barsmith_core::feature::{ComparisonSpec, FeatureCategory, FeatureDescriptor};
use barsmith_core::{config::Config, data::ColumnarData};
use tracing::info;

mod audit;
mod pairwise;
mod pruning;
mod series_kind;
#[cfg(test)]
mod tests;

use audit::{
    audit_boolean_coverage, audit_boolean_definitions, audit_continuous_coverage,
    audit_continuous_definitions,
};
use pairwise::append_pairwise_features;
use pruning::{prune_boolean_constants_and_duplicates, prune_duplicate_descriptor_names};

pub struct FeatureCatalog;

pub struct CatalogBuild {
    pub descriptors: Vec<FeatureDescriptor>,
    pub comparison_specs: HashMap<String, ComparisonSpec>,
}

impl FeatureCatalog {
    pub fn build_with_dataset(dataset_path: &Path, config: &Config) -> Result<CatalogBuild> {
        Self::build_with_dataset_and_registry(dataset_path, config, PUBLIC_TARGET_REGISTRY)
    }

    pub fn build_with_dataset_and_registry(
        dataset_path: &Path,
        config: &Config,
        registry: TargetRegistry,
    ) -> Result<CatalogBuild> {
        let dataset_display = dataset_path.display().to_string();
        let data = ColumnarData::load(dataset_path)?;
        let data = data.filter_by_date_range(config.include_date_start, config.include_date_end)?;
        let frame = data.data_frame();
        let df = frame.as_ref();
        let feature_spec = registry.feature_spec(&config.target).ok_or_else(|| {
            anyhow::anyhow!(
                "unsupported target '{}' while loading feature definitions",
                config.target
            )
        })?;
        let feature_policy = registry.feature_policy(&config.target)?;
        let run_catalog_policy =
            barsmith_core::run_policy::load_catalog_policy(&config.output_dir)?;
        audit_boolean_definitions(df, feature_spec);
        audit_boolean_coverage(df, registry, feature_spec);
        audit_continuous_definitions(df, feature_spec);
        audit_continuous_coverage(df, registry, feature_spec);

        // Constant flags and exact duplicate masks cannot add signal, but they
        // do multiply the search.
        let mut descriptors = Self::boolean_descriptors(&feature_policy, feature_spec);
        descriptors = prune_boolean_constants_and_duplicates(descriptors, df);

        let threshold_catalog = thresholds::generate_threshold_catalog_from_frame_with_registry(
            df,
            &dataset_display,
            &config.target,
            registry,
            feature_spec,
            &run_catalog_policy.enumeration_compat_features,
        )?;
        let mut comparison_specs = threshold_catalog.specs;
        descriptors.extend(threshold_catalog.descriptors);

        if config.enable_feature_pairs {
            append_pairwise_features(
                df,
                &dataset_display,
                config,
                &mut descriptors,
                &mut comparison_specs,
                registry,
                feature_spec,
            );
        }

        descriptors = prune_duplicate_descriptor_names(descriptors);

        info!(
            dataset = %dataset_display,
            boolean_features = descriptors
                .iter()
                .filter(|d| matches!(d.category, FeatureCategory::Boolean))
                .count(),
            feature_vs_constant = descriptors
                .iter()
                .filter(|d| matches!(d.category, FeatureCategory::FeatureVsConstant))
                .count(),
            feature_vs_feature = descriptors
                .iter()
                .filter(|d| matches!(d.category, FeatureCategory::FeatureVsFeature))
                .count(),
            catalog_total = descriptors.len(),
            "Feature catalog generated"
        );

        Ok(CatalogBuild {
            descriptors,
            comparison_specs,
        })
    }

    pub fn boolean_descriptors(
        feature_policy: &FeaturePolicy,
        _feature_spec: TargetFeatureSpec,
    ) -> Vec<FeatureDescriptor> {
        feature_policy
            .enabled_boolean_features()
            .iter()
            .map(|feature| FeatureDescriptor::boolean(&feature.name, &feature.description))
            .collect()
    }

    pub fn boolean_names(feature_spec: TargetFeatureSpec) -> &'static [&'static str] {
        feature_spec.boolean_features
    }

    pub fn descriptors_for(
        names: &[&str],
        feature_spec: TargetFeatureSpec,
    ) -> Vec<FeatureDescriptor> {
        names
            .iter()
            .map(|name| {
                if feature_spec.boolean_features.contains(name) {
                    FeatureDescriptor::boolean(name, feature_spec.boolean_note)
                } else if feature_spec.continuous_features.contains(name) {
                    FeatureDescriptor::new(
                        *name,
                        FeatureCategory::Continuous,
                        feature_spec.continuous_note,
                    )
                } else {
                    // Some parity tests pass curated historical feature names
                    // that are not part of the current boolean catalog.
                    FeatureDescriptor::boolean(name, feature_spec.boolean_note)
                }
            })
            .collect()
    }
}

pub(crate) fn is_target_output_column_with_registry(name: &str, registry: TargetRegistry) -> bool {
    registry.is_target_output_column(name)
}
