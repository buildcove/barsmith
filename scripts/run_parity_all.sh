#!/usr/bin/env bash
set -euo pipefail

# Simple orchestrator to exercise the main Rust validation surfaces.
# Run from the barsmith workspace root:
#   ./scripts/run_parity_all.sh

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

echo "== Rust: core tests =="
cargo test -p barsmith-core --tests
cargo test -p barsmith-target-kit --tests
cargo test -p barsmith-example-targets --tests
cargo test -p barsmith-example --tests

echo
echo "All parity checks completed."
