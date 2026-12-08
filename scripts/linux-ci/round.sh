#!/usr/bin/env bash
# The Linux round's cargo, package and runner steps on GitHub's runners (linux.yml): the
# builder's release round (the tests, the glibc 2.31 programs, the desktop app folders and
# both daemon packages with browser/ inside) split into jobs that fit in 6 hours, and the
# package's checks. Every step runs; one that needs another's output is skipped when that
# one failed. A step's output goes to the job log (folded) and OUT/report/round.log, its
# "STEP name EXIT=n" line to OUT/report/steps.txt and a row to the job summary.
# Exit 1 when a step failed.
#
# usage: round.sh lock OUT                          settle Cargo.lock (OUT/Cargo.lock)
#        round.sh frb OUT                           the phone app's FRB glue, regenerated with the
#                                                   pinned codegen (OUT/frb, laid out as the checkout)
#        round.sh tests core|runtime|server|browser|ui OUT
#        round.sh programs ARCH OUT                 agentfox, the latency and input tools,
#                                                   hwprobe (OUT/bins-ARCH.tar)
#        round.sh desktop ARCH OUT                  the desktop app's folder (OUT/app-ARCH.tar)
#        round.sh daemon ARCH OUT                   kanto-web's server and web assets
#                                                   (OUT/web-ARCH.tar)
#        round.sh package ARCH OUT ENGINE BINS WEB [WRITER]
#                                                   the daemon package (OUT/pkg-ARCH.tar)
#        round.sh proof ARCH OUT PACKAGE BINS IMAGE bundle_check.sh in IMAGE
#        round.sh host ARCH OUT PACKAGE BINS [APP]  the package's checks on this runner
# OUT is outside the checkout. The nix-using jobs run in the Kanto flake's linux shell
# (tests) or linux-compat shell (programs and packages), as on the builder.
set -uo pipefail
export LC_ALL=C PYTHONUNBUFFERED=1
# The Nix install step points TMPDIR at the runner's _temp. nix develop makes its folder under
# it, and with that prefix the runtime's per-run SSH agent socket in a test's data folder is
# longer than a socket path may be ("path must be shorter than SUN_LEN"). /tmp, as on the builder.
export TMPDIR=/tmp
unset KANTO_DATA_DIR
repo=$(cd "$(dirname "$0")/../.." && pwd)
here=$repo/scripts/linux-ci
cd "$repo" || exit 2
usage() {
  sed -n '/^# usage:/,/^# OUT is/p' "$0" | sed '$d' >&2
  exit 2
}

if [[ ${1:-} == web-bundle ]]; then
  # The daemon build of package-daemon.sh (keep the two in step), run in the compat shell
  # with CARGO_BUILD_TARGET and ORT_LIB_PATH set: kanto-web's server and its web assets in
  # target/dx/kanto-web/release/web.
  dx=$(python3 -B scripts/dioxus_cli.py) || exit 1
  # ort-sys links the ONNX Runtime in ORT_LIB_PATH statically unless told otherwise, and
  # Microsoft's release has only the shared library.
  export ORT_PREFER_DYNAMIC_LINK=1
  # dx builds the server for the host unless @server names the target (CARGO_BUILD_TARGET
  # does not reach it).
  exec "$dx" build --package kanto-web --platform web --renderer web --release --profile daemon \
    --frozen --fullstack true --force-sequential --codesign false \
    --session-cache-dir "$repo/target/daemon-session" \
    @server --platform server --renderer server --target "$CARGO_BUILD_TARGET"
fi

(($# >= 2)) || usage
job=$1
shift
case $job in
  lock) (($# == 1)) || usage; out=$1 title=lock ;;
  frb) (($# == 1)) || usage; out=$1 title="FRB glue" ;;
  tests) (($# == 2)) || usage; group=$1 out=$2 title="tests: $group" ;;
  programs | desktop | daemon) (($# == 2)) || usage; arch=$1 out=$2 title="$job: $arch" ;;
  package) (($# == 5 || $# == 6)) || usage; arch=$1 out=$2 engine=$3 bins=$4 web=$5 writer=${6:-}
    title="package: $arch" ;;
  proof) (($# == 5)) || usage; arch=$1 out=$2 pkg=$3 bins=$4 image=$5 title="proof: $arch, $image" ;;
  host) (($# == 4 || $# == 5)) || usage; arch=$1 out=$2 pkg=$3 bins=$4 app=${5:-}
    title="checks on the runner: $arch" ;;
  *) usage ;;
esac
case ${arch:-x86_64} in
  x86_64 | aarch64) ;;
  *) usage ;;
esac
triple=${arch:-x86_64}-unknown-linux-gnu
rel=target/$triple/release
mkdir -p "$out/report" "$out/shells"
out=$(realpath "$out")
report=$out/report
log=$report/round.log
steps=$report/steps.txt
table=$report/table.md
summary=${GITHUB_STEP_SUMMARY:-/dev/null}
shells=$out/shells
failed=0
# A step's exit code that is not a failure here, and why: "CODE:reason".
tolerate=

step() {
  local name=$1 limit=$2 start=$SECONDS code note=
  shift 2
  # In a flake shell: timeout runs programs, not functions.
  case $1 in
    linux) set -- nix develop "$shells/linux" -c "${@:2}" ;;
    compat) set -- nix develop "$shells/linux-compat" -c "${@:2}" ;;
  esac
  printf '\n=== %s ===\n' "$name" >> "$log"
  echo "::group::$name"
  timeout --kill-after=45s "$limit" "$@" 2>&1 | tee -a "$log"
  code=${PIPESTATUS[0]}
  echo "::endgroup::"
  if ((code != 0)); then
    if [[ -n $tolerate && $code == "${tolerate%%:*}" ]]; then
      note=" (${tolerate#*:})"
    else
      failed=1
      echo "::error::$name failed (exit $code)"
    fi
  fi
  printf 'STEP %s EXIT=%s%s\n' "$name" "$code" "$note" | tee -a "$log" "$steps"
  printf '|%s|%s%s|%s|\n' "$name" "$code" "$note" "$(((SECONDS - start) / 60))" >> "$table"
}
ok() { grep -qx "STEP $1 EXIT=0" "$steps" 2> /dev/null; }
skip() {
  printf 'STEP %s SKIPPED (%s)\n' "$1" "$2" | tee -a "$log" "$steps"
  printf '|%s|skipped: %s||\n' "$1" "$2" >> "$table"
}
# The flake's shells, evaluated once per job and kept as profiles.
shell() {
  local attr=$1
  step "shell-$attr" 90m nix develop ".#$attr" --profile "$shells/$attr" -c true
}
# A folder of OUT as one tarball for upload-artifact, which keeps neither modes nor links.
pack() {
  if [[ -d $out/$1 ]]; then tar -C "$out" -cf "$out/$1.tar" "$1"; fi
}
finish() {
  {
    echo "### $title"
    echo '|step|exit|minutes|'
    echo '|---|---|---|'
    cat "$table" 2> /dev/null
  } >> "$summary"
  echo "Steps:"
  cat "$steps" 2> /dev/null
  exit "$failed"
}

tests_core() {
  step fmt 15m linux cargo fmt --all --check
  step contracts 45m linux cargo test --locked --no-fail-fast -p kanto-contracts
  step platform 45m linux cargo test --locked --no-fail-fast -p kanto-platform --features installation
  step video-pure 30m linux cargo check --locked -p kanto-video -p kanto-live
  step video 60m linux cargo test --locked --no-fail-fast -p kanto-video --features decode
  step video-hw 60m linux cargo test --locked --no-fail-fast -p kanto-video --features vaapi,encode
  step live 45m linux cargo test --locked --no-fail-fast -p kanto-live
  step live-native 60m linux cargo test --locked --no-fail-fast -p kanto-live --features native
  step wasm-live 30m linux cargo check --locked -p kanto-live -p kanto-video --target wasm32-unknown-unknown
  step client 60m linux cargo test --locked --no-fail-fast -p kanto-client \
    --features native-client,in-process-client,live-browser,local-client
  step cli 60m linux cargo test --locked --no-fail-fast -p kanto-cli
}
tests_runtime() {
  step runtime 330m linux cargo test --locked --no-fail-fast -p kanto-runtime --lib -- --test-threads=8
}
tests_server() {
  step api 150m linux cargo test --locked --no-fail-fast -p kanto-api --features server -- --test-threads=4
  step daemon 150m linux cargo test --locked --no-fail-fast -p kanto-daemon --features iroh
}
tests_browser() {
  # The engine's adblock core writes a frame; agentfox's daemon-side tests read it.
  step adblock 60m linux env AFAB_TEST_FRAME="$report/afab-frame.bin" \
    cargo test --locked --manifest-path agentfox/engine/adblock/Cargo.toml
  step agentfox 60m linux env AFAB_TEST_FRAME="$report/afab-frame.bin" \
    cargo test --locked --no-fail-fast -p agentfox
  step agentfox-clippy 60m linux cargo clippy --locked -p agentfox --all-targets -- -D warnings
  step launch-clippy 90m linux cargo clippy --locked -p kanto-browser-input -p kanto-browser-latency \
    -p kanto-platform --features kanto-platform/installation -- -D warnings
  step latency-tool 40m linux cargo test --locked --no-fail-fast -p kanto-browser-latency
  step browser-input 40m linux cargo test --locked --no-fail-fast -p kanto-browser-input
  step python 30m linux python3 -B -m unittest discover -s scripts/tests -v
}
tests_ui() {
  step ui-server 90m linux cargo test --locked --no-fail-fast -p kanto-ui --features server --lib -- --test-threads=4
  step ui-appearance 60m linux cargo test --locked --no-fail-fast -p kanto-ui appearance
  step ui-check 60m linux cargo check --locked -p kanto-ui --all-targets
  step ui-wasm 60m linux cargo check --locked -p kanto-ui --target wasm32-unknown-unknown
  step desktop-native 120m linux cargo test --locked --no-fail-fast -p kanto-desktop-native
  step mobile-bridge 60m linux cargo test --locked --no-fail-fast -p kanto-mobile-bridge
  step gpui 90m linux cargo test --locked --no-fail-fast -p gpui --lib
}

case $job in
  lock)
    # The packaging and engine checks that need no build (lane L2's list).
    step static 10m bash -c 'shellcheck scripts/tests/bundle_check.sh &&
      node --check agentfox/engine/tests/ml-off-smoke.mjs &&
      python3 -m py_compile scripts/tests/bundle_probe.py agentfox/compat/runtime/assemble.py \
        agentfox/compat/runtime/check.py agentfox/engine/scripts/check-package.py'
    shell linux
    # D's blade-graphics path patch and A's rustc-hash shim: settle the lock (not --locked).
    step lock 30m linux bash -c 'cargo metadata --format-version 1 > /dev/null'
    cp Cargo.lock "$out/Cargo.lock"
    if git diff --quiet -- Cargo.lock; then
      echo "Cargo.lock: settled as committed" | tee -a "$log"
    else
      git diff -- Cargo.lock > "$report/lock.diff"
      echo "::notice::Cargo.lock changed when settled; every job uses the settled one (report/lock.diff)"
    fi
    ;;
  frb)
    shell linux
    # build.nix keeps the codegen in its flutter shell, beside an Android SDK this job never
    # needs, so that shell's own codegen and Flutter (the pinned ones) come in on PATH.
    export FRB_EXPR='
      let
        shell = (builtins.getFlake (toString ./.)).devShells.x86_64-linux.flutter;
        pick = name: builtins.head (builtins.filter (p: (p.pname or "") == name) shell.nativeBuildInputs);
      in
      [ (pick "flutter_rust_bridge_codegen") (pick "flutter-wrapped") ]'
    export FRB_TOOLS=$out/frb-tools.txt FRB_OUT=$out/frb FRB_REPORT=$report
    # shellcheck disable=SC2016 # expanded by the step's bash
    step frb-tools 30m bash -c 'set -o pipefail
      nix build --impure --no-link --print-out-paths --expr "$FRB_EXPR" | tee "$FRB_TOOLS"'
    FRB_PATH=$(sed 's|$|/bin|' "$FRB_TOOLS" 2> /dev/null | paste -sd:)
    export FRB_PATH
    if ok frb-tools; then
      # pubspec.yaml and mobile_bridge's Cargo.toml pin =2.12.0.
      # shellcheck disable=SC2016 # expanded by the step's bash
      step frb-version 5m linux bash -c 'PATH=$FRB_PATH:$PATH
        version=$(flutter_rust_bridge_codegen --version) || exit 1
        echo "$version"
        [[ $version =~ (^|[[:space:]])2\.12\.0$ ]] ||
          { echo "::error::flutter_rust_bridge_codegen is not 2.12.0, the version the app and the bridge pin"; exit 1; }'
    else
      skip frb-version "no codegen"
    fi
    if ok frb-version; then
      # As tool/build-apk.sh runs it: CARGO_MANIFEST_DIR makes the codegen read the bridge's
      # sources directly instead of running cargo-expand.
      # shellcheck disable=SC2016 # expanded by the step's bash
      step frb-generate 30m linux bash -c 'PATH=$FRB_PATH:$PATH
        cd frontends/native/mobile && flutter pub get &&
          CARGO_MANIFEST_DIR=$(cd ../mobile_bridge && pwd) flutter_rust_bridge_codegen generate'
    else
      skip frb-generate "no 2.12.0 codegen"
    fi
    if ok frb-generate; then
      # K's live text call is there; the removed chat background's function and settings are not.
      # shellcheck disable=SC2016 # expanded by the step's bash
      step frb-check 5m bash -c '
        rs=frontends/native/mobile_bridge/src/frb_generated.rs dart=frontends/native/mobile/lib/src/rust
        status=0
        grep -q phone_live_text "$rs" || { echo "$rs: no phone_live_text"; status=1; }
        grep -q "phoneLiveText(" "$dart/api.dart" || { echo "$dart/api.dart: no phoneLiveText"; status=1; }
        grep -q "\"phone_live_text\"" "$dart/frb_generated.dart" ||
          { echo "$dart/frb_generated.dart: no phone_live_text"; status=1; }
        if grep -n -E "background_?[Ff]rame|background_?[Oo]pacity|background_?[Ee]ffect" "$rs" "$dart"/*.dart; then
          echo "the chat background is still in the glue (above)"
          status=1
        fi
        exit "$status"'
      # The three files, and any other the codegen changed, so the glue stays whole.
      # shellcheck disable=SC2016 # expanded by the step's bash
      step frb-collect 5m bash -c '
        set -e
        files=(frontends/native/mobile_bridge/src/frb_generated.rs frontends/native/mobile/lib/src/rust/api.dart
          frontends/native/mobile/lib/src/rust/frb_generated.dart)
        while IFS= read -r path; do
          [[ " ${files[*]} " == *" $path "* ]] || files+=("$path")
        done < <(git status --porcelain --untracked-files=all -- frontends/native/mobile_bridge/src \
          frontends/native/mobile/lib/src/rust | cut -c4-)
        for path in "${files[@]}"; do
          [[ -f $path ]] || { echo "::warning::the codegen removed $path"; continue; }
          mkdir -p "$FRB_OUT/$(dirname "$path")"
          cp "$path" "$FRB_OUT/$path"
        done
        printf "%s\n" "${files[@]}" | tee "$FRB_REPORT/frb-files.txt"
        git diff --stat -- "${files[@]}" | tee "$FRB_REPORT/frb-diff.stat"'
    fi
    ;;
  tests)
    case $group in
      core | runtime | server | browser | ui) ;;
      *) usage ;;
    esac
    shell linux
    case $group in
      ui | browser)
        # The shared UI's Tailwind sheet is a build output (gitignored; dx writes it in a web
        # build, and the builder's tree keeps one). kanto-ui's asset! and include_str! and the
        # layout check read it, so it is made the way dx 0.7 makes it: the shell's Tailwind
        # (the CLI dx fetches) in the web app's folder, with its Dioxus.toml input and output.
        step tailwind 10m linux bash -c 'cd frontends/graphical/web &&
          "$TAILWIND" --input ../shared/input.css --output ../shared/assets/tailwind.css'
        ;;
    esac
    "tests_$group"
    ;;
  programs)
    shell linux-compat
    # The input tool alone stays pure-Rust Wayland, so it builds on its own.
    step agentfox 150m compat cargo build --locked --release --target "$triple" -p agentfox -p kanto-browser-latency
    step input 60m compat cargo build --locked --release --target "$triple" -p kanto-browser-input
    step hwprobe 60m compat cargo build --locked --release --target "$triple" -p kanto-video \
      --features vaapi,encode --example hwprobe
    bins=$out/bins-$arch
    mkdir -p "$bins"
    for file in agentfox kanto-browser-latency kanto-browser-input examples/hwprobe; do
      if [[ -f $rel/$file ]]; then cp "$rel/$file" "$bins/"; fi
    done
    step inventory 15m bash "$here/inventory.sh" "$report" "bins-$arch" "$bins"
    pack "bins-$arch"
    ;;
  desktop)
    shell linux-compat
    step desktop-runtime 90m nix build --out-link "$out/desktop-runtime-$arch" ".#desktop-runtime-$arch"
    # GPUI turns on the system libwayland, so the app builds on its own.
    step desktop 330m compat cargo build --locked --release --target "$triple" -p kanto-desktop-native
    if [[ -f $rel/kanto-desktop-native ]] && ok desktop-runtime; then
      step app 20m compat bash scripts/package-app.sh "$rel/kanto-desktop-native" \
        "$out/desktop-runtime-$arch" "$out/app-$arch"
    else
      skip app "no desktop build or runtime"
    fi
    if [[ -d $out/app-$arch ]]; then
      step inventory 15m bash "$here/inventory.sh" "$report" "app-$arch" "$out/app-$arch"
    fi
    pack "app-$arch"
    ;;
  daemon)
    shell linux-compat
    if ! grep -Fq -- '--platform web --renderer web --release --profile daemon' scripts/package-daemon.sh ||
      ! grep -Fq -- '--frozen --fullstack true --force-sequential --codesign false' scripts/package-daemon.sh ||
      ! grep -Fq -- '@server --platform server --renderer server --target' scripts/package-daemon.sh ||
      ! grep -Fq 'export ORT_PREFER_DYNAMIC_LINK=1' scripts/package-daemon.sh; then
      echo "::warning::package-daemon.sh builds the daemon differently now; bring round.sh web-bundle in step"
    fi
    step onnxruntime 30m nix build --out-link "$out/onnxruntime-$arch" ".#onnxruntime-$arch"
    step fetch 30m compat cargo fetch --locked
    if ok onnxruntime && ok fetch; then
      step daemon 330m compat env CARGO_BUILD_TARGET="$triple" ORT_LIB_PATH="$out/onnxruntime-$arch/lib" \
        bash "$0" web-bundle
    else
      skip daemon "no ONNX Runtime or crates"
    fi
    web=$repo/target/dx/kanto-web/release/web
    if [[ -f $web/server && -d $web/public ]]; then
      tar -C "$(dirname "$web")" -cf "$out/web-$arch.tar" web
      ls -l "$out/web-$arch.tar"
    fi
    ;;
  package)
    shell linux-compat
    step onnxruntime 30m nix build --out-link "$out/onnxruntime-$arch" ".#onnxruntime-$arch"
    args=()
    if [[ -n $writer ]]; then args=(--manifest-writer "$writer"); fi
    if ok onnxruntime && [[ -f $engine && -f $bins/agentfox && -f $web/server ]]; then
      step package 90m compat env CARGO_BUILD_TARGET="$triple" ORT_LIB_PATH="$out/onnxruntime-$arch/lib" \
        KANTO_AGENTFOX_ENGINE_ARCHIVE="$engine" KANTO_AGENTFOX_BIN="$bins/agentfox" KANTO_BROWSER_ARCH="$arch" \
        PKG="$out/pkg-$arch" \
        bash -c 'set -o pipefail; p=$(bash scripts/package-daemon.sh "$@" | tail -n 1) && [[ -d $p ]] && cp -a "$p" "$PKG"' \
        bash "${args[@]}" "$web"
    else
      skip package "no engine archive, agentfox, daemon or ONNX Runtime"
    fi
    if [[ -d $out/pkg-$arch ]]; then
      step inventory 15m bash "$here/inventory.sh" "$report" "pkg-$arch" "$out/pkg-$arch"
      for file in runtime-dependencies.txt browser/runtime-dependencies.txt bundle.json; do
        if [[ -f $out/pkg-$arch/$file ]]; then cp "$out/pkg-$arch/$file" "$report/$arch-${file//\//-}"; fi
      done
    fi
    pack "pkg-$arch"
    ;;
  proof)
    if ! command -v podman > /dev/null; then
      sudo apt-get update -q && sudo apt-get install -y -q podman
    fi
    # Short image names from Docker Hub alone, without asking.
    mkdir -p "$HOME/.config/containers"
    printf '%s\n' 'unqualified-search-registries = ["docker.io"]' 'short-name-mode = "permissive"' \
      > "$HOME/.config/containers/registries.conf"
    podman --version
    gpu=no
    if compgen -G '/dev/dri/renderD*' > /dev/null; then gpu=yes; fi
    echo "GPU (/dev/dri) on this runner: $gpu" | tee -a "$log"
    step bundle-check 110m bash scripts/tests/bundle_check.sh "$pkg" "$bins/kanto-browser-latency" \
      "$report/proof" "$image"
    if [[ -f $report/proof/report.txt ]]; then
      { echo "#### $image ($arch), GPU: $gpu"; echo '~~~'; cat "$report/proof/report.txt"; echo '~~~'; } >> "$summary"
    fi
    # The typing check's line of each container run.
    for run in "$report"/proof/*/; do
      [[ -d $run ]] || continue
      for client in typing-viewer typing-phone; do
        line=$(grep -h -m 1 -E '^(pass|FAIL) typing ' "$run$client/report.txt" 2> /dev/null) ||
          line="no typing line (see $client/harness.log)"
        echo "$image ($arch, $(basename "$run")) $client: $line"
      done
    done > "$report/typing.txt"
    ;;
  host)
    pkg=$(realpath "$pkg") bins=$(realpath "$bins")
    gpu=no
    if compgen -G '/dev/dri/renderD*' > /dev/null; then gpu=yes; fi
    echo "GPU (/dev/dri) on this runner: $gpu" | tee -a "$log"
    python3 -I "$here/session-processes.py" "$pkg" "$report/stop-counting" "$report/processes.json" \
      > "$report/processes.txt" 2>&1 &
    counter=$!
    step launch 60m python3 -I scripts/tests/browser_launch_check.py "$pkg" "$bins/kanto-browser-latency" \
      "$report/launch" --label "gh-$arch" --summary "$summary" --time-limit 50
    step probe-video 45m bash scripts/check-browser-package.sh "$pkg" "$report/probe" \
      --input "$bins/kanto-browser-input"
    tolerate="1:a latency budget missed, without a GPU"
    step latency-viewer 45m python3 -I scripts/tests/browser_latency_check.py "$pkg" \
      "$bins/kanto-browser-latency" "$report/latency-viewer" --label "gh-$arch"
    cage=
    if [[ -n $app && -f $app/kanto-desktop-native ]]; then
      # The app's cage is the package's, with the browser's libraries and keyboard data;
      # the app itself runs with its own (its lib/), as it ships. wlroots' GLES renderer
      # needs a render node, so without one the cage composites with pixman; the app still
      # draws with Vulkan (lavapipe here).
      cage=$out/app-cage
      renderer=
      if [[ $gpu == no ]]; then renderer='WLR_RENDERER=pixman '; fi
      {
        echo '#!/bin/sh'
        echo '[ "$1" = -- ] && shift'
        echo "exec env ${renderer}LD_LIBRARY_PATH='$pkg/browser/lib' XKB_CONFIG_ROOT='$pkg/browser/share/xkb' \\"
        echo "  '$pkg/browser/cage' -- env -u LD_LIBRARY_PATH -u XKB_CONFIG_ROOT \"\$@\""
      } > "$cage"
      chmod 0755 "$cage"
      step latency-app 45m python3 -I scripts/tests/browser_latency_check.py "$pkg" \
        "$bins/kanto-browser-latency" "$report/latency-app" --label "gh-app-$arch" \
        --app "$(realpath "$app")/kanto-desktop-native" --cage "$cage" --injector "$bins/kanto-browser-input"
    else
      skip latency-app "no desktop app folder"
    fi
    tolerate=
    # The typing check alone: the tool's viewer, the phone bridge's pipeline and the app.
    step typing-viewer 20m python3 -I scripts/tests/browser_latency_check.py "$pkg" \
      "$bins/kanto-browser-latency" "$report/typing-viewer" --typing-only --label "gh-$arch"
    step typing-phone 20m python3 -I scripts/tests/browser_latency_check.py "$pkg" \
      "$bins/kanto-browser-latency" "$report/typing-phone" --typing-only --phone-bridge --label "gh-$arch"
    if [[ -n $cage ]]; then
      step typing-app 20m python3 -I scripts/tests/browser_latency_check.py "$pkg" \
        "$bins/kanto-browser-latency" "$report/typing-app" --typing-only --label "gh-app-$arch" \
        --app "$(realpath "$app")/kanto-desktop-native" --cage "$cage" --injector "$bins/kanto-browser-input"
    else
      skip typing-app "no desktop app folder"
    fi
    for client in typing-viewer typing-phone typing-app; do
      line=$(grep -h -m 1 -E '^(pass|FAIL) typing ' "$report/$client/report.txt" 2> /dev/null) ||
        line="no typing line (see $client/)"
      echo "runner ($arch) $client: $line"
    done > "$report/typing.txt"
    touch "$report/stop-counting"
    wait "$counter"
    echo "Processes per browser session:"
    cat "$report/processes.txt"
    { echo '#### Processes per browser session'; echo '~~~'; cat "$report/processes.txt"; echo '~~~'; } >> "$summary"
    ;;
esac
finish
