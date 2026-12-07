#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C

root=$(cd -- "$(dirname -- "$0")/.." && pwd)
source_dir=${1:-"$root/source"}
mode=${2:-apply}

[[ $mode == apply || $mode == --check ]] || {
  echo "usage: $0 [FIREFOX_SOURCE_DIR] [--check]" >&2
  exit 2
}
[[ -d "$source_dir/remote/webdriver-bidi" && -d "$source_dir/.git" ]] || {
  echo "Firefox git source not found at $source_dir" >&2
  exit 1
}

mapfile -d '' patches < <(find "$root/patches" -maxdepth 1 -type f -name '*.patch' -print0 | sort -z)
((${#patches[@]})) || { echo "no patches found" >&2; exit 1; }
expected_count=$(awk -F ':=' '$1 ~ /^AGENTFOX_PATCH_COUNT / {gsub(/[[:space:]]/, "", $2); print $2}' "$root/source.mk")
expected_tree=$(awk -F ':=' '$1 ~ /^AGENTFOX_PATCH_TREE / {gsub(/[[:space:]]/, "", $2); print $2}' "$root/source.mk")
[[ ${#patches[@]} == "$expected_count" && $expected_tree =~ ^[0-9a-f]{40}$ ]] || {
  echo "patch manifest does not match patches/" >&2
  exit 1
}

baseline=$(git -C "$source_dir" rev-list --max-parents=0 HEAD)
index=$(mktemp "${TMPDIR:-/tmp}/agentfox-patches.XXXXXX")
rm -f "$index"
trap 'rm -f "$index"' EXIT
GIT_INDEX_FILE=$index git -C "$source_dir" read-tree "$baseline"
for patch in "${patches[@]}"; do
  echo "checking $(basename "$patch")"
  GIT_INDEX_FILE=$index git -C "$source_dir" apply --cached --check "$patch"
  GIT_INDEX_FILE=$index git -C "$source_dir" apply --cached "$patch"
done
actual_tree=$(GIT_INDEX_FILE=$index git -C "$source_dir" write-tree)
[[ $actual_tree == "$expected_tree" ]] || {
  echo "patch replay tree mismatch: expected $expected_tree, got $actual_tree" >&2
  exit 1
}
# Patch 0015's copy of the adblock crate is engine/adblock's.
"$root/scripts/sync-adblock.sh" --check "$source_dir" "$actual_tree"

if [[ $mode == --check ]]; then
  echo "patch replay verified: ${#patches[@]} patches -> $actual_tree"
  exit 0
fi

[[ $(git -C "$source_dir" rev-parse HEAD) == "$baseline" ]] || {
  echo "refusing to patch a source tree with commits after the Firefox baseline" >&2
  exit 1
}
[[ -z $(git -C "$source_dir" status --porcelain) ]] || {
  echo "refusing to patch a dirty Firefox source tree" >&2
  exit 1
}
for patch in "${patches[@]}"; do
  echo "applying $(basename "$patch")"
  git -C "$source_dir" apply "$patch"
done

echo "patches applied: ${#patches[@]} patches -> $actual_tree"
