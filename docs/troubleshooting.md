# Troubleshooting

## `--stacking-mode no-stacking` Fails

No-stacking needs an integer `<target>_exit_i` column. For the example target the
column is `atr_tp_atr_stop_exit_i`.

## Resume Is Rejected

Use a new `--run-id` when the CSV, target behavior, feature policy, sizing, or
filter settings changed. Use `--force` only when you intentionally replace an
old run folder.

## Contract Sizing Looks Different From Raw ATR

For the example target, contract sizing uses `atr_tp_atr_stop_risk`, which is
tick-rounded realized stop distance. That is expected and is more precise than
raw ATR for contract sizing.

## CI Fails But Local Passes

CI is advisory. Re-run the local gate from `docs/testing.md`, record the
evidence, and investigate real regressions before release.
