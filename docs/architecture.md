# Architecture

Barsmith is a Rust workspace designed for local, performance-sensitive research
runs and GitHub-tag installation.

```text
crates/
  barsmith-core/        # search, formula evaluation, stats, storage, protocol
  barsmith-target-kit/  # target registry, feature-block API, target helpers
  barsmith-sdk/         # stable extension SDK facade
  barsmith/             # shared target-agnostic CLI implementation library
  barsmith-bars/        # OHLCV/bars workflow facade
  barsmith-cli/         # official target-agnostic CLI package
  barsmith-bench/       # benchmark runner and regression gate

example/
  crates/barsmith-example/          # sample CLI wrapper
  crates/barsmith-example-targets/  # sample target registry and feature policy
```

## Boundaries

- `barsmith-core` is target-agnostic. It owns prepared-dataset loading,
  combination enumeration, formula evaluation, storage, resume, and research
  protocol types.
- `barsmith-target-kit` owns the target registry API, reusable target helpers,
  target-owned feature specs, prepare-time `FeatureBlock` orchestration, and
  preparation APIs used by wrapper crates.
- `barsmith-sdk` is the public extension surface. Wrapper target crates should
  import registry, feature-frame, and preparation contracts from this crate
  instead of depending directly on internal crate layout.
- `barsmith` owns the shared CLI implementation library.
- `barsmith-bars` exposes the OHLCV/bars workflow facade used by wrapper
  binaries.
- `barsmith-cli` owns the official target-agnostic public binary. It has no
  configured targets; wrapper binaries call `barsmith_bars::run_with_registry(...)`
  with a static registry.
- `barsmith-bench` provides synthetic benchmarks and performance regression
  comparisons.
- `example/` proves the extension shape without baking a strategy into the
  framework crates.

The public repo must not depend on private crates. Proprietary extensions live
in a separate private repository and depend on public Barsmith by Git reference
or local path during development.

The extension boundary is static, not runtime-loaded: targets register
`TargetMetadata`, a feature spec, and an attach function at compile time. The
heavy permutation evaluator receives an ordinary prepared CSV and feature
catalog, so target extensibility stays out of the hot search loop.

## Runtime Shape

`comb` reads raw OHLCV CSV, prepares a target-specific dataset through the
registry, then hands a columnar prepared dataset to `barsmith-core`. The search
hot path stays free of target-specific branching.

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
barsmith_bars = { package = "barsmith-bars", git = "https://github.com/latentedge/barsmith", rev = "<public-commit-sha>" }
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
