# Testing

Run the full local gate before ending a meaningful implementation pass:

```bash
cargo fmt --all --check
cargo check --workspace --all-targets
cargo test --workspace --all-targets
scripts/check_stale_cli_flags.sh
scripts/check_public_release_hygiene.sh
scripts/check_consumer_template.sh
scripts/golden_smoke.sh
scripts/performance_gate.sh
```

Install smoke:

```bash
BARSMITH_INSTALL_SMOKE_SOURCE=path scripts/install_smoke_git.sh
```

Use default `BARSMITH_INSTALL_SMOKE_SOURCE=git` for committed release
candidates because it exercises:

```bash
cargo install --git file://... -p barsmith-example --locked
```

The install smoke preflights source mode and package name before cleaning the
install root. Accepted source modes are `git` and `path`; accepted packages are
`barsmith`, `barsmith-bench`, and `barsmith-example`.

## Focused Commands

```bash
cargo test -p barsmith-core --tests
cargo test -p barsmith-target-kit --tests
cargo test -p barsmith-example --test cli_smoke
cargo test -p barsmith --test registry_schema
```

The shell gates that invoke Cargo source the shared build-job helper. Set
`BARSMITH_CARGO_BUILD_JOBS=all` to use every compile job, `0` for Cargo's
default, or a positive integer for a fixed compile cap. Invalid values fail
before Cargo starts so test evidence is not mixed with malformed build
configuration.

Performance:

```bash
scripts/benchmark_smoke.sh
BARSMITH_PERF_SUITE=comb-depth5 scripts/performance_gate.sh
BARSMITH_PERF_SUITE=gpu-count-first scripts/performance_gate.sh
BARSMITH_EVAL_DEVICE=gpu BARSMITH_PERF_SUITE=comb-cli scripts/performance_gate.sh
```

## Advisory CI

GitHub Actions are advisory for now. They provide remote evidence but do not
replace local closeout on performance-sensitive changes.
