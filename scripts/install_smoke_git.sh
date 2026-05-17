#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INSTALL_ROOT="${BARSMITH_INSTALL_SMOKE_ROOT:-$ROOT/target/install-smoke}"
SOURCE="${BARSMITH_INSTALL_SMOKE_SOURCE:-git}"
PACKAGE="${BARSMITH_INSTALL_SMOKE_PACKAGE:-barsmith-example}"

rm -rf "$INSTALL_ROOT"
mkdir -p "$INSTALL_ROOT"

case "$SOURCE" in
  git)
    cargo install \
      --git "file://$ROOT" \
      -p "$PACKAGE" \
      --locked \
      --root "$INSTALL_ROOT" \
      --force
    ;;
  path)
    cargo install \
      --path "$ROOT/$(if [[ "$PACKAGE" == "barsmith-example" ]]; then echo "example/crates/barsmith-example"; else echo "crates/$PACKAGE"; fi)" \
      --locked \
      --root "$INSTALL_ROOT" \
      --force
    ;;
  *)
    echo "Unsupported BARSMITH_INSTALL_SMOKE_SOURCE=$SOURCE. Use git or path." >&2
    exit 1
    ;;
esac

"$INSTALL_ROOT/bin/$PACKAGE" --help >/dev/null
echo "Install smoke passed: $INSTALL_ROOT/bin/$PACKAGE"
