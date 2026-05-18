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
number such as `BARSMITH_CARGO_BUILD_JOBS=4` for a fixed cap.

## Evaluation Device

`comb` has an exact count-first stage before full CPU statistics evaluation.
That stage rejects combinations whose bitset intersection cannot reach
`--min-samples`, so the expensive no-stacking, sizing, and equity simulation
work only runs for candidates that still have enough samples.

Device modes:

- `--eval-device auto` is the default. It initializes the GPU count-first
  backend when the runtime supports it and falls back to the CPU reference path
  otherwise.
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

### GPU Chunk Size

The default GPU count-first chunk is sized for high throughput on Apple Silicon
while staying under the adapter's storage-buffer limits. Override it only when
benchmarking the same command on the same machine:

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

CLI benchmark suites use the public `barsmith-example` wrapper by default
because the framework binary intentionally has no built-in targets. Private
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

Targeted suites:

```bash
BARSMITH_PERF_SUITE=comb-depth5 scripts/performance_gate.sh
BARSMITH_PERF_SUITE=gpu-count-first scripts/performance_gate.sh
BARSMITH_PERF_SUITE=stats scripts/performance_gate.sh
BARSMITH_PERF_SUITE=select-validate scripts/performance_gate.sh
BARSMITH_PERF_SUITE=target-generation scripts/performance_gate.sh
BARSMITH_PERF_SUITE=comb-cli BARSMITH_EVAL_DEVICE=gpu scripts/performance_gate.sh
```

Use `gpu-count-first` as the hard GPU regression gate. `comb-cli` with
`BARSMITH_EVAL_DEVICE=gpu` is useful for end-to-end integration evidence, but
the default tiny fixture can be noisy because fixed GPU startup and readback
costs dominate the run.

Set `BARSMITH_PERF_BASELINE` to compare against a same-machine baseline:

```bash
BARSMITH_PERF_BASELINE=target/barsmith-bench/baseline.json \
BARSMITH_PERF_REPORT=target/barsmith-bench/current.json \
scripts/performance_gate.sh
```

The gate reports median, p95, and mean deltas. Negative numbers are faster than
baseline. Positive numbers are slower and should be justified or fixed.
Failed comparisons retry once by default to filter local benchmark noise. Set
`BARSMITH_PERF_ATTEMPTS=1` when you need strict one-shot behavior.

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
