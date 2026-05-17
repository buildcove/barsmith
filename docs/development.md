# Development

## Toolchain

This repo pins a Rust toolchain for consistent formatting/linting in CI. See `rust-toolchain.toml`.

## Common commands

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo check -p barsmith_cli --no-default-features
cargo check -p barsmith_data
cargo test --workspace --all-targets --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --all-features
cargo audit --deny warnings
bash -n scripts/*.sh
scripts/check_stale_cli_flags.sh
scripts/check_registry_schema.sh
scripts/data_pipeline_smoke.sh
scripts/golden_smoke.sh
scripts/performance_gate.sh
scripts/benchmark_smoke.sh
```

`scripts/performance_gate.sh` runs the synthetic hard-gate benchmark suite and is the normal performance-sensitive closeout gate. `scripts/benchmark_smoke.sh` runs a small review-only CLI throughput check. Both use normal Cargo build parallelism by default; on memory-constrained machines, use `CARGO_BUILD_JOBS=1 <script>` as a fallback.

## Development principles

- Keep CLI behavior explicit. Remove unsupported flags instead of accepting no-op compatibility shims.
- Keep supported docs and scripts on canonical CLI flags. The stale-flag check should fail if removed aliases appear outside migration notes.
- Keep registry records schema-current and privacy-safe. Full artifacts stay in ignored directories.
- Keep hot loops allocation-aware and benchmarked. Prefer readable helper boundaries outside tight loops.
- Run the Rust benchmark gate before ending performance-sensitive implementation work and before pushing it.
- Keep formula evaluation on the shared Rust evaluator path so ranked-formula workflows do not drift from combination-search semantics.
- Keep target additions inside `custom_rs/src/targets/<target-id>/` plus the explicit `custom_rs` registry. Shared indicator math belongs in `barsmith_indicators`.
- Keep OHLCV source validation, backadjustment, and stitching in `barsmith_data`; do not put vendor data-maintenance logic in the evaluator hot path.
- Keep direct Databento DBN ingestion behind the `barsmith_data/databento-dbn` feature so default evaluator builds do not pull DBN/zstd dependencies.
- Keep resume semantics conservative. New settings that affect the search space or result meaning belong in the run identity manifest.
- Keep generated outputs, local benchmark data, Parquet, DuckDB, and raw private CSVs out of git.
- Document breaking changes in `docs/migration.md` and user-facing behavior in the relevant docs page.

## Dependency security (RustSec)

Run locally:

```bash
cargo audit --deny warnings
```

If you must temporarily ignore an advisory, record it in `.cargo/audit.toml` with the dependency path, rationale, mitigation, and revisit trigger, then open a tracking issue to remove the ignore. If the ignore is for an inactive optional upstream dependency, also verify the active feature graph with `cargo tree -i <crate> -e features`.

## Fixtures

Fixtures live under `tests/data/`:

- `ohlcv_tiny.csv`: small default fixture for smoke tests and docs
- `es_30m_sample.csv`: larger golden fixture (kept for deeper tests)

Avoid adding large datasets unless there is a clear test value.

For benchmark fixture tiers and local-only data paths, see `benchmarks/README.md`.

## Documentation changes

User-facing changes should update at least one of:

- `README.md` for top-level behavior and examples.
- `docs/cli.md` for flags.
- `docs/data-contract.md` for input/prepared data requirements.
- `docs/targets.md` for target, strategy-preparation, and shared-indicator behavior.
- `docs/runs.md` and `docs/outputs.md` for resume and run-folder behavior.
- `docs/performance.md` for performance-sensitive behavior.
- `docs/migration.md` for breaking changes.
