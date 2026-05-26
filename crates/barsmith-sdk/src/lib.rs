//! Stable SDK and extension surface for Barsmith wrapper crates.
//!
//! Wrapper repositories should depend on this crate for source/target contracts,
//! target registration, feature blocks, target frames, and preparation
//! entrypoints. Hot search execution remains in `barsmith-core`; this crate owns
//! cold-path extension wiring and reusable target helpers.

mod engineer;
pub mod feature_policy;
pub mod features;
pub mod runtime;
pub mod source;
pub mod target;
pub mod targets;
mod thresholds;

use anyhow::{Result, anyhow};
use barsmith_core::PermutationPipeline;

use features::FeatureCatalog;

pub use barsmith_core as core;
pub use barsmith_core::{Config, Direction, FeatureCategory, FeatureDescriptor, ReportMetricsMode};
#[cfg(feature = "bench-api")]
pub use engineer::benchmark_atr_bracket_checksum;
pub use engineer::{
    PrepareDatasetOptions, prepare_dataset, prepare_dataset_with_options,
    prepare_dataset_with_options_and_registry,
};
pub use targets::common::{
    attach::{AtrStopTargetFn, attach_atr_stop},
    barrier::{TargetResolution, compute_atr_bracket_target_resolution},
};
pub use targets::registry::{
    EMPTY_TARGET_REGISTRY, FeatureBlock, FeatureBlockFn, PUBLIC_TARGET_REGISTRY, PairwiseRule,
    TargetAttachFn, TargetFeatureSpec, TargetMetadata, TargetRegistry,
};
pub use targets::{FeatureFrame, TargetFrame, TargetTuple};

#[derive(Clone, Copy, Debug)]
pub struct CustomPipelineOptions {
    pub ack_source_change: bool,
    pub drop_nan_rows_in_core: bool,
}

impl Default for CustomPipelineOptions {
    fn default() -> Self {
        Self {
            ack_source_change: false,
            drop_nan_rows_in_core: true,
        }
    }
}

pub fn run_custom_pipeline(config: Config) -> Result<()> {
    run_custom_pipeline_with_options(config, CustomPipelineOptions::default())
}

pub fn run_custom_pipeline_with_options(
    config: Config,
    options: CustomPipelineOptions,
) -> Result<()> {
    run_custom_pipeline_with_options_and_registry(config, options, PUBLIC_TARGET_REGISTRY)
}

pub fn run_custom_pipeline_with_options_and_registry(
    config: Config,
    options: CustomPipelineOptions,
    registry: TargetRegistry,
) -> Result<()> {
    let mut config = config;
    let prepared_csv = prepare_dataset_with_options_and_registry(
        &config,
        PrepareDatasetOptions {
            ack_source_change: options.ack_source_change,
            drop_nan_rows_in_core: options.drop_nan_rows_in_core,
        },
        registry,
    )?;
    config.input_csv = prepared_csv.clone();
    let catalog =
        FeatureCatalog::build_with_dataset_and_registry(&config.input_csv, &config, registry)?;

    let pipeline_config = config;
    let descriptors = catalog.descriptors;
    let comparison_specs = catalog.comparison_specs;

    let builder = std::thread::Builder::new()
        .name("barsmith-pipeline".to_string())
        .stack_size(32 * 1024 * 1024);

    let handle = builder
        .spawn(move || -> Result<()> {
            let mut pipeline =
                PermutationPipeline::new(pipeline_config, descriptors, comparison_specs);
            pipeline.run()
        })
        .map_err(|err| anyhow!("failed to spawn barsmith pipeline thread: {err}"))?;

    handle
        .join()
        .map_err(|_| anyhow!("barsmith pipeline thread panicked"))?
}

pub mod prelude {
    //! Common imports for extension crates.

    pub use crate::{
        Config, CustomPipelineOptions, Direction, FeatureBlock, FeatureFrame, PairwiseRule,
        PrepareDatasetOptions, ReportMetricsMode, TargetFeatureSpec, TargetFrame, TargetMetadata,
        TargetRegistry, prepare_dataset_with_options_and_registry,
        run_custom_pipeline_with_options_and_registry, source, target,
    };
}
