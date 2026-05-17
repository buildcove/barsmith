# Quickstart

## Install From GitHub

```bash
RUSTFLAGS="-C target-cpu=native" cargo install \
  --git https://github.com/latentedge/barsmith \
  --tag v0.1.0-alpha.1 \
  -p barsmith-example \
  --locked \
  --force
```

For a local checkout:

```bash
RUSTFLAGS="-C target-cpu=native" cargo install \
  --path example/crates/barsmith-example \
  --locked \
  --force
```

## Dry Run

```bash
barsmith-example comb \
  --csv tests/data/ohlcv_tiny.csv \
  --direction long \
  --target atr_tp_atr_stop \
  --dataset-id tiny_sample \
  --run-id quickstart_dry \
  --max-depth 3 \
  --min-samples 100 \
  --workers 1 \
  --max-combos 1000 \
  --dry-run
```

## Small Search

```bash
barsmith-example comb \
  --csv tests/data/ohlcv_tiny.csv \
  --direction long \
  --target atr_tp_atr_stop \
  --dataset-id tiny_sample \
  --run-id quickstart_real \
  --max-depth 3 \
  --min-samples 100 \
  --workers 1 \
  --max-combos 10000 \
  --report formula \
  --force
```

## Query Results

```bash
barsmith-example results \
  --output-dir runs/artifacts/comb/atr_tp_atr_stop/long/tiny_sample/quickstart_real \
  --direction long \
  --target atr_tp_atr_stop \
  --limit 20
```

## Evaluate Formulas

```bash
barsmith-example eval-formulas \
  --prepared runs/artifacts/comb/atr_tp_atr_stop/long/tiny_sample/quickstart_real/barsmith_prepared.csv \
  --formulas formulas.txt \
  --target atr_tp_atr_stop \
  --cutoff 2024-12-31 \
  --stacking-mode no-stacking \
  --position-sizing fractional \
  --dataset-id tiny_sample \
  --run-id forward_test
```

Use `docs/selection.md` before promoting any formula from discovery results.
