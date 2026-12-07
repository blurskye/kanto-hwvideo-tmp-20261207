#!/usr/bin/env bash
# Repeatable non-live checks. Never use the developer's home or canonical DB.
# VPS only. Source guards and dependency checks are not app acceptance.
set -euo pipefail
cd "$(dirname "$0")/.."
mode=${1:-linux}
if [[ $# -gt 1 || ( "$mode" != linux && "$mode" != android ) ]]; then
    printf 'Usage: %s [linux|android]\n' "$0" >&2
    exit 2
fi
if [[ "$mode" == linux && -z "${ORT_LIB_PATH:-}" ]]; then
    printf 'Offline native tests require ORT_LIB_PATH pointing to a compatible ONNX Runtime library; build/test validation belongs on the VPS.\n' >&2
    exit 1
fi
validation_dir="$(mktemp -d "${TMPDIR:-/tmp}/kanto-foundations.XXXXXX")"
trap 'printf "Validation artifacts: %s\n" "$validation_dir"' EXIT
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
export HOME="$validation_dir/home"
export XDG_DATA_HOME="$validation_dir/data"
export XDG_CONFIG_HOME="$validation_dir/config"
export XDG_CACHE_HOME="$validation_dir/cache"
export KANTO_DATA_DIR="$validation_dir/data"
unset KANTO_DATABASE_URL KANTO_STORAGE_PATH KANTO_STORAGE_KIND
export CARGO_NET_OFFLINE=true
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
mkdir -p "$HOME" "$XDG_DATA_HOME" "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME"

css_before="$(sha256sum frontends/graphical/shared/assets/tailwind.css)"
check_css() {
    [[ "$(sha256sum frontends/graphical/shared/assets/tailwind.css)" == "$css_before" ]] || {
        printf 'Cargo validation unexpectedly mutated the generated CSS asset.\n' >&2
        exit 1
    }
}

# Each delivery graph is checked independently to avoid feature unification.
if [[ "$mode" == android ]]; then
    bash scripts/check-client-boundary.sh flutter-bridge
    cargo check --locked --offline -p kanto-client --target aarch64-linux-android --no-default-features --features iroh-client
    check_css
    exit 0
fi

python3 -B scripts/check-package-layout.py
python3 -B scripts/check-db-boundary.py
python3 -B scripts/check-frontend-boundaries.py
python3 -B scripts/check-access-protocol.py
python3 -B scripts/check-rust-ui.py
python3 -B -m unittest discover -s scripts/tests -v
bash scripts/check-client-boundary.sh browser
bash scripts/check-client-boundary.sh terminal
bash scripts/check-client-boundary.sh native-desktop
bash scripts/check-client-boundary.sh flutter-bridge
# Each delivery graph must compile independently: selecting several launchers in
# one Cargo invocation unifies dependency features and can hide missing wiring.
cargo check --locked --offline -p kanto-client --no-default-features
cargo check --locked --offline -p kanto-client --target x86_64-unknown-linux-gnu --no-default-features --features local-client
cargo check --locked --offline -p kanto-client --target wasm32-unknown-unknown --no-default-features --features browser-client
cargo check --locked --offline -p kanto-web --target wasm32-unknown-unknown --no-default-features --features web
cargo check --locked --offline -p kanto-web --target x86_64-unknown-linux-gnu --no-default-features --features server
cargo check --locked --offline -p kanto-desktop-native --target x86_64-unknown-linux-gnu --no-default-features
cargo check --locked --offline -p kanto-cli --target x86_64-unknown-linux-gnu --no-default-features
cargo check --locked --offline -p kanto-api --target x86_64-unknown-linux-gnu --no-default-features --features server
cargo check --locked --offline -p kanto-api --target x86_64-unknown-linux-gnu --no-default-features --features iroh
cargo check --locked --offline -p kanto-daemon --target x86_64-unknown-linux-gnu --no-default-features
cargo check --locked --offline -p kanto-daemon --target x86_64-unknown-linux-gnu --no-default-features --features iroh
# AgentFox runs on Linux only, but the workspace member must still build elsewhere.
cargo check --locked --offline -p agentfox --target x86_64-pc-windows-gnu --no-default-features
cargo check --locked --offline -p agentfox --target aarch64-apple-darwin --no-default-features
# Reject success from a stale filter or fixtures silently gated out. pipefail
# preserves Cargo failure; each command's own log must contain a passed test.
test_sequence=0
run_tests() {
    local -a required=()
    if [[ ${1:-} == --require ]]; then
        required=("$1" "$2")
        shift 2
    fi
    test_sequence=$((test_sequence + 1))
    local log="$validation_dir/tests-$test_sequence.log"
    cargo test --locked --offline "$@" 2>&1 | tee "$log"
    python3 -B scripts/check-test-results.py "$log" "${required[@]}"
}
run_tests -p kanto-contracts -p kanto-client -p kanto-frontend-shared -p kanto-platform -p kanto-runtime
# These Linux-only tests must actually enter bubblewrap and exercise the grants.
command -v bwrap >/dev/null
run_tests -p kanto-runtime --lib bots::projects_tests::sandbox:: -- --ignored
run_tests -p kanto-platform --features installation --lib
run_tests -p kanto-client --features local-client --lib
run_tests -p kanto-client --features in-process-client --lib
run_tests -p kanto-client --features iroh-client --lib
run_tests -p kanto-iroh-transport --lib
# Check the resolved transport graph rather than comments or dependency spelling.
transport_tree="$(cargo tree --locked --offline -p kanto-iroh-transport --all-features --target all --prefix none --format '{p}')"
if grep -Eq '^(kanto-api|kanto-runtime|kanto-daemon|kanto-client|kanto-frontend-shared|dioxus|sqlx|rusqlite) v' <<<"$transport_tree"; then
    printf 'kanto-iroh-transport depends on backend, frontend or storage implementation crates.\n' >&2
    exit 1
fi
run_tests -p kanto-daemon --lib
# Production public-surface probe: opaque Database/query privacy must hold
# without the fixture feature (compile_fail doctests in storage::db).
run_tests -p kanto-runtime --doc
# Verify real production ingress dependencies as well as source/manifest scans.
api_tree="$(cargo tree --locked --offline -p kanto-api --no-default-features --features iroh --edges normal,build --prefix none --format '{p}')"
if grep -Eq '^(kanto-client|kanto-frontend-shared|kanto-ui|kanto-cli) v' <<<"$api_tree"; then
    printf 'kanto-api production ingress depends on frontend calling/presentation machinery.\n' >&2
    exit 1
fi
# Dependency-direction guard: the domain crate stays headless. Any transport or
# renderer crate in this tree means an extraction leaked its owner's boundary.
runtime_tree="$(cargo tree --locked --offline -p kanto-runtime)"
if grep -Eq '(^|[^a-z_])(axum|dioxus)([^a-z_]|$)' <<<"$runtime_tree"; then
    printf 'kanto-runtime depends on axum/dioxus; domain code must not own transport or rendering.\n' >&2
    exit 1
fi
# kanto-runtime has no `server` feature: a `feature = "server"` gate in its
# sources silently disables the item (or wrongly enables a fallback branch).
runtime_server_cfg="$(grep -rn -E '#\[cfg(_attr)?\([^]]*feature = "server"' backend/runtime/src || true)"
if [[ -n "$runtime_server_cfg" ]]; then
    printf 'kanto-runtime sources must not gate on a server feature:\n%s\n' "$runtime_server_cfg" >&2
    exit 1
fi
# The contracts leaf stays dependency-free: wire shapes only, no transport,
# renderer or storage crate may appear in its tree.
contracts_tree="$(cargo tree --locked --offline -p kanto-contracts)"
if grep -Eq '(^|[^a-z_])(axum|dioxus|sqlx|tokio|reqwest)([^a-z_]|$)' <<<"$contracts_tree"; then
    printf 'kanto-contracts depends on a transport, renderer or storage crate; it must remain a leaf of wire shapes.\n' >&2
    exit 1
fi
# Frontend shared stays nonvisual: no renderer, transport, storage or client crate.
shared_tree="$(cargo tree --locked --offline -p kanto-frontend-shared)"
if grep -Eq '(^|[^a-z_])(dioxus|ratatui|axum|sqlx|reqwest|kanto-client)([^a-z_]|$)' <<<"$shared_tree"; then
    printf 'kanto-frontend-shared depends on a visual, transport, storage or client crate; it must stay contracts-only.\n' >&2
    exit 1
fi
run_tests -p kanto-ui --lib
run_tests -p kanto-ui --features server --lib
# This still-existing filter drives disposable SQLite order fixtures, not a live backend.
run_tests -p kanto-api --features server --lib conversations::order::repository::tests
run_tests -p kanto-runtime --lib storage::installed::tests::canonical_chat_core_round_trips_through_sqlx
# Real registered HTTP ingress and storage regressions, with no live provider calls.
run_tests --require host::tests::client_ingress::registered_ingress_in_owned_process \
    -p kanto-api --features server,native-client --lib host::tests
run_tests -p kanto-api --features server,native-client --lib agent_tools::tests::tool_policy_ignores_model_supplied_presentation_and_risk
run_tests -p kanto-api --features iroh --lib iroh_runtime::
run_tests -p kanto-runtime --lib storage::installed::tests::legacy_credential_references_are_preserved_and_never_used_as_secrets
# Terminal tests never call a live provider.
for module in cli::tests render::tests tui::tests; do
    run_tests -p kanto-cli --lib "$module"
done
[[ "$(sha256sum frontends/graphical/shared/assets/tailwind.css)" == "$css_before" ]] || {
    printf 'Cargo validation unexpectedly mutated the generated CSS asset.\n' >&2
    exit 1
}
