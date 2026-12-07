#!/usr/bin/env bash
# Lay out DAEMON-PACKAGE-DIRECTORY/browser/: the native runtime (cage, lib/,
# share/; .#browser-runtime-<arch>, agentfox/compat), the engine in engine/ and
# the agentfox driver, all copied out of the store and built for glibc 2.31.
# Nothing is installed or fetched when the daemon opens a browser session.
#
#   KANTO_AGENTFOX_ENGINE_ARCHIVE  the engine job's agentfox-engine-linux-<arch>.tar.zst
#   KANTO_AGENTFOX_BIN             the agentfox driver, built in the linux-compat shell
#                                  (cargo build --target <arch>-unknown-linux-gnu)
#   KANTO_BROWSER_ARCH             x86_64 (default) or aarch64
#
# Fails on a /nix/store reference, a GLIBC_ symbol above 2.31, a wrong machine or
# interpreter, an unstripped ELF file, a symlink, a NEEDED library found nowhere,
# a file without its row in browser/runtime-dependencies.txt, and any GPL licence
# (agentfox/compat/runtime/check.py). The last line is "browser files: N".
# Release acceptance runs separately via check-browser-package.sh.
set -euo pipefail
[[ $# == 1 && -d $1 ]] || { echo 'Usage: package-browser.sh DAEMON-PACKAGE-DIRECTORY' >&2; exit 2; }
root=$(cd "$(dirname "$0")/.." && pwd)
package=$(realpath "$1")
archive=$(realpath "${KANTO_AGENTFOX_ENGINE_ARCHIVE:?set KANTO_AGENTFOX_ENGINE_ARCHIVE to the AgentFox engine archive}")
agentfox=$(realpath "${KANTO_AGENTFOX_BIN:?set KANTO_AGENTFOX_BIN to the built agentfox binary}")
arch=${KANTO_BROWSER_ARCH:-x86_64}
case $arch in
  x86_64) machine=62 loader=/lib64/ld-linux-x86-64.so.2 ;;
  aarch64) machine=183 loader=/lib/ld-linux-aarch64.so.1 ;;
  *) echo "KANTO_BROWSER_ARCH is x86_64 or aarch64, not $arch." >&2; exit 2 ;;
esac
[[ -f $archive && -x $agentfox ]] || { echo 'The AgentFox engine archive or binary is missing.' >&2; exit 1; }
[[ ! -e $package/browser ]] || { echo "$package/browser already exists." >&2; exit 1; }
cd "$root"
# Beside the package, so the finished folder moves into place with one rename.
stage=$(mktemp -d "$package/.browser.XXXXXX")
trap 'chmod -R u+w "$stage" 2>/dev/null; rm -rf -- "$stage"' EXIT
browser=$stage/browser
native=$(nix build --no-link --print-out-paths ".#browser-runtime-$arch")
cp -a -- "$native" "$browser"
chmod -R u+w -- "$browser"
mkdir -p "$stage/engine"
tar --zstd -xf "$archive" -C "$stage/engine"
mv -- "$stage/engine/agentfox" "$browser/engine"
test -x "$browser/engine/agentfox"
# The engine's licences join the others; its desktop entry, icon and installer
# are for the standalone engine, not Kanto's.
mkdir -p "$browser/share/licenses/agentfox-engine"
mv -- "$browser/engine/share/licenses/"* "$browser/share/licenses/agentfox-engine/"
rm -rf -- "$browser/engine/share"
install -m755 -- "$agentfox" "$browser/agentfox"
"${KANTO_LLVM_STRIP:-llvm-strip}" -- "$browser/agentfox"
# The daemon package holds regular files only.
if [[ -n $(find "$browser" -type l -print -quit) ]]; then
  find "$browser" -type l >&2
  echo 'browser/ must not contain symlinks.' >&2
  exit 1
fi
# One row per engine file (the native runtime's rows cover everything else,
# the driver included).
python3 -I - "$browser" <<'PY'
import configparser, pathlib, sys

browser = pathlib.Path(sys.argv[1])
ini = configparser.ConfigParser(interpolation=None)
ini.read(browser / "engine/application.ini", encoding="utf-8")
version = ini["App"]["Version"]
firefox = f"https://archive.mozilla.org/pub/firefox/releases/{version}/source/firefox-{version}.source.tar.xz"
kanto = "https://github.com/blurskye/kanto"
# Everything else is Firefox's MPL-2.0 code; share/licenses/agentfox-engine has
# its LICENSE and about:license (license.html) for the code inside it.
SPDX = {
    "liblgpllibs.so": "LGPL-2.1-or-later",
    "libmozavcodec.so": "LGPL-2.1-or-later",
    "libmozavutil.so": "LGPL-2.1-or-later",
    "libmozsqlite3.so": "blessing",
    # AgentFox's own crate around Brave's adblock-rust 0.12.1.
    "libagentfox_adblock.so": "Apache-2.0 AND MPL-2.0",
    "fonts/TwemojiMozilla.ttf": "CC-BY-4.0",
}
URLS = {"libagentfox_adblock.so": f"{kanto} https://crates.io/crates/adblock/0.12.1"}
rows = browser / "runtime-dependencies.txt"
existing = {line.split("\t", 1)[0] for line in rows.read_text(encoding="utf-8").splitlines()}
lines = []
for path in sorted((browser / "engine").rglob("*")):
    relative = path.relative_to(browser).as_posix()
    if not path.is_file() or relative in existing:
        continue
    name = path.relative_to(browser / "engine").as_posix()
    spdx = SPDX.get(name)
    if spdx is None and name.startswith("dictionaries/en-US."):
        # Hunspell's en-US dictionary, from SCOWL word lists (README_en_US.txt).
        spdx = "LicenseRef-SCOWL"
    lines.append("\t".join((relative, "agentfox-engine", version, spdx or "MPL-2.0", URLS.get(name, f"{firefox} {kanto}"))))
with rows.open("a", encoding="utf-8") as handle:
    handle.write("".join(line + "\n" for line in lines))
PY
count=$(python3 -I agentfox/compat/runtime/check.py "$browser" --machine "$machine" --loader "$loader" \
  --search lib/newer-wins --search lib --external libvulkan.so.1 --rows)
mv -- "$browser" "$package/browser"
printf 'browser files: %s\n' "$count"
