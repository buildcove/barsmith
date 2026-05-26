use std::collections::BTreeMap;

pub use crate::{
    FeatureBlock, FeatureFrame, PairwiseRule, TargetFeatureSpec, TargetFrame, TargetMetadata,
    TargetRegistry, TargetTuple,
};

/// Key/value configuration owned by the selected target.
///
/// Targets are responsible for validating their own keys and values before any
/// expensive source loading or search work begins.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TargetConfig {
    values: BTreeMap<String, String>,
}

impl TargetConfig {
    pub fn from_values(values: BTreeMap<String, String>) -> Self {
        Self { values }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    pub fn values(&self) -> &BTreeMap<String, String> {
        &self.values
    }
}
