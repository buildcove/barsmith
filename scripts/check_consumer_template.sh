#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SMOKE_ROOT="${BARSMITH_CONSUMER_TEMPLATE_SMOKE_ROOT:-$ROOT/target/consumer-template-smoke}"

cargo test \
  --manifest-path "$ROOT/templates/consumer-workspace/Cargo.toml" \
  --workspace \
  --all-targets

rm -rf "$SMOKE_ROOT"
mkdir -p "$SMOKE_ROOT"

if command -v rsync >/dev/null 2>&1; then
  rsync -a --delete --exclude target/ "$ROOT/templates/consumer-workspace/" "$SMOKE_ROOT/"
else
  cp -R "$ROOT/templates/consumer-workspace/." "$SMOKE_ROOT/"
  rm -rf "$SMOKE_ROOT/target"
fi

cargo test \
  --manifest-path "$SMOKE_ROOT/Cargo.toml" \
  --workspace \
  --all-targets

echo "Consumer template smoke passed: $SMOKE_ROOT"
