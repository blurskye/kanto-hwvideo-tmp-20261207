#!/usr/bin/env bash
# Proof that a Linux daemon package needs only the OS and the GPU driver: in clean
# containers of Debian stable, Ubuntu 22.04 and Arch with nothing but Mesa (EGL, GLES, GBM,
# its DRI, VA-API and Vulkan drivers) and Intel's VA-API driver added, the package's
# daemon starts, opens a browser, streams it and the stream is decoded, once with the
# machine's /dev/dri (when it has one) and once without. Each run lists what every
# package file and every process run from the package loaded and sorts it as the
# package's, the OS's, the GPU driver's or UNEXPECTED (scripts/tests/bundle_probe.py);
# nothing of the package's software GL (browser/lib/fallback/) may load there.
#
# no-mesa/IMAGE is IMAGE with nothing added, checked to have no EGL, GLES, GL or gbm,
# and run without /dev/dri: the browser must start, stream and decode on the package's
# software GL (libglvnd, Mesa and llvmpipe from browser/lib/fallback/), and the report
# shows what of it loaded.
#
# It needs no GPU and runs on GitHub's ubuntu-24.04 and ubuntu-24.04-arm runners
# (podman, and nix with flakes for the test's Python).
#
# The containers have no network while they run and see only the package and the test
# tools, read-only: the latency tool and a Python of its own from the Nix store, so the
# test's own libraries never stand in for missing ones. Nothing of this machine's Kanto,
# its data or its ports is touched.
#
# Usage: bundle_check.sh DAEMON-PACKAGE TOOL OUTPUT [IMAGE ...]
#   DAEMON-PACKAGE  a folder package-daemon.sh made
#   TOOL            kanto-browser-latency, built for glibc 2.31 like the package
#   OUTPUT          report.txt and report.json, and each run's own under OUTPUT/RUN/
#   IMAGE           the systems to try; debian:stable ubuntu:22.04 archlinux:latest
#                   no-mesa/debian:stable (Arch has no aarch64 image, so not there)
# Exit 0: every run worked and nothing was unexpected. 1: something failed. 2: the check
# could not run.
set -euo pipefail
export LC_ALL=C
[[ $# -ge 3 && -f $1/kanto-daemon && -f $2 ]] ||
  { echo 'Usage: bundle_check.sh DAEMON-PACKAGE TOOL OUTPUT [IMAGE ...]' >&2; exit 2; }
root=$(cd "$(dirname "$0")/../.." && pwd)
package=$(realpath "$1")
tool=$(realpath "$2")
mkdir -p "$3"
output=$(realpath "$3")
shift 3
images=("$@")
if [[ ${#images[@]} == 0 ]]; then
  case $(uname -m) in
    aarch64) images=(debian:stable ubuntu:22.04 no-mesa/debian:stable) ;;
    *) images=(debian:stable ubuntu:22.04 archlinux:latest no-mesa/debian:stable) ;;
  esac
fi
command -v podman >/dev/null || { echo 'bundle_check.sh needs podman.' >&2; exit 2; }
# The test's Python, from the workspace's pinned nixpkgs, mounted at its store path.
python=$(nix build --no-link --print-out-paths --inputs-from "$root" nixpkgs#python3) ||
  { echo 'Could not build the test Python.' >&2; exit 2; }
mounts=()
while read -r path; do
  mounts+=(-v "$path:$path:ro")
done < <(nix-store --query --requisites "$python")
gpu=()
if compgen -G '/dev/dri/renderD*' >/dev/null; then
  gpu=(--device /dev/dri --group-add keep-groups)
fi
install_line() {
  case $1 in
    # Nothing added, and no GL of any kind.
    no-mesa/*)
      echo "if ldconfig -p | grep -E 'lib(EGL|GLESv2|GL|gbm)\\.so'; then echo 'This image has GL.' >&2; exit 1; fi" ;;
    # Mesa's EGL, GLES, GBM, DRI, VA-API and Vulkan drivers; Intel's VA-API driver on x86_64.
    debian:*|ubuntu:*)
      # shellcheck disable=SC2016 # the container's shell expands these
      echo 'intel=; if [ "$(dpkg --print-architecture)" = amd64 ]; then intel=intel-media-va-driver; fi && apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends libegl1 libgles2 libgbm1 libegl-mesa0 libgl1-mesa-dri mesa-va-drivers mesa-vulkan-drivers $intel && rm -rf /var/lib/apt/lists/*' ;;
    # Arch's mesa carries its VA-API drivers.
    archlinux:*)
      echo 'pacman -Syu --noconfirm --needed mesa libglvnd vulkan-radeon vulkan-intel intel-media-driver' ;;
    *) return 1 ;;
  esac
}
status=0
summary=()
runs=()
for image in "${images[@]}"; do
  slug=$(tr -c 'a-z0-9\n' '-' <<< "$image")
  tag="localhost/kanto-bundle-check:$slug"
  if ! line=$(install_line "$image"); then
    echo "No package list for $image." >&2
    exit 2
  fi
  context=$(mktemp -d)
  printf 'FROM %s\nRUN %s\n' "${image#no-mesa/}" "$line" > "$context/Containerfile"
  built=0
  podman build --quiet --tag "$tag" "$context" >&2 && built=1
  rm -rf -- "$context"
  (( built )) || { echo "Could not make the $image test image." >&2; exit 2; }
  passes=(no-dri)
  software_gl=no
  if [[ $image == no-mesa/* ]]; then
    software_gl=yes
  elif [[ ${#gpu[@]} != 0 ]]; then
    passes=(dri no-dri)
  fi
  for pass in "${passes[@]}"; do
    run="$slug-$pass"
    mkdir -p "$output/$run"
    devices=()
    if [[ $pass == dri ]]; then devices=("${gpu[@]}"); fi
    # As this user, not root, as on a person's machine; the output stays theirs.
    if podman run --rm --network=none --shm-size=1g --userns=keep-id \
        "${devices[@]}" "${mounts[@]}" \
        -v "$package:/kanto/package:ro" -v "$tool:/kanto/tools/kanto-browser-latency:ro" \
        -v "$root/scripts:/kanto/scripts:ro" -v "$output/$run:/kanto/out" \
        "$tag" "$python/bin/python3" -I /kanto/scripts/tests/bundle_probe.py \
        /kanto/package /kanto/tools/kanto-browser-latency /kanto/out --label "$run" \
        --software-gl "$software_gl" \
        > "$output/$run/probe.log" 2>&1; then
      summary+=("$run: ok")
    else
      summary+=("$run: FAILED (see $run/report.txt and $run/probe.log)")
      status=1
    fi
    runs+=("$output/$run/report.json")
  done
done
{
  echo "Bundle check of $package"
  printf '%s\n' "${summary[@]}"
  for run in "${runs[@]}"; do
    folder=$(dirname "$run")
    if [[ -f $folder/report.txt ]]; then echo; cat "$folder/report.txt"; fi
  done
} > "$output/report.txt"
"$python/bin/python3" -I - "$output/report.json" "$package" "$status" "${runs[@]}" <<'PY'
import json
import sys
from pathlib import Path

out, package, status, *runs = sys.argv[1:]
reports = []
for run in map(Path, runs):
    if run.is_file():
        reports.append(json.loads(run.read_text()))
    else:
        reports.append({"label": run.parent.name, "failures": ["the probe wrote no report"]})
Path(out).write_text(json.dumps({"package": package, "passed": status == "0", "runs": reports},
                                indent=1))
PY
cat "$output/report.txt"
exit "$status"
