#!/usr/bin/env bash
# release.sh must never publish a version bump that is not committed.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
repo="$work/repo"
mkdir -p "$repo/scripts" "$repo/misc" "$work/bin"
cp "$root/scripts/release.sh" "$root/scripts/docker-user.sh" "$repo/scripts/"

printf '[workspace.package]\nversion = "1.2.3"\n' >"$repo/Cargo.toml"
cat >"$repo/misc/prepare-release.sh" <<'STUB'
printf '[workspace.package]\nversion = "%s"\n' "$1" >Cargo.toml
STUB
# `gh`: nothing is published yet.
printf '#!/bin/sh\nexit 1\n' >"$work/bin/gh"
chmod +x "$work/bin/gh"

git -C "$repo" init -q
git -C "$repo" config user.email test@example.invalid
git -C "$repo" config user.name test
git -C "$repo" add -A
git -C "$repo" commit -qm initial
git -C "$repo" tag v1.2.3

# The build step is absent from the copy, so a started build fails at its banner.
built() { grep -q '^=== Linux' "$work/log"; }
release() {
    PATH="$work/bin:$PATH" GITHUB_REMOTE_URL="$repo" \
        bash "$repo/scripts/release.sh" --linux-only "$@" >"$work/log" 2>&1 || true
}
fail() {
    echo "FAIL: $1" >&2
    cat "$work/log" >&2
    exit 1
}

release
grep -q 'version = "1.2.4"' "$repo/Cargo.toml" || fail "no bump past the tag"
! built || fail "built right after bumping, before a commit"

release
! built || fail "built from an uncommitted bump"
grep -qi 'commit' "$work/log" || fail "does not ask for a commit"

git -C "$repo" commit -qam "prepare 1.2.4"
release
built || fail "a committed bump does not build"

# 1.2.4 is now tagged on a commit that HEAD has moved past.
git -C "$repo" tag v1.2.4
git -C "$repo" commit -q --allow-empty -m later
release --no-bump
! built || fail "built HEAD to publish under a tag of another commit"

echo "release bump: ok"
