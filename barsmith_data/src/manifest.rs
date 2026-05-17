use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::artifact::SourceFingerprint;
use crate::validate::ValidationStatus;

#[derive(Debug, Clone, Serialize)]
pub struct TimestampRange {
    pub first: Option<DateTime<Utc>>,
    pub last: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DataManifest {
    pub schema_version: u32,
    pub command: String,
    pub dataset_id: String,
    pub run_id: String,
    pub created_at: DateTime<Utc>,
    pub completed_at: DateTime<Utc>,
    pub status: ValidationStatus,
    pub sources: Vec<SourceFingerprint>,
    pub outputs: Vec<String>,
    pub notes: Vec<String>,
    pub source_authority: Option<String>,
    pub mismatch_policy: Option<String>,
    pub row_counts: BTreeMap<String, usize>,
    pub timestamp_ranges: BTreeMap<String, TimestampRange>,
}

impl DataManifest {
    pub fn new(
        command: impl Into<String>,
        dataset_id: impl Into<String>,
        run_id: impl Into<String>,
        created_at: DateTime<Utc>,
        status: ValidationStatus,
    ) -> Self {
        Self {
            schema_version: 1,
            command: command.into(),
            dataset_id: dataset_id.into(),
            run_id: run_id.into(),
            created_at,
            completed_at: Utc::now(),
            status,
            sources: Vec::new(),
            outputs: Vec::new(),
            notes: Vec::new(),
            source_authority: None,
            mismatch_policy: None,
            row_counts: BTreeMap::new(),
            timestamp_ranges: BTreeMap::new(),
        }
    }

    pub fn add_row_count(&mut self, label: impl Into<String>, rows: usize) {
        self.row_counts.insert(label.into(), rows);
    }

    pub fn add_timestamp_range(
        &mut self,
        label: impl Into<String>,
        first: Option<DateTime<Utc>>,
        last: Option<DateTime<Utc>>,
    ) {
        self.timestamp_ranges
            .insert(label.into(), TimestampRange { first, last });
    }
}
