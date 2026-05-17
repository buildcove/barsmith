## Summary

- What changed:
- Why it changed:

## Boundary Check

- [ ] Framework crates remain target-agnostic and indicator-agnostic.
- [ ] Trading indicators or research features live only under `example/**`, `templates/**`, or an external wrapper.
- [ ] No private target names, formulas, data paths, run artifacts, or benchmark payloads were added to the public repo.

## Validation

- [ ] `cargo fmt --all --check`
- [ ] `cargo check --workspace --all-targets`
- [ ] `cargo test --workspace --all-targets`
- [ ] `scripts/check_public_release_hygiene.sh`
- [ ] `scripts/check_consumer_template.sh`
- [ ] `scripts/performance_gate.sh`

## Performance

- Expected performance impact:
- Benchmark or gate evidence:

## Docs And Migration

- [ ] README/docs updated, or not needed.
- [ ] Changelog/migration note updated for breaking behavior, or not needed.
