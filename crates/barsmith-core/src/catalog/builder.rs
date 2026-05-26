use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use tracing::info;

use crate::catalog::feature_policy::FeaturePolicy;
use crate::catalog::feature_spec::{TargetFeatureSpec, TargetOutputCatalog};
use crate::catalog::thresholds;
use crate::config::Config;
use crate::data::ColumnarData;
use crate::feature::{ComparisonSpec, FeatureCategory, FeatureDescriptor};
use crate::run_policy;

use super::audit::{
    audit_boolean_coverage, audit_boolean_definitions, audit_continuous_coverage,
    audit_continuous_definitions,
};
use super::pairwise::append_pairwise_features;
use super::pruning::{prune_boolean_constants_and_duplicates, prune_duplicate_descriptor_names};

pub struct FeatureCatalog;

pub struct CatalogBuild {
    pub descriptors: Vec<FeatureDescriptor>,
    pub comparison_specs: HashMap<String, ComparisonSpec>,
}

#[derive(Debug, Clone)]
pub struct CatalogTargetContext {
    pub target_id: String,
    pub feature_policy: FeaturePolicy,
    pub feature_spec: TargetFeatureSpec,
    pub target_outputs: TargetOutputCatalog,
}

impl CatalogTargetContext {
    pub fn from_policy_json(
        target_id: impl Into<String>,
        feature_policy_json: &str,
        feature_spec: TargetFeatureSpec,
        target_outputs: TargetOutputCatalog,
    ) -> Result<Self> {
        let target_id = target_id.into();
        let feature_policy = FeaturePolicy::parse(feature_policy_json, &target_id)?;
        Ok(Self {
            target_id,
            feature_policy,
            feature_spec,
            target_outputs,
        })
    }
}

impl FeatureCatalog {
    pub fn build_with_dataset_and_context(
        dataset_path: &Path,
        config: &Config,
        context: &CatalogTargetContext,
    ) -> Result<CatalogBuild> {
        let dataset_display = dataset_path.display().to_string();
        let data = ColumnarData::load(dataset_path)?;
        let data = data.filter_by_date_range(config.include_date_start, config.include_date_end)?;
        let frame = data.data_frame();
        let df = frame.as_ref();
        let run_catalog_policy = run_policy::load_catalog_policy(&config.output_dir)?;
        audit_boolean_definitions(df, context.feature_spec);
        audit_boolean_coverage(df, &context.target_outputs, context.feature_spec);
        audit_continuous_definitions(df, context.feature_spec);
        audit_continuous_coverage(df, &context.target_outputs, context.feature_spec);

        // Constant flags and exact duplicate masks cannot add signal, but they
        // do multiply the search.
        let mut descriptors =
            Self::boolean_descriptors(&context.feature_policy, context.feature_spec);
        descriptors = prune_boolean_constants_and_duplicates(descriptors, df);

        let threshold_catalog = thresholds::generate_threshold_catalog_from_frame(
            df,
            &dataset_display,
            &context.feature_policy,
            &context.target_outputs,
            context.feature_spec,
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
                &context.target_outputs,
                context.feature_spec,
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
