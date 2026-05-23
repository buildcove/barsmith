#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CSV="${BARSMITH_BENCH_CSV:-tests/data/ohlcv_tiny.csv}"
SUITE="${BARSMITH_BENCH_SUITE:-comb-cli}"
EVAL_DEVICE="${BARSMITH_EVAL_DEVICE:-auto}"
SAFE_SUITE="$(printf '%s' "$SUITE" | tr -c 'A-Za-z0-9._-' '_')"
SAFE_EVAL_DEVICE="$(printf '%s' "$EVAL_DEVICE" | tr -c 'A-Za-z0-9._-' '_')"
case "$SUITE" in
  all|comb-cli|results-cli|select-validate|selection-workflow)
    SAFE_REPORT_ID="${SAFE_SUITE}-${SAFE_EVAL_DEVICE}"
    ;;
  *)
    SAFE_REPORT_ID="$SAFE_SUITE"
    ;;
esac
if [[ "$SUITE" == "comb-cli" ]]; then
  DEFAULT_OUT_DIR="tmp/benchmark-smoke/$SAFE_EVAL_DEVICE"
  DEFAULT_REPORT="target/barsmith-bench/benchmark-smoke-${SAFE_EVAL_DEVICE}.json"
else
  DEFAULT_OUT_DIR="tmp/benchmark-smoke/$SAFE_REPORT_ID"
  DEFAULT_REPORT="target/barsmith-bench/benchmark-smoke-$SAFE_REPORT_ID.json"
fi
OUT_DIR="${BARSMITH_BENCH_OUT:-$DEFAULT_OUT_DIR}"
MAX_DEPTH="${BARSMITH_BENCH_MAX_DEPTH:-2}"
MIN_SAMPLES="${BARSMITH_BENCH_MIN_SAMPLES:-25}"
MAX_COMBOS="${BARSMITH_BENCH_MAX_COMBOS:-200}"
BATCH_SIZE="${BARSMITH_BENCH_BATCH_SIZE:-200}"
WORKERS="${BARSMITH_BENCH_WORKERS:-1}"
SAMPLES="${BARSMITH_BENCH_SAMPLES:-7}"
WARMUPS="${BARSMITH_BENCH_WARMUPS:-5}"
REPORT="${BARSMITH_BENCH_REPORT:-$DEFAULT_REPORT}"
TARGET_DIR="${CARGO_TARGET_DIR:-target}"
BENCH_BIN="${BARSMITH_BENCH_BIN:-$TARGET_DIR/release/barsmith-bench}"
CLI_BIN="${BARSMITH_CLI_BIN:-$TARGET_DIR/release/barsmith-example}"

cd "$ROOT"
# shellcheck source=scripts/cargo_build_jobs.sh
source "$ROOT/scripts/cargo_build_jobs.sh"
# shellcheck source=scripts/path_safety.sh
source "$ROOT/scripts/path_safety.sh"
barsmith_configure_cargo_build_jobs

barsmith_assert_positive_integer "$SAMPLES" "BARSMITH_BENCH_SAMPLES"
barsmith_assert_nonnegative_integer "$WARMUPS" "BARSMITH_BENCH_WARMUPS"
barsmith_assert_positive_integer "$MAX_DEPTH" "BARSMITH_BENCH_MAX_DEPTH"
barsmith_assert_positive_integer "$MIN_SAMPLES" "BARSMITH_BENCH_MIN_SAMPLES"
barsmith_assert_positive_integer "$MAX_COMBOS" "BARSMITH_BENCH_MAX_COMBOS"
barsmith_assert_positive_integer "$BATCH_SIZE" "BARSMITH_BENCH_BATCH_SIZE"
barsmith_assert_positive_integer "$WORKERS" "BARSMITH_BENCH_WORKERS"
barsmith_assert_known_value "$SUITE" "BARSMITH_BENCH_SUITE" \
  smoke all combinator comb-eval comb-depth5 gpu-count-first target-generation \
  bitset stats comb-cli results-cli strict-eval formula-eval select-validate \
  selection-workflow
barsmith_assert_known_value "$EVAL_DEVICE" "BARSMITH_EVAL_DEVICE" auto cpu gpu

if [[ ! -f "$CSV" ]]; then
  echo "Benchmark CSV not found: $CSV" >&2
  exit 1
fi

barsmith_assert_repo_artifact_path "$REPORT" "benchmark smoke report"
barsmith_clean_repo_scratch_dir "$OUT_DIR" "benchmark smoke work directory"
mkdir -p "$(dirname "$OUT_DIR")"
mkdir -p "$(dirname "$REPORT")"

echo "== Barsmith benchmark smoke =="
echo "csv=$CSV"
echo "suite=$SUITE"
echo "out=$REPORT"
echo "work_dir=$OUT_DIR/work"
echo "max_depth=$MAX_DEPTH min_samples=$MIN_SAMPLES max_combos=$MAX_COMBOS batch_size=$BATCH_SIZE workers=$WORKERS samples=$SAMPLES warmups=$WARMUPS eval_device=$EVAL_DEVICE"
echo "cargo_build_jobs=$BARSMITH_CARGO_JOBS_LABEL"

build_args=(--release -p barsmith-bench)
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
  --out "$REPORT"
)

case "$SUITE" in
  all|comb-cli|results-cli|strict-eval|formula-eval|select-validate|selection-workflow)
    build_args+=(-p barsmith-example)
    bench_args+=(--barsmith-bin "$CLI_BIN")
    ;;
esac

if ((${#BARSMITH_CARGO_JOBS_ARGS[@]})); then
  cargo build "${BARSMITH_CARGO_JOBS_ARGS[@]}" "${build_args[@]}"
else
  cargo build "${build_args[@]}"
fi

"$BENCH_BIN" "${bench_args[@]}"

echo "Benchmark smoke complete. Structured report: $REPORT"
