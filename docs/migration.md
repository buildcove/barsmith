# Migration Notes

Current release line: `v0.1.0-alpha.1`.

## GitHub Tag Installs

Consumers should install immutable Git tags instead of pulling branches:

```bash
RUSTFLAGS="-C target-cpu=native" cargo install \
  --git https://github.com/latentedge/barsmith \
  --tag v0.1.0-alpha.1 \
  -p barsmith \
  --locked \
  --force
```

## Crate Layout

The workspace now lives under `crates/`:

- `crates/barsmith-core`
- `crates/barsmith-indicators`
- `crates/barsmith-targets`
- `crates/barsmith`
- `crates/barsmith-bench`

Use package names such as `barsmith-core` and `barsmith-targets` with `cargo -p`.

## Public Target Surface

The public binary exposes only `atr_tp_atr_stop`. Removed or proprietary target
IDs are intentionally not accepted by the public CLI.

## Output Policy

Run-producing commands use the standard run layout. Full artifacts and real run
records are private by default; the public repo keeps only synthetic examples.
