use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Result, anyhow};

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

/// Static source adapter metadata exposed by wrapper binaries.
///
/// Runtime fingerprints belong in `SourceMetadata`; this type describes the
/// adapter surface a binary supports before any vendor data is loaded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SourceDefinition {
    pub id: &'static str,
    pub description: &'static str,
}

impl SourceDefinition {
    pub const fn new(id: &'static str, description: &'static str) -> Self {
        Self { id, description }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SourceRegistry {
    sources: &'static [SourceDefinition],
    default_source_id: Option<&'static str>,
}

impl SourceRegistry {
    pub const fn new(
        sources: &'static [SourceDefinition],
        default_source_id: Option<&'static str>,
    ) -> Self {
        Self {
            sources,
            default_source_id,
        }
    }

    pub fn default_source_id(self) -> Option<&'static str> {
        self.default_source_id
    }

    pub fn metadata_for(self, source: &str) -> Option<&'static SourceDefinition> {
        self.sources
            .iter()
            .find(|definition| definition.id == source)
    }

    pub fn supported_sources(self) -> Vec<&'static str> {
        self.sources
            .iter()
            .map(|definition| definition.id)
            .collect()
    }

    pub fn ensure_supported_source(self, source: &str) -> Result<()> {
        if self.metadata_for(source).is_some() {
            return Ok(());
        }
        Err(self.unsupported_source_error(source))
    }

    fn unsupported_source_error(self, source: &str) -> anyhow::Error {
        if self.sources.is_empty() {
            return anyhow!(
                "Unsupported source '{source}'. This binary has no configured sources. Use a source wrapper binary or route the command through a registered source adapter."
            );
        }
        anyhow!(
            "Unsupported source '{source}'. Supported sources: {}",
            self.supported_sources().join(", ")
        )
    }
}

pub const SOURCES: &[SourceDefinition] = &[];
pub const EMPTY_SOURCE_REGISTRY: SourceRegistry = SourceRegistry::new(SOURCES, None);
pub const PUBLIC_SOURCE_REGISTRY: SourceRegistry = EMPTY_SOURCE_REGISTRY;

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_SOURCES: &[SourceDefinition] = &[SourceDefinition::new("csv", "CSV fixture")];

    #[test]
    fn source_registry_reports_supported_sources() {
        let registry = SourceRegistry::new(TEST_SOURCES, Some("csv"));

        assert_eq!(registry.default_source_id(), Some("csv"));
        assert_eq!(registry.supported_sources(), vec!["csv"]);
        registry.ensure_supported_source("csv").unwrap();
    }

    #[test]
    fn source_registry_rejects_unknown_sources_with_supported_list() {
        let registry = SourceRegistry::new(TEST_SOURCES, Some("csv"));
        let error = registry.ensure_supported_source("sharadar").unwrap_err();

        assert!(error.to_string().contains("Unsupported source 'sharadar'"));
        assert!(error.to_string().contains("Supported sources: csv"));
    }
}
