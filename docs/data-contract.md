# Data Contract

Barsmith wrapper workflows accept CSV input. Vendor-specific acquisition,
stitching, adjustment, and validation are intentionally outside the public
framework repository.

## Raw OHLCV Input

The built-in `comb` preparation path expects these columns:

- `timestamp`
- `open`
- `high`
- `low`
- `close`

Volume is optional for the example target. Timestamps must be non-null,
strictly increasing, and stable across reruns. RFC3339 timestamps are preferred;
Barsmith also accepts `YYYY-MM-DD`, `YYYY-MM-DD HH:MM[:SS[.fraction]]`, and
`YYYY-MM-DDTHH:MM[:SS[.fraction]]` when it only needs calendar-date filtering.
Keep source files outside Git when they contain real market data.

CSV parsing is strict. Malformed numeric OHLC values should fail preparation or
evaluation instead of being silently converted to nulls. Fix the source file or
data pipeline before starting a long search.

## Prepared Dataset

`barsmith_prepared.csv` is the evaluator input. It includes engineered feature
columns plus target columns:

- `<target>`
- `rr_<target>`
- `<target>_eligible`
- `<target>_exit_i`
- `<target>_risk` when contract sizing needs realized stop distance

For the example target:

- `atr_tp_atr_stop`
- `rr_atr_tp_atr_stop`
- `atr_tp_atr_stop_eligible`
- `atr_tp_atr_stop_exit_i`
- `atr_tp_atr_stop_risk`

No-stacking evaluation requires a valid integer exit-index column. Contract
sizing should use `atr_tp_atr_stop_risk` because it matches the tick-rounded
stop used by the target generator.

## Date Filters

`comb` applies `--date-start` and `--date-end` after preparation so feature
warmups and target lookahead remain consistent. Use discovery-only cutoffs for
formula search, then evaluate selected formulas on later windows with
`eval-formulas` or `select validate`.
