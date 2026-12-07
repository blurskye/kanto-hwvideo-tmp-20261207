#!/usr/bin/env bash
# Resolve real client features. Dependency isolation is not native runtime proof.
set -euo pipefail
cd "$(dirname "$0")/.."

forbidden='kanto-api|kanto-runtime|kanto-daemon|sqlx(-[a-z0-9-]+)?|rusqlite|libsqlite3-sys|fastembed|ort(-[a-z0-9-]+)?|qdrant-edge|wasmi(-[a-z0-9-]+)?|wasmi_[a-z0-9_]+'
case "${1:-browser}" in
  browser)
    package=kanto-web; target=wasm32-unknown-unknown; feature=web
    forbidden+='|kanto-iroh-transport|iroh(-[a-z0-9-]+)?|noq(-[a-z0-9-]+)?|quinn(-[a-z0-9-]+)?|dioxus-native(-[a-z0-9-]+)?|blitz(-[a-z0-9-]+)?|wgpu(-[a-z0-9-]+)?|vello(-[a-z0-9-]+|_[a-z0-9_]+)?|winit|dioxus-desktop|wry|webkit2gtk(-sys)?|javascriptcore-rs(-sys)?|webview2-com(-sys)?'
    ;;
  terminal)
    package=kanto-cli; target=x86_64-unknown-linux-gnu; feature=
    forbidden+='|kanto-iroh-transport|iroh(-[a-z0-9-]+)?|dioxus-native(-[a-z0-9-]+)?|blitz(-[a-z0-9-]+)?|wgpu(-[a-z0-9-]+)?|winit|dioxus-desktop|wry'
    ;;
  native-desktop)
    # The shipped local and Iroh client features are selected in the manifest.
    package=kanto-desktop-native; target=x86_64-unknown-linux-gnu; feature=
    ;;
  flutter-bridge)
    package=kanto-mobile-bridge; target=aarch64-linux-android; feature=
    ;;
  *) printf 'Usage: %s [browser|terminal|native-desktop|flutter-bridge]\n' "$0" >&2; exit 2 ;;
esac

features=()
if [[ -n "$feature" ]]; then features=(--features "$feature"); fi
check_graph() {
  local edges="$1" graph rejected
  graph="$(cargo tree --locked --offline -p "$package" --target "$target" \
    --no-default-features "${features[@]}" --edges "$edges" --prefix none --format '{p}')"

  if rejected="$(printf '%s\n' "$graph" | grep -E "^($forbidden) v")"; then
    printf '%s client dependency graph (%s) contains forbidden crates:\n%s\n' "$package" "$edges" "$rejected" >&2
    exit 1
  fi
  # An empty or unrelated successful Cargo output is not isolation evidence.
  if ! grep -qE "^$package v" <<<"$graph"; then
    printf '%s client dependency graph is missing the selected package.\n' "$package" >&2
    exit 1
  fi
}

check_graph normal,build
if [[ "$feature" == web ]]; then
  check_graph normal,build,dev
fi
printf '%s client dependency graph is free of forbidden backend/renderer crates.\n' "$package"
