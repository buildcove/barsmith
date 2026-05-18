#!/usr/bin/env bash

barsmith_assert_repo_scratch_dir() {
  local path="$1"
  local label="${2:-scratch directory}"
  local component=""
  local current=""
  local -a path_components=()

  if [[ -z "$path" || "$path" == "." || "$path" == ".." || "$path" == "/" ]]; then
    echo "Unsafe $label path: ${path:-<empty>}" >&2
    return 1
  fi
  if [[ "$path" == /* ]]; then
    echo "Unsafe absolute $label path: $path" >&2
    return 1
  fi
  case "/$path/" in
    *"/../"*|*"/./"*)
      echo "Unsafe non-normalized $label path: $path" >&2
      return 1
      ;;
  esac
  case "$path" in
    tmp|tmp/|target|target/)
      echo "Unsafe top-level $label path: $path" >&2
      return 1
      ;;
    tmp/*|target/*)
      ;;
    *)
      echo "Unsafe $label outside repo-local tmp/ or target/: $path" >&2
      return 1
      ;;
  esac

  IFS="/" read -r -a path_components <<< "$path"
  for component in "${path_components[@]}"; do
    current="${current:+$current/}$component"
    if [[ -L "$current" ]]; then
      echo "Unsafe $label path uses symlink component: $current" >&2
      return 1
    fi
    if [[ ! -e "$current" ]]; then
      break
    fi
  done

  if [[ -e "$path" && ! -d "$path" ]]; then
    echo "Unsafe existing non-directory $label path: $path" >&2
    return 1
  fi
}

barsmith_clean_repo_scratch_dir() {
  local path="$1"
  local label="${2:-scratch directory}"

  barsmith_assert_repo_scratch_dir "$path" "$label" || {
    echo "Refusing to clean $label: $path" >&2
    return 1
  }
  rm -rf -- "$path"
}
