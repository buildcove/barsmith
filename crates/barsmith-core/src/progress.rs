use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

use anyhow::{Context, Result};
use chrono::{DateTime, Duration as ChronoDuration, SecondsFormat, Utc};
use serde::Serialize;
use serde_json::Value;

use crate::config::Config;

pub const COMB_PROGRESS_SCHEMA_VERSION: &str = "comb.progress.v1";
const MAX_ETA_TIMESTAMP_REMAINING_MS: u128 = 100 * 366 * 24 * 60 * 60 * 1_000;

#[derive(Debug)]
pub struct ProgressTracker {
    processed: usize,
    limit: Option<usize>,
    start_offset: usize,
}

impl ProgressTracker {
    pub fn new(config: &Config) -> Self {
        let start_offset = config.resume_offset as usize;
        Self {
            processed: start_offset,
            limit: config.max_combos,
            start_offset,
        }
    }

    pub fn processed(&self) -> usize {
        self.processed
    }

    pub fn start_offset(&self) -> usize {
        self.start_offset
    }

    pub fn processed_since_start(&self) -> usize {
        self.processed.saturating_sub(self.start_offset)
    }

    pub fn next_batch_size(&self, requested: usize) -> usize {
        match self.limit {
            Some(limit) => requested.min(limit.saturating_sub(self.processed)),
            None => requested,
        }
    }

    pub fn record_batch(&mut self, batch_size: usize) -> bool {
        self.processed += batch_size;
        self.limit.is_none_or(|limit| self.processed < limit)
    }
}

#[derive(Debug, Clone)]
pub struct PlannedProgressCursor {
    planned: usize,
    limit: Option<usize>,
}

impl PlannedProgressCursor {
    #[cfg(test)]
    pub(crate) fn for_test(planned: usize, limit: Option<usize>) -> Self {
        Self { planned, limit }
    }

    pub fn from_committed(tracker: &ProgressTracker) -> Self {
        Self {
            planned: tracker.processed(),
            limit: tracker.limit,
        }
    }

    pub fn planned(&self) -> usize {
        self.planned
    }

    pub fn next_batch_size(&self, requested: usize) -> usize {
        match self.limit {
            Some(limit) => requested.min(limit.saturating_sub(self.planned)),
            None => requested,
        }
    }

    pub fn record_planned_batch(&mut self, batch_size: usize) -> bool {
        self.planned += batch_size;
        self.limit.is_none_or(|limit| self.planned < limit)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CombProgressEvent {
    pub schema_version: &'static str,
    pub timestamp: String,
    pub elapsed_ms: u128,
    pub level: String,
    pub event: String,
    pub phase: String,
    pub source_id: String,
    pub target_id: String,
    pub dataset_id: String,
    pub run_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime_identity_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub catalog_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rank_key_catalog_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_manifest_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub committed_offset: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub planned_offset: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_depth: Option<usize>,
    #[serde(flatten)]
    pub fields: BTreeMap<String, Value>,
}

#[derive(Debug, Clone)]
pub struct CombProgressIdentity {
    pub source_id: String,
    pub target_id: String,
    pub dataset_id: String,
    pub run_id: String,
    pub runtime_identity_hash: Option<String>,
    pub catalog_hash: Option<String>,
    pub rank_key_catalog_hash: Option<String>,
    pub source_manifest_hash: Option<String>,
}

impl CombProgressIdentity {
    pub fn new(
        source_id: impl Into<String>,
        target_id: impl Into<String>,
        dataset_id: impl Into<String>,
        run_id: impl Into<String>,
    ) -> Self {
        Self {
            source_id: source_id.into(),
            target_id: target_id.into(),
            dataset_id: dataset_id.into(),
            run_id: run_id.into(),
            runtime_identity_hash: None,
            catalog_hash: None,
            rank_key_catalog_hash: None,
            source_manifest_hash: None,
        }
    }

    pub fn with_hashes(
        mut self,
        runtime_identity_hash: impl Into<String>,
        catalog_hash: impl Into<String>,
        source_manifest_hash: impl Into<String>,
        rank_key_catalog_hash: impl Into<String>,
    ) -> Self {
        self.runtime_identity_hash = Some(runtime_identity_hash.into());
        self.catalog_hash = Some(catalog_hash.into());
        self.source_manifest_hash = Some(source_manifest_hash.into());
        self.rank_key_catalog_hash = Some(rank_key_catalog_hash.into());
        self
    }

    pub fn with_catalog_hash(mut self, catalog_hash: impl Into<String>) -> Self {
        self.catalog_hash = Some(catalog_hash.into());
        self
    }
}

impl CombProgressEvent {
    pub fn new(
        identity: &CombProgressIdentity,
        event: impl Into<String>,
        phase: impl Into<String>,
        level: impl Into<String>,
        elapsed_ms: u128,
    ) -> Self {
        Self {
            schema_version: COMB_PROGRESS_SCHEMA_VERSION,
            timestamp: utc_timestamp_rfc3339(),
            elapsed_ms,
            level: level.into(),
            event: event.into(),
            phase: phase.into(),
            source_id: identity.source_id.clone(),
            target_id: identity.target_id.clone(),
            dataset_id: identity.dataset_id.clone(),
            run_id: identity.run_id.clone(),
            runtime_identity_hash: identity.runtime_identity_hash.clone(),
            catalog_hash: identity.catalog_hash.clone(),
            rank_key_catalog_hash: identity.rank_key_catalog_hash.clone(),
            source_manifest_hash: identity.source_manifest_hash.clone(),
            committed_offset: None,
            planned_offset: None,
            current_depth: None,
            fields: BTreeMap::new(),
        }
    }

    pub fn with_offsets(
        mut self,
        committed_offset: Option<u64>,
        planned_offset: Option<u64>,
        current_depth: Option<usize>,
    ) -> Self {
        self.committed_offset = committed_offset;
        self.planned_offset = planned_offset;
        self.current_depth = current_depth;
        self
    }

    pub fn with_field(mut self, key: impl Into<String>, value: impl Into<Value>) -> Self {
        self.fields.insert(key.into(), value.into());
        self
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CombProgressOffsets {
    pub committed_offset: Option<u64>,
    pub planned_offset: Option<u64>,
    pub current_depth: Option<usize>,
}

impl CombProgressOffsets {
    pub fn new(
        committed_offset: Option<u64>,
        planned_offset: Option<u64>,
        current_depth: Option<usize>,
    ) -> Self {
        Self {
            committed_offset,
            planned_offset,
            current_depth,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CombProgressEventWriter {
    path: PathBuf,
    identity: CombProgressIdentity,
    started_at: Instant,
}

impl CombProgressEventWriter {
    pub fn new(
        path: impl Into<PathBuf>,
        identity: CombProgressIdentity,
        started_at: Instant,
    ) -> Self {
        Self {
            path: path.into(),
            identity,
            started_at,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn identity(&self) -> &CombProgressIdentity {
        &self.identity
    }

    pub fn with_identity(&self, identity: CombProgressIdentity) -> Self {
        Self {
            path: self.path.clone(),
            identity,
            started_at: self.started_at,
        }
    }

    pub fn elapsed_ms(&self) -> u128 {
        self.started_at.elapsed().as_millis()
    }

    pub fn elapsed_human(&self) -> String {
        format_human_duration_ms(self.elapsed_ms())
    }

    pub fn write_event(
        &self,
        event: &str,
        phase: &str,
        level: &str,
        offsets: CombProgressOffsets,
        fields: Vec<(&str, Value)>,
    ) -> Result<()> {
        let mut event =
            CombProgressEvent::new(&self.identity, event, phase, level, self.elapsed_ms())
                .with_offsets(
                    offsets.committed_offset,
                    offsets.planned_offset,
                    offsets.current_depth,
                );
        for (key, value) in fields {
            event = event.with_field(key, value);
        }
        append_progress_jsonl(&self.path, &event)
    }

    pub fn write_run_failed(
        &self,
        phase: &str,
        error: impl AsRef<str>,
        offsets: CombProgressOffsets,
    ) -> Result<()> {
        self.write_event(
            "run_failed",
            phase,
            "ERROR",
            offsets,
            vec![
                ("elapsed", serde_json::json!(self.elapsed_human())),
                ("error", serde_json::json!(error.as_ref())),
            ],
        )
    }

    pub fn write_summary_written(
        &self,
        phase: &str,
        artifact_path: impl AsRef<Path>,
        summary_schema_version: impl Into<Value>,
        offsets: CombProgressOffsets,
        mut fields: Vec<(&str, Value)>,
    ) -> Result<()> {
        fields.push(("elapsed", serde_json::json!(self.elapsed_human())));
        fields.push((
            "artifact_path",
            serde_json::json!(artifact_path.as_ref().display().to_string()),
        ));
        fields.push(("summary_schema_version", summary_schema_version.into()));
        self.write_event("summary_written", phase, "INFO", offsets, fields)
    }
}

#[derive(Debug, Clone)]
pub struct CombHeartbeatSnapshot {
    pub total_combinations: u128,
    pub batch_index: usize,
    pub current_offset: u64,
    pub enumerated_this_run: u64,
    pub rejected: u64,
    pub stored: u64,
    pub batch_size: usize,
    pub current_depth: Option<usize>,
    pub fields: BTreeMap<String, Value>,
}

impl CombHeartbeatSnapshot {
    pub fn new(
        total_combinations: u128,
        batch_index: usize,
        current_offset: u64,
        enumerated_this_run: u64,
        rejected: u64,
        stored: u64,
        batch_size: usize,
    ) -> Self {
        Self {
            total_combinations,
            batch_index,
            current_offset,
            enumerated_this_run,
            rejected,
            stored,
            batch_size,
            current_depth: None,
            fields: BTreeMap::new(),
        }
    }

    pub fn with_current_depth(mut self, current_depth: Option<usize>) -> Self {
        self.current_depth = current_depth;
        self
    }

    pub fn with_field(mut self, key: impl Into<String>, value: impl Into<Value>) -> Self {
        self.fields.insert(key.into(), value.into());
        self
    }

    fn percent_complete(&self) -> f64 {
        if self.total_combinations == 0 {
            100.0
        } else {
            self.current_offset as f64 * 100.0 / self.total_combinations as f64
        }
    }

    fn is_complete(&self) -> bool {
        self.current_offset as u128 >= self.total_combinations
    }

    fn estimated_remaining_ms(&self, elapsed_ms: u128) -> Option<u128> {
        if self.is_complete() {
            return Some(0);
        }
        if elapsed_ms == 0 || self.enumerated_this_run == 0 {
            return None;
        }
        let remaining_combinations = self
            .total_combinations
            .saturating_sub(self.current_offset as u128);
        let estimated = remaining_combinations
            .saturating_mul(elapsed_ms)
            .checked_div(self.enumerated_this_run as u128)?;
        Some(estimated)
    }
}

#[derive(Debug, Clone)]
pub struct CombHeartbeatPolicy {
    pub min_interval_ms: u128,
    pub large_batch_size: usize,
}

impl Default for CombHeartbeatPolicy {
    fn default() -> Self {
        Self {
            min_interval_ms: 30_000,
            large_batch_size: 1_000_000,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CombProgressReporter {
    quiet: bool,
    human_log_path: Option<PathBuf>,
    event_writer: Option<CombProgressEventWriter>,
    identity: CombProgressIdentity,
    started_at: Instant,
    policy: CombHeartbeatPolicy,
    last_emit_ms: u128,
    messages: usize,
}

impl CombProgressReporter {
    pub fn new(
        human_log_path: Option<PathBuf>,
        progress_jsonl_path: Option<PathBuf>,
        identity: CombProgressIdentity,
        started_at: Instant,
        quiet: bool,
        policy: CombHeartbeatPolicy,
    ) -> Self {
        let event_writer = progress_jsonl_path
            .map(|path| CombProgressEventWriter::new(path, identity.clone(), started_at));
        Self {
            quiet,
            human_log_path,
            event_writer,
            identity,
            started_at,
            policy,
            last_emit_ms: 0,
            messages: 0,
        }
    }

    pub fn durable_run_dir(
        run_dir: &Path,
        identity: CombProgressIdentity,
        started_at: Instant,
        quiet: bool,
    ) -> Self {
        Self::new(
            Some(run_dir.join("logs/run.log")),
            Some(run_dir.join("logs/run.jsonl")),
            identity,
            started_at,
            quiet,
            CombHeartbeatPolicy::default(),
        )
    }

    pub fn transient(identity: CombProgressIdentity, started_at: Instant, quiet: bool) -> Self {
        Self::new(
            None,
            None,
            identity,
            started_at,
            quiet,
            CombHeartbeatPolicy::default(),
        )
    }

    pub fn messages(&self) -> usize {
        self.messages
    }

    pub fn elapsed_ms(&self) -> u128 {
        self.started_at.elapsed().as_millis()
    }

    pub fn elapsed_human(&self) -> String {
        format_human_duration_ms(self.elapsed_ms())
    }

    pub fn maybe_emit(&mut self, snapshot: &CombHeartbeatSnapshot) -> Result<()> {
        let elapsed_ms = self.elapsed_ms();
        let is_first = self.messages == 0;
        let interval_elapsed =
            elapsed_ms.saturating_sub(self.last_emit_ms) >= self.policy.min_interval_ms;
        let is_large_batch = snapshot.batch_size >= self.policy.large_batch_size;
        if !(is_first || snapshot.is_complete() || is_large_batch || interval_elapsed) {
            return Ok(());
        }

        self.emit(snapshot, elapsed_ms)?;
        self.last_emit_ms = elapsed_ms;
        Ok(())
    }

    fn emit(&mut self, snapshot: &CombHeartbeatSnapshot, elapsed_ms: u128) -> Result<()> {
        let elapsed = format_human_duration_ms(elapsed_ms);
        let remaining_ms = snapshot.estimated_remaining_ms(elapsed_ms);
        let time_remaining = remaining_ms
            .map(format_human_remaining_duration_ms)
            .unwrap_or_else(|| "unknown".to_string());
        let eta_timestamp = remaining_ms.map(eta_timestamp_rfc3339);
        let eta_confidence =
            eta_confidence(snapshot, remaining_ms, self.messages, elapsed_ms).to_string();
        let current_depth = snapshot
            .current_depth
            .map(|depth| depth.to_string())
            .unwrap_or_else(|| "n/a".to_string());
        let extra_fields = format_human_log_fields(&snapshot.fields);
        let message = format!(
            "shared comb progress phase=heartbeat source={} target={} dataset={} run={} batch={} offset={} enumerated_this_run={} total={} pct={:.4} rejected={} stored={} current_depth={} elapsed={} time_remaining_until_evaluation_finish={} evaluation_eta_confidence={}{}\n",
            self.identity.source_id,
            self.identity.target_id,
            self.identity.dataset_id,
            self.identity.run_id,
            snapshot.batch_index,
            snapshot.current_offset,
            snapshot.enumerated_this_run,
            snapshot.total_combinations,
            snapshot.percent_complete(),
            snapshot.rejected,
            snapshot.stored,
            current_depth,
            elapsed,
            time_remaining,
            eta_confidence,
            extra_fields
        );

        if let Some(path) = &self.human_log_path {
            append_timestamped_human_log(path, self.quiet, &message)?;
        } else if !self.quiet {
            print!("{}", timestamped_log_line(&message));
        }

        if let Some(writer) = &self.event_writer {
            let mut fields = vec![
                ("elapsed", Value::from(elapsed)),
                ("evaluation_elapsed_ms", serde_json::json!(elapsed_ms)),
                (
                    "evaluation_remaining_ms",
                    remaining_ms
                        .map(|value| serde_json::json!(value))
                        .unwrap_or(Value::Null),
                ),
                (
                    "evaluation_eta_timestamp",
                    eta_timestamp
                        .map(|value| serde_json::json!(value))
                        .unwrap_or(Value::Null),
                ),
                (
                    "evaluation_eta_confidence",
                    serde_json::json!(eta_confidence),
                ),
                (
                    "time_remaining_until_evaluation_finish",
                    serde_json::json!(time_remaining),
                ),
                ("batch", serde_json::json!(snapshot.batch_index)),
                ("batch_size", serde_json::json!(snapshot.batch_size)),
                (
                    "enumerated_this_run",
                    serde_json::json!(snapshot.enumerated_this_run),
                ),
                (
                    "total_combinations",
                    serde_json::json!(snapshot.total_combinations),
                ),
                (
                    "percent_complete",
                    serde_json::json!(snapshot.percent_complete()),
                ),
                ("rejected", serde_json::json!(snapshot.rejected)),
                ("stored", serde_json::json!(snapshot.stored)),
            ];
            for (key, value) in &snapshot.fields {
                fields.push((key.as_str(), value.clone()));
            }
            writer.write_event(
                "heartbeat",
                "evaluation",
                "INFO",
                CombProgressOffsets::new(
                    Some(snapshot.current_offset),
                    Some(snapshot.current_offset),
                    snapshot.current_depth,
                ),
                fields,
            )?;
        }

        self.messages += 1;
        Ok(())
    }
}

pub fn utc_timestamp_rfc3339() -> String {
    let now: DateTime<Utc> = SystemTime::now().into();
    now.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn format_human_log_fields(fields: &BTreeMap<String, Value>) -> String {
    if fields.is_empty() {
        return String::new();
    }

    let mut output = String::new();
    for (key, value) in fields {
        output.push(' ');
        output.push_str(key);
        output.push('=');
        output.push_str(&format_human_log_value(value));
    }
    output
}

fn format_human_log_value(value: &Value) -> String {
    match value {
        Value::Bool(value) => value.to_string(),
        Value::Number(number) => {
            if let Some(value) = number.as_u64() {
                format_u128_with_commas(value as u128)
            } else if let Some(value) = number.as_i64() {
                if value < 0 {
                    format!("-{}", format_u128_with_commas(value.unsigned_abs() as u128))
                } else {
                    format_u128_with_commas(value as u128)
                }
            } else {
                number.to_string()
            }
        }
        Value::String(value) => quote_human_log_string_if_needed(value),
        Value::Null => "null".to_string(),
        Value::Array(_) | Value::Object(_) => serde_json::to_string(value)
            .unwrap_or_else(|_| "<unserializable-json-value>".to_string()),
    }
}

fn quote_human_log_string_if_needed(value: &str) -> String {
    if value.is_empty()
        || value
            .chars()
            .any(|ch| ch.is_whitespace() || matches!(ch, '"' | '\'' | '=' | '\\'))
    {
        serde_json::to_string(value).unwrap_or_else(|_| "\"<unserializable-string>\"".to_string())
    } else {
        value.to_string()
    }
}

fn format_u128_with_commas(value: u128) -> String {
    let digits = value.to_string();
    let mut output = String::with_capacity(digits.len() + digits.len() / 3);
    let first_group_len = match digits.len() % 3 {
        0 => 3,
        len => len,
    };

    output.push_str(&digits[..first_group_len]);
    for chunk_start in (first_group_len..digits.len()).step_by(3) {
        output.push(',');
        output.push_str(&digits[chunk_start..chunk_start + 3]);
    }
    output
}

fn eta_confidence(
    snapshot: &CombHeartbeatSnapshot,
    remaining_ms: Option<u128>,
    prior_messages: usize,
    elapsed_ms: u128,
) -> &'static str {
    if remaining_ms.is_none() {
        return "warming_up";
    }
    if snapshot.is_complete() {
        return "complete";
    }
    if elapsed_ms < 5_000 || prior_messages == 0 {
        return "low";
    }
    if prior_messages < 3 || snapshot.percent_complete() < 10.0 {
        return "medium";
    }
    "high"
}

fn eta_timestamp_rfc3339(remaining_ms: u128) -> String {
    let capped_remaining_ms = remaining_ms.min(MAX_ETA_TIMESTAMP_REMAINING_MS) as i64;
    (Utc::now() + ChronoDuration::milliseconds(capped_remaining_ms))
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub fn format_human_remaining_duration_ms(milliseconds: u128) -> String {
    if milliseconds < 1_000 {
        return format!("{milliseconds}ms");
    }

    let total_seconds = milliseconds / 1_000;
    if total_seconds < 60 {
        return format!("{:.1}s", milliseconds as f64 / 1_000.0);
    }

    let days = total_seconds / 86_400;
    let hours = (total_seconds % 86_400) / 3_600;
    let minutes = (total_seconds % 3_600) / 60;
    let seconds = total_seconds % 60;
    if days > 0 {
        return format!("{days}d {hours:02}h {minutes:02}m {seconds:02}s");
    }
    if hours > 0 {
        return format!("{hours}h {minutes:02}m {seconds:02}s");
    }
    format!("{minutes}m {seconds:02}s")
}

pub fn format_human_duration_ms(milliseconds: u128) -> String {
    if milliseconds < 1_000 {
        return format!("{milliseconds}ms");
    }

    let total_seconds = milliseconds / 1_000;
    if total_seconds < 60 {
        return format!("{:.1}s", milliseconds as f64 / 1_000.0);
    }

    let total_minutes = total_seconds / 60;
    let seconds = total_seconds % 60;
    if total_minutes < 60 {
        return format!("{total_minutes}m {seconds:02}s");
    }

    let total_hours = total_minutes / 60;
    let minutes = total_minutes % 60;
    if total_hours < 24 {
        return format!("{total_hours}h {minutes:02}m");
    }

    let days = total_hours / 24;
    let hours = total_hours % 24;
    format!("{days}d {hours:02}h")
}

pub fn timestamped_log_line(message: &str) -> String {
    let message = message.trim_end_matches(['\r', '\n']);
    format!("{} {message}\n", utc_timestamp_rfc3339())
}

pub fn append_timestamped_human_log(path: &Path, quiet: bool, message: &str) -> Result<String> {
    let line = timestamped_log_line(message);
    if !quiet {
        print!("{line}");
    }
    append_text(path, &line)?;
    Ok(line)
}

pub fn append_progress_jsonl(path: &Path, event: &CombProgressEvent) -> Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("create progress event log parent {}", parent.display()))?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("open progress event log {}", path.display()))?;
    serde_json::to_writer(&mut file, event)
        .with_context(|| format!("serialize progress event {}", path.display()))?;
    file.write_all(b"\n")
        .with_context(|| format!("append progress event {}", path.display()))
}

pub fn read_last_progress_event(path: &Path) -> Result<Value> {
    let events = fs::read_to_string(path)
        .with_context(|| format!("read progress event log {}", path.display()))?;
    let last_line = events
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .with_context(|| format!("progress event log is empty: {}", path.display()))?;
    serde_json::from_str(last_line)
        .with_context(|| format!("parse last progress event {}", path.display()))
}

pub fn format_progress_event_status(event: &Value) -> String {
    format!(
        "timestamp={} source={} target={} dataset={} run={} phase={} event={} elapsed={} committed_offset={} planned_offset={} current_depth={}",
        json_str(event, "timestamp"),
        json_str(event, "source_id"),
        json_str(event, "target_id"),
        json_str(event, "dataset_id"),
        json_str(event, "run_id"),
        json_str(event, "phase"),
        json_str(event, "event"),
        json_str(event, "elapsed"),
        json_u64_or_null(event, "committed_offset"),
        json_u64_or_null(event, "planned_offset"),
        json_u64_or_null(event, "current_depth"),
    )
}

fn json_str<'a>(event: &'a Value, key: &str) -> &'a str {
    event.get(key).and_then(Value::as_str).unwrap_or("n/a")
}

fn json_u64_or_null(event: &Value, key: &str) -> String {
    event
        .get(key)
        .and_then(Value::as_u64)
        .map(|value| value.to_string())
        .unwrap_or_else(|| "n/a".to_string())
}

fn append_text(path: &Path, text: &str) -> Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)
            .with_context(|| format!("create progress log parent {}", parent.display()))?;
    }
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("open progress log {}", path.display()))?;
    file.write_all(text.as_bytes())
        .with_context(|| format!("append progress log {}", path.display()))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::json;
    use tempfile::tempdir;

    use super::{
        COMB_PROGRESS_SCHEMA_VERSION, CombHeartbeatPolicy, CombHeartbeatSnapshot,
        CombProgressEvent, CombProgressEventWriter, CombProgressIdentity, CombProgressOffsets,
        CombProgressReporter, PlannedProgressCursor, ProgressTracker, append_progress_jsonl,
        append_timestamped_human_log, eta_timestamp_rfc3339, format_human_duration_ms,
        format_human_remaining_duration_ms, format_progress_event_status, read_last_progress_event,
        timestamped_log_line,
    };

    fn tracker(processed: usize, limit: Option<usize>) -> ProgressTracker {
        ProgressTracker {
            processed,
            limit,
            start_offset: processed,
        }
    }

    #[test]
    fn next_batch_size_caps_to_remaining_limit() {
        let tracker = tracker(8, Some(10));

        assert_eq!(tracker.next_batch_size(16), 2);
    }

    #[test]
    fn next_batch_size_returns_zero_after_limit() {
        let tracker = tracker(10, Some(10));

        assert_eq!(tracker.next_batch_size(16), 0);
    }

    #[test]
    fn next_batch_size_preserves_requested_size_without_limit() {
        let tracker = tracker(8, None);

        assert_eq!(tracker.next_batch_size(16), 16);
    }

    #[test]
    fn planned_cursor_can_run_ahead_of_committed_progress() {
        let tracker = tracker(10, Some(25));
        let mut planner = PlannedProgressCursor::from_committed(&tracker);

        assert_eq!(planner.planned(), 10);
        assert_eq!(planner.next_batch_size(8), 8);
        assert!(planner.record_planned_batch(8));

        assert_eq!(
            tracker.processed(),
            10,
            "planning lookahead must not advance committed progress"
        );
        assert_eq!(planner.planned(), 18);
        assert_eq!(planner.next_batch_size(8), 7);
        assert!(!planner.record_planned_batch(7));
        assert_eq!(planner.next_batch_size(8), 0);
    }

    #[test]
    fn human_duration_uses_operator_friendly_units() {
        assert_eq!(format_human_duration_ms(123), "123ms");
        assert_eq!(format_human_duration_ms(12_345), "12.3s");
        assert_eq!(format_human_duration_ms(252_000), "4m 12s");
        assert_eq!(format_human_duration_ms(11_280_000), "3h 08m");
        assert_eq!(format_human_duration_ms(190_800_000), "2d 05h");
    }

    #[test]
    fn human_remaining_duration_keeps_precise_eta_units() {
        assert_eq!(format_human_remaining_duration_ms(123), "123ms");
        assert_eq!(format_human_remaining_duration_ms(12_345), "12.3s");
        assert_eq!(format_human_remaining_duration_ms(252_000), "4m 12s");
        assert_eq!(
            format_human_remaining_duration_ms(190_808_000),
            "2d 05h 00m 08s"
        );
    }

    #[test]
    fn eta_timestamp_caps_pathological_remaining_time() {
        let timestamp = eta_timestamp_rfc3339(u128::MAX);

        assert!(timestamp.contains('T'));
    }

    #[test]
    fn timestamped_log_line_prefixes_one_rfc3339_timestamp() {
        let line = timestamped_log_line("phase=heartbeat elapsed=1.0s\n");
        assert!(line.contains(" phase=heartbeat elapsed=1.0s\n"));
        assert_eq!(line.matches(" phase=").count(), 1);
        assert!(
            line.as_bytes().get(4) == Some(&b'-')
                && line.as_bytes().get(7) == Some(&b'-')
                && line.contains('T')
                && line.contains('Z')
        );
    }

    #[test]
    fn append_timestamped_human_log_writes_the_same_line_that_it_returns() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("logs/run.log");

        let line = append_timestamped_human_log(&path, true, "run initialized").unwrap();

        assert_eq!(fs::read_to_string(path).unwrap(), line);
        assert!(line.ends_with(" run initialized\n"));
    }

    #[test]
    fn progress_jsonl_includes_schema_timestamp_and_elapsed_time() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("logs/run.jsonl");
        let identity = CombProgressIdentity::new("sharadar", "target", "dataset", "run")
            .with_hashes("runtime", "catalog", "source", "rank");
        let event = CombProgressEvent::new(&identity, "heartbeat", "evaluation", "INFO", 42)
            .with_offsets(Some(10), Some(20), Some(2))
            .with_field("elapsed", json!("42ms"));

        append_progress_jsonl(&path, &event).unwrap();

        let line = fs::read_to_string(path).unwrap();
        let json: serde_json::Value = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(json["schema_version"], COMB_PROGRESS_SCHEMA_VERSION);
        assert_eq!(json["event"], "heartbeat");
        assert_eq!(json["phase"], "evaluation");
        assert_eq!(json["elapsed_ms"], 42);
        assert_eq!(json["source_id"], "sharadar");
        assert_eq!(json["committed_offset"], 10);
        assert_eq!(json["elapsed"], "42ms");
        assert!(json["timestamp"].as_str().unwrap().contains('T'));
    }

    #[test]
    fn heartbeat_human_log_includes_structured_snapshot_fields() {
        let dir = tempdir().unwrap();
        let identity = CombProgressIdentity::new("sharadar", "target", "dataset", "run");
        let mut reporter = CombProgressReporter::new(
            Some(dir.path().join("logs/run.log")),
            Some(dir.path().join("logs/run.jsonl")),
            identity,
            std::time::Instant::now(),
            true,
            CombHeartbeatPolicy {
                min_interval_ms: u128::MAX,
                large_batch_size: usize::MAX,
            },
        );

        let snapshot = CombHeartbeatSnapshot::new(1_000_000, 1, 10_000, 10_000, 3_000, 7, 10_000)
            .with_field("required_feature_rejected", json!(1_234_567_u64))
            .with_field("pruning_mode", json!("support subset"));

        reporter.maybe_emit(&snapshot).unwrap();

        let log = fs::read_to_string(dir.path().join("logs/run.log")).unwrap();
        assert!(log.contains("current_depth=n/a"));
        assert!(log.contains("time_remaining_until_evaluation_finish="));
        assert!(log.contains("required_feature_rejected=1,234,567"));
        assert!(log.contains("pruning_mode=\"support subset\""));

        let event = read_last_progress_event(&dir.path().join("logs/run.jsonl")).unwrap();
        assert_eq!(event["required_feature_rejected"], 1_234_567);
        assert_eq!(event["pruning_mode"], "support subset");
        assert!(event["evaluation_elapsed_ms"].as_u64().is_some());
        assert!(event["evaluation_eta_confidence"].as_str().is_some());
        assert!(
            event["time_remaining_until_evaluation_finish"]
                .as_str()
                .is_some()
        );
    }

    #[test]
    fn heartbeat_eta_uses_this_run_throughput_for_resume_safe_remaining_time() {
        let dir = tempdir().unwrap();
        let identity = CombProgressIdentity::new("sharadar", "target", "dataset", "run");
        let mut reporter = CombProgressReporter::new(
            Some(dir.path().join("logs/run.log")),
            Some(dir.path().join("logs/run.jsonl")),
            identity,
            std::time::Instant::now() - std::time::Duration::from_secs(10),
            true,
            CombHeartbeatPolicy {
                min_interval_ms: u128::MAX,
                large_batch_size: usize::MAX,
            },
        );

        let snapshot = CombHeartbeatSnapshot::new(1_000_000, 1, 600_000, 100_000, 3_000, 7, 10_000);

        reporter.maybe_emit(&snapshot).unwrap();

        let event = read_last_progress_event(&dir.path().join("logs/run.jsonl")).unwrap();
        assert!(event["evaluation_remaining_ms"].as_u64().is_some());
        assert!(event["evaluation_eta_timestamp"].as_str().is_some());
        assert_ne!(
            event["time_remaining_until_evaluation_finish"].as_str(),
            Some("unknown")
        );
    }

    #[test]
    fn progress_event_writer_centralizes_offsets_and_elapsed_fields() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("logs/run.jsonl");
        let identity = CombProgressIdentity::new("bars", "target", "dataset", "run");
        let writer = CombProgressEventWriter::new(&path, identity, std::time::Instant::now());

        writer
            .write_event(
                "batch_started",
                "evaluation",
                "INFO",
                CombProgressOffsets::new(Some(10), Some(20), Some(2)),
                vec![("elapsed", json!(writer.elapsed_human()))],
            )
            .unwrap();

        let event = read_last_progress_event(&path).unwrap();
        assert_eq!(event["event"], "batch_started");
        assert_eq!(event["committed_offset"], 10);
        assert_eq!(event["planned_offset"], 20);
        assert_eq!(event["current_depth"], 2);
        assert!(event["elapsed_ms"].as_u64().is_some());
    }

    #[test]
    fn progress_event_writer_emits_standard_run_failed_event() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("logs/run.jsonl");
        let identity = CombProgressIdentity::new("bars", "target", "dataset", "run");
        let writer = CombProgressEventWriter::new(&path, identity, std::time::Instant::now());

        writer
            .write_run_failed(
                "evaluation",
                "forced failure",
                CombProgressOffsets::new(Some(10), Some(20), Some(2)),
            )
            .unwrap();

        let event = read_last_progress_event(&path).unwrap();
        assert_eq!(event["event"], "run_failed");
        assert_eq!(event["phase"], "evaluation");
        assert_eq!(event["level"], "ERROR");
        assert_eq!(event["error"], "forced failure");
        assert_eq!(event["committed_offset"], 10);
        assert_eq!(event["planned_offset"], 20);
        assert_eq!(event["current_depth"], 2);
        assert!(event["timestamp"].as_str().unwrap().contains('T'));
        assert!(event["elapsed"].as_str().unwrap().ends_with("ms"));
    }

    #[test]
    fn progress_event_writer_emits_standard_summary_written_event() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("logs/run.jsonl");
        let identity = CombProgressIdentity::new("bars", "target", "dataset", "run")
            .with_catalog_hash("catalog_hash");
        let writer = CombProgressEventWriter::new(&path, identity, std::time::Instant::now());

        writer
            .write_summary_written(
                "summary",
                "runtime/summary.json",
                serde_json::json!("comb.runtime_summary.v1"),
                CombProgressOffsets::new(Some(10), Some(20), Some(2)),
                vec![("formula_rows", json!(42))],
            )
            .unwrap();

        let event = read_last_progress_event(&path).unwrap();
        assert_eq!(event["event"], "summary_written");
        assert_eq!(event["phase"], "summary");
        assert_eq!(event["level"], "INFO");
        assert_eq!(event["artifact_path"], "runtime/summary.json");
        assert_eq!(event["summary_schema_version"], "comb.runtime_summary.v1");
        assert_eq!(event["formula_rows"], 42);
        assert_eq!(event["catalog_hash"], "catalog_hash");
        assert_eq!(event["committed_offset"], 10);
        assert_eq!(event["planned_offset"], 20);
        assert_eq!(event["current_depth"], 2);
        assert!(event["timestamp"].as_str().unwrap().contains('T'));
        assert!(event["elapsed"].as_str().unwrap().ends_with("ms"));
    }

    #[test]
    fn last_progress_event_reader_and_formatter_are_shared_cli_contract() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("logs/run.jsonl");
        let identity = CombProgressIdentity::new("bars", "target", "dataset", "run");
        let first =
            CombProgressEvent::new(&identity, "evaluation_started", "evaluation", "INFO", 1)
                .with_offsets(None, Some(0), None)
                .with_field("elapsed", json!("1ms"));
        let second =
            CombProgressEvent::new(&identity, "evaluation_completed", "evaluation", "INFO", 42)
                .with_offsets(Some(10), Some(10), Some(1))
                .with_field("elapsed", json!("42ms"));

        append_progress_jsonl(&path, &first).unwrap();
        append_progress_jsonl(&path, &second).unwrap();

        let event = read_last_progress_event(&path).unwrap();
        let status = format_progress_event_status(&event);

        assert!(status.contains("source=bars"));
        assert!(status.contains("event=evaluation_completed"));
        assert!(status.contains("committed_offset=10"));
        assert!(status.contains("current_depth=1"));
    }

    #[test]
    fn heartbeat_reporter_writes_human_and_jsonl_progress() {
        let dir = tempdir().unwrap();
        let identity = CombProgressIdentity::new("sharadar", "target", "dataset", "run");
        let mut reporter = CombProgressReporter::new(
            Some(dir.path().join("logs/run.log")),
            Some(dir.path().join("logs/run.jsonl")),
            identity,
            std::time::Instant::now(),
            true,
            CombHeartbeatPolicy {
                min_interval_ms: 60_000,
                large_batch_size: 10,
            },
        );
        let snapshot = CombHeartbeatSnapshot::new(100, 1, 10, 10, 2, 3, 10)
            .with_current_depth(Some(2))
            .with_field("queue_depth", json!(1));

        reporter.maybe_emit(&snapshot).unwrap();

        assert_eq!(reporter.messages(), 1);
        let human = fs::read_to_string(dir.path().join("logs/run.log")).unwrap();
        assert!(human.contains("shared comb progress phase=heartbeat"));
        assert!(human.contains("source=sharadar"));
        assert!(human.contains("current_depth=2"));
        let event = read_last_progress_event(&dir.path().join("logs/run.jsonl")).unwrap();
        assert_eq!(event["event"], "heartbeat");
        assert_eq!(event["committed_offset"], 10);
        assert_eq!(event["current_depth"], 2);
        assert_eq!(event["queue_depth"], 1);
    }

    #[test]
    fn heartbeat_reporter_throttles_small_batches_until_interval_or_completion() {
        let identity = CombProgressIdentity::new("bars", "target", "dataset", "run");
        let mut reporter = CombProgressReporter::new(
            None,
            None,
            identity,
            std::time::Instant::now(),
            true,
            CombHeartbeatPolicy {
                min_interval_ms: 60_000,
                large_batch_size: 1_000,
            },
        );

        reporter
            .maybe_emit(&CombHeartbeatSnapshot::new(100, 1, 1, 1, 0, 0, 10))
            .unwrap();
        reporter
            .maybe_emit(&CombHeartbeatSnapshot::new(100, 2, 2, 2, 0, 0, 10))
            .unwrap();
        reporter
            .maybe_emit(&CombHeartbeatSnapshot::new(100, 3, 100, 100, 0, 0, 10))
            .unwrap();

        assert_eq!(reporter.messages(), 2);
    }
}
