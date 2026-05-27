# Architecture

Barsmith is a Rust workspace designed for local, performance-sensitive research
runs and GitHub-tag installation.

```text
crates/
  barsmith-core/        # search, catalog planning, formula evaluation, storage
  barsmith-sdk/         # extension contracts, registry, feature blocks, helpers
  barsmith/             # shared target-agnostic CLI and app-runner library
  barsmith-bench/       # benchmark runner and regression gate

example/
  crates/barsmith-example/          # sample CLI wrapper
  crates/barsmith-example-targets/  # sample target registry and feature policy
```

## Boundaries

- `barsmith-core` is target-agnostic. It owns prepared-dataset loading,
  effective catalog planning, threshold and pairwise predicate planning,
  combination enumeration, formula evaluation, storage, resume, and research
  protocol types.
- `barsmith-sdk` is the public extension surface. It owns source/target
  contracts, the source and target registry APIs, reusable target helpers,
  target-owned feature specs, and prepare-time `FeatureBlock` contracts used by
  wrapper crates.
- `barsmith` owns the shared CLI and app-runner implementation used by wrapper
  binaries, including preparation entrypoints and `run_custom_pipeline*`.
- `barsmith-bench` provides synthetic benchmarks and performance regression
  comparisons.
- `example/` proves the extension shape without baking a strategy into the
  framework crates.

The public repo must not depend on private crates. Proprietary extensions live
in a separate private repository and depend on public Barsmith by Git reference
or local path during development.

The extension boundary is static, not runtime-loaded: sources register
`SourceDefinition` metadata, while targets register `TargetMetadata`, a feature
spec, and an attach function at compile time. Wrapper binaries route source
commands before preparation. The heavy permutation evaluator receives an
ordinary prepared CSV and feature catalog, so source/target extensibility stays
out of the hot search loop.

## Runtime Shape

`comb` reads raw OHLCV CSV, prepares a target-specific dataset through the
registry, then hands a columnar prepared dataset and core-owned catalog context
to `barsmith-core`. The search hot path stays free of target-specific
branching.

Combination search has two evaluation stages:

1. Exact count-first pruning intersects feature bitsets and rejects candidates
   that cannot reach the configured sample floor.
2. CPU statistics evaluation handles no-stacking, reward/risk lookup, contract
   sizing, costs, and equity simulation for the surviving candidates. Core-mode
   searches stop a candidate as soon as it breaches the configured max-drawdown
   storage gate, because max drawdown cannot later fall back below that gate.

`--eval-device auto` uses a GPU backend for the first stage when available.
`--eval-device gpu` requires that backend. `--eval-device cpu` keeps the whole
pipeline on the CPU reference path. The full stats evaluator remains CPU-owned
so target semantics, ordering, and resume behavior stay deterministic and easy
to audit.

The GPU count-first engine owns reusable upload, output, readback, and binding
resources. Each batch packs active combinations once, writes into those buffers,
dispatches fixed-size workgroups, and reads back only the two counts needed by
the CPU evaluator. This keeps target-specific logic out of the shader and avoids
per-chunk GPU resource churn during long `comb` runs.

## Search Pipeline

The public comb pipeline is split into small stages so the hot path stays
auditable while still allowing CPU, GPU, and writer work to overlap:

1. `data_stage` loads the raw CSV, applies date filters, infers equity-year
   context, and prunes unused columns before search begins.
2. `feature_stage` prepares the boolean, feature-vs-constant, and
   feature-vs-feature catalog that defines the search space.
3. `resume_stage` resolves existing run metadata, capped combination windows,
   and resume offsets before any new batch work is scheduled.
4. `batch_stage` enumerates formulas into reusable buffers and applies
   run-policy, subset, structural, and scalar-bound pruning.
5. `gpu_stage` owns optional GPU count-first execution. In GPU-backed runs it
   uses a bounded one-batch lookahead worker, so batch N+1 can be counted while
   the CPU evaluates survivors from batch N.
6. `cpu_eval_stage` remains the only authority for full formula statistics,
   including no-stacking, sizing, costs, drawdown, and storage/report gates.
7. `writer_stage` is the single durable commit owner for cumulative batch
   output. CPU workers never mutate persisted run state directly. Optional S3
   uploads are queued to a checked upload worker only after local batch commit;
   final closeout waits for the worker and propagates upload failures.
8. `report_stage` hydrates formula/full reports after search work has finished
   or after an existing cumulative surface is opened.
9. `progress_event_stage` writes the domain-neutral `comb.progress.v1` JSONL
   event stream under `logs/run.jsonl`.
10. `telemetry` writes `run_summary.json` and final human-readable timing logs.

`scheduler` is the orchestration layer that wires those stages together. It
does not own target semantics, formula scoring, or persistent file formats. That
keeps the readable boundaries aligned with the performance model: enumerate,
prune, count on GPU when available, evaluate on CPU, commit through one writer,
then report.

Determinism is the invariant that all stages preserve. Batch offsets,
batch-local formula positions, resume metadata, subset-pruning feedback, and
writer commits remain ordered even when GPU lookahead or async persistence is
enabled. If a faster path cannot prove the same formula order and run identity
as the reference path, it must stay behind validation and not become the normal
runtime path.

Catalog construction follows the same rule. Boolean, feature-vs-constant, and
feature-vs-feature descriptors define enumeration order explicitly; lookup maps
are never treated as ordering authorities. Feature-pair filtering and
`--feature-pairs-limit` therefore follow descriptor order instead of randomized
hash-map iteration, preserving resume offsets and capped-run reproducibility.

`runtime/summary.json` is the shared run-level scheduler evidence. Schema
`comb.runtime_summary.v1` records the run identity, source identity, target
identity, search surface, resume window, depth frontier, batch telemetry, phase
timings, throughput, pruning telemetry, GPU telemetry, CPU evaluation telemetry,
writer telemetry, resource telemetry, report-output telemetry, and
validation/report filter counts. During the transition, bars also writes legacy
`run_summary.json` schema version 11 and embeds that legacy summary under
`runtime/summary.json.domain_summary`. Treat `runtime/summary.json` as the first
artifact to inspect when deciding whether a run is resuming correctly,
GPU-bound, CPU-bound, writer-bound, or simply dominated by fixed startup cost.

`logs/run.jsonl` is the run-progress evidence. It is append-only and
line-delimited so a monitor can tail it while the run is active. The public bar
pipeline emits `evaluation_started`, `batch_started`, sampled `heartbeat`,
`batch_completed`, `gpu_count_first_disabled_after_error`,
`summary_written`, `evaluation_completed`, and fail-closed `run_failed` events.
The same `comb.progress.v1` envelope and shared heartbeat reporter are available
to private source/target adapters that need operator-visible progress during
long pre-commit work. The text log remains optimized for humans; the JSONL log is
optimized for resume/debug tooling, dashboards, and audit diffing.

`barsmith_core::comb::run_comb_pipeline` is the cold-path source/target/evaluator
runner boundary for the unified source/target architecture. It validates shared
comb knobs, sequences source preparation, target preparation, and evaluator
execution, and can emit the same progress event envelope. Production bars now
enter through this boundary while keeping the existing mature bar scheduler as
the evaluator. Private portfolio runners use the same boundary with
domain-specific source, target, and evaluator adapters.

`eval-formulas` reads an existing prepared dataset and ranked formulas, then
uses the same sizing, stacking, FRS, overfit, stress, and plot semantics as the
search workflow.

## Development Shape

For fast local development, wrappers can use path dependencies to the checked
out public workspace. For immutable release or private registry-style use, pin
the public repo by Git tag or revision.

The GitHub-first dependency shape is:

```toml
[dependencies]
barsmith = { package = "barsmith", git = "https://github.com/latentedge/barsmith", rev = "<public-commit-sha>" }
barsmith_sdk = { package = "barsmith-sdk", git = "https://github.com/latentedge/barsmith", rev = "<public-commit-sha>" }
```

Use semver-style tags such as `v0.1.0-alpha.1` for reproducible research
releases. Breaking `barsmith-sdk` changes require a migration note before the
tag is cut.

The example binary can be installed from this repository:

```bash
RUSTFLAGS="-C target-cpu=native" cargo install \
  --git https://github.com/latentedge/barsmith \
  --tag v0.1.0-alpha.1 \
  -p barsmith-example \
  --locked \
  --force
```

CI is advisory in this architecture. Local closeout remains strict: compile,
test, hygiene, golden smoke, install smoke, and performance gate.
