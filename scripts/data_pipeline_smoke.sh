#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

OUT_DIR="${BARSMITH_DATA_SMOKE_OUT:-target/barsmith-data-smoke}"
RUNS_ROOT="$OUT_DIR/runs/artifacts"
REGISTRY_DIR="$OUT_DIR/runs/registry"

rm -rf "$OUT_DIR"
mkdir -p "$OUT_DIR/databento/csv"
cp barsmith_data/tests/fixtures/contract_1m.csv "$OUT_DIR/databento/csv/ESH2024.csv"

cargo run -p barsmith_data -- tv-rolls \
  --raw barsmith_data/tests/fixtures/tv_raw.csv \
  --backadjusted barsmith_data/tests/fixtures/tv_backadjusted.csv \
  --dataset-id fixture_tv \
  --run-id infer \
  --runs-root "$RUNS_ROOT" \
  --registry-dir "$REGISTRY_DIR"

cargo run -p barsmith_data -- validate-raw \
  --tv-raw barsmith_data/tests/fixtures/tv_raw.csv \
  --databento "$OUT_DIR/databento/csv" \
  --tv-rolls "$RUNS_ROOT/data/fixture_tv/infer/tv_rolls.json" \
  --dataset-id fixture_tv \
  --run-id validate \
  --runs-root "$RUNS_ROOT" \
  --registry-dir "$REGISTRY_DIR"

cargo run -p barsmith_data -- backadjust-databento \
  --databento "$OUT_DIR/databento/csv" \
  --tv-rolls "$RUNS_ROOT/data/fixture_tv/infer/tv_rolls.json" \
  --contract-map "$RUNS_ROOT/data/fixture_tv/validate/contract_map.json" \
  --output "$OUT_DIR/backadjusted.csv" \
  --dataset-id fixture_tv \
  --run-id backadjust \
  --runs-root "$RUNS_ROOT" \
  --registry-dir "$REGISTRY_DIR"

cargo run -p barsmith_data -- backadjust-databento \
  --databento "$OUT_DIR/databento/csv" \
  --tv-rolls "$RUNS_ROOT/data/fixture_tv/infer/tv_rolls.json" \
  --contract-map "$RUNS_ROOT/data/fixture_tv/validate/contract_map.json" \
  --tv-backadjusted-parity barsmith_data/tests/fixtures/tv_backadjusted.csv \
  --output "$OUT_DIR/parity_candidate.csv" \
  --dataset-id fixture_tv \
  --run-id backadjust_parity \
  --runs-root "$RUNS_ROOT" \
  --registry-dir "$REGISTRY_DIR"

cargo run -p barsmith_data -- backadjust-databento \
  --databento "$OUT_DIR/databento/csv" \
  --tv-rolls "$RUNS_ROOT/data/fixture_tv/infer/tv_rolls.json" \
  --contract-map "$RUNS_ROOT/data/fixture_tv/validate/contract_map.json" \
  --tv-backadjusted-tail barsmith_data/tests/fixtures/tv_backadjusted.csv \
  --output "$OUT_DIR/hybrid.csv" \
  --dataset-id fixture_tv \
  --run-id backadjust_hybrid \
  --runs-root "$RUNS_ROOT" \
  --registry-dir "$REGISTRY_DIR"

cargo run -p barsmith_data -- hybrid-tv-tail validate \
  --databento-candidate "$OUT_DIR/parity_candidate.csv" \
  --tv-backadjusted barsmith_data/tests/fixtures/tv_backadjusted.csv \
  --dataset-id fixture_tv \
  --run-id validate_hybrid \
  --runs-root "$RUNS_ROOT" \
  --registry-dir "$REGISTRY_DIR"

cargo run -p barsmith_data -- hybrid-tv-tail write \
  --validation-report "$RUNS_ROOT/data/fixture_tv/validate_hybrid/hybrid_tail_validation.json" \
  --output "$OUT_DIR/hybrid_low_level.csv" \
  --dataset-id fixture_tv \
  --run-id write_hybrid \
  --runs-root "$RUNS_ROOT" \
  --registry-dir "$REGISTRY_DIR"

awk 'NR <= 4 { print }' barsmith_data/tests/fixtures/tv_backadjusted.csv > "$OUT_DIR/tv_base.csv"
cargo run -p barsmith_data -- tv-extend validate \
  --base "$OUT_DIR/tv_base.csv" \
  --incoming-tv-backadjusted barsmith_data/tests/fixtures/tv_backadjusted.csv \
  --dataset-id fixture_tv \
  --run-id validate_extension \
  --runs-root "$RUNS_ROOT" \
  --registry-dir "$REGISTRY_DIR"
cargo run -p barsmith_data -- tv-extend write \
  --validation-report "$RUNS_ROOT/data/fixture_tv/validate_extension/tv_extension_validation.json" \
  --output "$OUT_DIR/tv_extended.csv" \
  --dataset-id fixture_tv \
  --run-id write_extension \
  --runs-root "$RUNS_ROOT" \
  --registry-dir "$REGISTRY_DIR"
cmp barsmith_data/tests/fixtures/tv_backadjusted.csv "$OUT_DIR/tv_extended.csv"

awk 'NR <= 4 { print }' barsmith_data/tests/fixtures/tv_raw.csv > "$OUT_DIR/base.csv"
awk 'NR == 1 || NR >= 3 { print }' barsmith_data/tests/fixtures/tv_raw.csv > "$OUT_DIR/incoming.csv"

cargo run -p barsmith_data -- stitch validate \
  --base "$OUT_DIR/base.csv" \
  --incoming "$OUT_DIR/incoming.csv" \
  --dataset-id fixture_stitch \
  --run-id validate \
  --runs-root "$RUNS_ROOT" \
  --registry-dir "$REGISTRY_DIR"

cargo run -p barsmith_data -- stitch write \
  --validation-report "$RUNS_ROOT/data/fixture_stitch/validate/stitch_validation_report.json" \
  --output "$OUT_DIR/stitched.csv" \
  --dataset-id fixture_stitch \
  --run-id write \
  --runs-root "$RUNS_ROOT" \
  --registry-dir "$REGISTRY_DIR"

test -s "$OUT_DIR/backadjusted.csv"
test -s "$OUT_DIR/parity_candidate.csv"
test -s "$OUT_DIR/hybrid.csv"
test -s "$OUT_DIR/hybrid_low_level.csv"
test -s "$OUT_DIR/tv_extended.csv"
test -s "$OUT_DIR/stitched.csv"
test -s "$RUNS_ROOT/data/fixture_tv/backadjust_parity/tv_parity_mismatch_details.csv"
test -s "$RUNS_ROOT/data/fixture_tv/backadjust_hybrid/hybrid_tail_mismatch_details.csv"
test -s "$RUNS_ROOT/data/fixture_tv/validate_hybrid/hybrid_tail_mismatch_details.csv"
