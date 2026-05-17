# Data pipeline

`barsmith_data` is the Rust-native maintenance tool for canonical OHLCV files.
It is intentionally separate from `barsmith_cli` so vendor parsing,
backadjustment, and stitching dependencies stay outside the combination-search
hot path.

Use it when you need to:

- inspect an OHLCV CSV before research,
- infer TradingView additive backadjustment segments from raw/backadjusted exports,
- validate TradingView raw continuous data against Databento raw contracts,
- generate a TradingView-style backadjusted Databento candidate CSV,
- validate Databento-generated output against TradingView overlap without
  changing the output source,
- generate a hybrid Databento-prefix/TradingView-tail canonical CSV,
- validate and write a stitched canonical CSV without overwriting the source file in place.

Full market data, Databento DBN files, TradingView exports, generated canonical
CSVs, and mismatch reports are private local artifacts. Do not commit them.

## Output layout

Every command writes audit artifacts under the standard data run folder:

```text
runs/artifacts/data/<dataset-id>/<run-id>/
  command.txt
  command.json
  manifest.json
  checksums.sha256
  validation_report.json
  reports/
    summary.md
```

Command-specific outputs include files such as `tv_rolls.json`,
`contract_map.json`, `raw_parity_report.json`, `backadjust_report.json`,
`tv_parity_summary.json`, `hybrid_tail_validation.json`,
`row_source_ranges.json`, `stitch_validation_report.json`, and
`stitch_plan.json`.

A lightweight registry record is written under:

```text
runs/registry/data/<dataset-id>/<run-id>.json
```

Registry records contain run metadata and hashes, not raw market rows.

Set local path variables before adapting the examples below:

```bash
export TV_RAW=/path/to/tradingview/raw.csv
export TV_BACKADJUSTED=/path/to/tradingview/backadjusted.csv
export DATABENTO_CSV_DIR=/path/to/databento/per-contract-csv
export DATABENTO_DBN=/path/to/databento/ohlcv-1m.dbn.zst
export DATA_OUT=/path/to/local/output
```

Keep `DATA_OUT` outside Git, or use a Git-ignored directory, unless the file is
a deliberately sanitized fixture.

`--dataset-id` and `--run-id` must already be path-safe lowercase identifiers
using letters, numbers, `_`, `-`, or `.`. The tool refuses unsafe values instead
of silently sanitizing them, which keeps artifact paths auditable. Reusing an
existing data run folder also fails by default; pass `--force-run` only when you
intentionally want to replace that run, and the replacement command record will
store the previous artifact hash.

## Inspect a CSV

```bash
cargo run --release -p barsmith_data -- inspect \
  --input "$TV_RAW" \
  --dataset-id es_30m_tv \
  --run-id inspect_tv_raw
```

This reports row counts, timestamp range, duplicate timestamps, and monotonicity
findings.

## Infer TradingView roll segments

TradingView raw and backadjusted exports should have identical timestamps and
volumes. The price difference between the two files should be one additive OHLC
delta per row, and that delta should be piecewise constant across roll
segments.

```bash
cargo run --release -p barsmith_data -- tv-rolls \
  --raw "$TV_RAW" \
  --backadjusted "$TV_BACKADJUSTED" \
  --dataset-id es_30m_tv \
  --run-id infer_tv_rolls
```

Important outputs:

- `tv_rolls.json`: machine-readable roll schedule.
- `tv_rolls.csv`: human-readable roll schedule.
- `validation_report.json`: pass/fail status and findings.

Volume must match by default. If TradingView exports contain isolated volume
differences but the OHLC deltas are still valid, use
`--allow-volume-mismatches <N>` for a diagnostic roll schedule. That produces a
warning report and should be reviewed before production promotion.

## Validate TradingView raw vs Databento raw

Use this before trusting a TradingView roll schedule for Databento-generated
canonical data. The command resamples Databento per-contract CSVs to 30-minute
bars, chooses the best matching contract for each TradingView segment, and
compares overlap rows exactly by tick.

Direct `.dbn` and `.dbn.zst` OHLCV files are supported when the crate is built
with `--features databento-dbn`; the default path remains per-contract CSV so
normal Barsmith builds avoid DBN/zstd dependencies.

```bash
cargo run --release -p barsmith_data -- validate-raw \
  --tv-raw "$TV_RAW" \
  --databento "$DATABENTO_CSV_DIR" \
  --tv-rolls runs/artifacts/data/es_30m_tv/infer_tv_rolls/tv_rolls.json \
  --dataset-id es_30m_tv \
  --run-id validate_tv_raw_vs_databento
```

DBN example:

```bash
cargo run --release -p barsmith_data --features databento-dbn -- validate-raw \
  --tv-raw "$TV_RAW" \
  --databento "$DATABENTO_DBN" \
  --tv-rolls runs/artifacts/data/es_30m_tv/infer_tv_rolls/tv_rolls.json \
  --dataset-id es_30m_tv \
  --run-id validate_tv_raw_vs_databento_dbn
```

Default production behavior is strict:

- price mismatches fail,
- volume mismatches fail,
- missing overlap fails when there are no comparable rows,
- partial Databento coverage is reported as a warning unless `--require-full-tv-coverage` is set.

For diagnostics only, use explicit mismatch budgets:

```bash
cargo run --release -p barsmith_data -- validate-raw \
  --tv-raw "$TV_RAW" \
  --databento "$DATABENTO_CSV_DIR" \
  --tv-rolls runs/artifacts/data/es_30m_tv/infer_tv_rolls/tv_rolls.json \
  --allow-price-mismatches 10 \
  --allow-volume-mismatches 500 \
  --dataset-id es_30m_tv \
  --run-id validate_tv_raw_vs_databento_diagnostic
```

Treat diagnostic reports as investigation artifacts, not automatic production
approval.

## Backadjust Databento to the TV basis

Prefer a `contract_map.json` produced by `validate-raw`. Without one,
`backadjust-databento` can infer contracts by segment coverage, but that is a
weaker diagnostic path and the manifest records it.

```bash
cargo run --release -p barsmith_data -- backadjust-databento \
  --databento "$DATABENTO_CSV_DIR" \
  --tv-rolls runs/artifacts/data/es_30m_tv/infer_tv_rolls/tv_rolls.json \
  --contract-map runs/artifacts/data/es_30m_tv/validate_tv_raw_vs_databento/contract_map.json \
  --output "$DATA_OUT/es_30m_tv_backadjusted_candidate.csv" \
  --dataset-id es_30m_official_v2_tv_backadjusted \
  --run-id backadjust_databento_tv_basis
```

To validate the Databento-generated output against TradingView overlap, pass
the TradingView backadjusted export as a parity oracle:

```bash
cargo run --release -p barsmith_data -- backadjust-databento \
  --databento "$DATABENTO_CSV_DIR" \
  --tv-rolls runs/artifacts/data/es_30m_tv/infer_tv_rolls/tv_rolls.json \
  --contract-map runs/artifacts/data/es_30m_tv/validate_tv_raw_vs_databento/contract_map.json \
  --tv-backadjusted-parity "$TV_BACKADJUSTED" \
  --output "$DATA_OUT/es_30m_databento_tv_basis_candidate.csv" \
  --dataset-id es_30m_databento_tv_basis \
  --run-id backadjust_databento_tv_basis_parity
```

`--tv-backadjusted-parity` writes Databento rows. TradingView is used only to
report overlap parity in `tv_parity_summary.json` and `tv_parity_report.json`.
The command does not require the full output file to have the same content hash
as TradingView.

## Interpret overlap mismatches

Parity compares canonical OHLCV values after timestamp parsing and tick
normalization. A byte-for-byte match can still fail for two different reasons:

- text-shape differences, such as `time` versus `timestamp`, `T...Z` versus
  `...+00:00`, or extra TradingView indicator columns;
- real OHLCV differences between the Databento-selected contract bars and the
  TradingView continuous bars.

Barsmith reports the second case as `price_mismatch_rows` or
`volume_only_mismatch_rows`. Price mismatches usually mean the raw vendor bars
already differ before the additive roll delta is applied; a bad roll delta
would normally shift a whole segment, not a few isolated rows. Volume
mismatches are direct source-data differences because backadjustment never
changes volume.

Use `tv_parity_mismatch_details.csv` or `hybrid_tail_mismatch_details.csv` to
review the exact rows. These local artifacts include the candidate and
reference OHLCV values for every overlap mismatch. Keep them out of Git unless
the data has been sanitized.

## Generate the default hybrid dataset

Use the hybrid path when Databento has a validated prefix and TradingView has a
newer tail beyond Databento coverage:

```bash
cargo run --release -p barsmith_data -- backadjust-databento \
  --databento "$DATABENTO_CSV_DIR" \
  --tv-rolls runs/artifacts/data/es_30m_tv/infer_tv_rolls/tv_rolls.json \
  --contract-map runs/artifacts/data/es_30m_tv/validate_tv_raw_vs_databento/contract_map.json \
  --tv-backadjusted-tail "$TV_BACKADJUSTED" \
  --output "$DATA_OUT/es_30m_hybrid_databento_tv_tail.csv" \
  --dataset-id es_30m_official_v_next_hybrid_databento_tv_tail \
  --run-id backadjust_hybrid_tail
```

The hybrid output is canonical OHLCV. Databento owns rows through the validated
boundary, and TradingView owns only rows strictly after that boundary. Prefix
price and volume mismatches fail by default. If a reviewed local validation
accepts known vendor differences, pass explicit budgets such as
`--allow-prefix-price-mismatches` and `--allow-prefix-volume-mismatches`; those
budgets and actual mismatch counts are recorded in the artifacts. The run
manifest records the Databento candidate, Databento prefix, TradingView tail,
and final output row counts for quick registry review.

The lower-level form is useful when you already have a Databento candidate:

```bash
cargo run --release -p barsmith_data -- hybrid-tv-tail validate \
  --databento-candidate "$DATA_OUT/es_30m_databento_tv_basis_candidate.csv" \
  --tv-backadjusted "$TV_BACKADJUSTED" \
  --dataset-id es_30m_official_v_next_hybrid_databento_tv_tail \
  --run-id validate_hybrid_tail

cargo run --release -p barsmith_data -- hybrid-tv-tail write \
  --validation-report runs/artifacts/data/es_30m_official_v_next_hybrid_databento_tv_tail/validate_hybrid_tail/hybrid_tail_validation.json \
  --output "$DATA_OUT/es_30m_hybrid_databento_tv_tail.csv" \
  --dataset-id es_30m_official_v_next_hybrid_databento_tv_tail \
  --run-id write_hybrid_tail
```

Use a separate extension command when you have an existing trusted output and a
newer TradingView backadjusted export:

```bash
cargo run --release -p barsmith_data -- tv-extend validate \
  --base "$DATA_OUT/es_30m_existing_trusted.csv" \
  --incoming-tv-backadjusted "$TV_BACKADJUSTED" \
  --dataset-id es_30m_official_v2_tv_extended \
  --run-id validate_tv_extension

cargo run --release -p barsmith_data -- tv-extend write \
  --validation-report runs/artifacts/data/es_30m_official_v2_tv_extended/validate_tv_extension/tv_extension_validation.json \
  --output "$DATA_OUT/es_30m_tv_extended.csv" \
  --dataset-id es_30m_official_v2_tv_extended \
  --run-id write_tv_extension
```

`tv-extend validate` requires exact OHLCV overlap between the existing output
and the newer TradingView export, including the base file's final row. `tv-extend
write` then copies the existing output bytes as the exact prefix and appends
only post-base rows copied from the incoming TradingView CSV. Databento remains
the validation/simulation path; it is not the default production append source.

The command writes a new CSV. It refuses to overwrite an existing output unless
`--force` is passed. `--force-run` is separate and only controls replacement of
the audit artifact folder for the same `dataset-id` and `run-id`.

## Validate and write a stitched dataset

Validate first:

```bash
cargo run --release -p barsmith_data -- stitch validate \
  --base "$DATA_OUT/es_30m.csv" \
  --incoming "$DATA_OUT/es_30m_tv_backadjusted_candidate.csv" \
  --dataset-id es_30m_official_v2_tv_backadjusted \
  --run-id validate_stitch
```

Then write only from a passing validation report:

```bash
cargo run --release -p barsmith_data -- stitch write \
  --validation-report runs/artifacts/data/es_30m_official_v2_tv_backadjusted/validate_stitch/stitch_validation_report.json \
  --output "$DATA_OUT/es_30m_official_v2_tv_backadjusted.csv" \
  --dataset-id es_30m_official_v2_tv_backadjusted \
  --run-id write_stitch
```

`stitch write` refuses to run if the validation status is not `pass` or if the
base/incoming source hashes changed after validation. A passing validation
requires exact overlap and, when the incoming file extends the base, the
incoming file must include the base file's final row so the append boundary is
explicitly proven. The write command also refuses to overwrite an existing
output unless `--force` is passed.

## Dataset-id policy

Changing roll schedule, source vendor, source range, or adjustment basis changes
the dataset. Use a new `--dataset-id` for the generated canonical file and for
the Barsmith research run that consumes it.

Do not reuse an old discovery `dataset-id` for a different CSV basis.
