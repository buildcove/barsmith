use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use serde_json::{Value, json};

use crate::comb::{COMB_RUNTIME_SUMMARY_SCHEMA_VERSION, infer_dataset_and_run_id_from_run_dir};
use crate::config::Config;
use crate::progress::{
    CombProgressEventWriter as CoreCombProgressEventWriter, CombProgressIdentity,
    CombProgressOffsets, format_human_duration_ms,
};

use super::progress_log_stage::BatchProgressLogInput;

#[derive(Clone)]
pub(super) struct CombProgressEventWriter {
    inner: CoreCombProgressEventWriter,
}

#[derive(Clone)]
pub(super) struct BatchHeartbeatState {
    pub(super) batch_number: usize,
    pub(super) committed_offset: u64,
    pub(super) planned_offset: u64,
    pub(super) current_depth: usize,
    pub(super) batch_size: usize,
    pub(super) enumerated_this_run: u64,
    pub(super) batch_pruned: usize,
    pub(super) batch_policy_skipped: usize,
    pub(super) started_at: Instant,
}

pub(super) struct BatchStartedEvent {
    pub(super) batch_number: usize,
    pub(super) committed_offset: u64,
    pub(super) planned_offset: u64,
    pub(super) current_depth: usize,
    pub(super) batch_size: usize,
    pub(super) enumerated_this_run: u64,
    pub(super) batch_pruned: usize,
    pub(super) batch_policy_skipped: usize,
}

pub(super) struct EvaluationCompletedEvent {
    pub(super) committed_offset: u64,
    pub(super) planned_offset: u64,
    pub(super) batches_processed: usize,
    pub(super) total_enumerated: u64,
    pub(super) total_pruned: u64,
    pub(super) total_evaluated: u64,
    pub(super) total_stored: u64,
    pub(super) total_gpu_under_min: u64,
    pub(super) total_policy_skipped: u64,
    pub(super) total_drawdown_stopped: u64,
}

enum BatchHeartbeatCommand {
    Start(BatchHeartbeatState),
    Clear,
    Stop,
}

pub(super) struct BatchHeartbeatThread {
    tx: mpsc::Sender<BatchHeartbeatCommand>,
    handle: Option<thread::JoinHandle<()>>,
}

impl BatchHeartbeatThread {
    pub(super) fn start(writer: CombProgressEventWriter, interval: Duration) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let handle = thread::Builder::new()
            .name("barsmith-batch-heartbeat".to_string())
            .spawn(move || {
                let mut state: Option<BatchHeartbeatState> = None;
                loop {
                    match rx.recv_timeout(interval) {
                        Ok(BatchHeartbeatCommand::Start(next_state)) => state = Some(next_state),
                        Ok(BatchHeartbeatCommand::Clear) => state = None,
                        Ok(BatchHeartbeatCommand::Stop)
                        | Err(mpsc::RecvTimeoutError::Disconnected) => {
                            break;
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            if let Some(snapshot) = state.as_ref() {
                                let _ = writer.write_batch_heartbeat(snapshot);
                            }
                        }
                    }
                }
            })
            .map_err(|error| {
                anyhow::anyhow!("failed to spawn barsmith batch heartbeat thread: {error}")
            })?;

        Ok(Self {
            tx,
            handle: Some(handle),
        })
    }

    pub(super) fn start_batch(&self, state: BatchHeartbeatState) {
        let _ = self.tx.send(BatchHeartbeatCommand::Start(state));
    }

    pub(super) fn clear_batch(&self) {
        let _ = self.tx.send(BatchHeartbeatCommand::Clear);
    }
}

impl Drop for BatchHeartbeatThread {
    fn drop(&mut self) {
        let _ = self.tx.send(BatchHeartbeatCommand::Stop);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl CombProgressEventWriter {
    pub(super) fn from_config(config: &Config, started_at: Instant) -> Self {
        let identity = bars_comb_progress_identity(config);
        Self {
            inner: CoreCombProgressEventWriter::new(
                config.output_dir.join("logs").join("run.jsonl"),
                identity,
                started_at,
            ),
        }
    }

    pub(super) fn write_evaluation_started(
        &self,
        config: &Config,
        total_to_process: Option<u64>,
    ) -> Result<()> {
        self.write_event(
            "evaluation_started",
            "evaluation",
            Some(config.resume_offset),
            Some(config.resume_offset),
            None,
            vec![
                ("elapsed", json!(self.elapsed_human())),
                ("max_depth", json!(config.max_depth)),
                ("min_samples", json!(config.min_sample_size)),
                ("batch_size", json!(config.batch_size)),
                ("workers", json!(config.n_workers.max(1))),
                ("direction", json!(format!("{:?}", config.direction))),
                ("eval_device", json!(format!("{:?}", config.eval_device))),
                ("feature_pairs", json!(config.enable_feature_pairs)),
                ("subset_pruning", json!(config.enable_subset_pruning)),
                ("total_to_process", json!(total_to_process)),
            ],
        )
    }

    pub(super) fn write_batch_completed(
        &self,
        input: &BatchProgressLogInput,
        planned_offset: u64,
    ) -> Result<()> {
        let total_ms = ms(input.enum_secs)
            + ms(input.filter_secs)
            + ms(input.gpu_count_secs)
            + ms(input.eval_secs)
            + ms(input.ingest_secs)
            + ms(input.subset_save_secs);
        self.write_event(
            "batch_completed",
            "evaluation",
            Some(input.resume_offset),
            Some(planned_offset),
            Some(input.current_depth),
            vec![
                ("elapsed", json!(self.elapsed_human())),
                ("batch", json!(input.batches_processed)),
                ("enumerated_this_run", json!(input.enumerated)),
                ("batch_size", json!(input.batch_len)),
                ("batch_pruned", json!(input.batch_pruned)),
                ("batch_policy_skipped", json!(input.batch_policy_skipped)),
                (
                    "batch_drawdown_stopped",
                    json!(input.batch_drawdown_stopped),
                ),
                ("batch_evaluated", json!(input.batch_evaluated)),
                ("batch_stored", json!(input.batch_stored)),
                ("batch_gpu_under_min", json!(input.batch_gpu_under_min)),
                (
                    "writer_pending_batches",
                    json!(input.writer_pending_batches),
                ),
                (
                    "writer_max_pending_batches",
                    json!(input.writer_max_pending_batches),
                ),
                ("enum_ms", json!(ms(input.enum_secs))),
                ("filter_ms", json!(ms(input.filter_secs))),
                ("gpu_count_ms", json!(ms(input.gpu_count_secs))),
                ("eval_ms", json!(ms(input.eval_secs))),
                ("ingest_ms", json!(ms(input.ingest_secs))),
                ("subset_save_ms", json!(ms(input.subset_save_secs))),
                ("subset_prune_ms", json!(ms(input.subset_secs))),
                ("struct_prune_ms", json!(ms(input.struct_secs))),
                ("total_ms", json!(total_ms)),
            ],
        )
    }

    pub(super) fn write_batch_started(&self, event: BatchStartedEvent) -> Result<()> {
        self.write_event(
            "batch_started",
            "evaluation",
            Some(event.committed_offset),
            Some(event.planned_offset),
            Some(event.current_depth),
            vec![
                ("elapsed", json!(self.elapsed_human())),
                ("batch", json!(event.batch_number)),
                ("batch_size", json!(event.batch_size)),
                ("enumerated_this_run", json!(event.enumerated_this_run)),
                ("batch_pruned", json!(event.batch_pruned)),
                ("batch_policy_skipped", json!(event.batch_policy_skipped)),
            ],
        )
    }

    pub(super) fn write_batch_heartbeat(&self, state: &BatchHeartbeatState) -> Result<()> {
        let batch_age_ms = state.started_at.elapsed().as_millis();
        self.write_event(
            "heartbeat",
            "evaluation",
            Some(state.committed_offset),
            Some(state.planned_offset),
            Some(state.current_depth),
            vec![
                ("elapsed", json!(self.elapsed_human())),
                ("batch_age", json!(format_human_duration_ms(batch_age_ms))),
                ("batch_age_ms", json!(batch_age_ms)),
                ("batch", json!(state.batch_number)),
                ("batch_size", json!(state.batch_size)),
                ("enumerated_this_run", json!(state.enumerated_this_run)),
                ("batch_pruned", json!(state.batch_pruned)),
                ("batch_policy_skipped", json!(state.batch_policy_skipped)),
            ],
        )
    }

    pub(super) fn write_gpu_count_first_disabled(
        &self,
        committed_offset: u64,
        planned_offset: u64,
        error: &str,
    ) -> Result<()> {
        self.write_event(
            "gpu_count_first_disabled_after_error",
            "gpu_count_first",
            Some(committed_offset),
            Some(planned_offset),
            None,
            vec![
                ("elapsed", json!(self.elapsed_human())),
                ("error", json!(error)),
            ],
        )
    }

    pub(super) fn write_evaluation_completed(&self, event: EvaluationCompletedEvent) -> Result<()> {
        self.write_event(
            "evaluation_completed",
            "evaluation",
            Some(event.committed_offset),
            Some(event.planned_offset),
            None,
            vec![
                ("elapsed", json!(self.elapsed_human())),
                ("batches_processed", json!(event.batches_processed)),
                ("total_enumerated", json!(event.total_enumerated)),
                ("total_pruned", json!(event.total_pruned)),
                ("total_evaluated", json!(event.total_evaluated)),
                ("total_stored", json!(event.total_stored)),
                ("total_gpu_under_min", json!(event.total_gpu_under_min)),
                ("total_policy_skipped", json!(event.total_policy_skipped)),
                (
                    "total_drawdown_stopped",
                    json!(event.total_drawdown_stopped),
                ),
            ],
        )
    }

    pub(super) fn write_summary_written(
        &self,
        committed_offset: u64,
        planned_offset: u64,
    ) -> Result<()> {
        self.inner.write_summary_written(
            "summary",
            "runtime/summary.json",
            json!(COMB_RUNTIME_SUMMARY_SCHEMA_VERSION),
            CombProgressOffsets::new(Some(committed_offset), Some(planned_offset), None),
            vec![("legacy_artifact_path", json!("run_summary.json"))],
        )
    }

    fn write_event(
        &self,
        event: &str,
        phase: &str,
        committed_offset: Option<u64>,
        planned_offset: Option<u64>,
        current_depth: Option<usize>,
        fields: Vec<(&str, Value)>,
    ) -> Result<()> {
        self.inner.write_event(
            event,
            phase,
            "INFO",
            CombProgressOffsets::new(committed_offset, planned_offset, current_depth),
            fields,
        )
    }

    fn elapsed_human(&self) -> String {
        self.inner.elapsed_human()
    }
}

pub(super) fn bars_comb_progress_identity(config: &Config) -> CombProgressIdentity {
    let (dataset_id, run_id) = dataset_and_run_id_from_output_dir(&config.output_dir);
    let identity = CombProgressIdentity::new("bars", config.target.clone(), dataset_id, run_id);
    if let Some(catalog_hash) = config.catalog_hash.as_ref() {
        identity.with_catalog_hash(catalog_hash.clone())
    } else {
        identity
    }
}

fn dataset_and_run_id_from_output_dir(output_dir: &std::path::Path) -> (String, String) {
    infer_dataset_and_run_id_from_run_dir(output_dir)
}

fn ms(seconds: f32) -> u64 {
    (seconds * 1000.0).round() as u64
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use tempfile::tempdir;

    use crate::config::{
        Config, Direction, EvalDevice, EvalProfileMode, PositionSizingMode, ReportMetricsMode,
        StackingMode, StatsDetail, StopDistanceUnit,
    };

    use super::*;

    fn config(output_dir: PathBuf) -> Config {
        Config {
            input_csv: PathBuf::from("input.csv"),
            source_csv: None,
            direction: Direction::Long,
            target: "atr_tp_atr_stop".to_string(),
            output_dir,
            max_depth: 2,
            min_sample_size: 24,
            min_sample_size_report: 24,
            include_date_start: None,
            include_date_end: None,
            batch_size: 1_000,
            n_workers: 2,
            auto_batch: false,
            resume_offset: 0,
            explicit_resume_offset: false,
            max_combos: None,
            dry_run: false,
            quiet: true,
            report_metrics: ReportMetricsMode::Off,
            report_top: 10,
            force_recompute: false,
            max_drawdown: 30.0,
            max_drawdown_report: None,
            min_calmar_report: None,
            strict_min_pruning: false,
            enable_subset_pruning: true,
            enable_feature_pairs: true,
            feature_pairs_limit: None,
            catalog_hash: Some("catalog".to_string()),
            stats_detail: StatsDetail::Core,
            eval_profile: EvalProfileMode::Off,
            eval_device: EvalDevice::Cpu,
            eval_profile_sample_rate: 1,
            s3_output: None,
            s3_upload_each_batch: false,
            capital_dollar: None,
            risk_pct_per_trade: None,
            equity_time_years: None,
            asset: None,
            risk_per_trade_dollar: None,
            cost_per_trade_dollar: None,
            cost_per_trade_r: None,
            dollars_per_r: None,
            tick_size: None,
            stacking_mode: StackingMode::NoStacking,
            position_sizing: PositionSizingMode::Contracts,
            stop_distance_column: None,
            stop_distance_unit: StopDistanceUnit::Points,
            min_contracts: 1,
            max_contracts: None,
            point_value: None,
            tick_value: None,
            margin_per_contract_dollar: None,
            require_any_features: Vec::new(),
        }
    }

    #[test]
    fn bars_progress_identity_uses_standard_output_dataset_and_run_segments() {
        let config = config(PathBuf::from(
            "runs/artifacts/comb/atr_tp_atr_stop/long/es_30m/run_01",
        ));

        let identity = bars_comb_progress_identity(&config);

        assert_eq!(identity.source_id, "bars");
        assert_eq!(identity.target_id, "atr_tp_atr_stop");
        assert_eq!(identity.dataset_id, "es_30m");
        assert_eq!(identity.run_id, "run_01");
        assert_eq!(identity.catalog_hash.as_deref(), Some("catalog"));
    }

    #[test]
    fn event_writer_persists_schema_timestamp_and_offsets() {
        let dir = tempdir().unwrap();
        let config = config(dir.path().join("comb/atr_tp_atr_stop/long/es_30m/run_01"));
        let writer = CombProgressEventWriter::from_config(&config, Instant::now());

        writer
            .write_evaluation_started(&config, Some(1_000))
            .unwrap();

        let raw = std::fs::read_to_string(config.output_dir.join("logs/run.jsonl")).unwrap();
        let event: serde_json::Value = serde_json::from_str(raw.trim()).unwrap();
        assert_eq!(event["schema_version"], "comb.progress.v1");
        assert_eq!(event["event"], "evaluation_started");
        assert_eq!(event["source_id"], "bars");
        assert_eq!(event["dataset_id"], "es_30m");
        assert_eq!(event["run_id"], "run_01");
        assert_eq!(event["committed_offset"], 0);
        assert_eq!(event["planned_offset"], 0);
        assert_eq!(event["total_to_process"], 1_000);
        assert!(event["timestamp"].as_str().unwrap().contains('T'));
    }

    #[test]
    fn batch_heartbeat_thread_emits_for_long_in_flight_batch() {
        let dir = tempdir().unwrap();
        let config = config(dir.path().join("comb/atr_tp_atr_stop/long/es_30m/run_01"));
        let writer = CombProgressEventWriter::from_config(&config, Instant::now());
        let heartbeat = BatchHeartbeatThread::start(writer, Duration::from_millis(5)).unwrap();

        heartbeat.start_batch(BatchHeartbeatState {
            batch_number: 1,
            committed_offset: 10,
            planned_offset: 20,
            current_depth: 2,
            batch_size: 1_000,
            enumerated_this_run: 10,
            batch_pruned: 3,
            batch_policy_skipped: 1,
            started_at: Instant::now(),
        });

        let progress_path = config.output_dir.join("logs/run.jsonl");
        let deadline = Instant::now() + Duration::from_secs(1);
        while !progress_path.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        heartbeat.clear_batch();
        drop(heartbeat);

        let raw = std::fs::read_to_string(progress_path).unwrap();
        let event: serde_json::Value = serde_json::from_str(raw.lines().next().unwrap()).unwrap();
        assert_eq!(event["event"], "heartbeat");
        assert_eq!(event["phase"], "evaluation");
        assert_eq!(event["batch"], 1);
        assert_eq!(event["committed_offset"], 10);
        assert_eq!(event["planned_offset"], 20);
        assert_eq!(event["current_depth"], 2);
        assert!(event["batch_age"].as_str().unwrap().ends_with("ms"));
        assert!(event["timestamp"].as_str().unwrap().contains('T'));
    }
}
