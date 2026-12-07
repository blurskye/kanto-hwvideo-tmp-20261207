#!/usr/bin/env bash
set -euo pipefail

root=$(cd -- "$(dirname -- "$0")/.." && pwd)
source_dir=${AGENTFOX_ENGINE_SOURCE:-"$root/source"}
if [[ ${AGENTFOX_ENGINE_USE_NIX:-} == 1 && ${AGENTFOX_ENGINE_DEV_SHELL:-} != 1 ]]; then
  exec nix develop "$root/..#engine" \
    --extra-experimental-features 'nix-command flakes' \
    -c "$root/scripts/build.sh" "$@"
fi

case $(uname -s) in
  MINGW* | MSYS*) os=windows ;;
  Darwin) os=macos ;;
  *) os=linux ;;
esac

cd "$source_dir"
source_dir=$PWD
export AGENTFOX_ENGINE_SOURCE="$source_dir"
objdir=${MOZ_OBJDIR:-"$source_dir/objdir"}
state_dir=${MOZBUILD_STATE_PATH:-"$root/.mozbuild"}
export TMPDIR=${AGENTFOX_ENGINE_TMPDIR:-"$root/.tmp"}
# mach is Windows Python there and wants drive paths; MSYS bash takes them too.
if [[ $os == windows ]]; then
  objdir=$(cygpath -m "$objdir")
  state_dir=$(cygpath -m "$state_dir")
  TMPDIR=$(cygpath -m "$TMPDIR")
fi
configure_flags=()
if [[ ${AGENTFOX_ENGINE_DEV_SHELL:-} == 1 ]]; then
  eval "${AGENTFOX_ENGINE_PRE_CONFIGURE:?enter the engine devShell}"
  flags=$(jq -er '.[]' <<<"${AGENTFOX_ENGINE_CONFIGURE_FLAGS:?enter the engine devShell}")
  mapfile -t configure_flags <<< "$flags"
fi
for key in mozilla-api google-location-service-api google-safebrowsing-api; do
  keyfile=${AGENTFOX_ENGINE_KEYDIR:-"$root/keys"}/$key-keyfile
  [[ ! -s $keyfile ]] || configure_flags+=("--with-$key-keyfile=$keyfile")
done
# The nixpkgs hook sets its own state and object directories for its packaged
# build. Keep the persistent builder paths or the caller's explicit overrides.
export MOZ_OBJDIR="$objdir"
export MOZBUILD_STATE_PATH="$state_dir"
mkdir -p "$TMPDIR" "$MOZBUILD_STATE_PATH"
# Toolchains from an earlier Linux mach bootstrap. On Windows and macOS configure finds
# Mozilla's own bootstrap (--enable-bootstrap in mozconfig.windows and mozconfig.macos).
if [[ ${AGENTFOX_ENGINE_DEV_SHELL:-} != 1 && $os == linux ]]; then
  [[ ! -x $MOZBUILD_STATE_PATH/clang/bin/clang ]] || export CC="$MOZBUILD_STATE_PATH/clang/bin/clang"
  [[ ! -x $MOZBUILD_STATE_PATH/clang/bin/clang++ ]] || export CXX="$MOZBUILD_STATE_PATH/clang/bin/clang++"
  [[ ! -x $MOZBUILD_STATE_PATH/cbindgen/cbindgen ]] || export CBINDGEN="$MOZBUILD_STATE_PATH/cbindgen/cbindgen"
  [[ ! -d $MOZBUILD_STATE_PATH/sysroot-x86_64-linux-gnu ]] || configure_flags+=("--with-sysroot=$MOZBUILD_STATE_PATH/sysroot-x86_64-linux-gnu")
  [[ ! -d $MOZBUILD_STATE_PATH/sysroot-wasm32-wasi ]] || configure_flags+=("--with-wasi-sysroot=$MOZBUILD_STATE_PATH/sysroot-wasm32-wasi")
fi

configure() {
  [[ -f "$MOZ_OBJDIR/config.status" ]] || ./mach configure "${configure_flags[@]}"
}

# The directories under BASE that hold the engine program: BASE itself, or each app
# bundle's Contents/MacOS on macOS. The adblock library goes beside the program there.
program_dirs() {
  local app found=0
  if [[ $os != macos ]]; then
    echo "$1"
    return
  fi
  for app in "$1"/*.app; do
    if [[ -d $app/Contents/MacOS ]]; then
      echo "$app/Contents/MacOS"
      found=1
    fi
  done
  if ((! found)); then
    echo "no app bundle under $1" >&2
    return 1
  fi
}

# The adblock library beside every engine program under BASE.
install_adblock() {
  local dirs
  dirs=$(program_dirs "$1")
  mapfile -t dirs <<< "$dirs"
  "$root/scripts/install-adblock.sh" "$MOZ_OBJDIR" "${dirs[@]}"
}

# The engine a smoke runs when AGENTFOX_ENGINE_SMOKE_BINARY names none: the built tree's.
built_program() {
  local dirs
  case $os in
    windows) echo "$MOZ_OBJDIR/dist/bin/agentfox.exe" ;;
    macos)
      dirs=$(program_dirs "$MOZ_OBJDIR/dist")
      echo "${dirs%%$'\n'*}/agentfox"
      ;;
    linux) echo "$MOZ_OBJDIR/dist/bin/agentfox" ;;
  esac
}

case ${1:-check} in
  bootstrap)
    ./mach --no-interactive bootstrap --application-choice=browser
    ;;
  configure)
    rm -f "$MOZ_OBJDIR/config.status"
    ./mach configure "${configure_flags[@]}"
    ;;
  compile)
    # The engine alone, without the adblock library: package adds it.
    configure
    ./mach build
    ;;
  build)
    configure
    shift
    ./mach build "$@"
    if (($# == 0)); then
      # On macOS the built tree runs from its app bundle (dist/*.app), not from dist/bin.
      if [[ $os == macos ]]; then
        install_adblock "$MOZ_OBJDIR/dist"
      else
        install_adblock "$MOZ_OBJDIR/dist/bin"
      fi
    fi
    ;;
  check)
    cargo test --locked --manifest-path "$root/adblock/Cargo.toml"
    node --check "$root/tests/adblock-smoke.mjs"
    node "$root/tests/adblock-smoke.mjs" --unit \
      browser/components/adblock/AgentFoxShieldsPolicy.sys.mjs
    for module in browser/components/adblock/*.sys.mjs remote/webdriver-bidi/modules/root/agentfox/adblock.sys.mjs; do
      node --check "$module"
    done
    node --check "$root/tests/branding-smoke.mjs"
    node --check "$root/tests/bidi-pipe-smoke.mjs"
    node --check "$root/tests/capture-emulation-smoke.mjs"
    node --check "$root/tests/frame-dialog-smoke.mjs"
    node --check "$root/tests/forensic-debug-smoke.mjs"
    node --check "$root/tests/html5-drop-smoke.mjs"
    node --check "$root/tests/live-stream-control-smoke.mjs"
    node --check "$root/tests/native-realm-parity-smoke.mjs"
    node --check "$root/tests/native-worker-parity-smoke.mjs"
    node --check "$root/tests/stealth-tells-smoke.mjs"
    node --check "$root/tests/notification-events-smoke.mjs"
    node --check "$root/tests/tab-workload-stress.mjs"
    node --check "$root/tests/websocket-bidi-smoke.mjs"
    node --check remote/pipe/AgentFoxBiDiPipe.sys.mjs
    node --check remote/components/RemoteAgent.sys.mjs
    node --check remote/shared/js-process-actors/WebDriverWorkerListenerActor.sys.mjs
    node --check remote/shared/js-process-actors/WebDriverWorkerListenerChild.sys.mjs
    node --check remote/shared/js-process-actors/WebDriverWorkerListenerParent.sys.mjs
    node --check remote/webdriver-bidi/WebDriverBiDi.sys.mjs
    node --check remote/webdriver-bidi/modules/root/script.sys.mjs
    node --check remote/webdriver-bidi/modules/root/agentfox/browser.sys.mjs
    node --check remote/webdriver-bidi/modules/root/agentfox/debug.sys.mjs
    node --check remote/webdriver-bidi/modules/root/agentfox/dom.sys.mjs
    node --check remote/webdriver-bidi/modules/root/agentfox/resource.sys.mjs
    node --check remote/webdriver-bidi/modules/windowglobal/agentfox/browser.sys.mjs
    node --check remote/webdriver-bidi/modules/windowglobal/agentfox/debug.sys.mjs
    node --check remote/webdriver-bidi/modules/windowglobal/agentfox/dom.sys.mjs
    node --check testing/mochitest/tests/SimpleTest/EventUtils.js
    "$root/tests/no-debugger-check.sh" "$source_dir"
    configure
    shift || true
    if (($#)); then
      ./mach build "$@"
    else
      ./mach build \
        pre-export \
        export \
        remote/pipe/Unified_cpp_remote_pipe0.o \
        docshell/base/Unified_cpp_docshell_base0.o \
        dom/base/nsGlobalWindowInner.o \
        dom/base/Unified_cpp_dom_base1.o \
        dom/bindings/UnifiedBindings1.o \
        dom/bindings/UnifiedBindings4.o \
        dom/workers/Unified_cpp_dom_workers0.o \
        dom/workers/Unified_cpp_dom_workers1.o \
        layout/base/Unified_cpp_layout_base0.o \
        toolkit/components/alerts/Unified_cpp_components_alerts0.o
    fi
    ;;
  package)
    configure
    ./mach package
    # Into the staged package (dist/agentfox), which every system's archive is made from.
    install_adblock "$MOZ_OBJDIR/dist/agentfox"
    ;;
  smoke)
    shift
    if ((! $#)); then
      set -- branding bidi-pipe forensic-debug live-stream-control notification-events adblock
    fi
    browser=${AGENTFOX_ENGINE_SMOKE_BINARY:-}
    if [[ -z $browser ]]; then browser=$(built_program); fi
    rc=0
    for test; do
      case "$test" in
        branding|bidi-pipe|forensic-debug|live-stream-control|notification-events|native-realm-parity|websocket-bidi|adblock|stealth-tells|html5-drop|view)
          printf '\n=== smoke: %s ===\n' "$test"
          status=0
          node "$root/tests/$test-smoke.mjs" "$browser" || status=$?
          printf 'SMOKE %s EXIT=%s\n' "$test" "$status"
          if ((status != 0)); then rc=1; fi
          ;;
        *)
          printf 'Unknown smoke suite: %s\n' "$test" >&2
          rc=1
          ;;
      esac
    done
    exit "$rc"
    ;;
  *)
    echo "usage: $0 {bootstrap|configure|check [targets...]|compile|build [targets...]|package|smoke [suites...]}" >&2
    exit 2
    ;;
esac
