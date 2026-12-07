#!/usr/bin/env bash
# The desktop app's folder for Linux: kanto-desktop-native beside lib/, the libraries it
# needs that the OS and the GPU driver do not bring, from `nix build .#desktop-runtime-<arch>`
# (lane L). A library both the app and the GPU driver load is in lib/newer-wins/, which no
# search path names: at start the app links the newer of it and the system's copy and
# starts again with those (kanto-platform's newer_wins). Checked like the daemon package.
# Prints the folder.
#
# Usage: package-app.sh APP RUNTIME OUT
#   APP      kanto-desktop-native, built for glibc 2.31 (L's compat shell)
#   RUNTIME  the desktop-runtime-<arch> output: lib/, lib/newer-wins/ and share/licenses/
#   OUT      the folder to make; it must not exist
set -euo pipefail
export LC_ALL=C
[[ $# == 3 && -f $1 && -d $2/lib && ! -e $3 ]] ||
  { echo 'Usage: package-app.sh APP RUNTIME OUT (OUT must not exist)' >&2; exit 2; }
root=$(cd "$(dirname "$0")/.." && pwd)
app=$(realpath "$1")
runtime=$(realpath "$2")
out=$3
patcher=${PATCHELF:-patchelf}
mkdir "$out"
trap 'status=$?; if (( status != 0 )); then chmod -R u+w -- "$out" 2>/dev/null; rm -rf -- "$out"; fi' EXIT
out=$(realpath "$out")
# Plain, writable copies: the store's files are read-only and may be links.
cp -R --dereference "$runtime/lib" "$out/lib"
for extra in share/licenses runtime-dependencies.txt; do
  if [[ -e $runtime/$extra ]]; then
    mkdir -p "$(dirname "$out/$extra")"
    cp -R --dereference "$runtime/$extra" "$out/$extra"
  fi
done
chmod -R u+w,go-w "$out"
cp "$app" "$out/kanto-desktop-native"
chmod 0755 "$out/kanto-desktop-native"
"$patcher" --set-interpreter "$(python3 -B "$root/scripts/package_libraries.py" loader "$out/kanto-desktop-native")" "$out/kanto-desktop-native"
# shellcheck disable=SC2016 # the loader expands $ORIGIN
"$patcher" --set-rpath '$ORIGIN/lib' "$out/kanto-desktop-native"
machine=$(python3 -B "$root/scripts/package_libraries.py" check "$out")
echo "Checked the app for $machine: $(find "$out" -type f | wc -l) files." >&2
printf '%s\n' "$out"
