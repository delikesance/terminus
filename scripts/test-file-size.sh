#!/usr/bin/env bash
# check-file-size.sh in a throwaway repository: capped entries, no way around
# the comparison with the base branch in CI.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
repo="$(mktemp -d)"
trap 'rm -rf "$repo"' EXIT
mkdir -p "$repo/scripts" "$repo/crates/a"
cp "$root/scripts/check-file-size.sh" "$repo/scripts/"
list="$repo/scripts/file-size-allowlist.txt"
git -C "$repo" init -q
git -C "$repo" config user.email test@example.invalid
git -C "$repo" config user.name test

lines() { seq "$1" >"$repo/crates/a/big.rs"; }
lines 600
echo 'crates/a/big.rs 600' >"$list"
git -C "$repo" add -A
git -C "$repo" commit -qm base

check() { CI="${CI_VALUE-true}" FILE_SIZE_BASE_REF="${base:-HEAD}" bash "$repo/scripts/check-file-size.sh" >"$repo/log" 2>&1; }
fail() {
    echo "FAIL: $1" >&2
    cat "$repo/log" >&2
    exit 1
}

check || fail "a file at its cap is within budget"
lines 601
! check || fail "an allowlisted file grew past its cap"
echo 'crates/a/big.rs 601' >"$list"
! check || fail "a cap was raised"
lines 550
echo 'crates/a/big.rs 550' >"$list"
check || fail "a lower cap is fine"
echo 'crates/a/big.rs' >"$list"
! check || fail "an entry without a cap"
echo 'crates/a/big.rs 550' >"$list"
# Bash would read a leading zero as octal, and "0999" as no number at all.
lines 600
echo 'crates/a/big.rs 0999' >"$list"
! check || fail "a cap with a leading zero let the file grow"
lines 550
seq 600 >"$repo/crates/a/other.rs"
git -C "$repo" add crates
printf 'crates/a/big.rs 550\ncrates/a/other.rs 600\n' >"$list"
! check || fail "a new entry"
git -C "$repo" rm -qf crates/a/other.rs
echo 'crates/a/big.rs 550' >"$list"
base=nowhere
! check || fail "CI passed without the base to compare with"
CI_VALUE='' check || fail "a local run without the base only warns"

echo "file size check: ok"
