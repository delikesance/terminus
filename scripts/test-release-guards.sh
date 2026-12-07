#!/usr/bin/env bash
#
# Tests for the guards of scripts/release.sh: tag/version mismatch and an
# already published release. Builds nothing.
#
#   bash scripts/test-release-guards.sh
set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
FAILED=0

pass() { echo "ok   - $1"; }
fail() { echo "FAIL - $1"; FAILED=1; }

# Publishing again under a tag that already has a release used to replace
# its files silently. It must stop before building, unless --replace.
mkdir -p "$WORK/bin"
cat > "$WORK/bin/gh" <<'GH'
#!/bin/sh
# `gh release view` succeeds: the release exists. Anything else is a bug.
[ "$1 $2" = "release view" ] && exit 0
echo "unexpected gh $*" >&2; exit 97
GH
cat > "$WORK/bin/cargo" <<'CARGO'
#!/bin/sh
echo "cargo must not run" >&2; exit 98
CARGO
chmod +x "$WORK/bin/gh" "$WORK/bin/cargo"
cat > "$WORK/bin/docker" <<'DOCKER'
#!/bin/sh
echo "docker must not run" >&2; exit 98
DOCKER
chmod +x "$WORK/bin/docker"
# Present, so that publishing Windows gets as far as building.
for tool in makensis wixl msibuild; do
    printf '#!/bin/sh\n' > "$WORK/bin/$tool"
    chmod +x "$WORK/bin/$tool"
done
VERSION="$(grep -m 1 '^version = ' "$ROOT/Cargo.toml" | awk -F '"' '{print $2}')"
# --replace reaches dist cleanup: run release guards in an isolated repository
# so these tests cannot delete the developer's existing release artifacts.
mkdir -p "$WORK/repo/scripts"
cp "$ROOT/scripts/release.sh" "$ROOT/scripts/build-linux-release.sh" \
    "$ROOT/scripts/docker-user.sh" "$WORK/repo/scripts/"
cp "$ROOT/Cargo.toml" "$ROOT/rust-toolchain.toml" "$WORK/repo/"
git -C "$WORK/repo" init -q
git -C "$WORK/repo" add -A
git -C "$WORK/repo" -c user.name=test -c user.email=test@example.invalid commit -qm tree
# Everything runs in that copy: a broken guard reaches only stand-ins.
# The updater compares the release tag with the version compiled into the
# binary: a mismatch would make every install re-download the update.
if ! PATH="$WORK/bin:$PATH" GITHUB_REMOTE_URL="$WORK/repo" \
    bash "$WORK/repo/scripts/release.sh" --build-only --tag v0.0.0-mismatch \
    >"$WORK/out" 2>&1 && grep -q "does not match" "$WORK/out"; then
    pass "release.sh rejects a tag that differs from the Cargo version"
else
    fail "release.sh rejects a tag that differs from the Cargo version"; cat "$WORK/out"
fi

PATH="$WORK/bin:$PATH" GH_REPO=test/terminus GITHUB_REMOTE_URL="$WORK/repo" \
    bash "$WORK/repo/scripts/release.sh" >"$WORK/out" 2>&1
status=$?
if [[ $status -ne 0 ]] && grep -q "already published" "$WORK/out" \
    && grep -q "prepare-release.sh" "$WORK/out" \
    && ! grep -Eq "(cargo|docker) must not run" "$WORK/out"; then
    pass "release.sh refuses to overwrite v$VERSION before building"
else
    fail "release.sh refuses to overwrite v$VERSION before building"; cat "$WORK/out"
fi
PATH="$WORK/bin:$PATH" GH_REPO=test/terminus GITHUB_REMOTE_URL="$WORK/repo" \
    bash "$WORK/repo/scripts/release.sh" --replace >"$WORK/out" 2>&1
if grep -q "docker must not run" "$WORK/out"; then
    pass "--replace goes on to build"
else
    fail "--replace goes on to build"; cat "$WORK/out"
fi

exit "$FAILED"
