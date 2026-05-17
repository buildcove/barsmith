# Target Kit Boundary

`barsmith-target-kit` owns framework extension contracts and reusable target
helpers. It does not own public strategy targets or trading indicators.

Wrapper crates provide target folders, feature blocks, feature ranges, and a
static `TargetRegistry`. See `example/crates/barsmith-example-targets/` for the
public teaching example.

Reusable target geometry that is not private research can live under `common/`.
Indicator and feature computation should live in the wrapper crate that owns the
target.
