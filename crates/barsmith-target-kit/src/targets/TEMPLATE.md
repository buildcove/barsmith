# Target Template

Add targets in a wrapper target crate, not inside `barsmith-target-kit`.

## Files

Recommended wrapper shape:

- `crates/<wrapper-targets>/src/<target-id>/mod.rs`
- `crates/<wrapper-targets>/src/<target-id>/features.rs`
- `crates/<wrapper-targets>/src/<target-id>/feature_policy.json`
- `crates/<wrapper-targets>/src/indicators/**` for wrapper-owned indicators
- `crates/<wrapper-targets>/src/features/**` for wrapper-owned feature blocks
- `crates/<wrapper-targets>/src/lib.rs` for the static registry

## Metadata

Every target module should expose a `TargetMetadata`:

```rust
pub const METADATA: TargetMetadata = TargetMetadata::new(
    ID,
    SUPPORTS_BOTH_CANONICAL,
    DEFAULT_STOP_DISTANCE_COLUMN,
    FEATURE_POLICY_JSON,
    FEATURE_SPEC,
    FEATURE_BLOCKS,
    attach,
);
```

Use `SUPPORTS_BOTH_CANONICAL = false` when one canonical target/RR/risk column
cannot honestly represent combined long and short results.

## Feature Blocks

Feature blocks run during preparation only. They can read OHLCV columns through
`FeatureFrame`, write numeric and boolean features, and keep target-internal
support columns out of the catalog by omitting them from `TargetFeatureSpec`.

Keep indicator loops slice-based and free of trait objects or dynamic dispatch.

## Attachment

Targets attach labels after feature blocks run:

```rust
pub fn attach(frame: &mut TargetFrame<'_>, config: &Config) -> anyhow::Result<()> {
    // Read prepared columns, call pure slice functions, and write canonical
    // target output columns back to the frame.
}
```

## Required Columns

Emit the prepared-dataset columns described in `docs/data-contract.md`:

- `<target>` as the canonical boolean label
- `rr_<target>` as canonical R-unit reward
- `<target>_exit_i` for no-stacking workflows
- `<target>_eligible` when some rows cannot be valid entries
- `<target>_risk` when contract sizing should use realized stop risk

## Tests

Cover the target's actual risk cases:

- NaN or missing input columns
- long, short, and rejected `both` semantics
- same-bar target/stop touches
- gap opens through stop or target
- cutoff-capped exits
- tick rounding
- realized risk columns for contract sizing

Run `scripts/performance_gate.sh` before closing performance-sensitive target
changes. For ATR/high-low geometry, also run the target-generation suite
described in `docs/testing.md`.
