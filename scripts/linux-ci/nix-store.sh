#!/usr/bin/env bash
# The Nix side of the Linux round on GitHub's runners (linux.yml).
#   realize ROOTS        builds every shell and package the round's jobs use, each with a GC
#                        root in ROOTS; one that fails does not stop the others
#   export ROOTS OUT     writes the store paths this runner made itself (built or fetched
#                        here, "ultimate"; the rest comes from cache.nixos.org) to OUT, a
#                        file binary cache signed with a key made for this run (OUT/key.pub)
#   use DIR              makes such a folder a substituter of this runner's Nix
# So the Debian sysroots, the native libraries (kanto-ffmpeg, cage...), the Rust toolchains
# and the shells' environments are made once per run, and snapshot.debian.org is asked once.
set -uo pipefail
export LC_ALL=C
usage() {
  echo 'usage: nix-store.sh realize ROOTS | export ROOTS OUT | use DIR' >&2
  exit 2
}
(($# >= 2)) || usage
repo=$(cd "$(dirname "$0")/../.." && pwd)
cd "$repo" || exit 2
case $1 in
  realize)
    roots=$2
    mkdir -p "$roots"
    failed=()
    made() {
      local name=$1 start=$SECONDS
      shift
      echo "::group::$name"
      if "$@"; then
        echo "::endgroup::"
        echo "$name: $(((SECONDS - start) / 60)) min"
      else
        echo "::endgroup::"
        echo "::error::$name failed"
        failed+=("$name")
      fi
    }
    made 'kanto linux shell' nix develop .#linux --profile "$roots/kanto-linux" -c true
    made 'kanto linux-compat shell' nix develop .#linux-compat --profile "$roots/kanto-linux-compat" -c true
    for package in browser-runtime desktop-runtime onnxruntime; do
      for arch in x86_64 aarch64; do
        made "$package-$arch" nix build --out-link "$roots/$package-$arch" ".#$package-$arch"
      done
    done
    made 'engine shell (x86_64)' nix develop ./agentfox#engine --profile "$roots/engine-x86_64" -c true
    made 'engine shell (aarch64)' nix develop ./agentfox#engine-aarch64 --profile "$roots/engine-aarch64" -c true
    made 'agentfox linux shell' nix develop ./agentfox#linux --profile "$roots/agentfox-linux" -c true
    if ((${#failed[@]})); then
      printf -- '- failed: %s\n' "${failed[@]}" >> "${GITHUB_STEP_SUMMARY:-/dev/null}"
      exit 1
    fi
    ;;
  export)
    (($# == 3)) || usage
    roots=$2 out=$3
    rm -rf -- "$out"
    mkdir -p "$out"
    mapfile -t paths < <(find "$roots" -maxdepth 1 -type l -exec readlink -f {} \; | sort -u)
    ((${#paths[@]})) || { echo "nothing under $roots" >&2; exit 1; }
    key=$(mktemp)
    trap 'rm -f -- "$key" "$out.json" "$out.list" "$out.copy"' EXIT
    nix key generate-secret --key-name "linux-ci-${GITHUB_RUN_ID:-local}" > "$key" || exit 1
    nix key convert-secret-to-public < "$key" > "$out/key.pub" || exit 1
    nix path-info --json --recursive "${paths[@]}" > "$out.json" || exit 1
    python3 -I - "$out.json" > "$out.list" << 'PY' || exit 1
import json, sys
info = json.load(open(sys.argv[1]))
items = info.items() if isinstance(info, dict) else ((i["path"], i) for i in info)
for path, entry in items:
    if entry and entry.get("ultimate"):
        print(path)
PY
    echo "$(wc -l < "$out.list") store paths were made here"
    # A binary cache takes a path only with everything it refers to, so each goes with its
    # closure. The shells' environments are left out: their closures are every build input,
    # and nix develop makes one in seconds.
    grep -v -- '-nix-shell-env$' "$out.list" > "$out.copy" || true
    xargs -a "$out.copy" -r nix copy \
      --to "file://$out?compression=zstd&parallel-compression=true&secret-key=$key" || exit 1
    echo "- Nix store export: $(du -sh "$out" | cut -f1), $(wc -l < "$out.copy") store paths and their closures" |
      tee -a "${GITHUB_STEP_SUMMARY:-/dev/null}"
    ;;
  use)
    dir=$2
    if [[ ! -f $dir/nix-cache-info || ! -f $dir/key.pub ]]; then
      echo "No Nix store export in $dir: what cache.nixos.org lacks builds here."
      exit 0
    fi
    {
      echo "extra-substituters = file://$dir"
      echo "extra-trusted-public-keys = $(cat "$dir/key.pub")"
    } | sudo tee -a /etc/nix/nix.conf
    sudo systemctl restart nix-daemon
    echo "Using the Nix store export in $dir ($(du -sh "$dir" | cut -f1))"
    ;;
  *) usage ;;
esac
