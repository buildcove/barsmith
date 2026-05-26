# Targets

The Barsmith framework has no built-in strategy target. Targets are supplied by
wrapper crates through a static `TargetRegistry`.

The public repository includes one example registry:

```text
example/crates/barsmith-example-targets/src/
  lib.rs
  atr_tp_atr_stop/
    feature_policy.json
    features.rs
    mod.rs
```

`barsmith-example` is a thin binary that calls:

```rust
barsmith::run_with_registry(barsmith_example_targets::EXAMPLE_TARGET_REGISTRY);
```

## Example Target

The example `atr_tp_atr_stop` target emits:

- `atr_tp_atr_stop`
- `rr_atr_tp_atr_stop`
- `atr_tp_atr_stop_eligible`
- `atr_tp_atr_stop_exit_i`
- `atr_tp_atr_stop_risk`

`atr_tp_atr_stop_risk` is the tick-rounded realized entry-to-stop distance used
for contract sizing. Prefer it over raw ATR when `--position-sizing contracts`
is used.

## Feature Ownership

Each target owns its search surface:

- boolean feature names
- continuous feature names
- feature-pair anchors and pairing rules
- `feature_policy.json` search states and scalar threshold ranges
- target output/risk metadata
- formula-evaluation bans for retired or audit-only features

The framework does not ship trading indicators. Public example indicators live
under `example/`, and private or third-party wrappers own their production
indicator modules.

If a feature is useful as an internal diagnostic but is not safe for production
formula selection, keep it out of `TargetFeatureSpec` and mark it
`hard_disabled` in `feature_policy.json` if historical resume compatibility
needs the old threshold settings. Add unsafe historical features to
`formula_policy: "banned"` or `TargetMetadata::with_banned_formula_features(...)`.
`eval-formulas` and `select validate` then reject those formulas by default
while still allowing explicit historical replay with
`--allow-banned-formula-features`.

`feature_policy.json` is the target-owned source policy. It supports:

- boolean feature exposure;
- numeric feature threshold ranges;
- `hard_disabled` source removal for new runs;
- `formula_policy: "banned"` for historical formulas that must not pass normal
  validation.

Run-level policy lives under a run artifact at `policies/active.json`. Use it
only when an existing partial run must preserve an old enumeration offset while
skipping and filtering an excluded feature. New discovery runs should use the
source `feature_policy.json` only.

## Extension Boundary

Wrapper repositories should follow the example shape:

```text
crates/<wrapper-cli>/
crates/<wrapper-sources>/   # optional, when a wrapper owns non-CSV sources
crates/<wrapper-targets>/
  src/indicators/
  src/features/
  src/<target-id>/
    feature_policy.json
    features.rs
    mod.rs
```

Each target module should expose a `TargetMetadata` value. The wrapper target
crate collects those values into a static registry. `TargetMetadata` includes
the target's feature blocks, so users can add indicators, numeric features,
boolean features, ranges, and target attachment without editing framework
crates:

```rust
pub const TARGETS: &[TargetMetadata] = &[my_target::METADATA];
pub const MY_TARGET_REGISTRY: TargetRegistry =
    TargetRegistry::new(TARGETS, Some(my_target::ID));
```

App-runner workflows can call:

```rust
barsmith::prepare_dataset_with_options_and_registry(..., my_registry);
barsmith::run_custom_pipeline_with_options_and_registry(..., my_registry);
```

Catalog-only extension tests can still build descriptors through the app-runner
catalog helper:

```rust
barsmith::FeatureCatalog::build_with_dataset_and_registry(..., my_registry);
```

The registry is used only during preparation and catalog construction. The
combination evaluator works on prepared columns and feature descriptors, so
extension support does not add target dispatch to the hot search path.

Wrappers that own non-public data adapters should also expose a static
`SourceRegistry` from their source crate and route commands such as
`comb --source my_source` before preparation. Source registries describe
available adapters and source-owned config keys; target registries still own
feature policy, target attachment, risk columns, and feature blocks.

Proprietary targets and research-only indicators belong in a separate private
repository that depends on public Barsmith by Git tag, revision, or local path.
Do not add private target IDs, private feature names, data-vendor workflows, or
real run artifacts to the public repository.

## Target Review Checklist

- Keep the target folder self-contained.
- Keep `feature_policy.json` target-owned.
- Keep indicator kernels in the wrapper target crate unless they are truly
  framework-neutral target helpers.
- Add tests for NaNs, gap opens, same-bar stop/target touches, cutoff exits,
  direction restrictions, and tick rounding where they apply.
- Add a pre-window stability test when a searchable feature could be affected
  by rows appended after a cutoff.
- Hash target feature-policy changes through run identity.
- Run `scripts/performance_gate.sh` and the target-generation benchmark before
  merging target behavior changes.
