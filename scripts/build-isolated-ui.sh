#!/usr/bin/env bash
# Private DX bundle/session; never overwrite a running frontend's assets.
set -euo pipefail
cd "$(dirname "$0")/.."
usage='Usage: build-isolated-ui.sh [--release]'
[[ $# -le 1 ]] || { echo "$usage" >&2; exit 2; }
mode=debug
args=()
if [[ ${1:-} == --release ]]; then mode=release; args+=(--release);
elif [[ $# == 1 ]]; then echo "$usage" >&2; exit 2; fi
# The web bundle must not ship application script bridges.
python3 -B scripts/check-rust-ui.py >&2
dx=$(python3 -B scripts/dioxus_cli.py)
cache=$(cargo metadata --locked --offline --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
out=$(mktemp -d /tmp/kanto-client-build.XXXXXX)
trap 'rm -rf -- "$out"' EXIT
trap 'exit 129' HUP
trap 'exit 130' INT
trap 'exit 143' TERM

# DX regenerates Tailwind next to the source. Copy the workspace, not links to
# it, so both CSS generation and asset collection see only this build's sheet.
source="$out/source"
mkdir "$source" "$out/target"
excludes=(--exclude=./.git --exclude=./target --exclude=./build-output --exclude=./dist --exclude=./recordings
          --exclude=./frontends/graphical/shared/assets/tailwind.css)
case "$cache" in
  "$PWD"/*) excludes+=(--exclude="./${cache#"$PWD"/}") ;;
esac
tar "${excludes[@]}" -cf - . | tar -xf - -C "$source"
cd "$source"
for directory in debug release server-dev wasm-dev x86_64-unknown-linux-gnu wasm32-unknown-unknown; do
  mkdir -p "$cache/$directory"
  ln -s "$cache/$directory" "$out/target/$directory"
done
export CARGO_TARGET_DIR="$out/target"
"$dx" build --package kanto-web --platform web --renderer web \
  "${args[@]}" --no-default-features --frozen --fullstack true \
  --codesign false --session-cache-dir "$out/session" >&2
bundle="$out/target/dx/kanto-web/$mode/web"
printf '%s\n' "$bundle"
trap - EXIT
