#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

# shellcheck source=scripts/cargo_build_jobs.sh
source "$ROOT/scripts/cargo_build_jobs.sh"
barsmith_configure_cargo_build_jobs

failed=0

fail() {
  echo "public release hygiene: $*" >&2
  failed=1
}

if [[ -f .gitmodules ]]; then
  fail ".gitmodules is present; this architecture uses Cargo git dependencies instead of submodules"
fi

if ! grep -q 'target-cpu=native' .cargo/config.toml; then
  fail ".cargo/config.toml must keep target-cpu=native as the default local release build policy"
fi

if ! grep -q 'name = "barsmith-cli"' crates/barsmith-cli/Cargo.toml; then
  fail "official public CLI package must be named barsmith-cli"
fi

if ! grep -q 'name = "barsmith"' crates/barsmith-cli/Cargo.toml; then
  fail "official public CLI binary must be named barsmith"
fi

for required in \
  LICENSE-APACHE \
  CONTRIBUTING.md \
  SECURITY.md \
  CHANGELOG.md \
  deny.toml \
  .github/PULL_REQUEST_TEMPLATE.md \
  .github/ISSUE_TEMPLATE/bug_report.md \
  .github/ISSUE_TEMPLATE/feature_request.md \
  .github/ISSUE_TEMPLATE/performance_regression.md \
  .github/ISSUE_TEMPLATE/docs_issue.md; do
  if [[ ! -f "$required" ]]; then
    fail "missing open-source readiness file: $required"
  fi
done

if rg --line-number 'license = "MIT"' Cargo.toml crates example templates; then
  fail "public package license metadata must be Apache-2.0"
fi

if rg --line-number \
  --glob '!**/target/**' \
  --glob '!scripts/check_public_release_hygiene.sh' \
  'barsmith-private' Cargo.toml crates .github scripts docs README.md; then
  fail "public repo must not reference private package names or private repo names"
fi

if rg --fixed-strings --line-number \
  --glob '!**/target/**' \
  --glob '!Cargo.lock' \
  --glob '!scripts/check_public_release_hygiene.sh' \
  -- 'barsmith-indicators' .; then
  fail "removed indicator crate leaked into public source"
fi

private_terms=(
  "2x_atr_tp_atr_stop"
  "3x_atr_tp_atr_stop"
  "highlow_or_atr"
  "highlow_1r"
  "highlow_or_atr_tightest_stop"
  "next_bar_color_and_wicks"
  "tribar_4h_2atr"
  "wicks_kf"
  "barsmith_data"
)

for term in "${private_terms[@]}"; do
  if rg --fixed-strings --line-number \
    --glob '!**/target/**' \
    --glob '!Cargo.lock' \
    --glob '!scripts/check_public_release_hygiene.sh' \
    -- "$term" .; then
    fail "private or removed term leaked into the public source: $term"
  fi
done

while IFS= read -r path; do
  [[ -e "$path" ]] || continue
  case "$path" in
    runs/registry/examples/*.json|runs/registry/.gitkeep|runs/registry/README.md|runs/README.md)
      ;;
    runs/registry/*.json|runs/registry/**/*.json|runs/artifacts/*|runs/artifacts/**/*)
      fail "tracked run artifact or real registry record is not allowed in public source: $path"
      ;;
  esac
done < <(git ls-files)

barsmith_cargo_with_build_jobs test -p barsmith-cli official_cli_prints_version
barsmith_cargo_with_build_jobs test -p barsmith-target-kit framework_registry_has_no_targets
barsmith_cargo_with_build_jobs test -p barsmith-example-targets atr_example_boolean_catalog_is_the_public_demo_surface
scripts/check_consumer_template.sh

if [[ "$failed" -ne 0 ]]; then
  exit 1
fi

echo "Public release hygiene checks passed."
