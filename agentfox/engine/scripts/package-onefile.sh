#!/usr/bin/env bash
set -euo pipefail

if (($# != 3)); then
  echo "usage: $0 MUSL_LAUNCHER AGENTFOX_DIRECTORY OUTPUT" >&2
  exit 2
fi

launcher=$(realpath "$1")
runtime=$(realpath "$2")
output=$(realpath -m "$3")
[[ -x $launcher ]] || { echo "launcher is not executable: $launcher" >&2; exit 1; }
[[ -x $runtime/agentfox ]] || { echo "runtime does not contain agentfox: $runtime" >&2; exit 1; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
archive=$work/runtime.tar.zst

tar \
  --sort=name \
  --mtime='UTC 1970-01-01' \
  --owner=0 \
  --group=0 \
  --numeric-owner \
  --transform='flags=r;s,^\.$,agentfox,;s,^\./,agentfox/,' \
  -C "$runtime" \
  -cf - . | zstd -19 -T0 -o "$archive"

install -Dm0755 "$launcher" "$output"
cat "$archive" >> "$output"
python3 - "$archive" "$output" <<'PY'
import hashlib
import pathlib
import struct
import sys

archive = pathlib.Path(sys.argv[1]).read_bytes()
with pathlib.Path(sys.argv[2]).open("ab") as output:
    output.write(hashlib.sha256(archive).digest())
    output.write(struct.pack("<Q", len(archive)))
    output.write(b"AGENTFOX_ENGINE1")
PY
chmod 0755 "$output"
(cd "$(dirname "$output")" && sha256sum "$(basename "$output")" > "$(basename "$output").sha256")
