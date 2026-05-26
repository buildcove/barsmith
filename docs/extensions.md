# Extensions

Barsmith extensions are normal Rust crates linked into a wrapper binary. The
public framework does not load strategy code at runtime.

## What You Own

A target wrapper owns:

- optional source adapter registration,
- indicators,
- numeric feature blocks,
- boolean feature blocks,
- target folders,
- `feature_policy.json`,
- a static `TargetRegistry`,
- a small wrapper binary that calls `barsmith::run_with_registry(...)`.

`barsmith` owns preparation and wrapper pipeline orchestration. `barsmith-core`
owns effective catalog planning, search, formula evaluation, storage, and
benchmarkable hot-path primitives. `barsmith-sdk` owns the extension contracts,
including `SourceRegistry` for source routing and `TargetRegistry` for target
attachment.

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

Import extension contracts from `barsmith-sdk`:

```rust
use barsmith_sdk::{
    FeatureBlock, FeatureFrame, SourceDefinition, SourceRegistry, TargetFeatureSpec,
    TargetMetadata, TargetRegistry,
};
```

Source registration is cold-path metadata for wrapper dispatch:

```rust
pub const SOURCES: &[SourceDefinition] =
    &[SourceDefinition::new("my_source", "My source adapter")];

pub fn source_registry() -> SourceRegistry {
    SourceRegistry::new(SOURCES, Some("my_source"))
}
```

Import app-runner helpers from `barsmith` when a wrapper or integration test
needs to prepare data or run a full pipeline:

```rust
use barsmith::{CustomPipelineOptions, prepare_dataset_with_options_and_registry};
```

`FeatureFrame` reads raw/prepared columns and writes feature columns. A feature
becomes searchable only when the target declares it in `TargetFeatureSpec` and
exposes it through `feature_policy.json`. Target-internal support columns can be
written by a block and omitted from both.

## Hot Path

Feature blocks are prepare-time only. The combination evaluator sees prepared
columns and feature descriptors, so extension support does not add target
dispatch to the per-combination hot path.

## Starting Points

- `example/crates/barsmith-example-targets/` shows a complete public target.
- `templates/consumer-workspace/` shows a user-owned wrapper with custom source
  registration, a custom indicator, a custom numeric feature, a custom boolean
  feature, target policy, and registry.

During local development, use path dependencies to the checked-out repository.
For reproducible downstream use, pin GitHub tags or commit SHAs:

```toml
barsmith = { package = "barsmith", git = "https://github.com/latentedge/barsmith", tag = "v0.1.0-alpha.1" }
barsmith_sdk = { package = "barsmith-sdk", git = "https://github.com/latentedge/barsmith", tag = "v0.1.0-alpha.1" }
```
