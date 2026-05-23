#!/usr/bin/env bash

# Release builds are intentionally optimized for runtime speed. On smaller
# developer machines, compiling every release unit at once can be less reliable
# than using a modest job cap, especially with GPU and dataframe dependencies.

barsmith_cargo_jobs_fits_shell_range() {
  local value="$1"
  local max="9223372036854775807"
  local leading_zeros
  local normalized

  leading_zeros="${value%%[!0]*}"
  normalized="${value#$leading_zeros}"
  if [[ -z "$normalized" ]]; then
    normalized="0"
  fi

  if ((${#normalized} > ${#max})); then
    return 1
  fi
  if ((${#normalized} == ${#max})) && [[ "$normalized" > "$max" ]]; then
    return 1
  fi
}

barsmith_configure_cargo_build_jobs() {
  # These globals are intentionally read by the scripts that source this file.
  # shellcheck disable=SC2034
  BARSMITH_CARGO_JOBS_ARGS=()
  # shellcheck disable=SC2034
  BARSMITH_CARGO_JOBS_LABEL="all"

  local explicit="${BARSMITH_CARGO_BUILD_JOBS:-}"
  if [[ -n "$explicit" ]]; then
    if [[ "$explicit" == "all" || "$explicit" == "0" ]]; then
      # shellcheck disable=SC2034
      BARSMITH_CARGO_JOBS_LABEL="all"
      return 0
    fi
    if ! [[ "$explicit" =~ ^[0-9]+$ ]] || ! barsmith_cargo_jobs_fits_shell_range "$explicit" || ((10#$explicit < 1)); then
      echo "BARSMITH_CARGO_BUILD_JOBS must be a positive integer, 0, or all; got $explicit" >&2
      return 1
    fi
    # shellcheck disable=SC2034
    BARSMITH_CARGO_JOBS_ARGS=(-j "$explicit")
    # shellcheck disable=SC2034
    BARSMITH_CARGO_JOBS_LABEL="$explicit"
    return 0
  fi

  local ncpu=""
  local mem_bytes=""
  if [[ "$(uname -s)" == "Darwin" ]] && command -v sysctl >/dev/null 2>&1; then
    ncpu="$(sysctl -n hw.logicalcpu 2>/dev/null || sysctl -n hw.ncpu 2>/dev/null || true)"
    mem_bytes="$(sysctl -n hw.memsize 2>/dev/null || true)"
  elif command -v nproc >/dev/null 2>&1; then
    ncpu="$(nproc 2>/dev/null || true)"
    if [[ -r /proc/meminfo ]]; then
      mem_bytes="$(awk '/MemTotal:/ {printf "%.0f", $2 * 1024}' /proc/meminfo)"
    fi
  fi

  if [[ -z "$ncpu" || -z "$mem_bytes" || "$mem_bytes" == "0" ]]; then
    return 0
  fi

  local mem_gib=$((mem_bytes / 1024 / 1024 / 1024))
  if ((mem_gib <= 0)); then
    return 0
  fi

  local jobs=$((mem_gib / 4))
  if ((jobs < 1)); then
    jobs=1
  fi
  if ((jobs > ncpu)); then
    jobs="$ncpu"
  fi

  if ((jobs < ncpu)); then
    # shellcheck disable=SC2034
    BARSMITH_CARGO_JOBS_ARGS=(-j "$jobs")
    # shellcheck disable=SC2034
    BARSMITH_CARGO_JOBS_LABEL="$jobs (auto; set BARSMITH_CARGO_BUILD_JOBS=all to use every core)"
  fi
}

barsmith_cargo_with_build_jobs() {
  local -a cargo_job_args=()
  local subcommand="${1:-}"

  if declare -p BARSMITH_CARGO_JOBS_ARGS >/dev/null 2>&1; then
    cargo_job_args=("${BARSMITH_CARGO_JOBS_ARGS[@]}")
  fi
  case "$subcommand" in
    build|run|test|check|clippy|doc|bench|install)
      if ((${#cargo_job_args[@]})); then
        shift
        cargo "$subcommand" "${cargo_job_args[@]}" "$@"
        return
      fi
      ;;
  esac

  cargo "$@"
}
