//! Domain-neutral comb runtime contracts and lifecycle orchestration.
//!
//! The shared runner owns cold-path source preparation, target preparation,
//! evaluator invocation, progress events, run identity, and runtime summaries.
//! Domain evaluators still own hot-path semantics, so mature inner loops can
//! stay optimized without leaking strategy logic into the shared runtime.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::config::EvalDevice;

pub use crate::progress::{
    COMB_PROGRESS_SCHEMA_VERSION, CombHeartbeatPolicy, CombHeartbeatSnapshot, CombProgressEvent,
    CombProgressEventWriter, CombProgressIdentity, CombProgressOffsets, CombProgressReporter,
    append_progress_jsonl, append_timestamped_human_log, format_human_duration_ms,
    format_progress_event_status, read_last_progress_event, timestamped_log_line,
    utc_timestamp_rfc3339,
};

pub const COMB_RUNTIME_SUMMARY_SCHEMA_VERSION: &str = "comb.runtime_summary.v1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CombRunIdentity {
    pub source_id: String,
    pub target_id: String,
    pub dataset_id: String,
    pub run_id: String,
    pub runtime_identity_hash: Option<String>,
    pub catalog_hash: Option<String>,
    pub rank_key_catalog_hash: Option<String>,
    pub source_manifest_hash: Option<String>,
}

impl CombRunIdentity {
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

    pub fn progress_identity(&self) -> CombProgressIdentity {
        CombProgressIdentity {
            source_id: self.source_id.clone(),
            target_id: self.target_id.clone(),
            dataset_id: self.dataset_id.clone(),
            run_id: self.run_id.clone(),
            runtime_identity_hash: self.runtime_identity_hash.clone(),
            catalog_hash: self.catalog_hash.clone(),
            rank_key_catalog_hash: self.rank_key_catalog_hash.clone(),
            source_manifest_hash: self.source_manifest_hash.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CombRuntimeKnobs {
    pub max_depth: usize,
    pub min_samples: usize,
    pub batch_size: usize,
    pub workers: Option<usize>,
    pub report: CombReportMode,
    pub top_k: usize,
    pub max_drawdown: Option<f64>,
    pub max_drawdown_report: Option<f64>,
    pub min_calmar_report: Option<f64>,
    pub eval_device: EvalDevice,
    pub subset_pruning: bool,
    pub feature_pairs: bool,
}

impl CombRuntimeKnobs {
    pub fn validate(&self) -> Result<(), CombContractError> {
        if self.max_depth == 0 {
            return Err(CombContractError::NonPositive("max_depth"));
        }
        if self.min_samples == 0 {
            return Err(CombContractError::NonPositive("min_samples"));
        }
        if self.batch_size == 0 {
            return Err(CombContractError::NonPositive("batch_size"));
        }
        if self.top_k == 0 {
            return Err(CombContractError::NonPositive("top_k"));
        }
        if self.workers == Some(0) {
            return Err(CombContractError::NonPositive("workers"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CombReportMode {
    Full,
    Formula,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CombCatalogIdentity {
    pub predicate_catalog_hash: String,
    pub rank_key_catalog_hash: Option<String>,
    pub feature_pair_policy_hash: Option<String>,
    pub subset_pruning_policy_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreparedCombSource {
    pub source_id: String,
    pub manifest_hash: String,
    pub row_count: usize,
    pub metadata: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreparedCombTarget {
    pub target_id: String,
    pub catalog_identity: CombCatalogIdentity,
    pub predicate_count: usize,
    pub rank_key_count: usize,
    pub metadata: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CombEvaluationSummary {
    pub total_combinations: u128,
    pub start_offset: u64,
    pub final_offset: u64,
    pub completed: bool,
    pub formulas_evaluated: u64,
    pub formulas_stored: u64,
    pub elapsed_ms: u128,
    pub metadata: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CombRuntimeSummary {
    pub schema_version: String,
    pub generated_at: String,
    pub run_identity: CombRunIdentity,
    pub source_identity: Value,
    pub target_identity: Value,
    pub search_surface: Value,
    pub resume_window: Value,
    pub depth_frontier: Value,
    pub batch_telemetry: Value,
    pub phase_timings: Value,
    pub throughput: Value,
    pub support_pruning: Value,
    pub subset_pruning: Value,
    pub structural_pruning: Value,
    pub gpu_telemetry: Value,
    pub cpu_evaluation_telemetry: Value,
    pub writer_telemetry: Value,
    pub resource_telemetry: Value,
    pub report_output_telemetry: Value,
    pub validation_report_filter_counts: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain_summary: Option<Value>,
}

impl CombRuntimeSummary {
    pub fn new(run_identity: CombRunIdentity) -> Self {
        Self {
            schema_version: COMB_RUNTIME_SUMMARY_SCHEMA_VERSION.to_string(),
            generated_at: utc_timestamp_rfc3339(),
            run_identity,
            source_identity: empty_json_object(),
            target_identity: empty_json_object(),
            search_surface: empty_json_object(),
            resume_window: empty_json_object(),
            depth_frontier: empty_json_object(),
            batch_telemetry: empty_json_object(),
            phase_timings: empty_json_object(),
            throughput: empty_json_object(),
            support_pruning: empty_json_object(),
            subset_pruning: empty_json_object(),
            structural_pruning: empty_json_object(),
            gpu_telemetry: empty_json_object(),
            cpu_evaluation_telemetry: empty_json_object(),
            writer_telemetry: empty_json_object(),
            resource_telemetry: empty_json_object(),
            report_output_telemetry: empty_json_object(),
            validation_report_filter_counts: empty_json_object(),
            domain_summary: None,
        }
    }
}

fn empty_json_object() -> Value {
    json!({})
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CombContractError {
    #[error("{0} must be greater than zero")]
    NonPositive(&'static str),
}

pub trait CombSourceAdapter {
    type Prepared;

    fn source_id(&self) -> &str;
    fn prepare_source(&self) -> anyhow::Result<Self::Prepared>;
}

pub trait CombTargetAdapter<Source> {
    type Prepared;

    fn target_id(&self) -> &str;
    fn prepare_target(&self, source: &Source) -> anyhow::Result<Self::Prepared>;
}

pub trait CombEvaluator<Source, Target> {
    type Output;

    fn evaluate(
        &self,
        source: &Source,
        target: &Target,
        knobs: &CombRuntimeKnobs,
    ) -> anyhow::Result<Self::Output>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct CombPipelineOptions<'a> {
    pub progress_events: Option<&'a CombProgressEventWriter>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CombPipelineOutput<Source, Target, Evaluation> {
    pub prepared_source: Source,
    pub prepared_target: Target,
    pub evaluation: Evaluation,
    pub elapsed_ms: u128,
}

pub fn run_comb_pipeline<SourceAdapter, TargetAdapter, Evaluator>(
    source_adapter: &SourceAdapter,
    target_adapter: &TargetAdapter,
    evaluator: &Evaluator,
    knobs: &CombRuntimeKnobs,
    options: CombPipelineOptions<'_>,
) -> anyhow::Result<
    CombPipelineOutput<SourceAdapter::Prepared, TargetAdapter::Prepared, Evaluator::Output>,
>
where
    SourceAdapter: CombSourceAdapter,
    TargetAdapter: CombTargetAdapter<SourceAdapter::Prepared>,
    Evaluator: CombEvaluator<SourceAdapter::Prepared, TargetAdapter::Prepared>,
{
    let started = Instant::now();
    knobs.validate()?;
    write_pipeline_event(
        options.progress_events,
        "pipeline_started",
        "lifecycle",
        vec![
            ("source_adapter", json!(source_adapter.source_id())),
            ("target_adapter", json!(target_adapter.target_id())),
            ("max_depth", json!(knobs.max_depth)),
            ("min_samples", json!(knobs.min_samples)),
            ("batch_size", json!(knobs.batch_size)),
            ("feature_pairs", json!(knobs.feature_pairs)),
            ("subset_pruning", json!(knobs.subset_pruning)),
        ],
    )?;

    write_pipeline_event(
        options.progress_events,
        "source_prepare_started",
        "source_prepare",
        vec![("source_adapter", json!(source_adapter.source_id()))],
    )?;
    let prepared_source = source_adapter.prepare_source()?;
    write_pipeline_event(
        options.progress_events,
        "source_prepare_completed",
        "source_prepare",
        vec![("source_adapter", json!(source_adapter.source_id()))],
    )?;

    write_pipeline_event(
        options.progress_events,
        "target_prepare_started",
        "target_prepare",
        vec![("target_adapter", json!(target_adapter.target_id()))],
    )?;
    let prepared_target = target_adapter.prepare_target(&prepared_source)?;
    write_pipeline_event(
        options.progress_events,
        "target_prepare_completed",
        "target_prepare",
        vec![("target_adapter", json!(target_adapter.target_id()))],
    )?;

    write_pipeline_event(
        options.progress_events,
        "evaluation_started",
        "evaluation",
        vec![
            ("source_adapter", json!(source_adapter.source_id())),
            ("target_adapter", json!(target_adapter.target_id())),
        ],
    )?;
    let evaluation = evaluator.evaluate(&prepared_source, &prepared_target, knobs)?;
    write_pipeline_event(
        options.progress_events,
        "evaluation_completed",
        "evaluation",
        vec![
            ("source_adapter", json!(source_adapter.source_id())),
            ("target_adapter", json!(target_adapter.target_id())),
        ],
    )?;
    write_pipeline_event(
        options.progress_events,
        "pipeline_completed",
        "lifecycle",
        vec![
            ("source_adapter", json!(source_adapter.source_id())),
            ("target_adapter", json!(target_adapter.target_id())),
            ("elapsed_ms_total", json!(started.elapsed().as_millis())),
        ],
    )?;

    Ok(CombPipelineOutput {
        prepared_source,
        prepared_target,
        evaluation,
        elapsed_ms: started.elapsed().as_millis(),
    })
}

fn write_pipeline_event(
    writer: Option<&CombProgressEventWriter>,
    event: &str,
    phase: &str,
    fields: Vec<(&str, Value)>,
) -> anyhow::Result<()> {
    let Some(writer) = writer else {
        return Ok(());
    };
    let mut event_fields = Vec::with_capacity(fields.len() + 1);
    event_fields.push(("elapsed", json!(writer.elapsed_human())));
    event_fields.extend(fields);
    writer.write_event(
        event,
        phase,
        "INFO",
        CombProgressOffsets::default(),
        event_fields,
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CombRunLocator {
    pub runs_root: PathBuf,
    pub layout: CombRunPathLayout,
    pub target_id: String,
    pub dataset_id: String,
    pub run_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum CombRunPathLayout {
    LegacyBars { direction: String },
    SourceTarget { source_id: String },
}

impl CombRunLocator {
    pub fn legacy_bars(
        runs_root: impl Into<PathBuf>,
        target_id: impl Into<String>,
        direction: impl Into<String>,
        dataset_id: impl Into<String>,
        run_id: impl Into<String>,
    ) -> Self {
        Self {
            runs_root: runs_root.into(),
            layout: CombRunPathLayout::LegacyBars {
                direction: direction.into(),
            },
            target_id: target_id.into(),
            dataset_id: dataset_id.into(),
            run_id: run_id.into(),
        }
    }

    pub fn source_target(
        runs_root: impl Into<PathBuf>,
        source_id: impl Into<String>,
        target_id: impl Into<String>,
        dataset_id: impl Into<String>,
        run_id: impl Into<String>,
    ) -> Self {
        Self {
            runs_root: runs_root.into(),
            layout: CombRunPathLayout::SourceTarget {
                source_id: source_id.into(),
            },
            target_id: target_id.into(),
            dataset_id: dataset_id.into(),
            run_id: run_id.into(),
        }
    }

    pub fn run_dir(&self) -> PathBuf {
        let base = self.runs_root.join("comb");
        match &self.layout {
            CombRunPathLayout::LegacyBars { direction } => base
                .join(&self.target_id)
                .join(direction)
                .join(&self.dataset_id)
                .join(&self.run_id),
            CombRunPathLayout::SourceTarget { source_id } => base
                .join(source_id)
                .join(&self.target_id)
                .join(&self.dataset_id)
                .join(&self.run_id),
        }
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.run_dir().join("logs")
    }

    pub fn human_log_path(&self) -> PathBuf {
        self.logs_dir().join("run.log")
    }

    pub fn progress_jsonl_path(&self) -> PathBuf {
        self.logs_dir().join("run.jsonl")
    }
}

pub fn infer_dataset_and_run_id_from_run_dir(run_dir: &Path) -> (String, String) {
    let mut components = run_dir
        .components()
        .filter_map(|component| component.as_os_str().to_str())
        .filter(|segment| !segment.is_empty())
        .rev();
    let run_id = components.next().unwrap_or("run").to_string();
    let dataset_id = components.next().unwrap_or("dataset").to_string();
    (dataset_id, run_id)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Instant;

    use tempfile::tempdir;

    use super::*;

    struct TestSourceAdapter;
    struct TestTargetAdapter;
    struct TestEvaluator;

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct TestSource {
        rows: usize,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct TestTarget {
        predicates: usize,
    }

    impl CombSourceAdapter for TestSourceAdapter {
        type Prepared = TestSource;

        fn source_id(&self) -> &str {
            "test-source"
        }

        fn prepare_source(&self) -> anyhow::Result<Self::Prepared> {
            Ok(TestSource { rows: 10 })
        }
    }

    impl CombTargetAdapter<TestSource> for TestTargetAdapter {
        type Prepared = TestTarget;

        fn target_id(&self) -> &str {
            "test-target"
        }

        fn prepare_target(&self, source: &TestSource) -> anyhow::Result<Self::Prepared> {
            Ok(TestTarget {
                predicates: source.rows / 2,
            })
        }
    }

    impl CombEvaluator<TestSource, TestTarget> for TestEvaluator {
        type Output = usize;

        fn evaluate(
            &self,
            source: &TestSource,
            target: &TestTarget,
            knobs: &CombRuntimeKnobs,
        ) -> anyhow::Result<Self::Output> {
            Ok(source.rows + target.predicates + knobs.max_depth)
        }
    }

    #[test]
    fn run_identity_converts_to_progress_identity_without_losing_hashes() {
        let identity = CombRunIdentity::new("source", "target", "dataset", "run")
            .with_hashes("runtime", "catalog", "manifest", "rank");

        let progress = identity.progress_identity();

        assert_eq!(progress.source_id, "source");
        assert_eq!(progress.target_id, "target");
        assert_eq!(progress.dataset_id, "dataset");
        assert_eq!(progress.run_id, "run");
        assert_eq!(progress.runtime_identity_hash.as_deref(), Some("runtime"));
        assert_eq!(progress.catalog_hash.as_deref(), Some("catalog"));
        assert_eq!(progress.rank_key_catalog_hash.as_deref(), Some("rank"));
        assert_eq!(progress.source_manifest_hash.as_deref(), Some("manifest"));
    }

    #[test]
    fn runtime_summary_exposes_required_shared_sections() {
        let summary =
            CombRuntimeSummary::new(CombRunIdentity::new("source", "target", "dataset", "run"));
        let value = serde_json::to_value(&summary).unwrap();

        assert_eq!(
            value["schema_version"],
            json!(COMB_RUNTIME_SUMMARY_SCHEMA_VERSION)
        );
        assert!(value["generated_at"].as_str().unwrap().contains('T'));
        for section in [
            "run_identity",
            "source_identity",
            "target_identity",
            "search_surface",
            "resume_window",
            "depth_frontier",
            "batch_telemetry",
            "phase_timings",
            "throughput",
            "support_pruning",
            "subset_pruning",
            "structural_pruning",
            "gpu_telemetry",
            "cpu_evaluation_telemetry",
            "writer_telemetry",
            "resource_telemetry",
            "report_output_telemetry",
            "validation_report_filter_counts",
        ] {
            assert!(value.get(section).is_some(), "missing {section}");
        }
    }

    #[test]
    fn runtime_knobs_fail_closed_for_zero_hot_path_controls() {
        let knobs = CombRuntimeKnobs {
            max_depth: 0,
            min_samples: 1,
            batch_size: 1,
            workers: None,
            report: CombReportMode::Full,
            top_k: 1,
            max_drawdown: None,
            max_drawdown_report: None,
            min_calmar_report: None,
            eval_device: EvalDevice::Cpu,
            subset_pruning: true,
            feature_pairs: false,
        };

        assert_eq!(
            knobs.validate(),
            Err(CombContractError::NonPositive("max_depth"))
        );
    }

    #[test]
    fn pipeline_runner_sequences_source_target_and_evaluation() {
        let output = run_comb_pipeline(
            &TestSourceAdapter,
            &TestTargetAdapter,
            &TestEvaluator,
            &test_knobs(),
            CombPipelineOptions::default(),
        )
        .unwrap();

        assert_eq!(output.prepared_source, TestSource { rows: 10 });
        assert_eq!(output.prepared_target, TestTarget { predicates: 5 });
        assert_eq!(output.evaluation, 17);
    }

    #[test]
    fn pipeline_runner_writes_shared_progress_events() {
        let dir = tempdir().unwrap();
        let event_path = dir.path().join("logs/run.jsonl");
        let identity = CombRunIdentity::new("test-source", "test-target", "dataset", "run")
            .with_hashes("runtime", "catalog", "source-manifest", "rank")
            .progress_identity();
        let writer = CombProgressEventWriter::new(&event_path, identity, Instant::now());

        run_comb_pipeline(
            &TestSourceAdapter,
            &TestTargetAdapter,
            &TestEvaluator,
            &test_knobs(),
            CombPipelineOptions {
                progress_events: Some(&writer),
            },
        )
        .unwrap();

        let events = fs::read_to_string(event_path).unwrap();
        assert!(events.contains("\"event\":\"pipeline_started\""));
        assert!(events.contains("\"event\":\"source_prepare_started\""));
        assert!(events.contains("\"event\":\"target_prepare_completed\""));
        assert!(events.contains("\"event\":\"evaluation_completed\""));
        assert!(events.contains("\"event\":\"pipeline_completed\""));

        let first: Value = serde_json::from_str(events.lines().next().unwrap()).unwrap();
        assert_eq!(first["schema_version"], COMB_PROGRESS_SCHEMA_VERSION);
        assert_eq!(first["source_id"], "test-source");
        assert_eq!(first["target_id"], "test-target");
        assert_eq!(first["runtime_identity_hash"], "runtime");
        assert!(first["elapsed_ms"].is_number());
    }

    #[test]
    fn run_locator_builds_legacy_bars_layout_without_source_segment() {
        let locator =
            CombRunLocator::legacy_bars("runs/artifacts", "atr_tp_atr_stop", "long", "es", "run");

        assert_eq!(
            locator.run_dir(),
            PathBuf::from("runs/artifacts/comb/atr_tp_atr_stop/long/es/run")
        );
        assert_eq!(
            locator.progress_jsonl_path(),
            PathBuf::from("runs/artifacts/comb/atr_tp_atr_stop/long/es/run/logs/run.jsonl")
        );
    }

    #[test]
    fn run_locator_builds_source_target_layout_with_source_segment() {
        let locator = CombRunLocator::source_target(
            "runs/artifacts",
            "sharadar",
            "monthly_topn",
            "sharadar2",
            "run",
        );

        assert_eq!(
            locator.run_dir(),
            PathBuf::from("runs/artifacts/comb/sharadar/monthly_topn/sharadar2/run")
        );
        assert_eq!(
            locator.human_log_path(),
            PathBuf::from("runs/artifacts/comb/sharadar/monthly_topn/sharadar2/run/logs/run.log")
        );
    }

    #[test]
    fn run_dir_inference_uses_last_two_path_segments() {
        assert_eq!(
            infer_dataset_and_run_id_from_run_dir(Path::new(
                "runs/artifacts/comb/atr_tp_atr_stop/long/es_30m/run_01"
            )),
            ("es_30m".to_string(), "run_01".to_string())
        );
    }

    fn test_knobs() -> CombRuntimeKnobs {
        CombRuntimeKnobs {
            max_depth: 2,
            min_samples: 1,
            batch_size: 10,
            workers: None,
            report: CombReportMode::Full,
            top_k: 10,
            max_drawdown: None,
            max_drawdown_report: None,
            min_calmar_report: None,
            eval_device: EvalDevice::Cpu,
            subset_pruning: true,
            feature_pairs: false,
        }
    }
}
