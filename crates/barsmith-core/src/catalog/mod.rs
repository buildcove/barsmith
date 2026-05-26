mod audit;
mod builder;
mod feature_policy;
mod feature_spec;
mod pairwise;
mod pruning;
mod series_kind;
mod thresholds;

#[cfg(test)]
mod tests;

pub use builder::{CatalogBuild, CatalogTargetContext, FeatureCatalog};
pub use feature_policy::{
    EnabledBooleanFeature, EnabledNumericFeature, FeatureKind, FeaturePolicy, FormulaPolicy,
    PolicyFeature, SearchPolicy, SearchState,
};
pub use feature_spec::{PairwiseRule, TargetFeatureSpec, TargetOutputCatalog, TargetOutputSpec};
pub use thresholds::ThresholdCatalog;
