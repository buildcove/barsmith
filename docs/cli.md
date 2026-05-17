# CLI

The public binary is `barsmith`.

```bash
barsmith --help
barsmith comb --help
barsmith eval-formulas --help
barsmith results --help
barsmith select --help
```

## `comb`

Search feature combinations and write a standard run folder.

```bash
barsmith comb \
  --csv tests/data/ohlcv_tiny.csv \
  --direction long \
  --target atr_tp_atr_stop \
  --dataset-id tiny_sample \
  --run-id example \
  --max-depth 3 \
  --min-samples 100 \
  --batch-size 200000 \
  --workers 4 \
  --report formula
```

Important flags:

- `--csv`: raw OHLCV CSV.
- `--direction`: `long` or `short`.
- `--target`: public target id. The public binary supports `atr_tp_atr_stop`.
- `--dataset-id`: stable dataset label used in output paths.
- `--run-id`: stable run label. Reuse it only when intentionally resuming.
- `--max-depth`: maximum formula depth.
- `--min-samples`: minimum eligible trades for stored combinations.
- `--feature-pairs`: allow feature-to-feature comparisons from the target-owned catalog.
- `--subset-pruning`: skip higher-depth combinations that contain known dead prefixes.
- `--position-sizing contracts`: use asset and stop-distance settings for contract sizing.
- `--stop-distance-column`: explicit risk column. For the public target this defaults to `atr_tp_atr_stop_risk`.

`comb` always writes `barsmith.log` into the run folder.

## `results`

Query a completed or partial `comb` run.

```bash
barsmith results \
  --output-dir runs/artifacts/comb/atr_tp_atr_stop/long/tiny_sample/example \
  --direction long \
  --target atr_tp_atr_stop \
  --limit 50
```

Use `--export-formulas formulas.txt` when feeding stored formulas into
`eval-formulas` or `select validate`.

## `eval-formulas`

Evaluate ranked formulas on a prepared dataset.

```bash
barsmith eval-formulas \
  --prepared runs/artifacts/comb/atr_tp_atr_stop/long/tiny_sample/example/barsmith_prepared.csv \
  --formulas formulas.txt \
  --target atr_tp_atr_stop \
  --cutoff 2024-12-31 \
  --stacking-mode no-stacking \
  --position-sizing fractional \
  --dataset-id tiny_sample \
  --run-id validation
```

Add `--plot --plot-mode combined` to write PNG equity plots.

## `select validate`

Validate candidates from a discovery run without manually copying formulas.

```bash
barsmith select validate \
  --source-output-dir runs/artifacts/comb/atr_tp_atr_stop/long/tiny_sample/example \
  --prepared runs/artifacts/comb/atr_tp_atr_stop/long/tiny_sample/example/barsmith_prepared.csv \
  --target atr_tp_atr_stop \
  --direction long \
  --cutoff 2024-12-31 \
  --research-protocol runs/artifacts/comb/atr_tp_atr_stop/long/tiny_sample/example/research_protocol.json \
  --dataset-id tiny_sample \
  --run-id validation
```

Use this path when choosing across combinations; it records formula provenance,
pre-window gates, post-window confirmation, overfit diagnostics, and stress
diagnostics in the standard output folder.

## Removed Legacy Flags

The public CLI intentionally rejects removed aliases and unsupported modes such
as OR logic, branch-era resume aliases, and run-producing `--output-dir`. Use
standard `--runs-root`, `--registry-dir`, `--dataset-id`, and `--run-id`
instead.
