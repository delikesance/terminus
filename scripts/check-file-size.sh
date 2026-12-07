#!/usr/bin/env bash
# Fails when a Terminus source file exceeds the hard line budget and is not
# in the allowlist. Each entry is "path cap": the file may not grow past its
# cap. The allowlist may only shrink: no new entry, no higher cap, and an
# entry whose file is now under budget is reported as stale so it gets removed.
set -euo pipefail

SOFT=300
HARD=500
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
ALLOWLIST="$ROOT/scripts/file-size-allowlist.txt"
BASE_REF="${FILE_SIZE_BASE_REF:-origin/main}"
EXEMPT='(/icons\.rs|/os_icons\.rs)$'

entries() { grep -vE '^[[:space:]]*(#|$)' || true; }

allowed() { [[ -f "$ALLOWLIST" ]] && awk -v f="$1" '$1 == f { found = 1 } END { exit !found }' "$ALLOWLIST"; }

status=0
soft=0
while IFS= read -r file; do
  [[ "$file" =~ $EXEMPT ]] && continue
  lines=$(wc -l <"$ROOT/$file")
  if ((lines > HARD)); then
    allowed "$file" && continue
    echo "error: $file has $lines lines (hard limit $HARD)"
    status=1
  elif ((lines > SOFT)); then
    soft=$((soft + 1))
  fi
done < <(cd "$ROOT" && git ls-files 'crates/*.rs' 'frontends/rioterm/src/*.rs')

if [[ -f "$ALLOWLIST" ]]; then
  while read -r file cap; do
    if [[ ! -f "$ROOT/$file" ]] || (($(wc -l <"$ROOT/$file") <= HARD)); then
      echo "error: $file is under budget, remove it from the allowlist"
      status=1
    elif [[ ! "$cap" =~ ^[1-9][0-9]*$ ]]; then
      echo "error: $file needs a line cap in the allowlist"
      status=1
    elif (($(wc -l <"$ROOT/$file") > cap)); then
      echo "error: $file grew past its cap of $cap lines; split it"
      status=1
    fi
  done < <(entries <"$ALLOWLIST")

  if base=$(git -C "$ROOT" show "$BASE_REF:scripts/file-size-allowlist.txt" 2>/dev/null); then
    while read -r file cap; do
      # A base entry without a cap predates the caps.
      if ! base_cap=$(awk -v f="$file" '$1 == f { print $2; found = 1 } END { exit !found }' <<<"$base"); then
        echo "error: $file is a new allowlist entry; the allowlist may only shrink"
        status=1
      elif [[ -n "$base_cap" && "$cap" =~ ^[1-9][0-9]*$ ]] && ((cap > base_cap)); then
        echo "error: the cap of $file went up from $base_cap to $cap"
        status=1
      fi
    done < <(entries <"$ALLOWLIST")
  elif [[ -n "${CI:-}" ]]; then
    echo "error: $BASE_REF allowlist unavailable, cannot check for new entries"
    status=1
  else
    echo "warning: $BASE_REF allowlist unavailable, skipping the no-new-entries check"
  fi
fi

echo "files over soft limit ($SOFT): $soft"
exit "$status"
