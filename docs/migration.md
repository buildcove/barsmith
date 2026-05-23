# Migration Notes

Current release line: `v0.1.0-alpha.1`.

## GitHub Tag Installs

Consumers should install immutable Git tags instead of pulling branches:

```bash
RUSTFLAGS="-C target-cpu=native" cargo install \
  --git https://github.com/latentedge/barsmith \
  --tag v0.1.0-alpha.1 \
  -p barsmith-example \
  --locked \
  --force
```

## Crate Layout

The workspace now lives under `crates/`:

- `crates/barsmith-core`
- `crates/barsmith-target-kit`
- `crates/barsmith`
- `crates/barsmith-bench`
- `example/crates/barsmith-example`
- `example/crates/barsmith-example-targets`

Use package names such as `barsmith-core` and `barsmith-target-kit` with `cargo -p`.

Trading indicators and feature blocks no longer live in framework crates. Public
examples keep educational indicators under `example/`; private and third-party
wrappers keep production indicators in their own repositories.

## Target Surface

The target-agnostic `barsmith` binary has no configured targets. Use a wrapper binary such as
`barsmith-example` for `atr_tp_atr_stop`, or provide a private wrapper registry
for proprietary targets. Removed or proprietary target IDs are intentionally not
accepted by public example binaries unless their registry defines them.

## Output Policy

Run-producing commands use the standard run layout. Full artifacts and real run
records are private by default; the public repo keeps only synthetic examples.
