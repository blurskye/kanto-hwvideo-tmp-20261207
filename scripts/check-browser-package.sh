#!/usr/bin/env bash
# Release acceptance for a daemon package's browser: opens real sites in the
# packaged AgentFox the way Kanto runs it and measures its live picture stream.
# Extra arguments go to scripts/tests/browser_package_probe.py.
set -euo pipefail
[[ $# -ge 2 && -d $1 ]] || { echo 'Usage: check-browser-package.sh DAEMON-PACKAGE-DIRECTORY OUTPUT --input KANTO_BROWSER_INPUT [--layers] [--fingerprint] [--stock DIR] [--grim GRIM]' >&2; exit 2; }
root=$(cd "$(dirname "$0")/.." && pwd)
exec python3 -I "$root/scripts/tests/browser_package_probe.py" "$@"
