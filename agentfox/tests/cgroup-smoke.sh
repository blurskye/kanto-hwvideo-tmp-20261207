#!/usr/bin/env bash
set -euo pipefail

root=$(cd -- "$(dirname -- "$0")/.." && pwd)
agent=${AGENTFOX_BIN:-$root/target/debug/agentfox}
browser=${1:-${AGENTFOX_ENGINE_BROWSER:-}}
if [[ -z $browser || ! -x $browser ]]; then
  echo "usage: tests/cgroup-smoke.sh /path/to/agentfox-engine/agentfox" >&2
  exit 2
fi

uid=$(id -u)
cgroup_root=${AGENTFOX_CGROUP_ROOT:-/sys/fs/cgroup/user.slice/user-$uid.slice/user@$uid.service/app.slice}
if [[ ! -f $cgroup_root/cgroup.controllers || ! -w $cgroup_root ]]; then
  echo "SKIP: delegated user cgroup v2 app.slice is unavailable"
  exit 0
fi

if [[ ! -x $agent ]]; then
  cargo build --manifest-path "$root/Cargo.toml" --quiet
fi
output=$(mktemp)
trap 'rm -f "$output"' EXIT

AGENTFOX_CGROUP_CPU_PERCENT=50 \
AGENTFOX_CGROUP_MEMORY_HIGH=768MiB \
AGENTFOX_CGROUP_MEMORY_MAX=1GiB \
AGENTFOX_CGROUP_PIDS_MAX=512 \
  "$agent" bidi-probe "$browser" >"$output"

jq -e '
  .pipe == true and
  .identity.webdriver == false and
  .resources.limited == true and
  .resources.browserMember == true and
  .resources.brokerOutside == true and
  (.resources.processes | length > 1) and
  .resources.limits["cpu.max"] == "50000 100000" and
  .resources.limits["memory.high"] == "805306368" and
  .resources.limits["memory.max"] == "1073741824" and
  .resources.limits["pids.max"] == "512"
' "$output" >/dev/null
scope=$(jq -r .resources.path "$output")
[[ ! -e $scope ]] || { echo "browser cgroup leaked: $scope" >&2; exit 1; }
echo "cgroup process-tree limits passed and scope was cleaned"
