# Barsmith Example Workspace

This folder is a complete, open example of how an extension repository wires
target logic into the Barsmith framework.

- `crates/barsmith-example` is a thin CLI wrapper. It calls
  `barsmith_bars::run_with_registry(...)` with the example registry.
- `crates/barsmith-example-targets` owns target-specific code, feature policy,
  and the target registry. It imports public extension contracts through
  `barsmith-sdk`.
- `atr_tp_atr_stop` is intentionally implemented here instead of inside the
  framework crates. New targets should follow the same shape.

The example packages are root workspace members so local development can use
normal Cargo commands, but they are not default workspace members. A plain
`cargo build` builds the target-agnostic framework; use `-p barsmith-example`
when you want the sample target binary.
