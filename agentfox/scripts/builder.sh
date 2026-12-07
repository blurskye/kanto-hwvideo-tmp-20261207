#!/usr/bin/env bash
# Submit a job to the remote builder with AgentFox's upload exclusions.
#
#   scripts/builder.sh linux -- cargo test --locked
#   scripts/builder.sh engine --artifact engine/dist -- engine/scripts/builder-engine.sh
#   scripts/builder.sh engine-aarch64 --artifact engine/dist -- engine/scripts/builder-engine.sh
#
# builder uploads with `rsync --delete`. Excluded paths are never uploaded and
# therefore never send local browser profiles (cookies, logins) or local engine
# outputs. The engine pipeline keeps the remote Firefox source/objdir under
# the builder-managed /target so the server-side workspace sync preserves them.
set -euo pipefail

root=$(cd -- "$(dirname -- "$0")/.." && pwd)
env_name=${1:?usage: scripts/builder.sh ENV [builder submit options] -- COMMAND...}
shift

exec builder submit "$root" --env "$env_name" \
  --exclude .agentfox \
  --exclude /engine/source \
  --exclude /engine/downloads \
  --exclude /engine/.tmp \
  --exclude /engine/.mozbuild \
  --exclude /engine/aarch64 \
  --exclude /engine/dist \
  --exclude '*.log' \
  "$@"
