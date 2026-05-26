use std::path::Path;

use anyhow::Result;
use barsmith_core::{
    Config, FeatureDescriptor,
    catalog::{self, CatalogBuild, CatalogTargetContext, TargetFeatureSpec, TargetOutputCatalog},
};
use barsmith_sdk::{PUBLIC_TARGET_REGISTRY, TargetRegistry};

pub struct FeatureCatalog;

impl FeatureCatalog {
    pub fn build_with_dataset(dataset_path: &Path, config: &Config) -> Result<CatalogBuild> {
        Self::build_with_dataset_and_registry(dataset_path, config, PUBLIC_TARGET_REGISTRY)
    }

    pub fn build_with_dataset_and_registry(
        dataset_path: &Path,
        config: &Config,
        registry: TargetRegistry,
    ) -> Result<CatalogBuild> {
        let feature_spec = registry.feature_spec(&config.target).ok_or_else(|| {
            anyhow::anyhow!(
                "unsupported target '{}' while loading feature definitions",
                config.target
            )
        })?;
        let feature_policy_json =
            registry
                .feature_policy_json(&config.target)
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "unsupported target '{}' while loading feature policy",
                        config.target
                    )
                })?;
        let context = CatalogTargetContext::from_policy_json(
            config.target.clone(),
            feature_policy_json,
            feature_spec,
            registry.target_output_catalog(),
        )?;
        catalog::FeatureCatalog::build_with_dataset_and_context(dataset_path, config, &context)
    }

    pub fn boolean_names(feature_spec: TargetFeatureSpec) -> &'static [&'static str] {
        catalog::FeatureCatalog::boolean_names(feature_spec)
    }

    pub fn descriptors_for(
        names: &[&str],
        feature_spec: TargetFeatureSpec,
    ) -> Vec<FeatureDescriptor> {
        catalog::FeatureCatalog::descriptors_for(names, feature_spec)
    }
}

pub fn empty_target_output_catalog() -> TargetOutputCatalog {
    TargetOutputCatalog::empty()
}
