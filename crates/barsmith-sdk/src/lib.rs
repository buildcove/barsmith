//! Stable SDK and extension surface for Barsmith wrapper crates.
//!
//! Wrapper repositories should depend on this crate for source/target contracts,
//! target registration, feature blocks, and target frames. Application runner
//! entrypoints live in the `barsmith` crate; hot search execution remains in
//! `barsmith-core`.

#[cfg(feature = "bench-api")]
mod engineer;
pub mod source;
pub mod target;
pub mod targets;

pub use barsmith_core as core;
pub use barsmith_core::catalog::{
    EnabledBooleanFeature, EnabledNumericFeature, FeatureKind, FeaturePolicy, FormulaPolicy,
    PairwiseRule, PolicyFeature, SearchPolicy, SearchState, TargetFeatureSpec,
};
pub use barsmith_core::{Config, Direction, FeatureCategory, FeatureDescriptor, ReportMetricsMode};
#[cfg(feature = "bench-api")]
pub use engineer::benchmark_atr_bracket_checksum;
pub use source::{
    EMPTY_SOURCE_REGISTRY, PUBLIC_SOURCE_REGISTRY, SourceConfig, SourceDefinition, SourceId,
    SourceMetadata, SourceRegistry,
};
pub use targets::registry::{
    EMPTY_TARGET_REGISTRY, FeatureBlock, FeatureBlockFn, PUBLIC_TARGET_REGISTRY, TargetAttachFn,
    TargetMetadata, TargetRegistry,
};
pub use targets::{FeatureFrame, TargetFrame, TargetTuple};

pub mod prelude {
    //! Common imports for extension crates.

    pub use crate::{
        Config, Direction, FeatureBlock, FeatureFrame, PairwiseRule, ReportMetricsMode,
        SourceConfig, SourceDefinition, SourceId, SourceMetadata, SourceRegistry,
        TargetFeatureSpec, TargetFrame, TargetMetadata, TargetRegistry, source, target,
    };
}

pub mod feature_policy {
    pub use barsmith_core::catalog::{
        EnabledBooleanFeature, EnabledNumericFeature, FeatureKind, FeaturePolicy, FormulaPolicy,
        PolicyFeature, SearchPolicy, SearchState,
    };
}
