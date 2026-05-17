# Development

Use the official checkout and keep generated outputs out of Git.

## Local Gate

```bash
cargo fmt --all --check
cargo check --workspace --all-targets
cargo test --workspace --all-targets
scripts/check_stale_cli_flags.sh
scripts/check_public_release_hygiene.sh
scripts/golden_smoke.sh
scripts/performance_gate.sh
```

For install validation:

```bash
BARSMITH_INSTALL_SMOKE_SOURCE=path scripts/install_smoke_git.sh
```

Use the default `git` source mode on committed release candidates.

## Code Style

- Keep comments human and useful; remove comments that repeat the code.
- Keep hot paths allocation-aware and benchmarked.
- Prefer target-owned feature ranges.
- Keep reusable indicator math in `crates/barsmith-indicators`.
- Keep public target code in `crates/barsmith-targets`.
- Keep private research and real artifacts outside this public repository.

## Extension Checks

When changing the target API, validate both sides of the boundary:

- Public: `cargo test -p barsmith-targets custom_registry`
- Private companion workspace: `cargo test --workspace --all-targets`

The public test proves an external static registry can prepare a target and
keep target output columns out of the feature catalog. The private workspace
test proves the companion binary can compile against the public CLI library
without adding private dependencies to this repository.

## Advisory CI

GitHub Actions run the same broad gates but are advisory in this architecture.
Local closeout is still strict for performance-sensitive changes.
