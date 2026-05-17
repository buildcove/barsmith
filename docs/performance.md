# Performance

Barsmith is performance-sensitive. Public and local release builds default to:

```toml
[build]
rustflags = ["-C", "target-cpu=native"]
```

This optimizes for the machine doing the build. Use a portable CPU target only
when you intentionally distribute one binary across different CPU generations.

## Benchmark Gate

Fast local gate:

```bash
scripts/performance_gate.sh
```

CLI benchmark suites use the public `barsmith-example` wrapper by default
because the framework binary intentionally has no built-in targets. Private
wrappers can be measured by setting `BARSMITH_CLI_BIN` to the built binary.

Targeted suites:

```bash
BARSMITH_PERF_SUITE=comb-depth5 scripts/performance_gate.sh
BARSMITH_PERF_SUITE=select-validate scripts/performance_gate.sh
BARSMITH_PERF_SUITE=target-generation scripts/performance_gate.sh
```

Set `BARSMITH_PERF_BASELINE` to compare against a same-machine baseline:

```bash
BARSMITH_PERF_BASELINE=target/barsmith-bench/baseline.json \
BARSMITH_PERF_REPORT=target/barsmith-bench/current.json \
scripts/performance_gate.sh
```

The gate reports median, p95, and mean deltas. Negative numbers are faster than
baseline. Positive numbers are slower and should be justified or fixed.

## Direct Runner

```bash
cargo run --release -p barsmith-bench -- run \
  --suite all \
  --samples 7 \
  --warmups 5 \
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
- Treat unexplained p95 regressions as real until remeasured on a clean machine.
