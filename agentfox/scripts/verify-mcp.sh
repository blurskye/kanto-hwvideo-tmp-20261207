#!/usr/bin/env bash
# Run through scripts/builder.sh linux --wait -- bash scripts/verify-mcp.sh
set -uo pipefail

binary="$PWD/target/release/agentfox"
engine="${AGENTFOX_ENGINE_BROWSER:-/nix/store/jlxzs2jgh4h20nb9c8mzcqah0c3d78nd-agentfox-engine/bin/agentfox-engine}"
smoke=tests/mcp-streamable-http-smoke.mjs
failed=0

check() {
    local label=$1 status=0
    shift
    printf '\n=== %s ===\n' "$label"
    "$@" || status=$?
    printf '%s=%s\n' "$label" "$status"
    if (( status != 0 )); then
        failed=1
    fi
    return "$status"
}

verify_completion() {
    local plain=0 json=0
    "$binary" completion bash | bash -n || plain=$?
    "$binary" --json completion bash |
        jq -er 'select(.success == true and .shell == "bash") | .script | select(type == "string" and length > 0)' |
        bash -n || json=$?
    printf 'plain_completion=%s json_completion=%s\n' "$plain" "$json"
    (( plain == 0 && json == 0 ))
}

check fmt cargo fmt --check
check test cargo test --locked --no-fail-fast
check clippy cargo clippy --locked --all-targets --all-features -- -D warnings
check smoke_syntax node --check "$smoke"

release=0
check release cargo build --release --locked || release=$?
if (( release == 0 )); then
    check completion verify_completion
else
    echo "completion=blocked (release build failed)"
fi

if [[ ! -x "$engine" ]]; then
    printf 'stdio_live=skipped\nhttp_live=skipped\nPackaged engine unavailable on builder: %s\n' "$engine"
elif (( release != 0 )); then
    echo "stdio_live=blocked (release build failed)"
    echo "http_live=blocked (release build failed)"
else
    export AGENTFOX_BIN="$binary" AGENTFOX_ENGINE_BROWSER="$engine"
    check stdio_live env AGENTFOX_MCP_SMOKE_SCOPE=stdio node "$smoke"
    check http_live env AGENTFOX_MCP_SMOKE_SCOPE=http node "$smoke"
fi
exit "$failed"
