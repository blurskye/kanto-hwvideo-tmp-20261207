#!/usr/bin/env bash
# The built engine's browser binary under a Firefox objdir's dist, on any OS, or
# the binary itself when given one.
# usage: runner-engine-binary.sh DIST|BINARY
set -euo pipefail
dist=$1
[[ -f $dist && -x $dist ]] && { echo "$dist"; exit 0; }
for candidate in "$dist/bin/firefox" "$dist/bin/firefox.exe" "$dist"/*.app/Contents/MacOS/firefox \
  "$dist"/bin/*.app/Contents/MacOS/firefox "$dist"/AgentFox*.app/Contents/MacOS/*; do
  [[ -x $candidate && -f $candidate ]] && { echo "$candidate"; exit 0; }
done
echo "no engine binary under $dist" >&2
exit 1
