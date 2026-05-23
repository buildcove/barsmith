#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SMOKE_ROOT="${BARSMITH_CONSUMER_TEMPLATE_SMOKE_ROOT:-target/consumer-template-smoke}"

cd "$ROOT"
# shellcheck source=scripts/cargo_build_jobs.sh
source "$ROOT/scripts/cargo_build_jobs.sh"
# shellcheck source=scripts/path_safety.sh
source "$ROOT/scripts/path_safety.sh"
barsmith_configure_cargo_build_jobs
barsmith_assert_repo_scratch_dir "$SMOKE_ROOT" "consumer template smoke root"

barsmith_cargo_with_build_jobs test \
  --manifest-path "templates/consumer-workspace/Cargo.toml" \
  --workspace \
  --all-targets

barsmith_clean_repo_scratch_dir "$SMOKE_ROOT" "consumer template smoke root"
mkdir -p "$SMOKE_ROOT"

if command -v rsync >/dev/null 2>&1; then
  rsync -a --delete --exclude target/ "templates/consumer-workspace/" "$SMOKE_ROOT/"
else
  cp -R "templates/consumer-workspace/." "$SMOKE_ROOT/"
  rm -rf "$SMOKE_ROOT/target"
fi

barsmith_cargo_with_build_jobs test \
  --manifest-path "$SMOKE_ROOT/Cargo.toml" \
  --workspace \
  --all-targets

echo "Consumer template smoke passed: $SMOKE_ROOT"
