use std::path::PathBuf;

use anyhow::Result;
use barsmith_core::Config;
use barsmith_sdk::TargetRegistry;

#[test]
fn app_runner_entrypoints_are_exported_from_barsmith() {
    let _options = barsmith::CustomPipelineOptions::default();

    let _prepare: fn(&Config) -> Result<PathBuf> = barsmith::prepare_dataset;
    let _prepare_with_options: fn(&Config, barsmith::PrepareDatasetOptions) -> Result<PathBuf> =
        barsmith::prepare_dataset_with_options;
    let _prepare_with_registry: fn(
        &Config,
        barsmith::PrepareDatasetOptions,
        TargetRegistry,
    ) -> Result<PathBuf> = barsmith::prepare_dataset_with_options_and_registry;

    let _run: fn(Config) -> Result<()> = barsmith::run_custom_pipeline;
    let _run_with_options: fn(Config, barsmith::CustomPipelineOptions) -> Result<()> =
        barsmith::run_custom_pipeline_with_options;
    let _run_with_registry: fn(
        Config,
        barsmith::CustomPipelineOptions,
        TargetRegistry,
    ) -> Result<()> = barsmith::run_custom_pipeline_with_options_and_registry;
}
