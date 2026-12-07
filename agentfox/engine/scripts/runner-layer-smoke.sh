#!/usr/bin/env bash
# The layer stream on a runner: the engine, with the prefs Kanto's launcher sets,
# opens a page headed and must send layer frames (engine patch 0025) to a
# stand-in relay asking for layers. Same check on Windows, macOS and Linux.
# usage: runner-layer-smoke.sh DIST OUTPUT
set -euo pipefail
here=$(cd -- "$(dirname -- "$0")" && pwd)
engine=$(bash "$here/runner-engine-binary.sh" "$1")
out=$2
mkdir -p "$out"
work=$(mktemp -d)
trap 'kill "${pids[@]}" 2>/dev/null || :; rm -rf -- "$work"' EXIT
pids=()
socket=$work/video.sock
STREAM_RELAY_LAYERS=1 python3 -I "$here/../../tests/stream-relay.py" "$socket" "$out/layer-report.json" &
pids+=($!)
for ((i = 0; i < 50; i++)); do [[ -S $socket ]] && break; sleep 0.1; done
mkdir -p "$work/profile"
cat > "$work/profile/user.js" <<'PREFS'
user_pref("browser.shell.checkDefaultBrowser", false);
user_pref("browser.aboutwelcome.enabled", false);
user_pref("gfx.webrender.software", true);
user_pref("gfx.webrender.agentfox.layers", true);
PREFS
page='data:text/html,<body style="margin:0;height:5000px;background:linear-gradient(red,blue)">'
AGENTFOX_VIDEO_SOCKET=$socket "$engine" --no-remote --profile "$work/profile" "$page" \
  > "$out/engine.log" 2>&1 &
pids+=($!)
sleep 30
frames=$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["frames"])' "$out/layer-report.json")
cat "$out/layer-report.json"
echo
if ((frames < 5)); then
  echo "LAYER SMOKE FAILED: $frames layer frames"
  tail -40 "$out/engine.log"
  exit 1
fi
echo "LAYER SMOKE OK: $frames layer frames"
