# Consumer Workspace Template

This template shows how to build a Barsmith wrapper without editing framework
crates.

It includes:

- `my-barsmith`: wrapper binary,
- `my-barsmith-targets`: target registry crate,
- a custom source registration snippet using `SourceRegistry`,
- a custom indicator: `gap_from_previous_close_pct`,
- a custom numeric feature: `user_gap_from_prev_close_pct`,
- a custom boolean feature: `user_large_gap_up`,
- target-local feature policy and smoke tests.
- an example target config schema:
  `crates/my-barsmith-targets/src/targets/my_target/target_config_schema.json`.

The checked-in template uses local path dependencies so it can be tested from a
Barsmith checkout. Replace those paths with GitHub tags for reproducible
consumer installs.

The important dependency boundary is:

- wrapper binaries depend on `barsmith`,
- source, target, and indicator crates depend on `barsmith-sdk`,
- private or third-party code does not need to import internal framework crates
  unless it is writing tests against internals.

Minimal custom source registration:

```rust
use barsmith_sdk::{SourceDefinition, SourceRegistry};

pub const SOURCES: &[SourceDefinition] =
    &[SourceDefinition::new("my_source", "My source adapter")];

pub fn source_registry() -> SourceRegistry {
    SourceRegistry::new(SOURCES, Some("my_source"))
}
```

Source registries are cold-path wrapper metadata. They describe source adapters
and source-owned config before preparation; targets still own feature policy,
feature blocks, and target attachment.
