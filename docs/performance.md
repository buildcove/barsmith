# Performance

Barsmith is performance-sensitive. Public and local release builds default to:

```toml
[build]
rustflags = ["-C", "target-cpu=native"]
```

This optimizes for the machine doing the build. Use a portable CPU target only
when you intentionally distribute one binary across different CPU generations.

## Release Build Parallelism

The release profile keeps `opt-level=3`, ThinLTO, and `codegen-units=1` because
Barsmith is runtime-sensitive. That profile can use a lot of memory while
building Polars, DuckDB, and GPU dependencies.

Repository scripts that build release binaries apply a conservative Cargo job
cap on smaller machines so validation finishes reliably. Runtime worker counts
are unchanged. Set `BARSMITH_CARGO_BUILD_JOBS=all` when the machine has enough
memory and you explicitly want Cargo to compile with every core, or set a
number such as `BARSMITH_CARGO_BUILD_JOBS=4` for a fixed cap. The helper
accepts only a positive integer, `0`, or `all`; malformed values fail before a
release build starts.

## Evaluation Device

`comb` has an exact count-first stage before full CPU statistics evaluation.
That stage rejects combinations whose bitset intersection cannot reach
`--min-samples`, so the expensive no-stacking, sizing, and equity simulation
work only runs for candidates that still have enough samples.

Device modes:

- `--eval-device auto` is the default. It initializes the GPU count-first
  backend when the runtime supports it, uses the same bounded lookahead worker
  as required-GPU mode, and falls back to the CPU reference path when GPU
  initialization or a runtime count-first call fails.
- `--eval-device gpu` requires the GPU backend and fails early if no compatible
  adapter is available. Use this for Apple Silicon performance runs where GPU
  evidence is mandatory.
- `--eval-device cpu` disables the GPU backend and uses the deterministic CPU
  reference path only.

Full formula statistics remain CPU-owned because no-stacking and contract
sizing are branchy, order-sensitive, and easier to audit on the CPU. The GPU
accelerates the massively parallel count-only rejection step and every accepted
candidate still flows through the same CPU evaluator.

For `StatsDetail::Core` combination searches, the CPU evaluator also applies the
configured `--max-drawdown` storage gate as an early stop. R-space drawdown is
tracked as a max-drawdown magnitude, so once a candidate breaches the gate it
cannot become store-eligible later in the scan. Drawdown-stopped
candidates are never used as under-min subset-pruning evidence; only full scans
and exact count-first under-min proofs feed that cache.

`--profile-eval` modes intentionally keep the full evaluator path so timing
attribution remains exact; leave profiling off for production-speed runs.

The GPU backend keeps catalog buffers, scratch buffers, and bind groups alive
across batches. Runtime logs include chunk count, workgroups, dispatched
invocations, upload/readback bytes, and buffer reuse/reallocation counts so
large runs can be audited after the fact.
GPU under-min rejections are kept as sorted sparse proofs instead of a dense
per-batch option vector. This avoids writing millions of empty entries on large
batch sizes while still letting CPU survivor chunks consume exact GPU support
proofs in deterministic batch order.

Feature-pair catalog construction is descriptor-order driven. `HashMap` storage
is used only for lookup by predicate name, not as an ordering source for
enumeration or `--feature-pairs-limit`. This keeps offset-to-formula mapping
stable across process runs and across CPU/GPU evaluation modes.

### GPU Chunk Size

The default GPU count-first chunk is sized for high throughput while staying
under the adapter's storage-buffer limits. Apple Silicon Metal adapters default
to 8,000,000 combinations per chunk because that was fastest on the M4 benchmark
slice; other GPU backends keep the portable 1,000,000-combination default.
Override it only when benchmarking the same command on the same machine:

```bash
BARSMITH_GPU_CHUNK_COMBOS=2000000 \
BARSMITH_EVAL_DEVICE=gpu \
scripts/performance_gate.sh
```

Larger chunks improve occupancy when each candidate is cheap and readback is a
major part of runtime. Smaller chunks reduce peak GPU memory and can help if the
machine is under memory pressure. Invalid values fail early; values above the
adapter limit are capped to the maximum supported size.

## Benchmark Gate

Fast local gate:

```bash
scripts/performance_gate.sh
```

The default gate runs the `production-hot-path` suite. It covers the stable
depth-5 combination path, phase-level comb attribution, and production
statistics/equity rows. GPU count-first pruning remains a required dedicated
gate with `BARSMITH_PERF_SUITE=gpu-count-first`; keeping it separate avoids
mixing GPU timing with preceding CPU-heavy benchmark rows. The older aggregate
`smoke` suite remains available for explicit diagnostics with
`BARSMITH_PERF_SUITE=smoke`, but it is not the default because it mixes short
microbenchmarks that can be overly sensitive to transient laptop UI or system
load. Treat a broad smoke failure as a signal to rerun on a quieter machine and
then run the targeted gates below before attributing the result to source code.
Do not promote a new baseline from a noisy smoke comparison unless the
production hot-path gates support the same conclusion.

Treat `production-hot-path` as the broad promotion gate. If a broad run fails
only on a p95 row while the same row has a neutral or improved median, do not
weaken the budget or promote the baseline from that broad run. Rerun the
smallest targeted suite that owns the row, such as `stats`, `comb-profile`, or
`comb-depth5`, with the same samples, warmups, and same-machine baseline. A
targeted pass can be recorded as review evidence that the broad failure is
suite-level timing noise, but final baseline promotion still needs either a
clean broad pass or an explicit report entry that cites the broad failure, the
targeted pass, and the residual p95 risk.

CLI benchmark suites use the public `barsmith-example` wrapper by default
because the target-agnostic `barsmith` binary intentionally has no built-in targets. Private
wrappers can be measured by setting `BARSMITH_CLI_BIN` to the built binary.
Set `BARSMITH_EVAL_DEVICE=gpu`, `auto`, or `cpu` to force the device mode used
by CLI benchmark suites. CLI suites that execute `comb` use device-scoped
default report, baseline, and work-directory names such as
`comb-cli-gpu-baseline.json` so CPU and GPU runs are never compared or cleaned
up accidentally.
Benchmark scripts only clean repo-local scratch paths under `tmp/**` or
`target/**`; custom work directories outside those roots are rejected instead of
being removed. Symlink components and existing non-directory paths are rejected
too, so an unsafe work-directory value fails before the release build starts.
Report, comparison JSON, comparison Markdown, and active baseline paths must be
distinct. The gate rejects path collisions before running so benchmark evidence
cannot overwrite itself. JSON and Markdown benchmark reports, standard-output
reports, formula-evaluation exports, result exports, prepared datasets, run
manifests, and subset-pruning cache snapshots are written through create-new
same-directory temporary files, synced, and then replaced with a
platform-native rename followed by a parent directory sync. On supported
Linux/macOS filesystems, an interrupted gate leaves either the previous
complete artifact or the next complete artifact. Cumulative Parquet result
batches also use create-new same-directory temp files, file sync, and rename,
but skip per-batch directory sync by design because they sit on the
high-throughput ingest path.

Targeted suites:

```bash
BARSMITH_PERF_SUITE=comb-depth5 scripts/performance_gate.sh
BARSMITH_PERF_SUITE=comb-profile scripts/performance_gate.sh
BARSMITH_PERF_SUITE=gpu-count-first scripts/performance_gate.sh
BARSMITH_PERF_SUITE=stats scripts/performance_gate.sh
BARSMITH_PERF_SUITE=smoke scripts/performance_gate.sh
BARSMITH_PERF_SUITE=select-validate scripts/performance_gate.sh
BARSMITH_PERF_SUITE=target-generation scripts/performance_gate.sh
BARSMITH_PERF_SUITE=comb-cli BARSMITH_EVAL_DEVICE=gpu scripts/performance_gate.sh
```

Use `comb-profile` when you need filesystem-free attribution for the public
comb hot path. It splits depth-5 synthetic search work into enumeration,
support-order sorting, CPU count-first support rejection, and accepted-candidate
gated scan rows. Use `gpu-count-first` as the hard GPU regression gate. `comb-cli` with
`BARSMITH_EVAL_DEVICE=gpu` is useful for end-to-end integration evidence, but
the default tiny fixture can be noisy because fixed GPU startup and readback
costs dominate the run.

GPU-backed runs also record `gpu_count_first.cpu_eval_with_prefetch_in_flight_ms`.
That field is the CPU survivor-evaluation time spent while the next GPU
count-first batch was already submitted. Use it with `prefetch_batches`,
`avg_in_flight_batches`, and `wait_ms` to distinguish true staged overlap from a
run that initialized the GPU but kept CPU and GPU work mostly serialized.

Long comb runs also log aggregate writer telemetry in the final evaluation
summary. The summary includes throughput for enumerated combinations, evaluated
candidate formulas, and stored rows per second. `ingest` is the evaluator-side
time spent sending batches to the writer channel; `writer_queue_wait_ms` is time
batches spent waiting before the writer began persistence; `writer_persist_ms`
is the writer-owned Parquet/DuckDB time; and `writer_s3_upload_ms` is optional
remote artifact upload time. S3 uploads run on a checked upload worker after the
local writer has committed each batch, so remote latency no longer blocks local
Parquet/DuckDB persistence unless the bounded upload queue fills. Final run
closeout still waits for the upload worker and fails the command if any upload
fails. Use these fields to decide whether the next bottleneck is evaluation,
channel backpressure, local storage, or remote artifact upload before changing
batch size or writer logic.
The writer section also records the bounded writer channel capacity, maximum
pending batches, pending batches at finish, and
`time_to_first_batch_persist_ms`. The first-batch field measures wall time from
run start until the first batch has been persisted by the writer, so it is the
operator-facing "first recoverable checkpoint" latency for public comb runs.
`max_pending_batches` can exceed the channel capacity by one because it also
counts the evaluator batch currently blocked on `send`; that is useful
backpressure evidence. A nonzero `pending_batches_at_finish` indicates an
abnormal writer lifecycle and should be treated as a failed run artifact.
Schema version 11 also records `avg_pending_batches` and
`pending_batch_samples`, which sample the writer queue depth whenever the
evaluator queues, fails to queue, or the writer dequeues a batch. Use the
average together with `max_pending_batches`; a high max with a low average is
usually a transient storage blip, while a high average means the writer is
consistently behind the evaluator.

`runtime/summary.json` uses the shared `comb.runtime_summary.v1` envelope and
includes `resume_window`, with `start_offset`, `end_offset`,
`processed_this_run`, and `explicit_resume_offset`. Use it before inspecting
DuckDB when you need to know whether a resumed run started from committed
metadata, how far the current run advanced, and whether an explicit CLI resume
offset overrode metadata. Legacy bar-specific `run_summary.json` schema version
11 is still written during the transition and is embedded under
`runtime/summary.json.domain_summary`.

The scheduler also writes `logs/run.jsonl` using schema `comb.progress.v1`.
This is the low-overhead progress stream for live monitoring and audit replay.
It records start, batch-start, long-batch heartbeat, batch-completion,
GPU-auto-fallback, `summary_written`, completion, and `run_failed` events with
UTC timestamps, elapsed milliseconds, human-readable elapsed text,
source/target/dataset/run identity, committed/planned offsets, current depth
when known, batch counters, and phase timings. Shared heartbeat snapshots may
also carry adapter-specific structured counters. Those counters are appended to
the human `logs/run.log` heartbeat line and preserved as raw JSONL fields, so
operators can see pruning or survivor-evaluation progress without scraping a
separate artifact. Evaluation heartbeats also report
`time_remaining_until_evaluation_finish=<duration|unknown>` and
`evaluation_eta_confidence=<warming_up|low|medium|high|complete>` in human logs,
with `evaluation_elapsed_ms`, `evaluation_remaining_ms`, and
`evaluation_eta_timestamp` preserved in JSONL. Heartbeats are sampled by
interval, not per-formula, so the logging contract remains auditable without
becoming a hot path. Use `comb progress` to read the latest event without
opening DuckDB or mutating the run directory.

The generic `barsmith_core::comb::run_comb_pipeline` boundary is intentionally
cold-path orchestration. It validates shared knobs and sequences source
preparation, target preparation, and evaluator execution, but it does not own
domain-specific survivor scoring loops. Performance-sensitive work remains in
the existing bar and portfolio evaluators until a benchmark-backed migration
proves a shared implementation is equal or faster.

Schema version 11 of `run_summary.json` includes `batch_telemetry`, which is
the first place to look when deciding whether a run is dominated by search-space
pruning, survivor evaluation, or result storage. The percentages are weighted by
enumerated combinations across the full run:

- `requested_batch_size`, `auto_batch_enabled`, `batch_size_adjustments`,
  `min_effective_batch_size`, `max_effective_batch_size`, and
  `final_effective_batch_size` record whether `--auto-batch` changed future
  chunk sizes during the run. These fields prove batch adaptation without
  changing enumeration order or resume offsets.
- `pruned_by_flags_pct` is the share removed by run-policy, subset, structural,
  or scalar-bound pruning before evaluator work.
- `evaluated_pct_of_enumerated` is the share that reached CPU statistics
  evaluation after pruning and count-first checks.
- `stored_pct_of_enumerated` and `stored_pct_of_evaluated` show how selective
  the report/storage gates were.
- `gpu_under_min_pct_of_enumerated` is present only when the GPU count-first
  backend produced under-min support proofs for at least one batch.

Use these ratios before changing scheduler or GPU behavior. A high
`evaluated_pct_of_enumerated` points at survivor evaluation; a high
`pruned_by_flags_pct` means the search space is being removed before expensive
stats work; a low stored percentage with high writer wait suggests report gates
or storage shape, not enumeration, may be the next bottleneck.
Verbose per-batch logs also emit a companion operational telemetry line with
the current survivor percentage, evaluated percentage, stored percentage,
GPU-under-min count, and writer queue depth. Use that line to identify batch
shape changes that are hidden by aggregate run-level percentages.

Schema version 11 also persists aggregate `gpu_count_first` metrics. This is the
run-level version of the verbose per-batch GPU log line, and it should be used
when deciding whether a future CPU/GPU overlap change improved a real run:

- `active`, `adapter_name`, `backend`, `chunk_combos`, and `workgroup_size`
  identify whether the GPU path actually ran and which backend handled it.
- `initialization_ms` measures successful GPU count-first setup time, including
  adapter/device creation and shader/pipeline preparation before the first batch
  is submitted.
- `submitted_batches`, `completed_batches`, `prefetch_batches`,
  `queue_capacity_batches`, `max_in_flight_batches`,
  `avg_in_flight_batches`, `in_flight_batch_samples`, and `wait_ms` describe
  the bounded count-first queue. `prefetch_batches > 0` is the run-summary
  proof that a GPU-backed run submitted a later batch to the GPU before
  evaluating the current batch on CPU. Use the average in-flight depth with the
  max in-flight depth to distinguish sustained GPU queue occupancy from a
  transient one-batch lookahead.
- `batches`, `device_combos`, `under_min_rejections`, `chunks`, `workgroups`,
  and `invocations` describe the amount of count-first work sent to the device.
- `upload_bytes`, `output_bytes`, `buffer_reuse_hits`, and
  `buffer_reallocations` show memory-transfer pressure and whether buffer reuse
  is working.
- `pack_ms`, `upload_ms`, `gpu_ms`, `readback_ms`, and `total_ms` break down
  aggregate GPU count-first device work. In GPU lookahead mode, this is stage
  time and can overlap with CPU survivor evaluation.

The same summary also includes process resource telemetry when the platform
exposes it. `configured_worker_threads` is the worker count requested by the
run configuration, `effective_rayon_threads` is the active Rayon pool size seen
by the evaluator's run-local pool, and `available_parallelism_threads` is the operating-system
parallelism hint for the machine. `process_cpu_time` is the process user+system
CPU consumed during the comb run, `process_cpu_utilization` is that CPU time
divided by run wall time and can exceed 100% when multiple cores are active,
`worker_pool_utilization` normalizes that process-level CPU utilization by the
effective run-local worker count as a coarse saturation proxy, and `peak_rss` is
the process peak resident set size reported by the operating system.
`gpu_count_wall_share` is the share of run wall time spent in Barsmith's GPU
count-first stage; it is a portable stage-timing proxy, not hardware GPU
occupancy. These values are run-level diagnostics, not formula metrics; use
them to compare official workloads and to set memory-aware batch-size ceilings.
The same values are also persisted as numeric fields in `run_summary.json`
inside the run output directory so long official runs can be compared without
scraping `barsmith.log`.

### Official Workload Telemetry

Treat `run_summary.json` as the official run-level performance artifact for a
production-shaped comb command. Keep the command, dataset, target, feature
policy, batch size, evaluation device, and run identity stable when comparing
before and after code changes. Synthetic benchmark gates still prove hot-path
regressions, but official workload comparisons should use the persisted summary
because it captures real survivor ratios, writer behavior, and peak memory.

Recommended capture workflow:

1. Run the representative command with the intended `--batch-size`,
   `--eval-device`, target, dataset, and run ID.
2. Archive the run directory or record its artifact path in the implementation
   report.
3. Read `run_summary.json` and compare `throughput_per_second`,
   `phase_timing_seconds`, `batch_telemetry`, `gpu_count_first`, `writer`, and
   `resources` against the previous run.
4. Promote a new official baseline only when formula outputs, resume identity,
   and benchmark gates also pass.

For batch-size tuning, use `resources.peak_rss_bytes` as the hard memory signal.
Increase batch size only when peak RSS leaves comfortable headroom for the OS,
the GPU driver, the writer, and any concurrently running validation tools. On
developer laptops, keep at least 20-30% physical memory free during official
runs. If `peak_rss` approaches that ceiling, reduce `--batch-size` or
`BARSMITH_GPU_CHUNK_COMBOS` before changing evaluator logic. If
`writer_queue_wait_ms` grows while CPU utilization is low, storage is likely the
next bottleneck; if CPU utilization is high and writer timing is small, focus on
survivor evaluation instead.

### Apple Silicon Command Template

Use native CPU codegen on Apple Silicon and let `--eval-device auto` choose the
GPU count-first path when it is available. Switch to `--eval-device gpu` only
when the run is meant to fail closed if the accelerator is unavailable.

```bash
RUSTFLAGS="-C target-cpu=native" cargo build --release -p barsmith-example

caffeinate -dimsu target/release/barsmith-example comb \
  --csv ../algotrade/es_30m.csv \
  --direction long \
  --target atr_tp_atr_stop \
  --dataset-id es_30m_official \
  --run-id pre_2024_12_31_public_example \
  --max-depth 5 \
  --min-samples 4000 \
  --date-end 2024-12-31 \
  --feature-pairs \
  --batch-size 30000000 \
  --report full \
  --top-k 10000 \
  --max-drawdown 30 \
  --max-drawdown-report 30 \
  --min-calmar-report 1.0 \
  --eval-device auto
```

Keep `--batch-size`, `--eval-device`, dataset, target, and run policy stable
when comparing before/after code changes. Lower `--batch-size` first when peak
RSS leaves less than 20-30% physical-memory headroom, when the writer backlog is
sustained, or when GPU queue/readback timing grows without a formulas/sec gain.

Set `BARSMITH_PERF_BASELINE` to compare against a same-machine baseline:

```bash
BARSMITH_PERF_BASELINE=target/barsmith-bench/baseline.json \
BARSMITH_PERF_REPORT=target/barsmith-bench/current.json \
scripts/performance_gate.sh
```

Performance comparisons have two identity modes. `same-commit` requires an
identical clean git SHA and is useful when validating repeatability of one
baseline. `candidate-commit` is the normal before/after refactor mode: it
allows the candidate SHA to differ from the locked baseline while still
rejecting dirty trees, workload drift, compiler/profile drift, fixture drift,
device-mode drift, and output identity drift.

```bash
BARSMITH_PERF_COMPARISON_CONTEXT=candidate-commit \
BARSMITH_PERF_BASELINE=target/perf/baselines/<baseline>.json \
BARSMITH_PERF_REPORT=target/perf/candidates/<candidate>.json \
scripts/performance_gate.sh
```

The gate reports median, p95, and mean deltas. Median uses the average of the
two middle timing samples when the sample count is even. Negative numbers are
faster than baseline. Positive numbers are slower and should be justified or
fixed.
Failed comparisons retry once by default to filter local benchmark noise. Set
`BARSMITH_PERF_ATTEMPTS=1` when you need strict one-shot behavior.

Targeted suites can reuse the accepted larger baseline when a dedicated
per-suite baseline is absent. For example, `comb-depth5` can compare against
`all-auto-baseline.json`, and `stats` can compare against the smoke
`baseline.json`. In that subset mode the gate compares only matching benchmark
rows and still enforces the normal regression budget for those rows.

The `stats` suite hard-gates all production evaluator rows that official
searches depend on:

- `search-core-no-stacking-65536x1024` covers the normal core/no-stacking
  contract evaluator without the drawdown-stop shortcut.
- `search-full-no-stacking-65536x256` covers full-detail no-stacking contract
  evaluation, including RR/risk collection and percentile metrics.
- `search-core-stacking-65536x1024` covers normal core stacking contract
  evaluation.
- `search-full-stacking-65536x256` covers full-detail stacking contract
  evaluation, including RR/risk collection and percentile metrics.
- `search-drawdown-stop-65536x8192` covers the max-drawdown early-stop path
  used by storage-gated comb searches.

These rows were promoted after a clean same-machine baseline refresh, so a
future evaluator regression fails the gate instead of only requesting manual
review. If one of these rows changes workload identity intentionally, refresh
the same-machine baseline as a reviewed baseline-promotion step and record why
the new workload identity is comparable.

Each benchmark report also records workload identity: command line, fixture
path, fixture size and SHA-256, synthetic workload parameters, device mode,
worker count, and runtime-affecting environment variables. Comparisons surface
missing or mismatched workload identity so a speed delta is not accidentally
attributed to code when the fixture, policy, or runtime settings changed.

Comparison artifacts are intentionally fail-closed. Report-level identity
checks guard the machine, compiler, target triple, build profile, Rust flags,
Cargo features, and relevant environment. Comparison JSON and Markdown also
include an identity breakdown that separates workload, runtime, dependency
repo, output, and source/target identity. Public benchmark reports do not yet
emit a first-class output checksum, so that field is reported as `n/a` and
must be covered by the relevant golden/checksum tests for output-sensitive
changes. Each benchmark row also carries its own workload identity, including
fixture tier/label/hash, command, sample counts, warmups, iterations per sample,
and regression policy. A row-level identity mismatch is reported as
`workload-mismatch`, not as a performance regression, because the numbers are no
longer comparable. Empty reports and duplicate `suite::benchmark` rows are
rejected before comparison. Benchmark rows with impossible sample counts,
non-finite timing fields, negative budgets, or inconsistent
min/median/p95/mean/max relationships are also rejected so malformed evidence
cannot silently pass or overwrite baseline rows. The comparison budget
arguments themselves must also be finite and non-negative. Benchmark run
workload sizes such as samples, depth, max combinations, batch size, and worker
count must be greater than zero at both CLI parsing and runner boundaries. The
performance-gate shell wrapper validates the same environment-driven numeric
knobs before building release binaries, so malformed
values fail before producing artifacts. The benchmark smoke wrapper applies the
same preflight to its environment overrides because smoke reports are still
performance evidence. Suite and device selectors are also validated before the
release build starts, so typoed environment overrides fail directly. Shared
Cargo build-job overrides use the same fail-fast rule because they affect every
scripted release-build gate.
The Markdown comparison includes a Notes column with the exact field that
drifted.

## Direct Runner

```bash
cargo run --release -p barsmith-bench -- run \
  --suite all \
  --samples 7 \
  --warmups 5 \
  --eval-device auto \
  --out target/barsmith-bench/all-current.json
```

Compare two reports:

```bash
cargo run --release -p barsmith-bench -- compare \
  --baseline target/barsmith-bench/baseline.json \
  --candidate target/barsmith-bench/current.json \
  --fail-on-regression
```

Keep benchmark reports under `target/barsmith-bench/` unless you are attaching a
sanitized artifact to a review.

## Hot-Path Rules

- Avoid per-combination allocation.
- Keep target preparation outside the evaluator hot path.
- Prefer slice-based indicator kernels.
- Benchmark target-resolution changes with the target-generation suite.
- Benchmark `comb` changes with the CPU smoke gate and the `gpu-count-first`
  suite when touching pruning, bitsets, enumeration, or evaluator scheduling.
  Add a GPU `comb-cli` run when you need end-to-end device integration evidence.
- Treat unexplained p95 regressions as real until remeasured on a clean machine.
