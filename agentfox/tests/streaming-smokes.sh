#!/usr/bin/env bash
# The stealth and parity smokes with the live picture stream on, as Kanto runs
# the engine: every engine these smokes launch finds AGENTFOX_VIDEO_SOCKET and
# streams its largest window while the checks run. stream-invisibility runs the
# page-invisibility checks headed under a private Wayland display and fails
# unless pictures arrived during them.
#
# usage: streaming-smokes.sh ENGINE_BROWSER AGENTFOX_BIN OUTPUT_DIR
# AGENTFOX_FFMPEG_LIB names a directory with libavcodec for the engine's
# encoder: h264_vaapi when a render node works, else libopenh264. Every
# greeting must say how pictures reach the encoder; AGENTFOX_EXPECT_PATH
# (dmabuf, iosurface, d3d11 or readback), when set, is the way the last one
# must take.
set -uo pipefail
(($# == 3)) || { echo "usage: $0 ENGINE_BROWSER AGENTFOX_BIN OUTPUT_DIR" >&2; exit 2; }
browser=$(realpath "$1")
agent=$(realpath "$2")
out=$(realpath -m "$3")
here=$(cd -- "$(dirname -- "$0")" && pwd)
root=$(cd -- "$here/.." && pwd)
mkdir -p "$out"
[[ -x $browser && -x $agent ]] || { echo "missing engine or agentfox binary" >&2; exit 1; }

runtime=$(mktemp -d /tmp/afs.XXXXXX)
chmod 0700 "$runtime"
socket=$runtime/video.sock
pids=()
cleanup() {
  for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || :; done
  for pid in "${pids[@]}"; do wait "$pid" 2>/dev/null || :; done
  rm -rf -- "$runtime"
}
trap cleanup EXIT

python3 -I "$here/stream-relay.py" "$socket" "$out/stream-report.json" &
pids+=($!)
for ((i = 0; i < 50; i++)); do [[ -S $socket ]] && break; sleep 0.1; done
[[ -S $socket ]] || { echo "the relay did not start" >&2; exit 1; }

# Headed checks need a display: a private headless Wayland compositor.
export XDG_RUNTIME_DIR=$runtime WAYLAND_DISPLAY=streaming-smoke GDK_BACKEND=wayland MOZ_ENABLE_WAYLAND=1
unset MOZ_HEADLESS DISPLAY
weston --backend=headless --renderer=pixman --socket="$WAYLAND_DISPLAY" \
  --width=1920 --height=1080 --no-config --idle-time=0 --log="$out/weston.log" &
pids+=($!)
for ((i = 0; i < 60; i++)); do [[ -S $runtime/$WAYLAND_DISPLAY ]] && break; sleep 0.1; done
[[ -S $runtime/$WAYLAND_DISPLAY ]] || { tail -40 "$out/weston.log" >&2; exit 1; }

export AGENTFOX_VIDEO_SOCKET=$socket AGENTFOX_BIN=$agent AGENTFOX_ENGINE_BROWSER=$browser
if [[ -n ${AGENTFOX_FFMPEG_LIB:-} ]]; then
  export LD_LIBRARY_PATH=$AGENTFOX_FFMPEG_LIB${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}
fi

frames() { python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["frames"])' "${1:-$out/stream-report.json}"; }

status=0
run() {
  local name=$1 result=0
  shift
  printf '\n=== %s (streaming) ===\n' "$name"
  (cd "$root" && timeout --kill-after=15s 12m "$@") > "$out/$name.log" 2>&1 || result=$?
  if ((result == 0)); then
    tail -15 "$out/$name.log"
  else
    # Without the shell trace, which otherwise fills the tail with cleanup.
    grep -v '^+' "$out/$name.log" | tail -60
  fi
  printf 'SMOKE %s-streaming EXIT=%s\n' "$name" "$result"
  ((result == 0)) || status=1
}

before=$(frames)
run stream-invisibility env AGENTFOX_SMOKE_RENDER_MODE=headed node tests/page-invisibility-smoke.mjs "$browser"
after=$(frames)
printf 'stream-invisibility pictures during the checks: %s\n' "$((after - before))"
if ((after - before < 10)); then
  echo "SMOKE stream-invisibility-pictures EXIT=1 (the tab was not streamed)"
  status=1
else
  echo "SMOKE stream-invisibility-pictures EXIT=0"
fi
run page-invisibility node tests/page-invisibility-smoke.mjs "$browser"
# These two compare against Weston's GL renderer on a real GPU and refuse
# software GL, so a machine without a render node cannot run them.
if compgen -G '/dev/dri/renderD*' >/dev/null && [[ -n ${AGENTFOX_WESTON:-} && -n ${AGENTFOX_GL_LIBRARY_PATH:-} ]]; then
  run render-parity node tests/render-parity-smoke.mjs "$browser"
  run native-capture-emulation node tests/native-capture-emulation-smoke.mjs "$browser"
else
  echo 'SMOKE render-parity-streaming SKIP (no GPU render node, AGENTFOX_WESTON or AGENTFOX_GL_LIBRARY_PATH)'
  echo 'SMOKE native-capture-emulation-streaming SKIP (no GPU render node, AGENTFOX_WESTON or AGENTFOX_GL_LIBRARY_PATH)'
fi
run stealth-tells node engine/tests/stealth-tells-smoke.mjs "$browser" --headed
run view node engine/tests/view-smoke.mjs "$browser" --headed
run network-isolation bash -x tests/network-isolation-smoke.sh
# The same checks without the stream, to tell a streaming effect from the machine.
run network-isolation-unstreamed env -u AGENTFOX_VIDEO_SOCKET bash -x tests/network-isolation-smoke.sh
kill "${pids[0]}" 2>/dev/null || :
wait "${pids[0]}" 2>/dev/null || :
cat "$out/stream-report.json"

# How pictures reached the encoder, as the engine's greetings say (contract ZC1).
if python3 -I - "$out/stream-report.json" "${AGENTFOX_EXPECT_PATH:-}" <<'EOF'; then
import json, sys

report, expect = json.load(open(sys.argv[1])), sys.argv[2]
problems = []
encoders = [e for e in report["encoders"] if e.get("name") not in (None, "layers")]
for encoder in encoders:
    copies = encoder.get("copies")
    kind = "hardware" if encoder["hardware"] else "software"
    if copies:
        convert = ", colours converted on the CPU" if copies["cpu_convert"] else ""
        print(
            f"stream path: {encoder['name']} ({kind}) by {copies['path']}: "
            f"{copies['gpu_passes']} GPU passes, {copies['cpu_copies']} CPU copies{convert}"
        )
    else:
        problems.append(f"{encoder['name']} did not say how pictures reach it")
    if encoder["name"] == "libx264":
        problems.append("libx264 encoded; the software encoder is OpenH264")
for error in report["errors"]:
    print(f"engine said: {error}")
if not encoders:
    problems.append("no encoder greeted")
elif expect:
    last = (encoders[-1].get("copies") or {}).get("path")
    if last != expect:
        problems.append(f"pictures went by {last}, not {expect}")
for problem in problems:
    print(f"problem: {problem}")
sys.exit(1 if problems else 0)
EOF
  echo "SMOKE stream-path EXIT=0"
else
  echo "SMOKE stream-path EXIT=1"
  status=1
fi

# The same page checks while the engine sends the page as layers (engine patch 0025),
# through the prefs Kanto's launcher sets for it.
layer_socket=$runtime/layers.sock
STREAM_RELAY_LAYERS=1 python3 -I "$here/stream-relay.py" "$layer_socket" "$out/layer-report.json" &
pids+=($!)
for ((i = 0; i < 50; i++)); do [[ -S $layer_socket ]] && break; sleep 0.1; done
if [[ -S $layer_socket ]]; then
  export AGENTFOX_VIDEO_SOCKET=$layer_socket AGENTFOX_VIDEO_LAYERS=1
  before=$(frames "$out/layer-report.json")
  run stream-invisibility-layers env AGENTFOX_SMOKE_RENDER_MODE=headed node tests/page-invisibility-smoke.mjs "$browser"
  after=$(frames "$out/layer-report.json")
  printf 'stream-invisibility-layers frames during the checks: %s\n' "$((after - before))"
  if ((after - before < 10)); then
    echo "SMOKE stream-invisibility-layers-frames EXIT=1 (no layer frames arrived)"
    status=1
  else
    echo "SMOKE stream-invisibility-layers-frames EXIT=0"
  fi
  run stealth-tells-layers node engine/tests/stealth-tells-smoke.mjs "$browser" --headed
  run view-layers node engine/tests/view-smoke.mjs "$browser" --headed
  # The Windows and macOS runners' layer check, proven here first.
  run runner-layer-smoke bash engine/scripts/runner-layer-smoke.sh "$browser" "$out/runner-layers"
  kill "${pids[-1]}" 2>/dev/null || :
  wait "${pids[-1]}" 2>/dev/null || :
  cat "$out/layer-report.json"
else
  echo "SMOKE stream-invisibility-layers EXIT=1 (the layer relay did not start)"
  status=1
fi
exit "$status"
