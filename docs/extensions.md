# Extensions

Barsmith extensions are normal Rust crates linked into a wrapper binary. The
public framework does not load strategy code at runtime.

## What You Own

A target wrapper owns:

- indicators,
- numeric feature blocks,
- boolean feature blocks,
- target folders,
- `feature_ranges.json`,
- a static `TargetRegistry`,
- a small wrapper binary that calls `barsmith::run_with_registry(...)`.

The framework owns preparation orchestration, catalog construction, search,
formula evaluation, standard outputs, selection, and benchmark gates.

## Feature Blocks

Feature blocks run before target attachment:

```rust
pub const FEATURE_BLOCKS: &[FeatureBlock] = &[FeatureBlock::new(
    "my_features",
    &["user_gap_from_prev_close_pct", "user_large_gap_up"],
    1,
    compute_my_features,
)];
```

`FeatureFrame` reads raw/prepared columns and writes feature columns. Only names
listed in `TargetFeatureSpec` become searchable catalog features. Target-internal
support columns can be written by a block and omitted from the spec.

## Hot Path

Feature blocks are prepare-time only. The combination evaluator sees prepared
columns and feature descriptors, so extension support does not add target
dispatch to the per-combination hot path.

## Starting Points

- `example/crates/barsmith-example-targets/` shows a complete public target.
- `templates/consumer-workspace/` shows a user-owned wrapper with a custom
  indicator, custom numeric feature, custom boolean feature, target, ranges, and
  registry.
