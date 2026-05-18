#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SUITE="${BARSMITH_PERF_SUITE:-smoke}"
EVAL_DEVICE="${BARSMITH_EVAL_DEVICE:-auto}"
BASELINE_SUITE="$SUITE"
case "$BASELINE_SUITE" in
  formula-eval)
    BASELINE_SUITE="strict-eval"
    ;;
  selection-workflow)
    BASELINE_SUITE="select-validate"
    ;;
esac
SAFE_SUITE="$(printf '%s' "$SUITE" | tr -c 'A-Za-z0-9._-' '_')"
SAFE_BASELINE_SUITE="$(printf '%s' "$BASELINE_SUITE" | tr -c 'A-Za-z0-9._-' '_')"
SAFE_EVAL_DEVICE="$(printf '%s' "$EVAL_DEVICE" | tr -c 'A-Za-z0-9._-' '_')"
case "$SUITE" in
  all|comb-cli|results-cli|select-validate|selection-workflow)
    SAFE_REPORT_ID="${SAFE_SUITE}-${SAFE_EVAL_DEVICE}"
    ;;
  *)
    SAFE_REPORT_ID="$SAFE_SUITE"
    ;;
esac
case "$BASELINE_SUITE" in
  all|comb-cli|results-cli|select-validate)
    SAFE_BASELINE_ID="${SAFE_BASELINE_SUITE}-${SAFE_EVAL_DEVICE}"
    ;;
  *)
    SAFE_BASELINE_ID="$SAFE_BASELINE_SUITE"
    ;;
esac
SAMPLES="${BARSMITH_PERF_SAMPLES:-21}"
WARMUPS="${BARSMITH_PERF_WARMUPS:-5}"
ATTEMPTS="${BARSMITH_PERF_ATTEMPTS:-2}"
if [[ "$SUITE" == "smoke" ]]; then
  DEFAULT_REPORT="target/barsmith-bench/performance-gate.json"
  DEFAULT_COMPARISON="target/barsmith-bench/performance-gate-comparison.json"
  DEFAULT_COMPARISON_MD="target/barsmith-bench/performance-gate-comparison.md"
else
  DEFAULT_REPORT="target/barsmith-bench/${SAFE_REPORT_ID}-performance-gate.json"
  DEFAULT_COMPARISON="target/barsmith-bench/${SAFE_REPORT_ID}-performance-gate-comparison.json"
  DEFAULT_COMPARISON_MD="target/barsmith-bench/${SAFE_REPORT_ID}-performance-gate-comparison.md"
fi
REPORT="${BARSMITH_PERF_REPORT:-$DEFAULT_REPORT}"
if [[ "$BASELINE_SUITE" == "smoke" ]]; then
  DEFAULT_BASELINE="target/barsmith-bench/baseline.json"
else
  DEFAULT_BASELINE="target/barsmith-bench/${SAFE_BASELINE_ID}-baseline.json"
fi
BASELINE="${BARSMITH_PERF_BASELINE:-}"
COMPARISON="${BARSMITH_PERF_COMPARISON:-$DEFAULT_COMPARISON}"
COMPARISON_MD="${BARSMITH_PERF_COMPARISON_MD:-$DEFAULT_COMPARISON_MD}"
MEDIAN_BUDGET="${BARSMITH_PERF_MEDIAN_BUDGET_PCT:-3.0}"
P95_BUDGET="${BARSMITH_PERF_P95_BUDGET_PCT:-5.0}"
TARGET_DIR="${CARGO_TARGET_DIR:-target}"
BENCH_BIN="${BARSMITH_BENCH_BIN:-$TARGET_DIR/release/barsmith-bench}"
CLI_BIN="${BARSMITH_CLI_BIN:-$TARGET_DIR/release/barsmith-example}"
CSV="${BARSMITH_BENCH_CSV:-tests/data/ohlcv_tiny.csv}"
OUT_DIR="${BARSMITH_PERF_OUT:-tmp/performance-gate/$SAFE_REPORT_ID}"
MAX_DEPTH="${BARSMITH_BENCH_MAX_DEPTH:-2}"
MIN_SAMPLES="${BARSMITH_BENCH_MIN_SAMPLES:-25}"
MAX_COMBOS="${BARSMITH_BENCH_MAX_COMBOS:-200}"
BATCH_SIZE="${BARSMITH_BENCH_BATCH_SIZE:-200}"
WORKERS="${BARSMITH_BENCH_WORKERS:-1}"

cd "$ROOT"
# shellcheck source=scripts/cargo_build_jobs.sh
source "$ROOT/scripts/cargo_build_jobs.sh"
# shellcheck source=scripts/path_safety.sh
source "$ROOT/scripts/path_safety.sh"
barsmith_configure_cargo_build_jobs

if [[ ! -f "$CSV" ]]; then
  echo "Benchmark CSV not found: $CSV" >&2
  exit 1
fi

case "$BASELINE" in
  "" )
    if [[ -f "$DEFAULT_BASELINE" ]]; then
      BASELINE="$DEFAULT_BASELINE"
    fi
    ;;
  none|off|false|0 )
    BASELINE=""
    ;;
esac

mkdir -p "$(dirname "$REPORT")"
if ! [[ "$ATTEMPTS" =~ ^[0-9]+$ ]] || ((ATTEMPTS < 1)); then
  echo "BARSMITH_PERF_ATTEMPTS must be a positive integer; got $ATTEMPTS" >&2
  exit 1
fi
if [[ -n "$BASELINE" ]]; then
  if [[ ! -f "$BASELINE" ]]; then
    echo "Performance baseline not found: $BASELINE" >&2
    exit 1
  fi
  baseline_dir="$(cd "$(dirname "$BASELINE")" && pwd -P)"
  report_dir="$(cd "$(dirname "$REPORT")" && pwd -P)"
  baseline_path="$baseline_dir/$(basename "$BASELINE")"
  report_path="$report_dir/$(basename "$REPORT")"
  if [[ "$baseline_path" == "$report_path" ]]; then
    echo "Performance report must not overwrite the active baseline: $REPORT" >&2
    echo "Set BARSMITH_PERF_BASELINE=off when intentionally refreshing the accepted local baseline." >&2
    exit 1
  fi
fi
barsmith_assert_repo_scratch_dir "$OUT_DIR" "performance work directory"

echo "== Barsmith performance gate =="
echo "suite=$SUITE samples=$SAMPLES warmups=$WARMUPS"
echo "eval_device=$EVAL_DEVICE"
echo "attempts=$ATTEMPTS"
echo "cargo_build_jobs=$BARSMITH_CARGO_JOBS_LABEL"
echo "report=$REPORT"
echo "work_dir=$OUT_DIR/work"
if [[ -n "$BASELINE" ]]; then
  echo "baseline=$BASELINE"
else
  echo "baseline=<none; run-only mode>"
fi

build_args=(--release -p barsmith-bench)
case "$SUITE" in
  target-generation)
    build_args+=(--features target-generation)
    ;;
esac
needs_cli=false
case "$SUITE" in
  all|comb-cli|results-cli|strict-eval|formula-eval|select-validate|selection-workflow)
    build_args+=(-p barsmith-example)
    needs_cli=true
    ;;
esac

if ((${#BARSMITH_CARGO_JOBS_ARGS[@]})); then
  cargo build "${BARSMITH_CARGO_JOBS_ARGS[@]}" "${build_args[@]}"
else
  cargo build "${build_args[@]}"
fi

attempt=1
while ((attempt <= ATTEMPTS)); do
  if ((ATTEMPTS > 1)); then
    echo "attempt=$attempt/$ATTEMPTS"
  fi
  barsmith_clean_repo_scratch_dir "$OUT_DIR" "performance work directory"

  bench_args=(
    run
    --suite "$SUITE"
    --samples "$SAMPLES"
    --warmups "$WARMUPS"
    --fixture-csv "$CSV"
    --work-dir "$OUT_DIR/work"
    --max-depth "$MAX_DEPTH"
    --min-samples "$MIN_SAMPLES"
    --batch-size "$BATCH_SIZE"
    --workers "$WORKERS"
    --eval-device "$EVAL_DEVICE"
    --max-combos "$MAX_COMBOS"
    --median-budget-pct "$MEDIAN_BUDGET"
    --p95-budget-pct "$P95_BUDGET"
    --out "$REPORT"
  )

  if [[ "$needs_cli" == true ]]; then
    bench_args+=(--barsmith-bin "$CLI_BIN")
  fi

  "$BENCH_BIN" "${bench_args[@]}"

  if [[ -z "$BASELINE" ]]; then
    echo "Performance gate run complete. Create $DEFAULT_BASELINE or set BARSMITH_PERF_BASELINE to enforce a same-machine comparison."
    break
  fi

  mkdir -p "$(dirname "$COMPARISON")" "$(dirname "$COMPARISON_MD")"
  if "$BENCH_BIN" compare \
    --baseline "$BASELINE" \
    --candidate "$REPORT" \
    --median-budget-pct "$MEDIAN_BUDGET" \
    --p95-budget-pct "$P95_BUDGET" \
    --fail-on-regression \
    --out "$COMPARISON" \
    --markdown-out "$COMPARISON_MD"; then
    echo "Performance comparison written: $COMPARISON"
    echo "Performance comparison markdown written: $COMPARISON_MD"
    break
  fi

  if ((attempt == ATTEMPTS)); then
    echo "Performance comparison failed after $ATTEMPTS attempt(s)." >&2
    exit 1
  fi

  echo "Performance comparison failed on attempt $attempt; retrying once to filter local benchmark noise." >&2
  attempt=$((attempt + 1))
done
