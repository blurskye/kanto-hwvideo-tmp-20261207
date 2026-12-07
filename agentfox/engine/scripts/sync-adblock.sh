#!/usr/bin/env bash
# engine/adblock is the one copy of the Shields filtering core to edit. Patch 0015
# carries it into the engine as browser/components/adblock/agentfox-adblock, and
# Cargo.toml only up to its standalone section (Gecko has its own workspace and
# rustc-hash shim). After a change, copy it into the prepared source with this
# script and regenerate 0015; apply-patches.sh checks the patch's copy with --check.
#
# usage: sync-adblock.sh FIREFOX_SOURCE_DIR
#        sync-adblock.sh --check FIREFOX_SOURCE_DIR TREE
set -euo pipefail
export LC_ALL=C

crate=$(cd -- "$(dirname -- "$0")/../adblock" && pwd)
dest=browser/components/adblock/agentfox-adblock
files=(Cargo.toml build.rs src/frame.rs src/lib.rs)

copy_of() {
  if [[ $1 == Cargo.toml ]]; then
    sed '/^# Standalone build only/,$d' "$crate/$1" | sed '${/^$/d}'
  else
    cat -- "$crate/$1"
  fi
}

if [[ ${1:-} == --check ]]; then
  source_dir=${2:?usage: $0 --check FIREFOX_SOURCE_DIR TREE}
  tree=${3:?usage: $0 --check FIREFOX_SOURCE_DIR TREE}
  listed=$(git -C "$source_dir" ls-tree -r --name-only "$tree" -- "$dest")
  expected=$(printf "$dest/%s\n" "${files[@]}")
  if [[ $listed != "$expected" ]]; then
    echo "patch 0015 must carry exactly ${files[*]} under $dest" >&2
    exit 1
  fi
  for file in "${files[@]}"; do
    want=$(copy_of "$file" | git -C "$source_dir" hash-object --stdin)
    if [[ $want != "$(git -C "$source_dir" rev-parse "$tree:$dest/$file")" ]]; then
      echo "patch 0015's $dest/$file is not engine/adblock/$file: run scripts/sync-adblock.sh and regenerate 0015" >&2
      exit 1
    fi
  done
  exit 0
fi

source_dir=${1:?usage: $0 FIREFOX_SOURCE_DIR}
mkdir -p -- "$source_dir/$dest/src"
for file in "${files[@]}"; do
  copy_of "$file" > "$source_dir/$dest/$file"
done
