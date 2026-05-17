# Targets

The public binary exposes exactly one target:

- `atr_tp_atr_stop`

The registry invariant is tested in
`crates/barsmith-targets/src/targets/registry.rs`. New public targets should not
be added casually; they are part of the public research contract.

## Output Columns

`atr_tp_atr_stop` emits:

- `atr_tp_atr_stop`
- `rr_atr_tp_atr_stop`
- `atr_tp_atr_stop_eligible`
- `atr_tp_atr_stop_exit_i`
- `atr_tp_atr_stop_risk`

`atr_tp_atr_stop_risk` is the tick-rounded realized entry-to-stop distance used
for contract sizing. Prefer it over raw ATR when `--position-sizing contracts`
is used.

## Feature Ownership

Target-owned search ranges live with the target:

```text
crates/barsmith-targets/src/targets/atr_tp_atr_stop/
  feature_ranges.json
  features.rs
  mod.rs
```

Shared, reusable indicator math lives in `crates/barsmith-indicators`. The
indicator crate stays Polars-free and slice-based so it remains fast and easy to
reuse.

## Extension Boundary

Public extensions should follow the target folder shape above. Each target owns
its attach function, feature ranges, direction rules, and default stop-distance
column when it has one.

Companion repositories can define a static `TargetRegistry` with
`TargetMetadata::new(...)`, then call:

```rust
barsmith::run_with_registry(my_registry);
```

or, for lower-level workflows:

```rust
barsmith_targets::prepare_dataset_with_options_and_registry(..., my_registry);
barsmith_targets::features::FeatureCatalog::build_with_dataset_and_registry(..., my_registry);
```

The registry is used only during preparation and catalog construction. The
combination evaluator still works on prepared columns and feature descriptors,
so extension support does not add target dispatch to the hot search path.

Proprietary targets and research-only indicators belong in a separate private
repository that depends on public Barsmith by Git tag. Do not add private target
IDs, private feature names, data-vendor workflows, or real run artifacts to the
public repository.

## Target Review Checklist

- Keep the target folder self-contained.
- Keep feature ranges target-owned.
- Add tests for NaNs, gap opens, same-bar stop/target touches, cutoff exits,
  direction restrictions, and tick rounding where they apply.
- Hash target feature/range changes through run identity.
- Run `scripts/performance_gate.sh` and the target-generation benchmark before
  merging target behavior changes.
