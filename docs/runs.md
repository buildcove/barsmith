# Runs

Barsmith standardizes output paths so long experiments are auditable and easy
to resume.

```text
runs/artifacts/comb/<target>/<direction>/<dataset-id>/<run-id>/
runs/registry/comb/<target>/<direction>/<dataset-id>/<run-id>.json
runs/artifacts/forward-test/<target>/<dataset-id>/<cutoff>/<run-id>/
runs/registry/forward-test/<target>/<dataset-id>/<cutoff>/<run-id>.json
```

Every run folder includes `barsmith.log`, `command.txt`, `command.json`,
`run_manifest.json`, `checksums.sha256`, and `reports/summary.md`.

## Resume

Resume is allowed when the manifest matches the CSV fingerprint and
resume-sensitive settings. Increasing `--max-depth` is safe because enumeration
is deterministic and extends the processed prefix. Changing target behavior,
feature ranges, CSV content, sizing semantics, or filters requires a new
`--run-id` or `--force`.

When reusing a folder, pass `--ack-new-df` if the prepared CSV needs to be
rewritten.

## Audit Records

Full artifacts are ignored by Git. Public source may keep only synthetic
registry examples under `runs/registry/examples/`. Real registry records,
prepared CSVs, logs, Parquet, DuckDB, plots, and formulas belong in private
storage.

Run hygiene:

```bash
scripts/check_public_release_hygiene.sh
```
