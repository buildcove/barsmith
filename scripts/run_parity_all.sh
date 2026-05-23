#!/usr/bin/env bash
set -euo pipefail

# Simple orchestrator to exercise the main Rust validation surfaces.
# Run from the barsmith workspace root:
#   ./scripts/run_parity_all.sh

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

# shellcheck source=scripts/cargo_build_jobs.sh
source "$ROOT_DIR/scripts/cargo_build_jobs.sh"
barsmith_configure_cargo_build_jobs

echo "== Rust: core tests =="
barsmith_cargo_with_build_jobs test -p barsmith-core --tests
barsmith_cargo_with_build_jobs test -p barsmith-target-kit --tests
barsmith_cargo_with_build_jobs test -p barsmith-example-targets --tests
barsmith_cargo_with_build_jobs test -p barsmith-example --tests

echo
echo "All parity checks completed."
