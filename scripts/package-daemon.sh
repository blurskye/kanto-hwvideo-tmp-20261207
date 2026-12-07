#!/usr/bin/env bash
# Package the daemon for Linux: kanto-daemon with its web assets, its own libraries (lib/),
# the notices (share/licenses/) and the browser (browser/), every program set to the
# standard loader and its own folder, and checked to run on glibc 2.31 or newer with only
# the OS and the GPU driver beside it. Prints the package folder.
#
# Usage: package-daemon.sh [--local] [--browser DIR] [--manifest-writer DAEMON]
#                          [existing-production-web-bundle-directory]
#   --local            for this machine only: the daemon keeps the build's loader and
#                      library paths, and nothing is checked for other systems
#   --browser DIR      a browser folder already made; otherwise scripts/package-browser.sh
#                      makes one from KANTO_AGENTFOX_ENGINE_ARCHIVE (the engine job's
#                      archive), KANTO_AGENTFOX_BIN (agentfox, built in the compat shell)
#                      and KANTO_BROWSER_ARCH (x86_64, the default, or aarch64)
#   --manifest-writer  a production kanto-daemon of this revision that runs here, to write
#                      bundle.json when neither the packaged daemon nor the bundle's server
#                      can (an aarch64 package made on x86_64)
# ORT_LIB_PATH is the folder with the ONNX Runtime (libonnxruntime.so.1) the daemon was
# built against; its LICENSE and ThirdPartyNotices.txt are taken from the folder above it.
# CARGO_BUILD_TARGET, when set, is the target the daemon is built for (the host otherwise).
set -euo pipefail
export LC_ALL=C
usage() {
  echo 'Usage: package-daemon.sh [--local] [--browser DIR] [--manifest-writer DAEMON] [existing-production-web-bundle-directory]' >&2
  exit 2
}
local_only=0
browser=
writer=
while [[ $# -gt 0 ]]; do
  case $1 in
    --local) local_only=1; shift ;;
    --browser) [[ $# -ge 2 && -d $2 && ! -L $2 ]] || usage; browser=$(realpath "$2"); shift 2 ;;
    --manifest-writer) [[ $# -ge 2 && -f $2 ]] || usage; writer=$(realpath "$2"); shift 2 ;;
    --*) usage ;;
    *) break ;;
  esac
done
[[ $# -le 1 ]] || usage
root=$(cd "$(dirname "$0")/.." && pwd)
if [[ $# == 1 ]]; then
  bundle=$(realpath "$1")
else
  cd "$root"
  dx=$(python3 -B scripts/dioxus_cli.py)
  cache=$(cargo metadata --locked --offline --format-version 1 --no-deps | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
  export CARGO_TARGET_DIR="$cache"
  mkdir -p "$cache"
  # Hold the lock until both the executable and the assets have been copied.
  exec {bundle_lock}>"$cache/daemon-package.lock"
  python3 -c 'import fcntl; fcntl.flock(3, fcntl.LOCK_EX)' 3>&"$bundle_lock"
  echo "Reusing daemon build cache: $cache" >&2
  # ort-sys links the ONNX Runtime in ORT_LIB_PATH statically unless told otherwise, and
  # Microsoft's release has only the shared library.
  if [[ -n ${ORT_LIB_PATH:-} ]]; then export ORT_PREFER_DYNAMIC_LINK=1; fi
  # dx builds the server for the host unless @server names the target (CARGO_BUILD_TARGET
  # does not reach it).
  "$dx" build --package kanto-web --platform web --renderer web --release --profile daemon \
    --frozen --fullstack true --force-sequential --codesign false --session-cache-dir "$cache/daemon-session" \
    @server --platform server --renderer server --target "${CARGO_BUILD_TARGET:-$(rustc -vV | sed -n 's/^host: //p')}" >&2
  bundle="$cache/dx/kanto-web/release/web"
fi
[[ -f "$bundle/server" && -d "$bundle/public" && ! -L "$bundle/public" ]] ||
  { echo 'Production bundle must contain server and an unlinked public directory.' >&2; exit 1; }
mkdir -p "$root/target/daemon-packages"
out=$(mktemp -d "$root/target/daemon-packages/kanto-daemon.XXXXXX")
trap 'status=$?; if (( status != 0 )); then rm -rf -- "$out"; fi' EXIT
cp --reflink=auto "$bundle/server" "$out/kanto-daemon"
cp -R "$bundle/public" "$out/public"
if [[ -n ${bundle_lock:-} ]]; then exec {bundle_lock}>&-; fi
licenses="$out/share/licenses"
mkdir -p "$licenses"
# QuickJS is linked into the daemon itself, so its notice ships with it.
cp "$root/licenses/quickjs.txt" "$licenses/quickjs.txt"
# Include the license for the provider icons embedded in the binary.
cp "$root/backend/api/src/providers/LICENSE-Lobe-Icons" "$licenses/lobe-icons.txt"
# SDK is a separate opt-in helper installation.
mkdir -p "$out/providers/claude_agent_sdk"
for sdk_file in bridge.py install.py release.txt requirements.txt requirements.lock README.md; do
  cp "$root/backend/runtime/src/providers/adapters/claude/agent_sdk/$sdk_file" "$out/providers/claude_agent_sdk/$sdk_file"
done
patcher=${PATCHELF:-patchelf}
clean_loader=(env -u LD_LIBRARY_PATH -u LD_PRELOAD -u LD_AUDIT -u LD_TRACE_LOADED_OBJECTS)
# The ONNX Runtime the embeddings use ships beside the daemon, one plain file.
if grep -Fxq 'libonnxruntime.so.1' < <("$patcher" --print-needed "$out/kanto-daemon"); then
  ort=${ORT_LIB_PATH:+$ORT_LIB_PATH/libonnxruntime.so.1}
  [[ -n $ort && -f $ort ]] ||
    { echo 'Set ORT_LIB_PATH to the folder with the libonnxruntime.so.1 the daemon was built against.' >&2; exit 1; }
  mkdir -p "$out/lib"
  cp --dereference "$ort" "$out/lib/libonnxruntime.so.1"
  chmod 0644 "$out/lib/libonnxruntime.so.1"
  ort_home=$(dirname "$(realpath "$ORT_LIB_PATH")")
  if [[ -f $ort_home/LICENSE ]]; then
    mkdir -p "$licenses/onnxruntime"
    cp "$ort_home/LICENSE" "$licenses/onnxruntime/LICENSE"
    if [[ -f $ort_home/ThirdPartyNotices.txt ]]; then
      cp "$ort_home/ThirdPartyNotices.txt" "$licenses/onnxruntime/ThirdPartyNotices.txt"
    fi
  elif (( ! local_only )); then
    echo "The ONNX Runtime ships with its notices; put LICENSE in $ort_home." >&2
    exit 1
  fi
fi
if (( local_only )); then
  # This machine's loader stays; only the store's library folders are kept, after lib/.
  rpath=$("$patcher" --print-rpath "$out/kanto-daemon" | python3 -c 'from pathlib import Path; import sys; print(":".join(p for p in sys.stdin.read().strip().split(":") if p.startswith("/nix/store/") and Path(p).resolve().is_relative_to("/nix/store")))')
  "$patcher" --set-rpath "\$ORIGIN/lib${rpath:+:$rpath}" "$out/kanto-daemon"
else
  "$patcher" --set-interpreter "$(python3 -B "$root/scripts/package_libraries.py" loader "$out/kanto-daemon")" "$out/kanto-daemon"
  if [[ -d $out/lib ]]; then
    # shellcheck disable=SC2016 # the loader expands $ORIGIN
    "$patcher" --set-rpath '$ORIGIN/lib' "$out/kanto-daemon"
  else
    "$patcher" --remove-rpath "$out/kanto-daemon"
  fi
fi
if [[ -n $browser ]]; then
  cp -R "$browser" "$out/browser"
else
  bash "$root/scripts/package-browser.sh" "$out" >&2
fi
[[ -d $out/browser ]] || { echo 'package-browser.sh made no browser/ folder.' >&2; exit 1; }
if (( ! local_only )); then
  report="$out/runtime-dependencies.txt"
  {
    echo 'Kanto daemon package. Every program uses the standard loader and needs glibc 2.31 or'
    echo 'newer; everything below that is not in the package comes from the OS or the GPU driver.'
    echo 'Each file of browser/, with its version and license, is in browser/runtime-dependencies.txt.'
    echo
  } > "$report"
  machine=$(python3 -B "$root/scripts/package_libraries.py" check "$out" --report "$report")
  echo "Checked the package for $machine." >&2
fi
python3 -B - "$root/scripts" "$out" <<'PYCODE'
from pathlib import Path
import sys

scripts, package = map(Path, sys.argv[1:])
sys.path.insert(0, str(scripts))
from managed_api_version import managed_api_version

source = (scripts / "install-user-daemon.py").read_text()
dependencies = (scripts / "package_dependencies.py").read_text()
imports = """from package_dependencies import (
    LOADER_VARIABLES, check_dependencies, check_loader, clean_loader_environment,
)"""
if source.count(imports) != 1:
    raise SystemExit("Installer dependency import changed.")
source = source.replace(imports, dependencies[dependencies.index("LOADER_VARIABLES ="):])
version_import = "from managed_api_version import managed_api_version"
if source.count(version_import) != 1:
    raise SystemExit("Installer version import changed.")
source = source.replace(version_import, f"def managed_api_version(*_):\n    return {managed_api_version(scripts.parent)}")
installer = package / "install-user-daemon.py"
installer.write_text(source)
installer.chmod(0o755)
PYCODE
# Any daemon of this revision that runs here writes the manifest of the package's own.
writers=("$out/kanto-daemon" "$bundle/server")
if [[ -n $writer ]]; then writers=("$writer"); fi
errors=
for candidate in "${writers[@]}"; do
  if error=$("${clean_loader[@]}" "$candidate" --write-package-manifest "$out" 2>&1 >/dev/null); then
    break
  fi
  errors+="$candidate: $error"$'\n'
done
[[ -f $out/bundle.json ]] ||
  { printf 'Nothing here could write bundle.json; pass --manifest-writer.\n%s' "$errors" >&2; exit 1; }
echo "Packaged $(find "$out" -type f | wc -l) files." >&2
printf '%s\n' "$out"
