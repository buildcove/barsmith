//! Stable SDK surface for Barsmith extension crates.
//!
//! Wrapper repositories should depend on this crate for target registration,
//! feature blocks, target frames, and preparation entrypoints. The SDK is a
//! small facade over the lower-level crates so public extensions do not need to
//! couple themselves to internal crate layout while Barsmith is still pre-1.0.

pub use barsmith_core as core;
pub use barsmith_target_kit as target_kit;

pub use barsmith_core::{Config, Direction, FeatureCategory, FeatureDescriptor, ReportMetricsMode};
pub use barsmith_target_kit::{
    CustomPipelineOptions, FeatureBlock, FeatureBlockFn, FeatureFrame, PairwiseRule,
    PrepareDatasetOptions, TargetAttachFn, TargetFeatureSpec, TargetFrame, TargetMetadata,
    TargetRegistry, TargetTuple, attach_atr_stop, compute_atr_bracket_target_resolution,
    prepare_dataset, prepare_dataset_with_options, prepare_dataset_with_options_and_registry,
    run_custom_pipeline, run_custom_pipeline_with_options,
    run_custom_pipeline_with_options_and_registry,
};

pub mod prelude {
    //! Common imports for extension crates.

    pub use crate::{
        Config, CustomPipelineOptions, Direction, FeatureBlock, FeatureFrame, PairwiseRule,
        PrepareDatasetOptions, ReportMetricsMode, TargetFeatureSpec, TargetFrame, TargetMetadata,
        TargetRegistry, prepare_dataset_with_options_and_registry,
        run_custom_pipeline_with_options_and_registry,
    };
}
