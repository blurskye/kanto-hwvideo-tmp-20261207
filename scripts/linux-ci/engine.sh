#!/usr/bin/env bash
# The AgentFox engine for Linux on GitHub's runners (linux.yml), through the builder's own
# pipeline, agentfox/engine/scripts/builder-engine.sh, in agentfox's engine shell (x86_64) or
# engine-aarch64 shell (cross-built on x86_64): source and patches, the build, the package
# stage and audit, the runnable copy and the smokes (x86_64 only, as on the builder) and the
# archive, all unchanged.
#
# A cold Firefox build can outlast one job (6 h), so "run" gives the pipeline a time limit.
# When it runs out, the build stops (SIGINT) and WORK/state says "resume"; "pack" keeps the
# source, objdir and mozbuild state with their file times, the next job unpacks them in the
# same place and runs again, and builder-engine.sh carries on from the prepared tree (a
# changed patch series moves the source in place, so only what changed recompiles).
#
# agentfox/ is copied to WORK/agentfox and built there on its own, as the builder receives
# it. Mozilla's API keys (agentfox/engine/keys) are never published: the copy gets
# placeholder keys, so the engine is configured as usual, and
# AGENTFOX_ENGINE_PLACEHOLDER_KEYS=1 skips the comparison with stock Firefox's keys.
#
# usage: engine.sh ARCH WORK run MINUTES   one pass; WORK/state is done, resume or failed
#        engine.sh ARCH WORK pack FILE      the build state as one zstd tarball
#        engine.sh ARCH WORK unpack FILE    the reverse; removes FILE to free its room
#        engine.sh ARCH WORK collect OUT    the engine archive and the smokes' files
#        engine.sh ARCH WORK verdict        exit 1 when the pipeline or one of its steps
#                                           failed, or the last phase (PHASE=3) ran out of time
# ARCH is x86_64 or aarch64. WORK is the same path in every phase (the objdir holds
# absolute paths).
set -euo pipefail
export LC_ALL=C
usage() {
  echo 'usage: engine.sh x86_64|aarch64 WORK run MINUTES|pack FILE|unpack FILE|collect OUT|verdict' >&2
  exit 2
}
(($# >= 3)) || usage
arch=$1 work=$2 action=$3 arg=${4:-}
case $arch in
  x86_64) shell=engine state=agentfox-engine ;;
  aarch64) shell=engine-aarch64 state=agentfox-engine/aarch64 ;;
  *) usage ;;
esac
repo=$(cd "$(dirname "$0")/../.." && pwd)
agentfox=$work/agentfox
log=$work/engine-$arch.log
# builder-engine.sh keeps its source, objdir and mozbuild state under CARGO_TARGET_DIR.
export CARGO_TARGET_DIR=$work/target
# Firefox's configure looks for rustc and cargo in $CARGO_HOME/bin before PATH. On GitHub's
# runners ~/.cargo/bin is rustup's stable, which configure took instead of the engine shell's
# toolchain (and could not map the host triplet); an empty CARGO_HOME leaves the shell's.
export CARGO_HOME=$work/cargo

case $action in
  run)
    [[ $arg =~ ^[0-9]+$ ]] || usage
    if ((arg < 20)); then
      echo "::error::only $arg minutes left for the engine"
      echo failed > "$work/state"
      exit 0
    fi
    rm -rf -- "$agentfox"
    mkdir -p "$work"
    cp -a -- "$repo/agentfox" "$agentfox"
    rm -rf -- "$agentfox/engine/keys"
    mkdir -p "$agentfox/engine/keys"
    for key in mozilla-api google-location-service-api google-safebrowsing-api; do
      echo "ci-placeholder-$key" > "$agentfox/engine/keys/$key-keyfile"
    done
    export AGENTFOX_ENGINE_PLACEHOLDER_KEYS=1
    cd "$agentfox"
    status=0
    timeout --signal=INT --kill-after=10m "${arg}m" \
      nix develop "path:$agentfox#$shell" -c engine/scripts/builder-engine.sh 2>&1 |
      tee "$log" || status=${PIPESTATUS[0]}
    if ((status == 124 || status == 137)); then
      result='resume'
    elif ((status == 0)) || grep -qx 'STEP build EXIT=0' "$log"; then
      # Built; a later step may still have failed (its STEP line says which).
      result='done'
    else
      result='failed'
    fi
    echo "$result" > "$work/state"
    {
      echo "### Engine $arch: $result (exit $status)"
      echo '|step|exit|'
      echo '|---|---|'
      sed -n 's/^STEP \(.*\) EXIT=\(.*\)$/|\1|\2|/p; s/^SMOKE \(.*\) EXIT=\(.*\)$/|smoke \1|\2|/p' "$log"
    } >> "${GITHUB_STEP_SUMMARY:-/dev/null}"
    grep -E '^(STEP|SMOKE|SKIP|Blocked)' "$log" || true
    # The linkers' marks: relrhack (elfhack/ld.lld), a host program, has nixpkgs' loader and a
    # RUNPATH to its libstdc++; the engine's own files have the standard loader and only
    # COMPAT_RPATH. Into the log, which every phase uploads.
    objdir=$CARGO_TARGET_DIR/$state/source/objdir
    for elf in build/unix/elfhack/ld.lld dist/bin/agentfox dist/bin/libxul.so; do
      if [[ ! -f $objdir/$elf ]]; then
        echo "ELF $elf: not built"
        continue
      fi
      echo "ELF $elf"
      # A time-limited build may have been interrupted while writing the ELF.
      readelf -lW "$objdir/$elf" | sed -n 's/^ *\[Requesting program interpreter: \(.*\)\]$/  interpreter: \1/p' ||
        echo "  interpreter could not be read"
      readelf -dW "$objdir/$elf" | sed -n 's/^.*(\(RUNPATH\|RPATH\|NEEDED\)) *\(.*\)$/  \1 \2/p' ||
        echo "  dynamic section could not be read"
    done 2>&1 | tee -a "$log"
    ;;
  pack)
    [[ -n $arg && -d $CARGO_TARGET_DIR/$state ]] || { echo "no build state in $CARGO_TARGET_DIR/$state" >&2; exit 1; }
    mkdir -p "$(dirname "$arg")"
    # Not the downloads (fetched again when needed) or the scratch folder. x86_64's state
    # folder holds aarch64's (agentfox-engine/aarch64), which stays out of x86_64's.
    excludes=(--exclude="$state/downloads" --exclude="$state/.tmp")
    if [[ $arch == x86_64 ]]; then
      excludes+=(--exclude=agentfox-engine/aarch64)
    fi
    tar -C "$CARGO_TARGET_DIR" "${excludes[@]}" -cf - "$state" | zstd -T0 -3 -q -o "$arg"
    ls -l "$arg"
    ;;
  unpack)
    [[ -f $arg ]] || usage
    mkdir -p "$CARGO_TARGET_DIR"
    zstd -d -q -c "$arg" | tar -C "$CARGO_TARGET_DIR" -xpf -
    rm -f -- "$arg"
    if [[ -d $CARGO_TARGET_DIR/$state ]]; then
      du -sh "$CARGO_TARGET_DIR/$state"
    else
      # aarch64 archives packed before the pack fix (e5cdd18be) are empty.
      echo "::warning::the archive holds no $arch build state; building from the start"
    fi
    ;;
  collect)
    [[ -n $arg ]] || usage
    mkdir -p "$arg"
    cp -a -- "$agentfox/engine/dist/." "$arg/"
    ls -lR "$arg" | head -n 40
    test -f "$arg/agentfox-engine-linux-$arch.tar.zst"
    ;;
  verdict)
    result=$(cat "$work/state" 2> /dev/null || echo none)
    case $result in
      resume)
        if [[ ${PHASE:-} == 3 ]]; then
          echo "::error::the $arch engine did not finish in three phases; dispatch again with resume_run_id set to this run"
          exit 1
        fi
        echo "The $arch engine goes on in the next phase."
        ;;
      done)
        failed=$(grep -E '^STEP .* EXIT=[1-9]' "$log" || true)
        if [[ -n $failed ]]; then
          echo "::error::$arch engine steps failed: $(cut -d' ' -f2 <<< "$failed" | paste -sd' ')"
          echo "$failed"
          exit 1
        fi
        echo "Every step of the $arch engine pipeline passed."
        ;;
      *)
        echo "::error::the $arch engine pipeline failed before its build finished"
        grep -E '^(STEP|Blocked)' "$log" 2> /dev/null || true
        exit 1
        ;;
    esac
    ;;
  *) usage ;;
esac
