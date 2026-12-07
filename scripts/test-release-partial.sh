#!/usr/bin/env bash
# A release published in two runs keeps every checksum, and one that lacks a
# Windows installer is not published at all. Builds nothing.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
repo="$work/repo"
published="$work/published"
mkdir -p "$repo/scripts" "$repo/misc/windows" "$work/bin" "$published"
cp "$root/scripts/release.sh" "$root/scripts/docker-user.sh" "$repo/scripts/"
printf '[workspace.package]\nversion = "1.2.3"\n' >"$repo/Cargo.toml"
touch "$repo/misc/windows/installer.nsi" "$repo/misc/windows/terminus.wxs"

# Stand-ins for the build: each writes the files the real step would.
cat >"$repo/scripts/build-linux-release.sh" <<'STUB'
for d in x86_64-unknown-linux-gnu/release/terminus x86_64-unknown-linux-musl/release/terminus-walk; do
    mkdir -p "$(dirname "target/linux-release/$d")" && echo binary >"target/linux-release/$d"
done
STUB
printf '' >"$repo/scripts/check-linux-release.py"

stub() { cat >"$work/bin/$1" && chmod +x "$work/bin/$1"; }
stub nfpm <<'STUB'
#!/bin/sh
while [ $# -gt 0 ]; do
    case "$1" in -p) format=$2 ;; -t) dist=$2 ;; esac
    shift
done
case "$format" in deb) echo p >"$dist/terminus_1.2.3_amd64.deb" ;; rpm) echo p >"$dist/terminus-1.2.3-1.x86_64.rpm" ;; esac
STUB
stub cargo <<'STUB'
#!/bin/sh
# A release builds exactly what Cargo.lock says.
case " $* " in *" --locked "*) ;; *) echo "cargo ran without --locked" >&2; exit 1 ;; esac
mkdir -p target/x86_64-pc-windows-msvc/release
echo exe >target/x86_64-pc-windows-msvc/release/terminus.exe
STUB
stub makensis <<'STUB'
#!/bin/sh
for a in "$@"; do case "$a" in -DOUTFILE=*) echo setup >"${a#-DOUTFILE=}" ;; esac; done
STUB
stub wixl <<'STUB'
#!/bin/sh
while [ $# -gt 0 ]; do [ "$1" = -o ] && echo msi >"$2"; shift; done
STUB
printf '#!/bin/sh\n' | stub msibuild
# `gh`: a release is the directory of its assets.
stub gh <<STUB
#!/usr/bin/env bash
published="$published"
# Only "create" takes these two, as with the real gh.
if [[ "\$2" != create && " \$* " =~ " --"(draft|prerelease)" " ]]; then
    echo "unknown flag for gh release \$2" >&2
    exit 1
fi
if [[ "\$2" == create ]]; then echo "\$*" >"$work/create-args"; fi
case "\$2" in
    view)
        [[ -n "\$(ls "\$published")" ]] || exit 1
        if [[ " \$* " == *" --json "* ]]; then ls "\$published"; fi ;;
    download)
        while [[ \$# -gt 0 ]]; do [[ "\$1" == --dir ]] && dir="\$2"; shift; done
        cp "\$published/checksums.txt" "\$dir/" ;;
    create|upload)
        for a in "\$@"; do
            if [[ -f "\$a" ]]; then cp "\$a" "\$published/"; fi
        done ;;
esac
STUB

git -C "$repo" init -q
git -C "$repo" config user.email test@example.invalid
git -C "$repo" config user.name test
printf 'target/\ndist/\n.dev/\n' >"$repo/.gitignore"
git -C "$repo" add -A
git -C "$repo" commit -qm initial

release() {
    PATH="$work/bin:$PATH" GITHUB_REMOTE_URL="$repo" \
        bash "$repo/scripts/release.sh" --no-bump "$@" >"$work/log" 2>&1
}
fail() {
    echo "FAIL: $1" >&2
    cat "$work/log" >&2
    exit 1
}

release --linux-only || fail "the Linux release did not publish"
release --windows-only --replace || fail "adding Windows did not publish"
(cd "$published" && sha256sum --check --quiet checksums.txt) || fail "checksums do not verify"
for name in terminus-linux-x86_64.tar.gz terminus_1.2.3_amd64.deb terminus-1.2.3-1.x86_64.rpm \
    terminus-windows-x86_64.zip terminus-setup-x86_64.exe terminus-x86_64.msi; do
    [[ "$(grep -c " $name\$" "$published/checksums.txt")" == 1 ]] ||
        fail "checksums.txt does not list $name once"
done

# An upload cut short before checksums.txt can still be completed.
rm "$published/checksums.txt"
release --linux-only --replace || fail "a release without checksums.txt is stuck"
grep -q ' terminus-linux-x86_64.tar.gz$' "$published/checksums.txt" ||
    fail "the rerun published no checksums"

# A draft or pre-release is created as such, and can be replaced like any other.
rm "$published"/*
release --linux-only --draft --prerelease || fail "a draft did not publish"
grep -q -- '--draft --prerelease' "$work/create-args" || fail "not created as a draft"
rm "$work/create-args"
release --linux-only --replace --draft --prerelease || fail "a draft cannot be replaced"
[[ ! -e "$work/create-args" ]] || fail "replacing a draft created a second release"

# Everything the system has, except makensis.
mkdir "$work/sys"
for tool in /usr/bin/* /bin/*; do
    [[ "${tool##*/}" == makensis || -e "$work/sys/${tool##*/}" ]] || ln -s "$tool" "$work/sys/"
done
rm "$work/bin/makensis" "$published"/*
without_makensis() {
    PATH="$work/bin:$work/sys" GITHUB_REMOTE_URL="$repo" \
        "$work/sys/bash" "$repo/scripts/release.sh" --no-bump --windows-only "$@" >"$work/log" 2>&1
}
! without_makensis || fail "published Windows without its setup wizard"
grep -q 'makensis not found; install it' "$work/log" || fail "stopped for another reason"
[[ -z "$(ls "$published")" ]] || fail "uploaded part of a release"
without_makensis --build-only || fail "--build-only needs no installer tool"

echo "release partial: ok"
