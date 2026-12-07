#!/usr/bin/env bash
# Run each GPUI recipe in a fresh disposable session on the builder.
set -u
export PYTHONUNBUFFERED=1
if [[ $# -lt 2 || $# -gt 3 || ! -x $1 || ! -x $2 ]]; then
  echo "Usage: $0 APP DAEMON [OUTPUT]" >&2
  exit 2
fi
app=$1
daemon=$2
case "$app" in /*) ;; *) app="$PWD/$app" ;; esac
case "$daemon" in /*) ;; *) daemon="$PWD/$daemon" ;; esac
if [[ -n ${3:-} ]]; then
  output=$3
  case "$output" in /*) ;; *) output="$PWD/$output" ;; esac
else
  output=target/gpui-screens
fi
cd "$(dirname "${BASH_SOURCE[0]}")/.." || exit 1
# GPUI_CAPTURE_THEME and GPUI_CAPTURE_SHARD let separate builder worktrees
# share the full matrix. A targeted rerun uses GPUI_CAPTURE_RECIPES instead.
themes=(dark light)
case ${GPUI_CAPTURE_THEME:-both} in
  both) ;;
  dark|light) themes=("$GPUI_CAPTURE_THEME") ;;
  *) echo 'GPUI_CAPTURE_THEME must be dark, light, or both' >&2; exit 2 ;;
esac
shard=${GPUI_CAPTURE_SHARD:-all}
case $shard in
  all|1/2|2/2) ;;
  *) echo 'GPUI_CAPTURE_SHARD must be 1/2, 2/2, or all' >&2; exit 2 ;;
esac
read -r -a requested <<< "${GPUI_CAPTURE_RECIPES:-}"
if (( ${#requested[@]} != 0 )) && [[ $shard != all ]]; then
  echo 'Specify a shard or a recipe list, not both' >&2
  exit 2
fi

failed=0
# Called through the recipe dispatcher below.
# shellcheck disable=SC2329
capture() {
  local recipe=$1 rc=0 bound=6m
  # These walk through many screens on one daemon, so they need longer than one screen family.
  [[ $recipe != full && $recipe != dashboard-only && $recipe != mock-parity ]] || bound=18m
  shift
  printf '\n=== gpui-%s-%s ===\n' "$theme" "$recipe"
  # The Python driver bounds individual screen waits. Also bound the whole recipe
  # so startup, cleanup or repeated slow screens cannot block later recipes.
  timeout --kill-after=90s "$bound" python3 scripts/capture-gpui-screens.py --skip-terminal \
    --no-build --app "$app" --daemon "$daemon" --theme "$theme" \
    --output "$output" "$@" || rc=$?
  printf 'STEP gpui-%s-%s EXIT=%s\n' "$theme" "$recipe" "$rc"
  if (( rc != 0 )); then
    failed=1
  fi
}

recipes() {
  local recipe page
  local emit=$1
  for recipe in worker-rows parity-panels startup-only shell-only pickers-only \
    picker-notices subagent-bar composer-dialogs mock-parity \
    quote-selection surface-selection composer-mentions composer-paste composer-recall \
    questions active-run motion-only sidebar-only transcript activity-only \
    run-notices new-divider; do
    "$emit" "$recipe" "--$recipe"
  done

  # Start each Settings page separately: a failed marker after an action can
  # leave a modal open, so only a fresh recipe can safely continue.
  for page in general chat appearance notifications agents models; do
    "$emit" "preference-failures-$page" --preference-failures --settings "$page"
  done
  for page in providers models; do
    "$emit" "settings-failures-$page" --settings-failures --settings "$page"
  done
  for page in agents bots general network; do
    "$emit" "settings-avatars-$page" --settings-avatars --settings "$page"
  done
  for page in chat agents bots models appearance media editor-terminal memory network; do
    "$emit" "desk2-failures-$page" --desk2-failures --settings "$page"
  done
  for page in general chat appearance notifications shortcuts providers models agents bots \
    memory media usage tools extensions skills hooks editor-terminal browser machines \
    projects secrets network data; do
    "$emit" "settings-$page" --settings "$page"
  done

  if [[ ${GPUI_CAPTURE_EXTRAS:-0} == 1 ]] || (( ${#requested[@]} != 0 )); then
    "$emit" dashboard-only --dashboard-only
    "$emit" full
  fi
  # Append this recipe to preserve the established assignment of the rest.
  "$emit" settings-model-overrides --settings model-overrides
  "$emit" browser-scroll --browser-scroll
}

matrix=()
# shellcheck disable=SC2329
collect() { matrix+=("$1"); }
recipes collect
for name in "${requested[@]}"; do
  found=0
  for recipe in "${matrix[@]}"; do
    if [[ $name == "$recipe" ]]; then found=1; break; fi
  done
  if (( !found )); then printf 'Unknown GPUI recipe: %s\n' "$name" >&2; exit 2; fi
done

# Alternate assignments so both shards get long flows and short settings pages.
index=0
# shellcheck disable=SC2329
select_recipe() {
  local recipe=$1 assignment theme name
  assignment=$((index++ % 2 + 1))
  if [[ $shard != all && $shard != "$assignment/2" ]]; then return; fi
  if (( ${#requested[@]} != 0 )); then
    local selected=0
    for name in "${requested[@]}"; do
      if [[ $name == "$recipe" ]]; then selected=1; break; fi
    done
    if (( !selected )); then return; fi
  fi
  for theme in "${themes[@]}"; do capture "$@"; done
}
recipes select_recipe

# Only report the unsupported terminal cases once per theme, never as passes.
if (( ${#requested[@]} == 0 )) && [[ $shard != 2/2 ]]; then
  for theme in "${themes[@]}"; do
    for recipe in focus-only editor-terminal-failures; do
      printf 'STEP gpui-%s-%s SKIPPED (requires terminal)\n' "$theme" "$recipe"
    done
  done
fi
exit "$failed"
