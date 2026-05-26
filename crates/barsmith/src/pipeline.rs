use anyhow::{Result, anyhow};
use barsmith_core::{Config, PermutationPipeline};
use barsmith_sdk::{PUBLIC_TARGET_REGISTRY, TargetRegistry};

use crate::catalog::FeatureCatalog;
use crate::prepare::{PrepareDatasetOptions, prepare_dataset_with_options_and_registry};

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
    config.input_csv = prepared_csv;

    let catalog =
        FeatureCatalog::build_with_dataset_and_registry(&config.input_csv, &config, registry)?;
    let descriptors = catalog.descriptors;
    let comparison_specs = catalog.comparison_specs;

    let builder = std::thread::Builder::new()
        .name("barsmith-pipeline".to_string())
        .stack_size(32 * 1024 * 1024);

    let handle = builder
        .spawn(move || -> Result<()> {
            let mut pipeline = PermutationPipeline::new(config, descriptors, comparison_specs);
            pipeline.run()
        })
        .map_err(|err| anyhow!("failed to spawn barsmith pipeline thread: {err}"))?;

    handle
        .join()
        .map_err(|_| anyhow!("barsmith pipeline thread panicked"))?
}
