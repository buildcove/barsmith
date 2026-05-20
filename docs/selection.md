# Selection Workflow

This is the recommended path after a `comb` discovery run finishes.

Barsmith treats selection as a research-control problem, not a leaderboard
problem. The safe workflow chooses from the discovery/pre ranking, uses the
post window only as confirmation gates, and reserves lockbox for one frozen
formula.

## Commands

Inspect the protocol first:

```bash
barsmith-example select explain \
  --protocol research_protocol.json
```

Run strict validation from a discovery/pre-only comb run:

```bash
barsmith-example select validate \
  --source-output-dir runs/artifacts/comb/atr_tp_atr_stop/long/es_30m_official_v1/pre_2024_12_31_refactor \
  --prepared runs/artifacts/comb/atr_tp_atr_stop/long/es_30m_official_v1/full_prepared/barsmith_prepared.csv \
  --target atr_tp_atr_stop \
  --direction long \
  --cutoff 2024-12-31 \
  --research-protocol research_protocol.json \
  --dataset-id es_30m_official_v1 \
  --run-id validation_2024_12_31 \
  --asset MES \
  --position-sizing contracts
```

The validation command does three things in one strict workflow:

- exports ranked formulas from the discovery comb store,
- writes `candidate_formulas.txt` and `formula_export_manifest.json`,
- runs strict `eval-formulas` with selection, overfit, stress, and standard output artifacts.

The source comb run must include `date_end` metadata, usually by running
discovery with `--date-end`. `select validate` rejects missing metadata or any
source run that ends after the protocol discovery window before it writes
candidate artifacts.

Use `--dry-run` before a long run:

```bash
barsmith-example select validate \
  --source-output-dir runs/artifacts/comb/atr_tp_atr_stop/long/es_30m_official_v1/pre_2024_12_31_refactor \
  --prepared runs/artifacts/comb/atr_tp_atr_stop/long/es_30m_official_v1/full_prepared/barsmith_prepared.csv \
  --target atr_tp_atr_stop \
  --direction long \
  --cutoff 2024-12-31 \
  --research-protocol research_protocol.json \
  --dataset-id es_30m_official_v1 \
  --run-id validation_2024_12_31 \
  --dry-run
```

Run lockbox once with the frozen selected formula:

```bash
barsmith-example select lockbox \
  --prepared runs/artifacts/comb/atr_tp_atr_stop/long/es_30m_official_v1/full_prepared/barsmith_prepared.csv \
  --formulas runs/artifacts/forward-test/atr_tp_atr_stop/es_30m_official_v1/2024-12-31/validation_2024_12_31/selected_formulas.txt \
  --target atr_tp_atr_stop \
  --cutoff 2025-06-30 \
  --research-protocol research_protocol.json \
  --formula-export-manifest runs/artifacts/forward-test/atr_tp_atr_stop/es_30m_official_v1/2024-12-31/validation_2024_12_31/formula_export_manifest.json \
  --dataset-id es_30m_official_v1 \
  --run-id lockbox_2025_06_30 \
  --asset MES \
  --position-sizing contracts
```

Lockbox requires exactly one formula. A repeated lockbox formula/protocol is
rejected unless `--ack-rerun-lockbox` is passed, and acknowledged reruns are
recorded as contaminated evidence.

## Presets

`select validate` defaults to `--preset institutional`.

Institutional defaults are intentionally conservative:

- `holdout-confirm` selection only,
- candidate cap from protocol or 1000,
- pre trade floor 4000,
- post trade floor 50 and warning below 100,
- positive pre/post Total R and expectancy,
- max selected drawdown 25R,
- minimum post/pre R-per-1k-bars retention 0.50,
- minimum post/pre expectancy retention 0.50,
- raw post/pre Total R retention disabled by default,
- concentration, depth, and density guards enabled,
- overfit and stress diagnostics enabled.

Barsmith does not use raw post/pre Total R as a default pass/fail gate. Pre and
post windows are usually different sizes, so raw Total R can reject a stable
formula only because the post window is shorter. The default retention gates
compare normalized edge quality:

- `post_r_per_1k_bars / pre_r_per_1k_bars`
- `post_expectancy / pre_expectancy`

Raw Total R retention is still reported for diagnostics and can be enabled
explicitly with `--min-raw-total-r-retention`, but that should be rare and
called out in review notes.

The normalized gates are intentionally on by default. Disable them only for a
diagnostic replay or a protocol-documented calibration run:

- `--no-r-per-1k-bars-retention`
- `--no-expectancy-retention`

Use `--preset exploratory` when you need a less restrictive development pass.
Use `--preset custom` only when the protocol or review notes explain why the
gate values changed before validation.

## Artifacts

Validation writes the usual forward-test folder plus selection-specific files:

- `candidate_formulas.txt`
- `formula_export_manifest.json`
- `selection_report.json`
- `selection_policy.json`
  - Includes the selection schema, gate version, mode, preset, effective policy,
    and policy SHA-256. The hash covers the effective selection contract, not
    only the numeric threshold values, so changing the mode or gate version
    changes the audit fingerprint.
- `selection_manifest.json`
- `selection_summary.json`
- `selection_decisions.csv`
- `selected_formulas.txt`
- `protocol_validation.json`
- `overfit_report.json`
- `stress_report.json`
- `reports/selection.md`
- `reports/overfit.md`
- `reports/stress.md`
- `reports/summary.md`

Standard run manifests and registry records include `workflow_status`:

- `validation-selected-for-lockbox`
- `validation-rejected`
- `lockbox-pass`
- `lockbox-fail`
- `lockbox-contaminated-rerun`

Formula manifests also record source search accounting when available:

- `source_processed_combinations`
- `source_stored_combinations`

Overfit reports record `effective_trials_source`, so DSR reviewers can tell
whether effective trials came from processed source combinations, stored source
rows, an explicit CLI value, or a weaker exported-formula fallback.

## Review Order

Review these files in order:

1. `reports/summary.md`
2. `reports/selection.md`
3. `reports/overfit.md`
4. `reports/stress.md`
5. `selection_decisions.csv`
6. `selected_formulas.txt`

Do not choose the diagnostic top-post formula in holdout mode. It exists to
show what post-window optimization would have picked; it is not the selected
strategy unless you deliberately run a diagnostic workflow and reserve a later
lockbox.

## Re-selecting Existing Comb Runs

If only the selection policy changes, do not re-run `comb`. Re-run
`select validate` against the existing discovery output directory with a new
validation `--run-id`. The old selection artifacts remain historical
`v1`/raw-gate evidence, while the new run writes `v2`/`normalized_v1`
selection artifacts.

Use a new run id when changing gates so the previous validation evidence remains
auditable.
