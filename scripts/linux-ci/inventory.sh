#!/usr/bin/env bash
# Files per folder and the glibc floor of every ELF file of one of the round's folders
# (linux.yml). OUT/counts.txt gets the folder's files (the "together" count), links and size,
# the same for each folder in it, in browser/ and in the lib/ folders, and its biggest files;
# OUT/glibc-floor-LABEL.txt one line per ELF file: the newest GLIBC_ version it needs, its
# path, its interpreter and RUNPATH. Exit 1 when an ELF file needs a glibc newer than 2.31.
#
# usage: inventory.sh OUT LABEL DIR
set -euo pipefail
export LC_ALL=C
(($# == 3)) && [[ -d $3 ]] || { echo 'usage: inventory.sh OUT LABEL DIR' >&2; exit 2; }
out=$1 label=$2 dir=$3
floor=2.31
mkdir -p "$out"
files() { find "$1" -type f | wc -l; }
size() { du -sh "$1" | cut -f1; }
{
  echo "== $label: $(files "$dir") files, $(find "$dir" -type l | wc -l) links, $(size "$dir")"
  for sub in "$dir"/* "$dir"/lib/* "$dir"/browser/* "$dir"/browser/lib/*; do
    if [[ -d $sub && ! -L $sub ]]; then
      echo "  ${sub#"$dir"/}: $(files "$sub") files, $(size "$sub")"
    fi
  done
  find "$dir" -type f -size +5M -printf '%s %P\n' | sort -rn | head -n 15 |
    awk '{ printf "  big: %s %.1f MiB\n", $2, $1 / 1048576 }'
} | tee -a "$out/counts.txt"

report=$out/glibc-floor-$label.txt
over=()
newest=0
count=0
{
  echo "== $label: the newest GLIBC_ version each ELF file needs"
  while IFS= read -r -d '' file; do
    [[ $(head -c 4 "$file" | od -An -c | tr -d ' \n') == 177ELF ]] || continue
    count=$((count + 1))
    need=$(readelf -W -V "$file" 2> /dev/null |
      awk '/^Version needs section/ { on = 1; next } /^Version .* section/ { on = 0 } on' |
      grep -o 'GLIBC_[0-9][0-9.]*' | sed 's/^GLIBC_//' | sort -uV | tail -n 1 || true)
    interp=$(readelf -W -l "$file" 2> /dev/null | sed -n 's/.*Requesting program interpreter: \(.*\)]$/\1/p')
    runpath=$(readelf -W -d "$file" 2> /dev/null | sed -n 's/.*(\(RUNPATH\|RPATH\)).*\[\(.*\)\]$/\1=\2/p' | paste -sd' ')
    printf '%s\t%s\t%s\t%s\n' "${need:-none}" "${file#"$dir"/}" "${interp:+interp=$interp}" "$runpath"
    if [[ -n $need ]]; then
      if [[ $newest == 0 || $(printf '%s\n' "$need" "$newest" | sort -V | tail -n 1) == "$need" ]]; then
        newest=$need
      fi
      if [[ $(printf '%s\n' "$need" "$floor" | sort -V | tail -n 1) != "$floor" ]]; then
        over+=("${file#"$dir"/} (GLIBC_$need)")
      fi
    fi
  done < <(find "$dir" -type f -print0 | sort -z)
} > "$report"
line="$label: $count ELF files, the newest glibc any needs: $newest"
echo "$line" | tee -a "$report" "$out/counts.txt"
echo "- $line" >> "${GITHUB_STEP_SUMMARY:-/dev/null}"
if ((${#over[@]})); then
  printf 'needs a glibc newer than %s: %s\n' "$floor" "${over[@]}" | tee -a "$report"
  exit 1
fi
