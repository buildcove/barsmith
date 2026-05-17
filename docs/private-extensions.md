# Private Extensions

Private research should live outside the public Barsmith repository.

Recommended layout:

```text
private-companion/
  crates/
    private-cli/
    private-indicators/
    private-targets/
      src/
        features/
        <target-id>/
          features.rs
          feature_ranges.json
          mod.rs
        lib.rs
    private-data/
  artifacts/
    benchmarks/
    runs/
```

During fast local development, use adjacent path overrides so private code sees
local public changes. For reproducible installs, pin public Barsmith by GitHub
tag.

Private code should use the same public extension API as any external user.
Do not depend on public example modules; examples are teaching material, not a
production API.

Keep private formulas, private feature names, datasets, generated run logs,
DuckDB/Parquet outputs, and benchmark payloads out of the public repository.
