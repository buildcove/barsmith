# Outputs

## `comb`

```text
barsmith_prepared.csv
barsmith.log
command.txt
command.json
run_manifest.json
checksums.sha256
reports/summary.md
results_parquet/
cumulative.duckdb
research_protocol.json
```

`results_parquet/` stores incremental result batches. `cumulative.duckdb`
provides a queryable catalog over those batches.

## `eval-formulas`

```text
formula_results.csv
formula_results.json
selection_report.json
selection_policy.json
selection_manifest.json
selection_summary.json
selection_decisions.csv
frs_summary.csv
frs_windows.csv
overfit_report.json
stress_report.json
equity_curves.csv
plots/
```

The exact files depend on enabled flags, but command metadata, manifest,
checksums, summary, and log files are always written.

Selection artifacts are versioned. `selection_report.json` contains the full
decision surface, `selection_policy.json` records the effective gates and policy
hash, `selection_manifest.json` binds the run identity and source artifacts, and
`selection_summary.json` gives a script-friendly selected/no-selection status
with rejection counts. The policy hash covers the effective selection contract:
schema version, gate version, mode, preset, and resolved policy values.

Disabled optional gates are stored as `null` in the policy JSON, not inferred
from missing columns or terminal output. This makes diagnostic replays auditable
when a normalized retention gate is intentionally turned off.

## Querying

Use `barsmith results` instead of opening DuckDB manually:

```bash
barsmith-example results \
  --output-dir runs/artifacts/comb/atr_tp_atr_stop/long/tiny_sample/example \
  --direction long \
  --target atr_tp_atr_stop \
  --rank-by total-r \
  --limit 20
```

Use `--export-formulas` to create a formula file for forward evaluation.
The paired `formula_export_manifest.json` records the source run identity,
catalog hash, and target banned-feature policy so stale formula exports can be
rejected before validation or lockbox selection.
