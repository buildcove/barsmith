#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "$script_dir/.."
# shellcheck source=scripts/cargo_build_jobs.sh
source "$script_dir/cargo_build_jobs.sh"
barsmith_configure_cargo_build_jobs

if ((${#BARSMITH_CARGO_JOBS_ARGS[@]})); then
  cmd=(caffeinate -dimsu cargo run "${BARSMITH_CARGO_JOBS_ARGS[@]}" --release -p barsmith-example -- "$@")
else
  cmd=(caffeinate -dimsu cargo run --release -p barsmith-example -- "$@")
fi
export BARSMITH_LAUNCHER_COMMAND="${cmd[*]}"
exec "${cmd[@]}"
