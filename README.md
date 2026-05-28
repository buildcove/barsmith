# Barsmith

High-performance Rust tooling for feature-combination research over OHLCV bars.

Barsmith is built for long local runs where deterministic enumeration, safe
resume, persistent logs, and predictable throughput matter. The framework is
source- and target-agnostic: concrete sources and targets live in wrapper crates
that provide static `SourceRegistry` and `TargetRegistry` values. The public
repository includes an `example/` wrapper with the sample `atr_tp_atr_stop`
target; proprietary sources, targets, indicators, data tools, and real run
artifacts belong in a separate private repository.

## Install

Install the example target binary from a GitHub tag:

```bash
RUSTFLAGS="-C target-cpu=native" cargo install \
  --git https://github.com/latentedge/barsmith \
  --tag v0.1.0-alpha.1 \
  -p barsmith-example \
  --locked \
  --force
```

When building your own wrapper, depend on `barsmith` and call
`barsmith::run_with_registry(...)` from that wrapper binary. The framework crate
is a reusable library, not a standalone production binary.

`target-cpu=native` is the default performance recommendation for this project.
Use a portable CPU target only when you intentionally distribute one binary
across different CPU generations.

Confirm the installed binary and release metadata:

```bash
barsmith-example --version
```

## Quickstart

Dry-run against the synthetic sample dataset:

```bash
cargo run --release -p barsmith-example -- comb \
  --source csv_ohlcv \
  --source-config path=tests/data/ohlcv_tiny.csv \
  --target atr_tp_atr_stop \
  --target-config direction=long \
  --dataset-id tiny_sample \
  --run-id quickstart_dry \
  --max-depth 3 \
  --min-samples 100 \
  --workers 1 \
  --max-combos 1000 \
  --dry-run
```

Run a small real exploration:

```bash
cargo run --release -p barsmith-example -- comb \
  --source csv_ohlcv \
  --source-config path=tests/data/ohlcv_tiny.csv \
  --target atr_tp_atr_stop \
  --target-config direction=long \
  --dataset-id tiny_sample \
  --run-id quickstart_real \
  --max-depth 3 \
  --min-samples 100 \
  --workers 1 \
  --max-combos 10000 \
  --report formula \
  --force
```

Query stored results:

```bash
cargo run --release -p barsmith-example -- results \
  --output-dir runs/artifacts/comb/atr_tp_atr_stop/long/tiny_sample/quickstart_real \
  --direction long \
  --target atr_tp_atr_stop \
  --limit 20
```

## Apple Silicon Performance Command

For long Apple Silicon runs, build with the native CPU target and keep
`--eval-device auto` unless you intentionally want the command to fail when the
GPU backend is unavailable. Use `--eval-device gpu` for accelerator-required
performance captures.

```bash
RUSTFLAGS="-C target-cpu=native" cargo build --release -p barsmith-example

caffeinate -dimsu target/release/barsmith-example comb \
  --source csv_ohlcv \
  --source-config path=../algotrade/es_30m.csv \
  --target atr_tp_atr_stop \
  --target-config direction=long \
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

Start with a smaller `--batch-size` if `run_summary.json` shows peak RSS too
close to physical memory, sustained writer backlog, or high GPU readback/wait
time. Increase batch size only when the prior run has comfortable memory
headroom and the bottleneck is still scheduler overhead rather than survivor
evaluation or storage.

## What Barsmith Writes

`comb` creates a standard run folder:

```text
runs/artifacts/comb/<target>/<direction>/<dataset-id>/<run-id>/
  barsmith_prepared.csv
  barsmith.log
  logs/run.log
  logs/run.jsonl
  command.json
  command.txt
  run_manifest.json
  runtime/summary.json
  run_summary.json
  checksums.sha256
  reports/summary.md
  results_parquet/
  cumulative.duckdb
```

It also writes a lightweight registry record:

```text
runs/registry/comb/<target>/<direction>/<dataset-id>/<run-id>.json
```

Full artifacts and logs are ignored by Git because they can contain private
market data, private formulas, and large generated files. Public source may keep
only synthetic examples under `runs/registry/examples/`.

`runtime/summary.json` uses the shared `comb.runtime_summary.v1` envelope used
by all comb domains. During the transition, bars also writes legacy
`run_summary.json`; the legacy content is embedded under
`runtime/summary.json.domain_summary` so audit tooling can read one top-level
summary path without losing the mature bar-specific telemetry.

`barsmith.log` is the legacy human-readable tracing log. `logs/run.log` receives
the same human-readable tracing stream under the shared progress-log location.
`logs/run.jsonl` is the machine-readable progress stream using schema
`comb.progress.v1`; every event has a UTC timestamp, elapsed time in
milliseconds, operator-friendly elapsed text, source/target/dataset/run
identity, offsets, and phase-specific counters. The shared core progress layer
also owns throttled heartbeat events for long in-flight bar batches and
source/target adapters that need operator-visible progress before a batch
commit. Adapter-specific heartbeat fields are appended to the human heartbeat
line and also written as raw JSONL fields, which keeps pruning counters visible
without making human log text the machine contract. Summary persistence appends
`summary_written`, and failed runs append a `run_failed` event with the failed
phase and error summary. Use the read-only
progress command to inspect the latest durable event without mutating run
artifacts:

Evaluation heartbeats include
`time_remaining_until_evaluation_finish=<duration|unknown>` and
`evaluation_eta_confidence=<warming_up|low|medium|high|complete>` in
human-readable output. `logs/run.jsonl` stores the matching
`evaluation_elapsed_ms`, `evaluation_remaining_ms`, and
`evaluation_eta_timestamp` fields for audit tools.

```bash
cargo run --release -p barsmith-example -- comb progress \
  --runs-root runs/artifacts \
  --target atr_tp_atr_stop \
  --direction long \
  --dataset-id tiny_sample \
  --run-id quickstart_real
```

The shared public core also exposes `barsmith_core::comb::run_comb_pipeline`
for source/target/evaluator orchestration. It is a cold-path boundary for
extension runners: source preparation, target preparation, evaluator execution,
and shared progress events are sequenced in one place while hot scoring loops
stay inside the domain evaluator.

## Example Target

The example wrapper supports `atr_tp_atr_stop`. It emits:

- `atr_tp_atr_stop`
- `rr_atr_tp_atr_stop`
- `atr_tp_atr_stop_eligible`
- `atr_tp_atr_stop_exit_i`
- `atr_tp_atr_stop_risk`

For contract sizing, `atr_tp_atr_stop_risk` is the realized stop distance after
asset tick rounding. That keeps contract counts, fees, equity, drawdown, and
Calmar aligned with the same risk used by target generation.

Run long and short searches separately. `--direction both` is rejected for this
canonical target because one target column cannot honestly represent a combined
long+short strategy.

## Formula Evaluation

Evaluate formulas against a prepared dataset:

```bash
cargo run --release -p barsmith-example -- eval-formulas \
  --prepared runs/artifacts/comb/atr_tp_atr_stop/long/tiny_sample/quickstart_real/barsmith_prepared.csv \
  --formulas formulas.txt \
  --target atr_tp_atr_stop \
  --cutoff 2024-12-31 \
  --stacking-mode no-stacking \
  --position-sizing fractional \
  --dataset-id tiny_sample \
  --run-id forward_test \
  --plot \
  --plot-mode combined
```

Use `select validate` for the strict pre-ranked, post-confirmed selection
workflow described in `docs/selection.md`. Selection uses normalized retention
gates by default, so a shorter post window is judged by R per 1k bars and
expectancy retention rather than raw Total R. Diagnostic replays can disable
those gates explicitly, and the effective policy is persisted with the run.

## Architecture

```text
crates/
  barsmith-core/        # search, catalog planning, formula evaluation, storage
  barsmith-sdk/         # extension contracts, registry, feature blocks, helpers
  barsmith/             # shared target-agnostic CLI and app-runner library
  barsmith-bench/       # benchmark and regression gate

example/
  crates/barsmith-example/          # sample CLI wrapper
  crates/barsmith-example-targets/  # sample target registry and feature policy
```

Public framework crates do not ship trading indicators. The example target owns
its small educational indicator/feature blocks under `example/`; private or
third-party wrappers own their own indicators, features, target policy, and run
artifacts. Public crates must never depend on private crates.

Companion repositories provide their own static `SourceRegistry` and
`TargetRegistry`, then call `barsmith::run_with_registry(...)` or a
source-aware wrapper dispatch from a wrapper binary. Source, target, and feature
crates should depend on `barsmith-sdk` for the public extension contracts.
App-runner entrypoints such as `prepare_dataset_with_options_and_registry` and
`run_custom_pipeline_with_options_and_registry` live under `barsmith`. Source
routing and target registration happen before preparation and core-owned catalog
generation; the evaluator still receives plain prepared columns, so extension
support does not add dispatch overhead to the search hot path.

Downstream users should pin this repository by Git tag or commit SHA until
crates.io publication is explicitly approved:

```toml
[dependencies]
barsmith = { package = "barsmith", git = "https://github.com/latentedge/barsmith", tag = "v0.1.0-alpha.1" }
barsmith_sdk = { package = "barsmith-sdk", git = "https://github.com/latentedge/barsmith", tag = "v0.1.0-alpha.1" }
```

Release tags use semver-style names such as `v0.1.0-alpha.1`. Any breaking
change to `barsmith-sdk` extension contracts or target policy schema must ship
with a migration note in `CHANGELOG.md` and the affected docs.

`barsmith_core::search_runtime` exposes the small domain-neutral pieces that
other Rust adapters can reuse without depending on private strategy code:
deterministic runtime predicates, a catalog-backed index combination batcher,
and compact bitset masks for count-first filtering. Domain adapters still own
their own strategy semantics, result schemas, and promotion gates. Keep those
adapters monomorphized and benchmarked before moving any abstraction into a
hot loop.

## Development Gate

Before ending an implementation pass:

```bash
cargo fmt --all --check
cargo check --workspace --all-targets
cargo test --workspace --all-targets
scripts/check_stale_cli_flags.sh
scripts/check_public_release_hygiene.sh
scripts/check_consumer_template.sh
scripts/golden_smoke.sh
scripts/performance_gate.sh
```

`comb` defaults to `--eval-device auto`: it uses exact GPU count-first pruning
with bounded GPU/CPU lookahead when available and falls back to the CPU
reference path otherwise. Use `--eval-device gpu` for Apple Silicon performance
runs that must fail if the accelerator is unavailable, or `--eval-device cpu`
for reference comparisons.

For install/release validation:

```bash
scripts/install_smoke_git.sh
```

CI is advisory in this plan, but local closeout treats these checks as the bar
for production readiness.

## Documentation

- `docs/quickstart.md`: first run and install paths
- `docs/cli.md`: command reference
- `docs/data-contract.md`: raw and prepared CSV schema
- `docs/targets.md`: target extension boundary and example target
- `docs/extensions.md`: wrapper-owned indicators, features, targets, and registries
- `docs/indicators.md`: indicator ownership boundary
- `docs/private-extensions.md`: private companion repository guidance
- `docs/runs.md`: long-running experiments and resume
- `docs/selection.md`: choosing formulas without leaking holdout signal
- `docs/performance.md`: build and benchmark policy
- `docs/api-stability.md`: API stability tiers before a stable release
- `docs/architecture.md`: crate and search-pipeline boundaries
- `docs/testing.md`: validation matrix
- `docs/unsafe.md`: first-party unsafe Rust inventory
