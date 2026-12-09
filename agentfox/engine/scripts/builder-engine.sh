#!/usr/bin/env bash
# Run inside an engine devShell (engine: x86_64, engine-aarch64) on the builder.
set -euo pipefail
export LC_ALL=C

root=$(cd -- "$(dirname -- "$0")/.." && pwd)
arch=${AGENTFOX_ENGINE_ARCH:-x86_64}
# The server-side workspace sync excludes /target. Keep build state under it.
cache="$root"
if [[ -n ${CARGO_TARGET_DIR:-} ]]; then
  cache=$(realpath -m -- "$CARGO_TARGET_DIR")/agentfox-engine
fi
# Each architecture keeps its own source, objdir and mozbuild state.
if [[ $arch != x86_64 ]]; then cache="$cache/$arch"; fi
source_dir="$cache/source"
dist="$root/dist"
artifact="$dist/agentfox-engine-linux-$arch.tar.zst"
stamp="$source_dir/.git/agentfox-inputs"
configure_stamp="$source_dir/.git/agentfox-configure-inputs"
export AGENTFOX_ENGINE_SOURCE="$source_dir" MOZ_OBJDIR="$source_dir/objdir"
export MOZBUILD_STATE_PATH="$cache/.mozbuild" AGENTFOX_ENGINE_TMPDIR="$cache/.tmp"
export SOURCE_DIR="$source_dir" DOWNLOAD_DIR="$cache/downloads"
# Official-build API keys, committed in keys/ and checked against stock below.
export AGENTFOX_ENGINE_KEYDIR="$root/keys"
cd "$root"

if (($#)) || [[ ${AGENTFOX_ENGINE_DEV_SHELL:-} != 1 ]]; then
  echo "Use scripts/builder.sh engine|engine-aarch64 -- engine/scripts/builder-engine.sh" >&2
  exit 2
fi
mkdir -p "$AGENTFOX_ENGINE_TMPDIR" "$dist"
rm -f -- "$artifact" "$artifact.part"
stage=$(mktemp -d "$AGENTFOX_ENGINE_TMPDIR/agentfox-package.XXXXXX")
trap 'rm -rf -- "$stage" "$artifact.part"' EXIT
runtime="$stage/agentfox"
# The smokes' copy of Kanto's browser folder (make_runnable) and its engine.
run="$stage/run"
engine="$run/browser/engine/agentfox"

prepare() (
  set -euo pipefail
  # Include the source pin, ordered patch contents, and baseline mozconfig.
  key=$(sha256sum source.mk mozconfig patches/*.patch | sha256sum)
  if [[ -f $source_dir/browser/moz.configure && -f $MOZ_OBJDIR/config.status &&
        -f $stamp && $(<"$stamp") == "$key" ]]; then
    echo "Reusing prepared Firefox source and objdir"
    exit 0
  fi
  rm -f -- "$stamp"
  version=$(awk -F ':=' '$1 ~ /^FIREFOX_VERSION / {gsub(/[[:space:]]/, "", $2); print $2}' source.mk)
  if [[ -f $source_dir/browser/moz.configure && -d $source_dir/.git &&
        -f $MOZ_OBJDIR/config.status && -n $version ]] &&
     cmp -s "$source_dir/browser/config/version.txt" <(printf '%s\n' "$version") &&
     repatch_in_place; then
    printf '%s\n' "$key" > "$stamp"
    exit 0
  fi
  make prepare
  printf '%s\n' "$key" > "$stamp"
)

# Move a prepared source of the same Firefox version to the current patch
# series, rewriting only the files whose patched content changed. The objdir
# stays, so a new or edited patch rebuilds what it touches instead of
# everything. Any failure falls back to a fresh prepare.
repatch_in_place() (
  set -euo pipefail
  echo "Moving the prepared source to the current patch series in place"
  # Replays the series into a scratch index and checks the manifest tree; this
  # also stores the new tree's objects in the source repository.
  make check-patches
  new_tree=$(awk -F ':=' '$1 ~ /^AGENTFOX_PATCH_TREE / {gsub(/[[:space:]]/, "", $2); print $2}' source.mk)
  baseline=$(git -C "$source_dir" rev-list --max-parents=0 HEAD)
  index=$(mktemp "$AGENTFOX_ENGINE_TMPDIR/agentfox-index.XXXXXX")
  rm -f -- "$index"
  trap 'rm -f -- "$index"' EXIT
  export GIT_INDEX_FILE=$index
  git -C "$source_dir" read-tree "$baseline"
  git -C "$source_dir" add -A -- . ':(exclude)objdir'
  old_tree=$(git -C "$source_dir" write-tree)
  git -C "$source_dir" read-tree -m -u "$old_tree" "$new_tree"
  echo "Source moved from tree $old_tree to $new_tree"
)

require() {
  if (( !$1 )); then
    printf 'Blocked: %s\n' "$2" >&2
    return 1
  fi
}

# make relinks a host program when its objects change, not when the host compiler
# or linker does (build/shell.nix), so after a change to the configure inputs the
# host programs go and the build links them again: relrhack, nsinstall, wasm2c.
# Each folder's backend.mk names its HOST_PROGRAM relative to that folder or to
# the objdir.
remove_host_programs() {
  local backend program
  [[ -d $MOZ_OBJDIR ]] || return 0
  while IFS= read -r -d '' backend; do
    while IFS= read -r program; do
      # shellcheck disable=SC2016 # make's $(DEPTH), not a shell expansion
      case $program in
        '$(DEPTH)/'*) program=$MOZ_OBJDIR/${program#'$(DEPTH)/'} ;;
        *) program=${backend%/*}/$program ;;
      esac
      if [[ -e $program || -L $program ]]; then
        echo "Relinking host program ${program#"$MOZ_OBJDIR/"}"
        rm -f -- "$program"
      fi
    done < <(sed -n 's/^HOST_PROGRAM = //p' "$backend")
  done < <(find "$MOZ_OBJDIR" -name backend.mk -type f -print0)
}

build() (
  set -euo pipefail
  require "$((ready && replayed))" "source preparation or patch replay failed"
  key=$(
    {
      sha256sum ../flake.lock ../flake.nix build/build.nix build/shell.nix || exit 1
      printf '%s\0' "${AGENTFOX_ENGINE_CONFIGURE_FLAGS:?}" "${AGENTFOX_ENGINE_PRE_CONFIGURE:?}"
      cat "$AGENTFOX_ENGINE_KEYDIR"/*-keyfile 2>/dev/null || true
    } | sha256sum
  )
  if [[ ! -f $configure_stamp || $(<"$configure_stamp") != "$key" ]]; then
    echo "Configure inputs changed; retaining the source tree and forcing configure"
    rm -f -- "$MOZ_OBJDIR/config.status"
    remove_host_programs
    printf '%s\n' "$key" > "$configure_stamp"
  fi
  scripts/build.sh build
)

package_stage() (
  set -euo pipefail
  require "$built" "no successful full build"
  # A library linked into dist/bin from the read-only Nix store keeps its 0444
  # mode in the stage, and the packager then cannot strip the copy in place,
  # so give it writable files.
  while IFS= read -r -d '' link; do
    target=$(readlink -f -- "$link")
    [[ $target == /nix/store/* && -f $target ]] || continue
    install -m755 -- "$target" "$link.agentfox-writable"
    mv -f -- "$link.agentfox-writable" "$link"
  done < <(find "$MOZ_OBJDIR/dist/bin" -type l -print0)
  if [[ -d $MOZ_OBJDIR/dist/agentfox ]]; then
    chmod -R u+w -- "$MOZ_OBJDIR/dist/agentfox"
  fi
  scripts/build.sh package
  cp -a -- "$MOZ_OBJDIR/dist/agentfox" "$runtime"
  # No updater, so none of its files: pingsender (sends pings after exit),
  # precomplete and removed-files (update manifests). Firefox has no option for
  # them; package-manifest.in and the installer Makefile always add them.
  # Nor libmozinference: the ML features are off (patch 0033) and only their
  # llama.cpp backend loads it, but Firefox builds and packages it regardless.
  rm -f -- "$runtime/pingsender" "$runtime/precomplete" "$runtime/removed-files" \
    "$runtime/libmozinference.so"
  install -Dm644 -t "$runtime/share/licenses" "$source_dir/LICENSE" "$source_dir/toolkit/content/license.html"
  # The packager strips Firefox's own files; the adblock library is added after it.
  while IFS= read -r -d '' file; do
    [[ $(head -c4 -- "$file" | tr -d '\0') == $'\177ELF' ]] || continue
    llvm-strip -- "$file"
  done < <(find "$runtime" -type f -print0)
  install -Dm644 build/agentfox.desktop "$runtime/share/agentfox/agentfox.desktop.in"
  install -Dm644 scripts/install-desktop.py "$runtime/share/agentfox/install-desktop.py"
  install -Dm644 "$source_dir/browser/branding/unofficial/default128.png" \
    "$runtime/share/icons/hicolor/128x128/apps/agentfox.png"
)

audit_package() (
  set -euo pipefail
  require "$staged" "no packaged runtime"
  python3 scripts/check-package.py "$MOZ_OBJDIR/config.status" "$runtime" "$arch"
)

# The aarch64 engine is cross-built: it gets the package audit, not the smokes.
runs_here() {
  [[ $arch == x86_64 ]] && return 0
  printf 'SKIP: the %s engine does not run on this builder\n' "$arch"
  return 1
}

# The packaged engine wants glibc 2.31's loader at /lib64 and browser/lib beside
# it; this builder has neither. The smokes run a copy laid out as Kanto's
# browser/ folder (the native runtime, the engine in engine/), with the
# sysroot's ld.so as interpreter and engine/agentfox a wrapper that applies
# share/environment the way the daemon does. glibc comes from the sysroot too,
# through LD_LIBRARY_PATH: the wrapper's alone, never this script's, so the
# builder's own programs (node, weston) keep their libraries.
make_runnable() (
  set -euo pipefail
  runs_here || exit 0
  require "$staged" "no packaged runtime"
  local native sysroot session file lib key value loader headers interpreter
  local binary library_path dependencies libc
  native=$(nix build --no-link --print-out-paths "..#browser-runtime-$arch")
  sysroot=${AGENTFOX_ENGINE_SYSROOT:?}
  interpreter=/lib64/ld-linux-x86-64.so.2
  loader=$(realpath -e -- "$sysroot$interpreter")
  session="$run/session"
  rm -rf -- "$run"
  mkdir -p -- "$run" "$session/newer-wins" "$session/glibc" "$session/xdg/fontconfig"
  cp -a -- "$native" "$run/browser"
  chmod -R u+w -- "$run/browser"
  cp -a -- "$runtime" "$run/browser/engine"
  while IFS= read -r -d '' file; do
    [[ $(head -c4 -- "$file" | tr -d '\0') == $'\177ELF' ]] || continue
    headers=$(llvm-readelf --program-headers "$file")
    [[ $headers == *INTERP* ]] || continue
    if [[ $(patchelf --print-interpreter "$file") != "$interpreter" ]]; then
      printf '%s: expected interpreter %s\n' "$file" "$interpreter" >&2
      exit 1
    fi
    # patchelf treats -- as a file name. All these paths are absolute.
    patchelf --set-interpreter "$loader" "$file"
    printf 'Runnable interpreter: %s -> %s\n' "${file#"$run/browser/"}" "$loader"
  done < <(find "$run/browser" -type f -perm -u+x -print0)
  for lib in libc.so.6 libm.so.6 libpthread.so.0 libdl.so.2 librt.so.1 libresolv.so.2 \
    libutil.so.1 libanl.so.1 libnss_files.so.2 libnss_dns.so.2; do
    ln -s -- "$sysroot/lib/x86_64-linux-gnu/$lib" "$session/glibc/$lib"
  done
  # The daemon links the newer of ours and the computer's; here ours always.
  for lib in "$run/browser/lib/newer-wins/"*; do
    ln -s -- "$lib" "$session/newer-wins/${lib##*/}"
  done
  sed "s|@ROOT@|$run/browser|g" "$run/browser/share/fontconfig/fonts.conf.in" >"$session/xdg/fontconfig/fonts.conf"
  sed "s|@ROOT@|$run/browser|g" "$run/browser/share/gdk-pixbuf/loaders.cache.in" >"$session/loaders.cache"
  binary="$run/browser/engine/agentfox-bin"
  if [[ $(patchelf --print-interpreter "$binary") != "$loader" ]]; then
    printf '%s: expected runnable interpreter %s\n' "$binary" "$loader" >&2
    exit 1
  fi
  {
    printf '#!%s\n' "$(command -v bash)"
    echo 'unset GTK_MODULES GTK3_MODULES GTK_THEME GIO_EXTRA_MODULES GTK_IM_MODULE_FILE LD_PRELOAD'
    while IFS='=' read -r key value; do
      [[ -n $key ]] || continue
      value=${value//@ROOT@/$run/browser}
      value=${value//@RUN@/$session}
      if [[ $key == LD_LIBRARY_PATH ]]; then
        library_path="$session/glibc:$value"
        value=$library_path
      fi
      printf 'export %s=%q\n' "$key" "$value"
    done <"$run/browser/share/environment"
    printf 'exec %q "$@"\n' "$binary"
  } >"$engine"
  dependencies=$(env -u LD_PRELOAD "LD_LIBRARY_PATH=${library_path:?}" "$loader" --list "$binary")
  libc=$(awk '$1 == "libc.so.6" && $2 == "=>" {print $3}' <<<"$dependencies")
  if [[ $libc != "$session/glibc/libc.so.6" ]]; then
    printf '%s: expected sysroot libc via %s, got:\n%s\n' "$binary" "$loader" "$dependencies" >&2
    exit 1
  fi
  libc=$(realpath -e -- "$libc")
  printf 'Runnable libc: %s -> %s\n' "${binary##*/}" "$libc"
  chmod 0755 -- "$engine"
  "$engine" --version
)

smoke_packaged() (
  set -euo pipefail
  runs_here || exit 0
  require "$runnable" "no runnable engine copy"
  export MOZ_HEADLESS=1 AGENTFOX_ENGINE_SMOKE_BINARY="$engine"
  scripts/build.sh smoke branding websocket-bidi native-realm-parity adblock stealth-tells html5-drop view ml-off
)

prepare_stock() (
  set -euo pipefail
  local version=152.0.4 archive_url sums archive release_file digest
  archive_url="https://archive.mozilla.org/pub/firefox/releases/$version"
  release_file="linux-x86_64/en-US/firefox-$version.tar.xz"
  sums="$stage/firefox-SHA256SUMS"
  archive="$DOWNLOAD_DIR/stock-firefox-$version-linux-x86_64-en-US.tar.xz"
  mkdir -p -- "$DOWNLOAD_DIR" "$stage/stock"
  curl --fail --silent --show-error --location --retry 3 --proto '=https' --proto-redir '=https' \
    "$archive_url/SHA256SUMS" -o "$sums"
  digest=$(awk -v path="$release_file" '$2 == path || $2 == "*" path {print $1}' "$sums")
  [[ $digest =~ ^[0-9a-f]{64}$ ]] || { echo "Invalid/missing SHA256SUMS entry: $release_file" >&2; exit 1; }
  check_stock() { printf '%s  %s\n' "$digest" "$1" | sha256sum --check --status; }
  if ! check_stock "$archive"; then
    trap 'rm -f -- "$archive.part"' EXIT
    curl --fail --silent --show-error --location --retry 3 --proto '=https' --proto-redir '=https' \
      "$archive_url/$release_file" -o "$archive.part"
    check_stock "$archive.part"
    mv -- "$archive.part" "$archive"
  fi
  printf 'Stock Firefox %s SHA-256: %s\n' "$release_file" "$digest"
  tar -xJf "$archive" -C "$stage/stock"
  # The verified Mozilla payload is not a Nix binary. On NixOS without the
  # conventional loader path, change only PT_INTERP in the staged ELF copies.
  if [[ ! -e /lib64/ld-linux-x86-64.so.2 ]]; then
    for executable in firefox firefox-bin; do
      patchelf --set-interpreter "${AGENTFOX_STOCK_LOADER:?}" "$stage/stock/firefox/$executable"
    done
  fi
  test -x "$stage/stock/firefox/firefox"
)

smoke_shields_weston() (
  set -euo pipefail
  runs_here || exit 0
  require "$runnable" "no runnable engine copy"
  # Wayland socket paths are limited to 108 bytes; the builder workspace is deeper.
  XDG_RUNTIME_DIR=$(mktemp -d /tmp/afw.XXXXXX)
  export XDG_RUNTIME_DIR
  export WAYLAND_DISPLAY=shields-smoke GDK_BACKEND=wayland MOZ_ENABLE_WAYLAND=1
  unset MOZ_HEADLESS DISPLAY
  chmod 0700 "$XDG_RUNTIME_DIR"
  weston --backend=headless --renderer=pixman --socket="$WAYLAND_DISPLAY" \
    --width=1920 --height=1080 --no-config --idle-time=0 --log="$stage/weston.log" &
  weston_pid=$!
  trap 'kill "$weston_pid" 2>/dev/null || :; wait "$weston_pid" 2>/dev/null || :; rm -rf -- "$XDG_RUNTIME_DIR"' EXIT
  for ((attempt=0; attempt<60; attempt++)); do
    [[ ! -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]] || break
    kill -0 "$weston_pid" 2>/dev/null || break
    sleep 0.1
  done
  if [[ ! -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]]; then
    tail -80 "$stage/weston.log" >&2 || :
    exit 1
  fi
  local status=0 result=0 test
  for test in adblock stealth-tells html5-drop view; do
    result=0
    node "tests/$test-smoke.mjs" "$engine" --headed || result=$?
    printf 'SMOKE %s-headed EXIT=%s\n' "$test" "$result"
    if ((result != 0)); then status=1; fi
  done
  result=0
  # Prefer an OS-level loopback-only network so protocols that ignore HTTP
  # proxy prefs cannot leave the host. The proxy itself never forwards.
  runner=(node tests/network-fingerprint-smoke.mjs "$engine" --headed)
  if ((stock_ready)); then runner+=(--stock "$stage/stock/firefox/firefox"); fi
  if unshare -Urn ip link set lo up; then
    echo "Network smoke: isolated loopback namespace"
    unshare -Urn bash -ec 'ip link set lo up; exec "$@"' bash "${runner[@]}" || result=$?
  else
    # Never fall back to a host network: stock Firefox would reach real
    # Mozilla services and the comparison would no longer be deterministic.
    echo "Network smoke: no isolated network namespace available; refusing to run"
    result=1
  fi
  printf 'SMOKE network-fingerprint-headed EXIT=%s\n' "$result"
  if ((result != 0)); then status=1; fi
  exit "$status"
)

# The stealth and parity smokes again while the packaged engine streams its
# window to a stand-in relay, the way Kanto runs it.
smoke_streaming() (
  set -euo pipefail
  runs_here || exit 0
  require "$runnable" "no runnable engine copy"
  # The engine job uploads agentfox/ alone, without the Kanto workspace's lock, so
  # this smoke-only binary resolves from agentfox/Cargo.lock, updated where stale.
  # The engine shell has no host C compiler; the linux shell links it.
  (cd .. && nix develop .#linux -c cargo build --release --bin agentfox)
  local agent tools
  agent=$(realpath -- "${CARGO_TARGET_DIR:-../target}/release/agentfox")
  # The engine finds kanto-ffmpeg in the run copy's lib/ (no AGENTFOX_FFMPEG_LIB).
  # The network isolation smoke's tunnels, which the engine shell lacks, and the
  # sysctl the daemon runs to lock the tunnel's underlay (the linux shell's procps).
  tools=$(nix build --no-link --print-out-paths --inputs-from .. 'nixpkgs#wireguard-tools' 'nixpkgs#slirp4netns' 'nixpkgs#openvpn' 'nixpkgs#procps' | sed 's|$|/bin|' | paste -sd:)
  export PATH=$tools:$PATH
  local status=0
  bash ../tests/streaming-smokes.sh "$engine" "$agent" "$dist/streaming" || status=$?
  # The control plane these smokes ran, for the GPU-only smokes run elsewhere.
  install -m 0755 "$agent" "$dist/streaming/agentfox"
  return "$status"
)

package_archive() (
  set -euo pipefail
  require "$((staged && audited))" "no audited packaged runtime"
  tar --zstd -C "$stage" -cf "$artifact.part" agentfox
  mv -- "$artifact.part" "$artifact"
)

# Stock Firefox's network services (Safe Browsing list updates, network
# geolocation, Mozilla APIs) carry the official build's keys. The committed
# keys/ must equal the ones in the SHA-256-verified Mozilla payload.
stock_keys() (
  set -euo pipefail
  # A public CI copy has no keys/ and builds with placeholders (scripts/linux-ci/engine.sh).
  if [[ ${AGENTFOX_ENGINE_PLACEHOLDER_KEYS:-} == 1 ]]; then
    echo 'SKIP: placeholder keys (a CI copy without keys/); not compared with stock'
    exit 0
  fi
  require "$stock_ready" "stock Firefox was not prepared"
  python3 -I - "$stage/stock/firefox/omni.ja" "$AGENTFOX_ENGINE_KEYDIR" <<'PY'
import os, re, struct, sys, zlib
omni, keydir = sys.argv[1:]
# Official omni.ja is an optimized jar (central directory up front) that
# zipfile rejects; its local file headers are standard, so read the entry there.
data = open(omni, "rb").read()
name = b"modules/AppConstants.sys.mjs"
at = 0
while True:
    at = data.find(b"PK\x03\x04", at)
    if at < 0:
        sys.exit("AppConstants.sys.mjs not found in stock omni.ja")
    flags, method, _, _, crc, size, _, name_len, extra_len = struct.unpack_from("<HHHHIIIHH", data, at + 6)
    if data[at + 30:at + 30 + name_len] == name:
        if flags & 8 or method not in (0, 8):
            sys.exit("unsupported AppConstants.sys.mjs jar entry")
        start = at + 30 + name_len + extra_len
        raw = data[start:start + size]
        body = zlib.decompress(raw, -15) if method == 8 else raw
        if zlib.crc32(body) != crc:
            sys.exit("AppConstants.sys.mjs CRC mismatch")
        constants = body.decode()
        break
    at += 4
for constant, option in (
    ("MOZ_MOZILLA_API_KEY", "mozilla-api"),
    ("MOZ_GOOGLE_LOCATION_SERVICE_API_KEY", "google-location-service-api"),
    ("MOZ_GOOGLE_SAFEBROWSING_API_KEY", "google-safebrowsing-api"),
):
    match = re.search(constant + r': "([^"\\]*)"', constants)
    value = match.group(1) if match else ""
    if not value or value.startswith("no-") or value.startswith("@"):
        sys.exit(f"stock build has no {constant}")
    with open(os.path.join(keydir, f"{option}-keyfile")) as fh:
        if fh.read().strip() != value:
            sys.exit(f"keys/{option}-keyfile differs from stock {constant}")
    print(f"stock {constant}: matches keys/{option}-keyfile")
PY
)

# Invoke each step even when a previous one fails. Only dependent steps are
# blocked, rather than accidentally using an old binary. Call step outside
# conditionals so errexit stays active inside each strict worker subshell.
set +e
failed=0
step() {
  local name=$1
  shift
  printf '\n=== %s ===\n' "$name"
  "$@"
  step_status=$?
  printf 'STEP %s EXIT=%s\n' "$name" "$step_status"
  if ((step_status != 0)); then failed=1; fi
}

step prepare prepare
ready=$((step_status == 0))
step patch-replay make check-patches
replayed=$((step_status == 0))
step stock-firefox prepare_stock
stock_ready=$((step_status == 0))
step stock-keys stock_keys
step build build
built=$((step_status == 0))
step package-stage package_stage
staged=$((step_status == 0))
step package-audit audit_package
audited=$((step_status == 0))
step runnable make_runnable
runnable=$((step_status == 0))
step smoke-packaged smoke_packaged
step smoke-shields-weston smoke_shields_weston
step smoke-streaming smoke_streaming
step package-archive package_archive
exit "$failed"
