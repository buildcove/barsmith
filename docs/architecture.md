# Architecture

Barsmith is a GitHub-tag-installed Rust workspace.

```text
crates/
  barsmith-core/        # search, formula evaluation, stats, storage, protocol
  barsmith-indicators/  # reusable indicator kernels
  barsmith-targets/     # public target registry and preparation API
  barsmith/             # public CLI binary and reusable CLI entrypoint
  barsmith-bench/       # benchmark runner and regression gate
```

## Boundaries

- `barsmith-core` is target-agnostic. It owns prepared-dataset loading,
  combination enumeration, formula evaluation, storage, resume, and research
  protocol types.
- `barsmith-indicators` is Polars-free reusable math.
- `barsmith-targets` owns the public target registry, the `TargetRegistry`
  extension boundary, target-owned feature ranges, and the preparation API used
  by companion repos.
- `barsmith` wires the CLI to a target registry. The public binary uses
  `PUBLIC_TARGET_REGISTRY`; a private wrapper binary can call
  `barsmith::run_with_registry(...)` with its own static registry.
- `barsmith-bench` provides synthetic benchmarks and performance regression
  comparisons.

The public repo must not depend on private crates. Proprietary extensions live
in a separate private repository and depend on public Barsmith by Git tag.

The extension boundary is static, not runtime-loaded: targets register
`TargetMetadata` and an attach function at compile time, then the heavy
permutation evaluator receives an ordinary prepared CSV and feature catalog.
That keeps proprietary extension support out of the hot search loop.

## Runtime Shape

`comb` reads raw OHLCV CSV, prepares a target-specific dataset, then hands a
columnar prepared dataset to `barsmith-core`. The search hot path stays free of
target-specific branching.

`eval-formulas` reads an existing prepared dataset and ranked formulas, then
uses the same sizing, stacking, FRS, overfit, stress, and plot semantics as the
search workflow.

## Release Shape

Consumers install immutable Git tags:

```bash
RUSTFLAGS="-C target-cpu=native" cargo install \
  --git https://github.com/latentedge/barsmith \
  --tag v0.1.0-alpha.1 \
  -p barsmith \
  --locked \
  --force
```

CI is advisory in this architecture. Local closeout remains strict: compile,
test, hygiene, golden smoke, install smoke, and performance gate.
