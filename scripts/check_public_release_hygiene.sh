#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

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

if ! grep -q 'name = "barsmith"' crates/barsmith/Cargo.toml; then
  fail "public binary package must be named barsmith"
fi

if rg --line-number --glob '!scripts/check_public_release_hygiene.sh' 'barsmith-private' Cargo.toml crates .github scripts docs README.md; then
  fail "public repo must not reference private package names or private repo names"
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
  if rg --fixed-strings --line-number --glob '!target/**' --glob '!Cargo.lock' --glob '!scripts/check_public_release_hygiene.sh' -- "$term" .; then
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

cargo test -p barsmith-targets public_registry_exposes_only_atr_tp_atr_stop

if [[ "$failed" -ne 0 ]]; then
  exit 1
fi

echo "Public release hygiene checks passed."
