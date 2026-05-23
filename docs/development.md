# Development

Use the official checkout and keep generated outputs out of Git.

## Local Gate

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

Release and performance gates use the same optimized release profile as
production runs. Test, hygiene, install-smoke, and performance scripts that
invoke Cargo share the same build-job preflight, so malformed
`BARSMITH_CARGO_BUILD_JOBS` values fail before Cargo starts. On
memory-constrained laptops the scripts may cap Cargo build jobs while leaving
runtime parallelism untouched. Override with `BARSMITH_CARGO_BUILD_JOBS=all`
only when the build is stable on that machine, or use a positive integer for a
fixed cap. Accepted values are a positive integer, `0`, or `all`. Benchmark,
protocol, standard-output, formula-evaluation, result-export, prepared-dataset,
and subset-pruning cache artifacts are written to create-new same-directory
temporary files, synced, replaced with a platform-native rename, and followed
by a parent directory sync. On supported Linux/macOS filesystems this keeps
partial JSON, Markdown, CSV, text, checksum, prepared CSV, and cache files out
of future comparison inputs. High-throughput cumulative Parquet batches use the
same create-new temp-file, file-sync, and rename discipline but intentionally
skip a per-batch parent directory sync to avoid adding filesystem latency to
the comb ingest path. Use `barsmith_core::artifact_io` for new public writers
instead of copying the temp-file protocol.

For device-sensitive comb work, run a CPU reference gate plus the direct GPU
count-first gate on Apple Silicon. The direct GPU suite is the hard signal for
the accelerator because tiny end-to-end CLI runs are dominated by process
startup, shader setup, and readback overhead.

```bash
BARSMITH_EVAL_DEVICE=cpu scripts/performance_gate.sh
BARSMITH_PERF_SUITE=gpu-count-first scripts/performance_gate.sh
BARSMITH_EVAL_DEVICE=gpu BARSMITH_PERF_SUITE=comb-cli scripts/performance_gate.sh
```

Treat the GPU `comb-cli` gate as an integration smoke unless it is configured
with a production-shape fixture and same-device baseline.

For install validation:

```bash
BARSMITH_INSTALL_SMOKE_SOURCE=path scripts/install_smoke_git.sh
```

Use the default `git` source mode on committed release candidates. The install
smoke only accepts `git` or `path` source modes and known installable packages
(`barsmith`, `barsmith-bench`, or `barsmith-example`) before it cleans the
install smoke root.

## Code Style

- Keep comments human and useful; remove comments that repeat the code.
- Keep hot paths allocation-aware and benchmarked.
- Prefer target-owned `feature_policy.json` files.
- Keep indicator and feature logic in the wrapper target crate that owns it.
- Keep target-kit reusable, target-agnostic, and free of trading indicators.
- Keep concrete public examples under `example/`.
- Keep private research and real artifacts outside this public repository.

## Extension Checks

When changing the target API, validate both sides of the boundary:

- Public: `cargo test -p barsmith-target-kit custom_registry`
- Private companion workspace: `cargo test --workspace --all-targets`

The public test proves an external static registry can prepare a target and
keep target output columns out of the feature catalog. The private workspace
test proves the companion binary can compile against the public CLI library
without adding private dependencies to this repository.

For target correctness changes, add focused tests for target math and feature
causality. Formula replay should also cover target-declared banned features so
historical formulas cannot bypass the current target catalog by accident.

## Advisory CI

GitHub Actions run the same broad gates but are advisory in this architecture.
Local closeout is still strict for performance-sensitive changes.
