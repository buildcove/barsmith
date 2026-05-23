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

barsmith_integer_fits_shell_range() {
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

barsmith_assert_positive_integer() {
  local value="$1"
  local label="${2:-value}"

  if ! [[ "$value" =~ ^[0-9]+$ ]] || ! barsmith_integer_fits_shell_range "$value" || ((10#$value < 1)); then
    echo "$label must be a positive integer; got ${value:-<empty>}" >&2
    return 1
  fi
}

barsmith_assert_nonnegative_integer() {
  local value="$1"
  local label="${2:-value}"

  if ! [[ "$value" =~ ^[0-9]+$ ]] || ! barsmith_integer_fits_shell_range "$value"; then
    echo "$label must be a non-negative integer; got ${value:-<empty>}" >&2
    return 1
  fi
}

barsmith_assert_nonnegative_number() {
  local value="$1"
  local label="${2:-value}"

  if ! [[ "$value" =~ ^\+?(([0-9]+([.][0-9]*)?)|([.][0-9]+))([eE][+-]?[0-9]+)?$ ]] ||
    ! awk -v value="$value" 'BEGIN {
      max = 1.7976931348623157e308
      parsed = value + 0
      exit !(parsed >= 0 && parsed <= max)
    }'; then
    echo "$label must be a finite non-negative number; got ${value:-<empty>}" >&2
    return 1
  fi
}

barsmith_assert_known_value() {
  local value="$1"
  local label="$2"
  shift 2
  local allowed

  for allowed in "$@"; do
    if [[ "$value" == "$allowed" ]]; then
      return 0
    fi
  done

  echo "$label must be one of: $*; got ${value:-<empty>}" >&2
  return 1
}

barsmith_assert_repo_artifact_path() {
  local path="$1"
  local label="${2:-artifact path}"
  local dir

  if [[ -z "$path" || "$path" == "." || "$path" == ".." || "$path" == "/" ]]; then
    echo "Unsafe $label: ${path:-<empty>}" >&2
    return 1
  fi
  case "/$path/" in
    *"/../"*|*"/./"*)
      echo "Unsafe non-normalized $label: $path" >&2
      return 1
      ;;
  esac
  case "$path" in
    */)
      echo "Unsafe directory-like $label: $path" >&2
      return 1
      ;;
  esac
  dir="$(dirname "$path")"
  case "$dir" in
    tmp|tmp/|target|target/)
      if [[ -L "$dir" ]]; then
        echo "Unsafe $label directory uses symlink component: $dir" >&2
        return 1
      fi
      if [[ -e "$dir" && ! -d "$dir" ]]; then
        echo "Unsafe existing non-directory $label directory: $dir" >&2
        return 1
      fi
      ;;
    *)
      barsmith_assert_repo_scratch_dir "$dir" "$label directory" || return 1
      ;;
  esac
  if [[ -L "$path" ]]; then
    echo "Unsafe symlink $label: $path" >&2
    return 1
  fi
  if [[ -e "$path" && ! -f "$path" ]]; then
    echo "Unsafe existing non-file $label: $path" >&2
    return 1
  fi
}

barsmith_canonical_artifact_path() {
  local path="$1"
  local dir
  local base
  local parent
  local component
  local pending_suffix=""
  local pending_count=0
  local -a components=()
  dir="$(dirname "$path")"
  base="$(basename "$path")"

  # Preflight checks must compare paths without creating artifact directories.
  if [[ "$dir" == "." ]]; then
    printf '%s/%s\n' "$(pwd -P)" "$base"
    return
  fi

  if [[ "$dir" == /* ]]; then
    parent="/"
    IFS="/" read -r -a components <<< "${dir#/}"
  else
    parent="$(pwd -P)"
    IFS="/" read -r -a components <<< "$dir"
  fi

  for component in "${components[@]+"${components[@]}"}"; do
    case "$component" in
      ""|.)
        continue
        ;;
      ..)
        if ((pending_count > 0)); then
          pending_suffix="${pending_suffix%/*}"
          pending_count=$((pending_count - 1))
        else
          parent="$(cd "$parent/.." && pwd -P)"
        fi
        ;;
      *)
        if ((pending_count == 0)) && [[ -d "$parent/$component" ]]; then
          parent="$(cd "$parent/$component" && pwd -P)"
        else
          pending_suffix="${pending_suffix:+$pending_suffix/}$component"
          pending_count=$((pending_count + 1))
        fi
        ;;
    esac
  done

  if [[ -n "$pending_suffix" ]]; then
    printf '%s/%s/%s\n' "$parent" "$pending_suffix" "$base"
  else
    printf '%s/%s\n' "$parent" "$base"
  fi
}

barsmith_reject_same_artifact_path() {
  local left_label="$1"
  local left_path="$2"
  local right_label="$3"
  local right_path="$4"
  if [[ "$(barsmith_canonical_artifact_path "$left_path")" == "$(barsmith_canonical_artifact_path "$right_path")" ]]; then
    echo "$left_label must not overwrite $right_label: $left_path" >&2
    exit 1
  fi
  if [[ -e "$left_path" && -e "$right_path" && "$left_path" -ef "$right_path" ]]; then
    echo "$left_label must not overwrite $right_label: $left_path" >&2
    exit 1
  fi
}
