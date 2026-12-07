#!/usr/bin/env bash
# Submit once via scripts/builder.sh linux. Every stage records its own result.
set -uo pipefail

declare -A result
step() {
    local name=$1
    shift
    printf '\n=== %s ===\n' "$name"
    "$@"
    result[$name]=$?
    printf 'STEP %s EXIT=%d\n' "$name" "${result[$name]}"
}
fmt() {
    local format
    cargo fmt
    format=$?
    cargo fmt --check && (( format == 0 ))
}
unit_tests() {
    cargo test --locked 2>&1 | awk '!/^test .* ok$/'
}
stage() {
    if (( result[release] != 0 )); then
        echo "not staging a potentially stale release after a failed build" >&2
        return 1
    fi
    stage_dir=$(mktemp -d /tmp/afx-builder-smoke.XXXXXX) || return
    chmod 0755 "$stage_dir" || return
    install -m 0755 target/release/agentfox "$stage_dir/agentfox" || return
    install -m 0755 tests/network-isolation-smoke.sh "$stage_dir/smoke.sh" || return
    install -m 0644 tests/network-isolation-fixture.py "$stage_dir/network-isolation-fixture.py" || return
    local candidate
    engine=${AGENTFOX_ENGINE_BROWSER:-$(command -v agentfox-engine || :)}
    if [[ ! -x $engine ]]; then
        for candidate in /nix/store/*-agentfox-engine/bin/agentfox-engine engine/dist/*/agentfox*; do
            if [[ -f $candidate && -x $candidate ]]; then
                engine=$(realpath "$candidate")
                break
            fi
        done
    fi
    if [[ ! -f $engine || ! -x $engine ]]; then
        echo "missing packaged Firefox; provide AGENTFOX_ENGINE_BROWSER on the builder" >&2
        return 1
    fi
}
smoke() {
    local role=$1
    local -a command=(env "PATH=$PATH" "AGENTFOX_BIN=$stage_dir/agentfox" "AGENTFOX_ENGINE_BROWSER=$engine" bash "$stage_dir/smoke.sh")
    if [[ -z $stage_dir || ! -x $stage_dir/agentfox || ! -x $engine ]]; then
        echo "$role smoke blocked: release binary or packaged Firefox unavailable" >&2
        return 1
    fi
    case "$role:$(id -u)" in
        root:0|non-root:[1-9]*) timeout --kill-after=12s 9m "${command[@]}" ;;
        root:*)
            if command -v sudo >/dev/null && sudo -n true 2>/dev/null; then
                timeout --kill-after=12s 9m sudo -n "${command[@]}"
            else
                echo "root smoke: uid 0 in a user namespace (no passwordless sudo)"
                timeout --kill-after=12s 9m unshare --user --map-root-user -- "${command[@]}"
            fi
            ;;
        non-root:0)
            # Existing unprivileged account, no persistent user changes on the builder.
            timeout --kill-after=12s 9m setpriv --reuid=65534 --regid=65534 --clear-groups "${command[@]}"
            ;;
    esac
}

stage_dir=
engine=
trap '[[ -z $stage_dir ]] || rm -rf -- "$stage_dir"' EXIT
step fmt fmt
if (( $# > 0 )); then step formatting_artifact tar -czf afx-network-review-format.tar.gz "$@"; fi
step test unit_tests
step clippy cargo clippy --locked --all-targets --all-features -- -D warnings
step release cargo build --locked --release
step stage stage
step smoke_root smoke root
step smoke_non_root smoke non-root
failed=0
for name in fmt formatting_artifact test clippy release stage smoke_root smoke_non_root; do
    if [[ -v "result[$name]" ]]; then
        printf '%s=%s\n' "$name" "${result[$name]}"
        if (( result[$name] != 0 )); then failed=1; fi
    fi
done
exit "$failed"
