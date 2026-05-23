#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
INSTALL_ROOT="${BARSMITH_INSTALL_SMOKE_ROOT:-target/install-smoke}"
SOURCE="${BARSMITH_INSTALL_SMOKE_SOURCE:-git}"
PACKAGE="${BARSMITH_INSTALL_SMOKE_PACKAGE:-barsmith-example}"

cd "$ROOT"
# shellcheck source=scripts/cargo_build_jobs.sh
source "$ROOT/scripts/cargo_build_jobs.sh"
# shellcheck source=scripts/path_safety.sh
source "$ROOT/scripts/path_safety.sh"

barsmith_configure_cargo_build_jobs
barsmith_assert_known_value "$SOURCE" "BARSMITH_INSTALL_SMOKE_SOURCE" git path
barsmith_assert_known_value "$PACKAGE" "BARSMITH_INSTALL_SMOKE_PACKAGE" barsmith-cli barsmith-bench barsmith-example
barsmith_clean_repo_scratch_dir "$INSTALL_ROOT" "install smoke root"
mkdir -p "$INSTALL_ROOT"

case "$SOURCE" in
  git)
    barsmith_cargo_with_build_jobs install \
      --git "file://$ROOT" \
      -p "$PACKAGE" \
      --locked \
      --root "$INSTALL_ROOT" \
      --force
    ;;
  path)
    barsmith_cargo_with_build_jobs install \
      --path "$(if [[ "$PACKAGE" == "barsmith-example" ]]; then echo "example/crates/barsmith-example"; else echo "crates/$PACKAGE"; fi)" \
      --locked \
      --root "$INSTALL_ROOT" \
      --force
    ;;
esac

case "$PACKAGE" in
  barsmith-cli)
    binary="barsmith"
    ;;
  *)
    binary="$PACKAGE"
    ;;
esac

"$INSTALL_ROOT/bin/$binary" --help >/dev/null
echo "Install smoke passed: $INSTALL_ROOT/bin/$binary"
