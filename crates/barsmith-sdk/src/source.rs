use std::collections::BTreeMap;
use std::path::PathBuf;

/// Stable identifier for a source adapter selected by a wrapper binary.
///
/// A source owns data access, vendor quirks, source fingerprints, and cold-path
/// preparation. Targets consume the prepared frame rather than knowing how the
/// source was loaded.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceId(String);

impl SourceId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Key/value configuration passed to a source adapter.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SourceConfig {
    values: BTreeMap<String, String>,
}

impl SourceConfig {
    pub fn from_values(values: BTreeMap<String, String>) -> Self {
        Self { values }
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    pub fn path(&self, key: &str) -> Option<PathBuf> {
        self.get(key).map(PathBuf::from)
    }

    pub fn values(&self) -> &BTreeMap<String, String> {
        &self.values
    }
}

/// Source metadata recorded into run manifests and resume identities.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SourceMetadata {
    pub id: SourceId,
    pub fingerprint: String,
}
