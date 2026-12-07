#!/usr/bin/env bash
set -euo pipefail

root=$(cd -- "$(dirname -- "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export XDG_CACHE_HOME="$work/cache"

cargo build --locked --manifest-path "$root/launcher/Cargo.toml" --target-dir "$work/target"
mkdir -p "$work/runtime" "$work/old-runtime"
cat > "$work/runtime/agentfox" <<'ENGINE'
#!/usr/bin/env bash
if [[ ${1:-} == --version ]]; then
  echo 'AgentFox 152.0.4'
  exit
fi
printf '<%s>\n' "$@"
exit 23
ENGINE
chmod 0755 "$work/runtime/agentfox"
cp "$work/runtime/agentfox" "$work/old-runtime/firefox"

launcher="$work/target/debug/agentfox-engine-launcher"
if bash "$root/scripts/package-onefile.sh" "$launcher" "$work/old-runtime" "$work/old"; then
  echo 'packager accepted a Firefox-named runtime' >&2
  exit 1
fi
bash "$root/scripts/package-onefile.sh" "$launcher" "$work/runtime" "$work/agentfox"
(cd "$work" && sha256sum -c agentfox.sha256)
version=$("$work/agentfox" --version)
if [[ $version != 'AgentFox 152.0.4' ]]; then
  printf 'Expected AgentFox engine version, got: %s\n' "$version" >&2
  exit 1
fi

# A second invocation must reuse the already-extracted runtime.
mapfile -t engines < <(find "$XDG_CACHE_HOME" -path '*/agentfox/agentfox' -type f)
[[ ${#engines[@]} == 1 ]]
touch -t 200001010000 "${engines[0]}"
mtime=$(stat -c %Y "${engines[0]}")
status=0
"$work/agentfox" 'two words' '' '--flag=value' > "$work/args" || status=$?
[[ $status == 23 ]]
printf '<two words>\n<>\n<--flag=value>\n' | cmp - "$work/args"
[[ $(stat -c %Y "${engines[0]}") == "$mtime" ]]
echo 'AgentFox one-file packaging smoke passed'
