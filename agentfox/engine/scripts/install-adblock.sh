#!/usr/bin/env bash
# Builds the AgentFox Shields adblock library for the engine configured in OBJDIR and
# installs it into each DESTINATION: the directories that hold the engine program, where
# the shields module loads it from (GreBinD; Contents/MacOS in a macOS app bundle).
#
# The library builds with the engine's own cargo for the engine's own Rust target, so it
# always matches the engine it ships in. Its file name is what ctypes.libraryName gives on
# that system: libagentfox_adblock.so, libagentfox_adblock.dylib or agentfox_adblock.dll.
#
# usage: install-adblock.sh OBJDIR DESTINATION...
set -euo pipefail
root=$(cd -- "$(dirname -- "$0")/.." && pwd)
objdir=${1:?usage: install-adblock.sh OBJDIR DESTINATION...}
shift
if ((! $#)); then
  echo "usage: install-adblock.sh OBJDIR DESTINATION..." >&2
  exit 2
fi
config=$objdir/config.status.json
if [[ ! -f $config ]]; then
  echo "no $config: configure the engine before installing its adblock library" >&2
  exit 1
fi

# Windows Python ends its lines with CR LF.
subst() {
  python3 -c 'import json, sys; print(json.load(open(sys.argv[1], encoding="utf-8"))["substs"][sys.argv[2]])' \
    "$config" "$1" | tr -d '\r'
}
target=$(subst RUST_TARGET)
cargo=$(subst CARGO)
case $target in
  *-windows-*) library=agentfox_adblock.dll ;;
  *-apple-darwin) library=libagentfox_adblock.dylib ;;
  *) library=libagentfox_adblock.so ;;
esac

"$cargo" build --manifest-path "$root/adblock/Cargo.toml" --target-dir "$root/adblock/target" \
  --target "$target" --locked --release
for destination; do
  if [[ ! -d $destination ]]; then
    echo "no engine directory $destination" >&2
    exit 1
  fi
  install -m 0755 "$root/adblock/target/$target/release/$library" "$destination/$library"
  echo "installed $destination/$library"
done
