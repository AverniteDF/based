#!/usr/bin/env bash
# --- based-script ---
# name = Create Archive
# description = Create an archive from selected files or folders
# sandbox = writable-dir
# output_ext = md
#
# [field.paths]
# label = Files and Folders
# type = paths
# required = true
# positional = true
# exclude_arg = --exclude
# help = Select files or folders to include, or switch to Exclude to skip paths and globs
#
# [field.name]
# label = Archive Name
# type = text
# arg = --name=
# placeholder = Defaults to the first item's name
#
# [field.format]
# label = Format
# type = choice
# arg = --format
# options = tar.gz | tar.xz | tar
# default = tar.gz
#
# [field.timestamp]
# label = Timestamp Format
# type = text
# arg = --timestamp-format=
# default = _%Y-%m-%d_%H%M
# placeholder = Leave blank for none (strftime or {sec} for seconds since midnight)
#
# [field.dest]
# label = Destination Folder
# type = dir
# writable = true
# arg = --dest=
# placeholder = Defaults to the allowed writable folder (or first item's parent)
#
# [field.overwrite]
# label = Overwrite existing archive
# type = bool
# arg = --overwrite
# default = false
# --- end-based-script ---

set -euo pipefail

MAX_REPORT_ENTRIES=200

die() {
  printf 'Error: %s\n' "$*" >&2
  exit 1
}

format_bytes() {
  awk -v n="$1" 'BEGIN {
    if (n < 1024) printf "%d B", n
    else if (n < 1024 * 1024) printf "%.1f KB", n / 1024
    else if (n < 1024 * 1024 * 1024) printf "%.2f MB", n / (1024 * 1024)
    else printf "%.2f GB", n / (1024 * 1024 * 1024)
  }'
}

format_cmd() {
  local out="" arg q
  for arg in "$@"; do
    printf -v q '%q' "$arg"
    if [[ -n "$out" ]]; then
      out+=" $q"
    else
      out="$q"
    fi
  done
  printf '%s' "$out"
}

trim() {
  local s="$1"
  s="${s#"${s%%[![:space:]]*}"}"
  s="${s%"${s##*[![:space:]]}"}"
  printf '%s' "$s"
}

name_arg=""
fmt="tar.gz"
timestamp_fmt=""
dest_arg=""
overwrite=0
excludes=()
paths=()

while (($# > 0)); do
  case "$1" in
    --name=*)
      name_arg="${1#--name=}"
      shift
      ;;
    --name)
      (($# >= 2)) || die "--name requires a value"
      name_arg="$2"
      shift 2
      ;;
    --format=*)
      fmt="${1#--format=}"
      shift
      ;;
    --format)
      (($# >= 2)) || die "--format requires a value"
      fmt="$2"
      shift 2
      ;;
    --timestamp-format=*)
      timestamp_fmt="${1#--timestamp-format=}"
      shift
      ;;
    --timestamp-format)
      (($# >= 2)) || die "--timestamp-format requires a value"
      timestamp_fmt="$2"
      shift 2
      ;;
    -x|--exclude)
      (($# >= 2)) || die "--exclude requires a value"
      excludes+=("$2")
      shift 2
      ;;
    --exclude=*)
      excludes+=("${1#--exclude=}")
      shift
      ;;
    --dest=*)
      dest_arg="${1#--dest=}"
      shift
      ;;
    --dest)
      (($# >= 2)) || die "--dest requires a value"
      dest_arg="$2"
      shift 2
      ;;
    --overwrite)
      overwrite=1
      shift
      ;;
    --)
      shift
      while (($# > 0)); do
        paths+=("$1")
        shift
      done
      ;;
    -*)
      die "Unknown option: $1"
      ;;
    *)
      paths+=("$1")
      shift
      ;;
  esac
done

((${#paths[@]} > 0)) || die "Select at least one file or folder to archive."

case "$fmt" in
  tar.gz) tar_flag="-czf" ;;
  tar.xz) tar_flag="-cJf" ;;
  tar)    tar_flag="-cf" ;;
  *)      die "Unsupported format: $fmt (expected tar.gz, tar.xz, or tar)" ;;
esac

abs_paths=()
for raw in "${paths[@]}"; do
  [[ -e "$raw" || -L "$raw" ]] || die "No such file or directory: $raw"
  abs_paths+=("$(realpath -s "$raw")")
done

first_abs="${abs_paths[0]}"

# Resolve destination directory.
dest_arg="$(trim "$dest_arg")"
if [[ -n "$dest_arg" ]]; then
  if [[ "$dest_arg" == "~" ]]; then
    dest_dir="$HOME"
  elif [[ "$dest_arg" == "~/"* ]]; then
    dest_dir="$HOME/${dest_arg#~/}"
  else
    dest_dir="$dest_arg"
  fi
  dest_dir="$(realpath -m "$dest_dir")"
elif [[ -n "${BASED_WRITABLE_DIR:-}" ]]; then
  dest_dir="$(realpath -m "$BASED_WRITABLE_DIR")"
else
  dest_dir="$(dirname "$first_abs")"
fi

[[ -d "$dest_dir" ]] || die "Destination folder does not exist: $dest_dir"

if [[ "${BASED_SANDBOX:-}" == "writable-dir" && -n "${BASED_WRITABLE_DIR:-}" ]]; then
  dest_real="$(realpath "$dest_dir")"
  writable_real="$(realpath "$BASED_WRITABLE_DIR")"
  if [[ "$dest_real" != "$writable_real" && "$dest_real" != "$writable_real/"* ]]; then
    die "Destination folder ($dest_dir) is outside the allowed writable folder ($BASED_WRITABLE_DIR)."
  fi
fi

# Build archive filename.
raw_name="$(trim "$name_arg")"
if [[ -n "$raw_name" ]]; then
  if [[ "$raw_name" == *"/"* || "$raw_name" == *"\\"* || "$raw_name" == "." || "$raw_name" == ".." ]]; then
    die "Archive Name must be a plain file name, not a path: $raw_name"
  fi
  suffix=".$fmt"
  if [[ "${raw_name,,}" == *"${suffix,,}" ]]; then
    raw_name="${raw_name:0:${#raw_name}-${#suffix}}"
  fi
  base="$raw_name"
else
  base="$(basename "${first_abs%/}")"
fi
[[ -n "$base" ]] || base="archive"

ts_fmt="$(trim "$timestamp_fmt")"
if [[ -n "$ts_fmt" ]]; then
  sec_of_day=$((10#$(date +%H) * 3600 + 10#$(date +%M) * 60 + 10#$(date +%S)))
  printf -v sec_padded '%05d' "$sec_of_day"
  expanded="${ts_fmt//\{sec\}/$sec_padded}"
  rendered="$(date +"$expanded")" || die "Invalid Timestamp Format: $ts_fmt"
  if [[ "$rendered" == *"/"* || "$rendered" == *"\\"* ]]; then
    die "Timestamp Format must not produce path separators: $rendered"
  fi
  base="${base}${rendered}"
fi

dest_path="$dest_dir/${base}.${fmt}"
if ((overwrite == 0)) && [[ -e "$dest_path" || -L "$dest_path" ]]; then
  die "Archive already exists: $dest_path (enable \"Overwrite existing archive\" or choose a different name)"
fi

# Find deepest common parent directory across all selected items.
common_parent="$(dirname "${abs_paths[0]}")"
for p in "${abs_paths[@]:1}"; do
  parent="$(dirname "$p")"
  while [[ "$parent" != "$common_parent" && "$parent" != "$common_parent/"* && "$common_parent" != "/" ]]; do
    common_parent="$(dirname "$common_parent")"
  done
done

rel_targets=()
for p in "${abs_paths[@]}"; do
  if [[ "$common_parent" == "/" ]]; then
    rel="${p#/}"
  else
    rel="${p#"$common_parent"/}"
  fi
  rel_targets+=("$rel")
done

# Build tar exclude flags.
exclude_args=("--exclude=.based-archive-*.tmp")
dest_real_dir="$(realpath "$dest_dir")"
dest_real_path="$dest_real_dir/$(basename "$dest_path")"
common_real="$(realpath "$common_parent")"
if [[ "$dest_real_path" == "$common_real/"* ]]; then
  exclude_args+=("--exclude=${dest_real_path#"$common_real"/}")
fi

for raw_pat in "${excludes[@]}"; do
  pat="$(trim "$raw_pat")"
  [[ -n "$pat" ]] || continue
  pat="${pat%/}"
  if [[ "$pat" == /* ]]; then
    if [[ -e "$pat" || -L "$pat" ]]; then
      exc_real="$(realpath "$pat")"
    else
      exc_real="$(realpath -m "$pat")"
    fi
    if [[ "$exc_real" == "$common_real/"* ]]; then
      pat="${exc_real#"$common_real"/}"
    elif [[ -e "$pat" || -L "$pat" ]]; then
      continue
    else
      pat="${pat#/}"
    fi
  else
    while [[ "$pat" == "./"* ]]; do
      pat="${pat#./}"
    done
  fi
  [[ -n "$pat" ]] || continue
  exclude_args+=("--exclude=$pat")
done

tmp_path="$(mktemp "$dest_dir/.based-archive-XXXXXX.tmp")"
cleanup() {
  rm -f "$tmp_path"
}
trap cleanup EXIT

tar_cmd=(tar "$tar_flag" "$tmp_path" "${exclude_args[@]}" -C "$common_parent" "${rel_targets[@]}")
display_cmd=(tar "$tar_flag" "$dest_path" "${exclude_args[@]}" -C "$common_parent" "${rel_targets[@]}")

"${tar_cmd[@]}"
chmod 644 "$tmp_path"

if ((overwrite)); then
  mv -f "$tmp_path" "$dest_path"
else
  if ln "$tmp_path" "$dest_path" 2>/dev/null; then
    rm -f "$tmp_path"
  elif [[ -e "$dest_path" || -L "$dest_path" ]]; then
    die "Archive already exists: $dest_path"
  else
    mv -f "$tmp_path" "$dest_path"
  fi
fi
trap - EXIT

compressed_size="$(stat -c '%s' "$dest_path")"
mapfile -t archive_entries < <(tar -tf "$dest_path")
file_count=0
file_entries=()
for item in "${archive_entries[@]}"; do
  if [[ "$item" != */ ]]; then
    file_entries+=("$item")
    file_count=$((file_count + 1))
  fi
done

cmd_str="$(format_cmd "${display_cmd[@]}")"
size_str="$(format_bytes "$compressed_size")"

printf '# Archive Created\n\n'
printf -- '- **Command:** `%s`\n' "$cmd_str"
printf -- '- **Archive:** `%s`\n' "$dest_path"
printf -- '- **Format:** `%s`\n' "$fmt"
printf -- '- **Files:** %d\n' "$file_count"
printf -- '- **Compressed size:** %s\n' "$size_str"

printf '\n## Contents\n\n'
shown=0
for item in "${file_entries[@]}"; do
  if ((shown >= MAX_REPORT_ENTRIES)); then
    break
  fi
  printf -- '- `%s`\n' "$item"
  shown=$((shown + 1))
done
if ((file_count > MAX_REPORT_ENTRIES)); then
  printf -- '- *… and %d more*\n' "$((file_count - MAX_REPORT_ENTRIES))"
fi

printf 'Created %s (%d files, %s)\n' "$dest_path" "$file_count" "$size_str" >&2
