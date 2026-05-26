# CLI

Use a wrapper binary for real target work. The public repository ships
`barsmith-example` as the sample wrapper; private and downstream users own their
own wrapper binaries and target registries.

```bash
barsmith-example --help
barsmith-example comb --help
barsmith-example eval-formulas --help
barsmith-example results --help
barsmith-example select --help
```

## `comb`

Search feature combinations and write a standard run folder.

```bash
barsmith-example comb \
  --source csv_ohlcv \
  --source-config path=tests/data/ohlcv_tiny.csv \
  --target atr_tp_atr_stop \
  --target-config direction=long \
  --dataset-id tiny_sample \
  --run-id example \
  --max-depth 3 \
  --min-samples 100 \
  --batch-size 200000 \
  --workers 4 \
  --report formula
```

Important flags:

- `--source`: source adapter selected by the wrapper binary. Public examples use `csv_ohlcv`.
- `--source-config`: source-owned key/value settings such as `path=...`.
- `--target`: target id supplied by the wrapper registry.
- `--target-config`: target-owned key/value settings such as `direction=long`.
- `--dataset-id`: stable dataset label used in output paths.
- `--run-id`: stable run label. Reuse it only when intentionally resuming.
- `--max-depth`: maximum formula depth.
- `--min-samples`: minimum eligible trades for stored combinations.
- `--feature-pairs`: allow feature-to-feature comparisons from the target-owned catalog.
- subset pruning is enabled by default; use `--no-subset-pruning` only for
  diagnostics when validating pruning behavior.
- `--eval-device`: `auto`, `gpu`, or `cpu` for exact count-first pruning. `auto` uses the GPU backend when available and falls back to the CPU reference path.
- `--position-sizing contracts`: use asset and stop-distance settings for contract sizing.
- `--stop-distance-column`: explicit risk column. The example target defaults to `atr_tp_atr_stop_risk`.
- `--ack-source-change`: acknowledge that an existing prepared run dataset can
  be overwritten after the input/source feature surface intentionally changed.

`comb` always writes `barsmith.log` into the run folder. GPU-assisted runs log
the selected adapter plus per-batch count-first timing so later audits can see
whether a run used the accelerator or the CPU reference path. Core-mode search
logs also include drawdown-stopped candidate counts when `--max-drawdown`
short-circuits formulas that can no longer be stored.

## `results`

Query a completed or partial `comb` run.

```bash
barsmith-example results \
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
barsmith-example eval-formulas \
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

By default, `eval-formulas` rejects formulas that reference features the target
declares as banned for production evaluation. This protects historical audit
columns or removed non-causal features from being accidentally promoted into a
new selection run. Use `--allow-banned-formula-features` only when replaying old
formulas for audit, and keep those results separate from production-valid
selection evidence.

## `select validate`

Validate candidates from a discovery run without manually copying formulas.

```bash
barsmith-example select validate \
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

Selection defaults use normalized retention gates:

- `--min-r-per-1k-bars-retention 0.50`
- `--min-expectancy-retention 0.50`

Use `--no-r-per-1k-bars-retention` or `--no-expectancy-retention` only for a
diagnostic replay or a protocol-documented calibration run. The resulting
selection policy records the disabled gate explicitly.

Raw post/pre Total R retention is disabled by default because it is not
comparable across unequal pre/post windows. Use
`--min-raw-total-r-retention` only when a protocol explicitly calls for that
diagnostic gate.

## Removed Legacy Flags

The public CLI intentionally rejects removed aliases and unsupported modes such
as OR logic, branch-era resume aliases, and run-producing `--output-dir`. Use
standard `--runs-root`, `--registry-dir`, `--dataset-id`, and `--run-id`
instead.
