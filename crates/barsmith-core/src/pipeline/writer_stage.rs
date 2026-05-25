use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::mpsc;
use std::thread;
use std::time::Instant;

use anyhow::{Context, Result, anyhow};
use tracing::{info, warn};

use crate::config::Config;
use crate::s3::S3Destination;
use crate::stats::StatSummary;
use crate::storage::CumulativeStore;

use super::telemetry::format_int;

pub(super) const WRITER_CHANNEL_CAPACITY_BATCHES: u64 = 2;
const S3_UPLOAD_QUEUE_CAPACITY_TASKS: usize = 8;
const NO_FIRST_BATCH_PERSIST_MS: u64 = u64::MAX;

/// Messages sent from the evaluation loop to the writer thread to decouple
/// Parquet/DuckDB I/O from combination evaluation.
pub(super) enum StoreMsg {
    Ingest {
        queued_at: Instant,
        combinations: Vec<String>,
        stats: Vec<StatSummary>,
        resume_offsets: Vec<u64>,
        enumerated_count: usize,
    },
    Flush,
}

pub(super) struct WriterTelemetry {
    batches: AtomicU64,
    queued_results: AtomicU64,
    pending_batches: AtomicU64,
    max_pending_batches: AtomicU64,
    pending_batch_samples: AtomicU64,
    pending_batch_sample_sum: AtomicU64,
    first_batch_persist_ms: AtomicU64,
    queue_wait_ms: AtomicU64,
    persist_ms: AtomicU64,
    s3_uploaded_files: AtomicU64,
    s3_upload_ms: AtomicU64,
}

pub(super) struct WriterTelemetrySnapshot {
    pub(super) batches: u64,
    pub(super) queued_results: u64,
    pub(super) max_pending_batches: u64,
    pub(super) avg_pending_batches: Option<f64>,
    pub(super) pending_batch_samples: u64,
    pub(super) pending_batches_at_finish: u64,
    pub(super) time_to_first_batch_persist_ms: Option<u64>,
    pub(super) queue_wait_ms: u64,
    pub(super) persist_ms: u64,
    pub(super) s3_uploaded_files: u64,
    pub(super) s3_upload_ms: u64,
}

impl Default for WriterTelemetry {
    fn default() -> Self {
        Self {
            batches: AtomicU64::new(0),
            queued_results: AtomicU64::new(0),
            pending_batches: AtomicU64::new(0),
            max_pending_batches: AtomicU64::new(0),
            pending_batch_samples: AtomicU64::new(0),
            pending_batch_sample_sum: AtomicU64::new(0),
            first_batch_persist_ms: AtomicU64::new(NO_FIRST_BATCH_PERSIST_MS),
            queue_wait_ms: AtomicU64::new(0),
            persist_ms: AtomicU64::new(0),
            s3_uploaded_files: AtomicU64::new(0),
            s3_upload_ms: AtomicU64::new(0),
        }
    }
}

impl WriterTelemetry {
    pub(super) fn mark_batch_queued(&self) {
        let pending_batches = self.pending_batches.fetch_add(1, AtomicOrdering::Relaxed) + 1;
        update_atomic_max(&self.max_pending_batches, pending_batches);
        self.record_pending_sample(pending_batches);
    }

    pub(super) fn mark_batch_send_failed(&self) {
        let pending_batches = self
            .pending_batches
            .fetch_sub(1, AtomicOrdering::Relaxed)
            .saturating_sub(1);
        self.record_pending_sample(pending_batches);
    }

    fn mark_batch_dequeued(&self) {
        let pending_batches = self
            .pending_batches
            .fetch_sub(1, AtomicOrdering::Relaxed)
            .saturating_sub(1);
        self.record_pending_sample(pending_batches);
    }

    fn record_pending_sample(&self, pending_batches: u64) {
        self.pending_batch_samples
            .fetch_add(1, AtomicOrdering::Relaxed);
        self.pending_batch_sample_sum
            .fetch_add(pending_batches, AtomicOrdering::Relaxed);
    }

    fn record_persisted_batch(
        &self,
        queued_results: usize,
        time_to_batch_persist_ms: u64,
        queue_wait_ms: u64,
        writer_ingest_ms: u64,
    ) {
        self.batches.fetch_add(1, AtomicOrdering::Relaxed);
        self.queued_results
            .fetch_add(queued_results as u64, AtomicOrdering::Relaxed);
        let _ = self.first_batch_persist_ms.compare_exchange(
            NO_FIRST_BATCH_PERSIST_MS,
            time_to_batch_persist_ms,
            AtomicOrdering::Relaxed,
            AtomicOrdering::Relaxed,
        );
        self.queue_wait_ms
            .fetch_add(queue_wait_ms, AtomicOrdering::Relaxed);
        self.persist_ms
            .fetch_add(writer_ingest_ms, AtomicOrdering::Relaxed);
    }

    fn record_s3_upload(&self, uploaded: usize, upload_ms: u64) {
        self.s3_uploaded_files
            .fetch_add(uploaded as u64, AtomicOrdering::Relaxed);
        self.s3_upload_ms
            .fetch_add(upload_ms, AtomicOrdering::Relaxed);
    }

    pub(super) fn snapshot(&self) -> WriterTelemetrySnapshot {
        let first_batch_persist_ms = self.first_batch_persist_ms.load(AtomicOrdering::Relaxed);
        let pending_batch_samples = self.pending_batch_samples.load(AtomicOrdering::Relaxed);
        let pending_batch_sample_sum = self.pending_batch_sample_sum.load(AtomicOrdering::Relaxed);
        WriterTelemetrySnapshot {
            batches: self.batches.load(AtomicOrdering::Relaxed),
            queued_results: self.queued_results.load(AtomicOrdering::Relaxed),
            max_pending_batches: self.max_pending_batches.load(AtomicOrdering::Relaxed),
            avg_pending_batches: average(pending_batch_sample_sum, pending_batch_samples),
            pending_batch_samples,
            pending_batches_at_finish: self.pending_batches.load(AtomicOrdering::Relaxed),
            time_to_first_batch_persist_ms: (first_batch_persist_ms != NO_FIRST_BATCH_PERSIST_MS)
                .then_some(first_batch_persist_ms),
            queue_wait_ms: self.queue_wait_ms.load(AtomicOrdering::Relaxed),
            persist_ms: self.persist_ms.load(AtomicOrdering::Relaxed),
            s3_uploaded_files: self.s3_uploaded_files.load(AtomicOrdering::Relaxed),
            s3_upload_ms: self.s3_upload_ms.load(AtomicOrdering::Relaxed),
        }
    }
}

fn average(numerator: u64, denominator: u64) -> Option<f64> {
    if denominator == 0 {
        return None;
    }
    let value = numerator as f64 / denominator as f64;
    value.is_finite().then_some(value)
}

pub(super) struct WriterStageOptions {
    output_dir: PathBuf,
    catalog_hash: Option<String>,
    s3_destination: Option<S3Destination>,
    run_started_at: Instant,
}

impl WriterStageOptions {
    pub(super) fn from_config(config: &Config, run_started_at: Instant) -> Result<Self> {
        let s3_destination = if config.s3_upload_each_batch {
            config
                .s3_output
                .as_deref()
                .map(S3Destination::parse)
                .transpose()?
        } else {
            None
        };
        Ok(Self {
            output_dir: config.output_dir.clone(),
            catalog_hash: config.catalog_hash.clone(),
            s3_destination,
            run_started_at,
        })
    }
}

pub(super) fn start_cumulative_writer(
    mut store: CumulativeStore,
    rx: mpsc::Receiver<StoreMsg>,
    telemetry: Arc<WriterTelemetry>,
    options: WriterStageOptions,
) -> Result<thread::JoinHandle<Result<()>>> {
    let builder = thread::Builder::new()
        .name("cumulative-writer".to_string())
        // Writer owns Polars/DuckDB work; give it a generous stack.
        .stack_size(16 * 1024 * 1024);
    builder
        .spawn(move || run_writer_loop(&mut store, rx, telemetry, options))
        .context("failed to spawn cumulative-writer thread")
}

fn run_writer_loop(
    store: &mut CumulativeStore,
    rx: mpsc::Receiver<StoreMsg>,
    telemetry: Arc<WriterTelemetry>,
    options: WriterStageOptions,
) -> Result<()> {
    let mut s3_uploaded_prepared = false;
    let mut s3_snapshot_sequence = 0u64;
    let s3_worker = options
        .s3_destination
        .clone()
        .map(|dest| start_s3_upload_worker(dest, Arc::clone(&telemetry)))
        .transpose()?;

    let loop_result = (|| -> Result<()> {
        for msg in rx {
            match msg {
                StoreMsg::Ingest {
                    queued_at,
                    combinations,
                    stats,
                    resume_offsets,
                    enumerated_count,
                } => {
                    telemetry.mark_batch_dequeued();
                    let queue_wait_ms = (queued_at.elapsed().as_secs_f32() * 1000.0).round() as u64;
                    let writer_start = Instant::now();
                    let parquet_path = store.ingest_with_enumerated_offsets(
                        &combinations,
                        &stats,
                        &resume_offsets,
                        enumerated_count,
                    )?;
                    let writer_ingest_ms =
                        (writer_start.elapsed().as_secs_f32() * 1000.0).round() as u64;
                    let time_to_batch_persist_ms =
                        (options.run_started_at.elapsed().as_secs_f32() * 1000.0).round() as u64;
                    telemetry.record_persisted_batch(
                        combinations.len(),
                        time_to_batch_persist_ms,
                        queue_wait_ms,
                        writer_ingest_ms,
                    );
                    info!(
                        queued_results = %format_int(combinations.len() as u64),
                        enumerated_count = %format_int(enumerated_count as u64),
                        time_to_batch_persist_ms = %format_int(time_to_batch_persist_ms),
                        writer_queue_wait_ms = %format_int(queue_wait_ms),
                        writer_ingest_ms = %format_int(writer_ingest_ms),
                        "Writer batch persisted"
                    );
                    if let Some(worker) = s3_worker.as_ref() {
                        enqueue_batch_artifact_uploads(
                            store,
                            worker,
                            &options,
                            &mut s3_uploaded_prepared,
                            parquet_path.as_ref(),
                            &mut s3_snapshot_sequence,
                        )?;
                    }
                }
                StoreMsg::Flush => {
                    store.flush()?;
                    if let Some(worker) = s3_worker.as_ref() {
                        enqueue_duckdb_snapshot_upload(
                            store,
                            worker,
                            &options,
                            &mut s3_snapshot_sequence,
                        )?;
                    }
                    break;
                }
            }
        }
        Ok(())
    })();

    let s3_finish_result = if let Some(worker) = s3_worker {
        worker.finish()
    } else {
        Ok(())
    };

    loop_result?;
    s3_finish_result?;
    Ok(())
}

#[derive(Debug)]
struct S3UploadTask {
    local_path: PathBuf,
    relative_path: String,
    cleanup_after_upload: bool,
}

impl S3UploadTask {
    fn direct(local_path: PathBuf, relative_path: impl Into<String>) -> Self {
        Self {
            local_path,
            relative_path: relative_path.into(),
            cleanup_after_upload: false,
        }
    }

    fn snapshot(local_path: PathBuf, relative_path: impl Into<String>) -> Self {
        Self {
            local_path,
            relative_path: relative_path.into(),
            cleanup_after_upload: true,
        }
    }
}

struct S3UploadWorker {
    tx: mpsc::SyncSender<S3UploadTask>,
    handle: thread::JoinHandle<Result<()>>,
}

impl S3UploadWorker {
    fn submit(&self, task: S3UploadTask) -> Result<()> {
        self.tx
            .send(task)
            .map_err(|_| anyhow!("S3 upload worker stopped before accepting an upload task"))
    }

    fn finish(self) -> Result<()> {
        drop(self.tx);
        self.handle
            .join()
            .map_err(|_| anyhow!("S3 upload worker panicked"))??;
        Ok(())
    }
}

fn start_s3_upload_worker(
    dest: S3Destination,
    telemetry: Arc<WriterTelemetry>,
) -> Result<S3UploadWorker> {
    start_s3_upload_worker_with(move |path, relative| dest.cp(path, relative), telemetry)
}

fn start_s3_upload_worker_with<F>(
    mut upload: F,
    telemetry: Arc<WriterTelemetry>,
) -> Result<S3UploadWorker>
where
    F: FnMut(&Path, &str) -> Result<u64> + Send + 'static,
{
    let (tx, rx) = mpsc::sync_channel(S3_UPLOAD_QUEUE_CAPACITY_TASKS);
    let handle = thread::Builder::new()
        .name("s3-upload-worker".to_string())
        .spawn(move || run_s3_upload_worker(rx, telemetry, &mut upload))
        .context("failed to spawn s3-upload-worker thread")?;
    Ok(S3UploadWorker { tx, handle })
}

fn run_s3_upload_worker<F>(
    rx: mpsc::Receiver<S3UploadTask>,
    telemetry: Arc<WriterTelemetry>,
    upload: &mut F,
) -> Result<()>
where
    F: FnMut(&Path, &str) -> Result<u64>,
{
    for task in rx {
        let upload_ms = upload(&task.local_path, &task.relative_path).with_context(|| {
            format!(
                "failed to upload {} to {}",
                task.local_path.display(),
                task.relative_path
            )
        });
        if task.cleanup_after_upload {
            cleanup_s3_snapshot(&task.local_path);
        }
        let upload_ms = upload_ms?;
        telemetry.record_s3_upload(1, upload_ms);
        info!(
            s3_object = %task.relative_path,
            s3_upload_ms = %format_int(upload_ms),
            "S3 upload completed"
        );
    }
    Ok(())
}

fn enqueue_batch_artifact_uploads(
    store: &mut CumulativeStore,
    worker: &S3UploadWorker,
    options: &WriterStageOptions,
    s3_uploaded_prepared: &mut bool,
    parquet_path: Option<&PathBuf>,
    s3_snapshot_sequence: &mut u64,
) -> Result<()> {
    let prepared_path = options.output_dir.join("barsmith_prepared.csv");
    if !*s3_uploaded_prepared && prepared_path.exists() {
        submit_s3_upload_task(
            worker,
            S3UploadTask::direct(prepared_path, "barsmith_prepared.csv"),
        )?;
        *s3_uploaded_prepared = true;
    }

    if let Some(path) = parquet_path {
        let filename = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("part.parquet");
        submit_s3_upload_task(
            worker,
            S3UploadTask::direct(path.clone(), format!("results_parquet/{filename}")),
        )?;
    }

    enqueue_duckdb_snapshot_upload(store, worker, options, s3_snapshot_sequence)?;

    if let Some(hash) = options.catalog_hash.as_deref() {
        let filename = format!("subset_pruning_cache_{hash}.bin");
        let cache_path = options.output_dir.join(&filename);
        if cache_path.exists() {
            let task = copy_s3_snapshot(
                &cache_path,
                &options.output_dir,
                &filename,
                s3_snapshot_sequence,
            )?;
            submit_s3_upload_task(worker, task)?;
        }
    }

    Ok(())
}

fn enqueue_duckdb_snapshot_upload(
    store: &mut CumulativeStore,
    worker: &S3UploadWorker,
    options: &WriterStageOptions,
    s3_snapshot_sequence: &mut u64,
) -> Result<()> {
    let duckdb_path = options.output_dir.join("cumulative.duckdb");
    if duckdb_path.exists() {
        // Persist a consistent snapshot before uploading.
        store.flush()?;
        let task = copy_s3_snapshot(
            &duckdb_path,
            &options.output_dir,
            "cumulative.duckdb",
            s3_snapshot_sequence,
        )?;
        submit_s3_upload_task(worker, task)?;
    }
    Ok(())
}

fn copy_s3_snapshot(
    source_path: &Path,
    output_dir: &Path,
    relative_path: &str,
    s3_snapshot_sequence: &mut u64,
) -> Result<S3UploadTask> {
    let filename = source_path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("artifact");
    let tmp_path = output_dir.join(format!(".{filename}.s3tmp.{}", *s3_snapshot_sequence));
    *s3_snapshot_sequence += 1;
    fs::copy(source_path, &tmp_path).with_context(|| {
        format!(
            "Failed to copy S3 upload snapshot from {} to {}",
            source_path.display(),
            tmp_path.display()
        )
    })?;
    Ok(S3UploadTask::snapshot(tmp_path, relative_path))
}

fn submit_s3_upload_task(worker: &S3UploadWorker, task: S3UploadTask) -> Result<()> {
    let cleanup_path = task.cleanup_after_upload.then(|| task.local_path.clone());
    match worker.submit(task) {
        Ok(()) => Ok(()),
        Err(error) => {
            if let Some(path) = cleanup_path {
                cleanup_s3_snapshot(&path);
            }
            Err(error)
        }
    }
}

fn cleanup_s3_snapshot(path: &Path) {
    if let Err(error) = fs::remove_file(path) {
        warn!(
            path = %path.display(),
            error = %error,
            "failed to remove S3 upload snapshot"
        );
    }
}

fn update_atomic_max(target: &AtomicU64, value: u64) {
    let mut current = target.load(AtomicOrdering::Relaxed);
    while value > current {
        match target.compare_exchange_weak(
            current,
            value,
            AtomicOrdering::Relaxed,
            AtomicOrdering::Relaxed,
        ) {
            Ok(_) => break,
            Err(observed) => current = observed,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::AtomicU64;

    use super::*;

    #[test]
    fn update_atomic_max_is_monotonic() {
        let max_value = AtomicU64::new(3);
        update_atomic_max(&max_value, 2);
        assert_eq!(max_value.load(AtomicOrdering::Relaxed), 3);

        update_atomic_max(&max_value, 8);
        assert_eq!(max_value.load(AtomicOrdering::Relaxed), 8);
    }

    #[test]
    fn writer_telemetry_records_first_batch_persist_time_once() {
        let telemetry = WriterTelemetry::default();
        assert_eq!(telemetry.snapshot().time_to_first_batch_persist_ms, None);

        telemetry.mark_batch_queued();
        telemetry.mark_batch_dequeued();
        telemetry.record_persisted_batch(3, 42, 5, 7);
        telemetry.record_persisted_batch(4, 100, 6, 8);

        let snapshot = telemetry.snapshot();
        assert_eq!(snapshot.batches, 2);
        assert_eq!(snapshot.queued_results, 7);
        assert_eq!(snapshot.time_to_first_batch_persist_ms, Some(42));
        assert_eq!(snapshot.queue_wait_ms, 11);
        assert_eq!(snapshot.persist_ms, 15);
        assert_eq!(snapshot.pending_batch_samples, 2);
        assert_eq!(snapshot.avg_pending_batches, Some(0.5));
    }

    #[test]
    fn s3_upload_worker_records_uploads_in_order_and_cleans_snapshots() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let direct_path = dir.path().join("direct.txt");
        let snapshot_path = dir.path().join("snapshot.txt");
        fs::write(&direct_path, "direct")?;
        fs::write(&snapshot_path, "snapshot")?;

        let uploads = Arc::new(Mutex::new(Vec::<(String, String)>::new()));
        let uploads_for_worker = Arc::clone(&uploads);
        let telemetry = Arc::new(WriterTelemetry::default());
        let worker = start_s3_upload_worker_with(
            move |path, relative| {
                assert!(path.exists());
                uploads_for_worker.lock().unwrap().push((
                    path.file_name()
                        .and_then(|value| value.to_str())
                        .unwrap_or("")
                        .to_string(),
                    relative.to_string(),
                ));
                Ok(7)
            },
            Arc::clone(&telemetry),
        )?;

        worker.submit(S3UploadTask::direct(direct_path.clone(), "direct.txt"))?;
        worker.submit(S3UploadTask::snapshot(
            snapshot_path.clone(),
            "snapshot.txt",
        ))?;
        worker.finish()?;

        let uploads = uploads.lock().unwrap();
        assert_eq!(
            uploads.as_slice(),
            &[
                ("direct.txt".to_string(), "direct.txt".to_string()),
                ("snapshot.txt".to_string(), "snapshot.txt".to_string())
            ]
        );
        assert!(direct_path.exists());
        assert!(!snapshot_path.exists());

        let snapshot = telemetry.snapshot();
        assert_eq!(snapshot.s3_uploaded_files, 2);
        assert_eq!(snapshot.s3_upload_ms, 14);
        Ok(())
    }

    #[test]
    fn s3_upload_worker_propagates_errors_and_still_cleans_snapshots() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let snapshot_path = dir.path().join("snapshot.txt");
        fs::write(&snapshot_path, "snapshot")?;

        let telemetry = Arc::new(WriterTelemetry::default());
        let worker = start_s3_upload_worker_with(
            |_path, _relative| Err(anyhow!("forced upload failure")),
            Arc::clone(&telemetry),
        )?;

        worker.submit(S3UploadTask::snapshot(
            snapshot_path.clone(),
            "snapshot.txt",
        ))?;
        let error = worker.finish().unwrap_err();

        assert!(
            error.to_string().contains("failed to upload"),
            "unexpected error: {error:#}"
        );
        assert!(!snapshot_path.exists());
        let snapshot = telemetry.snapshot();
        assert_eq!(snapshot.s3_uploaded_files, 0);
        assert_eq!(snapshot.s3_upload_ms, 0);
        Ok(())
    }

    #[test]
    fn copy_s3_snapshot_uses_unique_temp_paths_without_mutating_source() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source_path = dir.path().join("cumulative.duckdb");
        fs::write(&source_path, "db")?;
        let mut sequence = 0;

        let first = copy_s3_snapshot(&source_path, dir.path(), "cumulative.duckdb", &mut sequence)?;
        let second =
            copy_s3_snapshot(&source_path, dir.path(), "cumulative.duckdb", &mut sequence)?;

        assert_eq!(sequence, 2);
        assert_eq!(first.relative_path, "cumulative.duckdb");
        assert_eq!(second.relative_path, "cumulative.duckdb");
        assert!(first.cleanup_after_upload);
        assert!(second.cleanup_after_upload);
        assert_ne!(first.local_path, second.local_path);
        assert_eq!(fs::read_to_string(&source_path)?, "db");
        assert_eq!(fs::read_to_string(&first.local_path)?, "db");
        assert_eq!(fs::read_to_string(&second.local_path)?, "db");
        Ok(())
    }
}
