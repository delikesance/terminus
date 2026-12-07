#!/usr/bin/env bash
#
# Terminus release build & publish (Linux x86_64 + Windows x86_64).
#
# Intended to run inside `nix develop .#release` (which provides cargo,
# cargo-xwin, the Windows MSVC std, fontconfig, krb5, gh, nfpm, minisign, nix
# and tar). Linux compilation runs in Docker against distro libraries,
# never against the Nix shell's libraries. A running Docker daemon is required.
# Without Nix (`make release-linux`), --linux-only needs only docker, gh,
# openssl and python3; nfpm then runs from its container image.
# The convenient entry point is the flake app:
#
#   nix run .#release                 # build Linux + Windows and publish
#   nix run .#release -- --build-only # build only, do not publish
#   nix run .#release -- --tag v1.2.3 # publish under an explicit tag
#
# Linux artifacts include terminus.nix (NixOS binary package expression).
set -euo pipefail

SCRIPT_PATH="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/$(basename "${BASH_SOURCE[0]}")"
ROOT="$(cd "$(dirname "$SCRIPT_PATH")/.." && pwd)"
cd "$ROOT"

# Target repository for `gh`. Defaults to the `github` git remote so the
# release never lands on the upstream fork by accident.
REPO="${GH_REPO:-}"
if [[ -z "$REPO" ]]; then
    REPO="$(git remote get-url github 2>/dev/null | sed -E -e 's#\.git$##' -e 's#^[^:]+[:/]([^/]+/[^/]+)$#\1#' || true)"
fi
[[ -z "$REPO" ]] && REPO="delikesance/terminus"
GITHUB_REMOTE_URL="${GITHUB_REMOTE_URL:-$(git remote get-url github 2>/dev/null || git remote get-url origin 2>/dev/null)}"

VERSION="$(grep -m 1 '^version = ' Cargo.toml | awk -F '"' '{print $2}')"
TAG="v${VERSION}"
TITLE=""
BUILD_ONLY=0
LINUX_ONLY=0
WINDOWS_ONLY=0
DRAFT=0
PRERELEASE=0
REPLACE=0
BUMP=1
NOTES=""

usage() {
    sed -n '3,9p' "$SCRIPT_PATH" | sed 's/^# \{0,1\}//'
    cat <<'EOF'
Options:
  --build-only     Build artifacts but do not publish to GitHub
  --linux-only     Only build the Linux artifact
  --windows-only   Only cross-compile the Windows artifact
  --tag <tag>      Release tag (default: $TAG)
  --draft          Mark the GitHub release as draft
  --prerelease     Mark the GitHub release as pre-release
  --replace        Replace the files of an already-published release
  --no-bump        Do not bump the version past the latest git tag
                   (a bump stops the run: commit and push it first)
  --title <title>  Release title (default: Terminus $TAG)
  --notes <text>   Release body; omit to auto-generate notes
  -h, --help       Show this help
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --build-only|--no-deploy) BUILD_ONLY=1 ;;
        --linux-only) LINUX_ONLY=1 ;;
        --windows-only) WINDOWS_ONLY=1 ;;
        --tag) TAG="${2:?--tag needs a value}"; BUMP=0; shift ;;
        --title) TITLE="${2:?--title needs a value}"; shift ;;
        --notes) NOTES="${2:?--notes needs a value}"; shift ;;
        --draft) DRAFT=1 ;;
        --prerelease) PRERELEASE=1 ;;
        --replace) REPLACE=1 ;;
        --no-bump) BUMP=0 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "release.sh: unknown option '$1' (see --help)" >&2; exit 2 ;;
    esac
    shift
done

# Publishing from a Cargo version that is not past the latest tag would rebuild
# an existing release: bump the patch version past that tag first.
auto_bump_version() {
    git fetch --tags --quiet 2>/dev/null || true
    local latest next
    latest="$(git tag --list 'v[0-9]*.[0-9]*.[0-9]*' | sed 's/^v//' | sort -V | tail -n 1)"
    [[ -z "$latest" ]] && return
    [[ "$VERSION" != "$latest" && "$(printf '%s\n%s\n' "$latest" "$VERSION" | sort -V | tail -n 1)" == "$VERSION" ]] && return
    next="${latest%.*}.$(( ${latest##*.} + 1 ))"
    echo "release.sh: Cargo is at $VERSION, latest tag is v$latest: bumping to $next"
    sh misc/prepare-release.sh "$next"
    # Stop here: the release is cut from a commit, and this bump is not in one.
    echo "release.sh: review and commit the bump, push it, then run again." >&2
    exit 1
}

# The tag points at HEAD, so what gets built must be what is committed. The
# assignment is on its own line so that a failing git stops the script.
if [[ "$BUILD_ONLY" == "0" ]]; then
    changes="$(git status --porcelain --untracked-files=no)"
    if [[ -n "$changes" ]]; then
        echo "release.sh: uncommitted changes; commit and push them first." >&2
        exit 1
    fi
fi

if [[ "$BUMP" == "1" && "$BUILD_ONLY" == "0" && "$REPLACE" == "0" ]]; then
    auto_bump_version
fi
TITLE="${TITLE:-Terminus ${TAG}}"

# The in-app updater compares the release tag with the version compiled into
# the binary; a mismatch would make every install re-download this release.
if [[ "$TAG" != "v${VERSION}" ]]; then
    echo "release.sh: tag $TAG does not match the Cargo version v${VERSION}" >&2
    echo "  bump [workspace.package] version in Cargo.toml instead" >&2
    exit 1
fi

# The tag comes from Cargo.toml, so forgetting to bump the version would
# rebuild and overwrite the files of the last release. Stop before building.
if [[ "$BUILD_ONLY" == "0" && "$REPLACE" == "0" ]] && command -v gh >/dev/null 2>&1 \
    && gh release view "$TAG" --repo "$REPO" >/dev/null 2>&1; then
    echo "release.sh: $TAG is already published on $REPO." >&2
    echo "  Bump the version first:  misc/prepare-release.sh <next version>" >&2
    echo "  (or pass --replace to overwrite that release's files)" >&2
    exit 1
fi

# A tag that already exists, here or on GitHub, is what the release would point
# at: it must be the commit being built.
if [[ "$BUILD_ONLY" == "0" ]]; then
    head_commit="$(git rev-parse HEAD)"
    local_tag="$(git rev-parse --quiet --verify "refs/tags/$TAG^{commit}" || true)"
    remote_refs="$(git ls-remote "$GITHUB_REMOTE_URL" "refs/tags/$TAG" "refs/tags/$TAG^{}")"
    # An annotated tag lists its commit last, as `^{}`.
    remote_tag="$(printf '%s\n' "$remote_refs" | awk 'NF { commit = $1 } END { print commit }')"
    for tagged in "$local_tag" "$remote_tag"; do
        if [[ -n "$tagged" && "$tagged" != "$head_commit" ]]; then
            echo "release.sh: tag $TAG points at ${tagged:0:12}, not at HEAD." >&2
            echo "  Check out that commit, or bump the version." >&2
            exit 1
        fi
    done
fi

# Windows installs update through their installer, so a published Windows build
# needs both. Checked before the hour of building.
if [[ "$LINUX_ONLY" == "0" && "$BUILD_ONLY" == "0" ]]; then
    # msibuild fixes the codepage without which Windows rejects the MSI.
    for tool in makensis wixl msibuild; do
        if ! command -v "$tool" >/dev/null 2>&1; then
            echo "release.sh: $tool not found; install it or pass --linux-only" >&2
            exit 1
        fi
    done
fi

# Fat LTO (Cargo.toml [profile.release]) can sit in the final link for an
# hour on constrained machines. Releases do not need it here; these env
# overrides are the same knobs the removed GitHub Actions release flow used.
export CARGO_PROFILE_RELEASE_LTO="${CARGO_PROFILE_RELEASE_LTO:-false}"
export CARGO_PROFILE_RELEASE_CODEGEN_UNITS="${CARGO_PROFILE_RELEASE_CODEGEN_UNITS:-16}"
export CARGO_PROFILE_RELEASE_DEBUG="${CARGO_PROFILE_RELEASE_DEBUG:-0}"

# nfpm from PATH (Nix release shell), else its official container image.
NFPM_IMAGE="${NFPM_IMAGE:-ghcr.io/goreleaser/nfpm:v2.43.0@sha256:929e1056ba69bf1da57791e851d210e9d6d4f528fede53a55bd43cf85674450c}"
source "$ROOT/scripts/docker-user.sh"
run_nfpm() {
    if command -v nfpm >/dev/null 2>&1; then
        VERSION="$VERSION" nfpm "$@"
        return
    fi
    docker run --rm --user "$(docker_user)" -e VERSION="$VERSION" \
        -v "$ROOT:$ROOT" -w "$ROOT" "$NFPM_IMAGE" "$@"
}

DIST_DIR="$ROOT/dist"
# Start empty: files left by an earlier build (another version's .deb/.rpm)
# would otherwise be picked up by the globs below and published again.
rm -rf "$DIST_DIR"
mkdir -p "$DIST_DIR"
UPLOAD=()

if [[ "$WINDOWS_ONLY" == "0" ]]; then
    echo "=== Linux x86_64: isolated distro build ==="
    bash "$ROOT/scripts/build-linux-release.sh"
    BIN="$ROOT/target/linux-release/x86_64-unknown-linux-gnu/release/terminus"
    python3 "$ROOT/scripts/check-linux-release.py" "$BIN"
    # Every distribution format consumes this validated copy. Never package
    # target/release: it may contain an unrelated local/Nix development build.
    mkdir -p "$DIST_DIR/linux"
    install -m755 "$BIN" "$DIST_DIR/linux/terminus"
    BIN="$DIST_DIR/linux/terminus"

    # Portable tarball (Arch, NixOS, and other distros without a native package).
    STAGE="$(mktemp -d)"
    mkdir -p "$STAGE/terminus"
    cp "$BIN" "$STAGE/terminus/terminus"
    cp misc/terminus.desktop "$STAGE/terminus/" 2>/dev/null || true
    cp misc/logo.svg "$STAGE/terminus/" 2>/dev/null || true
    cp misc/rio.terminfo "$STAGE/terminus/" 2>/dev/null || true
    TARBALL="$DIST_DIR/terminus-linux-x86_64.tar.gz"
    tar -czf "$TARBALL" -C "$STAGE" terminus
    rm -rf "$STAGE"
    UPLOAD+=("$TARBALL")

    # NixOS binary package expression (fetchurl + autoPatchelf).
    # Users: pkgs.callPackage ./terminus.nix { }
    if [[ -f "$ROOT/misc/nix/terminus-bin.nix.in" ]]; then
        echo "Generating dist/terminus.nix for NixOS users..."
        TARBALL_HASH="sha256-$(openssl dgst -sha256 -binary "$TARBALL" | base64 -w0)"
        sed \
            -e "s|@VERSION@|${VERSION}|g" \
            -e "s|@TARBALL_HASH@|${TARBALL_HASH}|g" \
            "$ROOT/misc/nix/terminus-bin.nix.in" \
            > "$DIST_DIR/terminus.nix"
        UPLOAD+=("$DIST_DIR/terminus.nix")
    else
        echo "release.sh: misc/nix/terminus-bin.nix.in missing; skipping terminus.nix" >&2
    fi

    # Debian/Ubuntu (.deb) and Fedora/RHEL (.rpm) packages via nfpm.
    echo "Packaging .deb and .rpm with nfpm..."
    for format in deb rpm; do
        run_nfpm package -p "$format" -f misc/nfpm-terminus.yaml -t "$DIST_DIR"
    done
    for f in "$DIST_DIR"/terminus_*.deb "$DIST_DIR"/terminus-*.rpm; do
        [[ -f "$f" ]] && UPLOAD+=("$f")
    done

    echo "Linux artifacts written."
fi

if [[ "$LINUX_ONLY" == "0" ]]; then
    echo "=== Windows x86_64: cargo xwin build --locked --release -p rioterm --target x86_64-pc-windows-msvc --features wgpu ==="
    export XWIN_CACHE_DIR="${XWIN_CACHE_DIR:-$ROOT/.dev/xwin-cache}"
    mkdir -p "$XWIN_CACHE_DIR"
    # terminus-bridge embeds the Linux helper run on servers. The release shell
    # has no musl toolchain, so take the one built (and checked to be static)
    # in the Linux release image.
    TERMINUS_HELPER_ONLY=1 bash "$ROOT/scripts/build-linux-release.sh"
    install -D -m 755 \
        "$ROOT/target/linux-release/x86_64-unknown-linux-musl/release/terminus-walk" \
        "${CARGO_TARGET_DIR:-$ROOT/target}/x86_64-unknown-linux-musl/release/terminus-walk"
    TERMINUS_REQUIRE_WALK=1 \
        cargo xwin build --locked --release -p rioterm --target x86_64-pc-windows-msvc --features wgpu

    WIN_BIN="$(find "$ROOT/target/x86_64-pc-windows-msvc/release" -maxdepth 1 -type f -name terminus.exe | head -1)"
    if [[ -z "$WIN_BIN" ]]; then
        echo "release.sh: terminus.exe not found in target/x86_64-pc-windows-msvc/release" >&2
        exit 1
    fi
    # Zip the in-app updater installs from (per-user and portable copies
    # replace their own executable; the entry stays terminus.exe, see
    # WINDOWS_BINARY in crates/terminus-update).
    WIN_STAGE="$(mktemp -d)"
    cp "$WIN_BIN" "$WIN_STAGE/terminus.exe"
    rm -f "$DIST_DIR/terminus-windows-x86_64.zip"
    (cd "$WIN_STAGE" && zip -q -9 "$DIST_DIR/terminus-windows-x86_64.zip" terminus.exe)
    rm -rf "$WIN_STAGE"
    UPLOAD+=("$DIST_DIR/terminus-windows-x86_64.zip")

    # Build Windows NSIS Setup Wizard (.exe)
    if command -v makensis >/dev/null 2>&1; then
        echo "Building Windows installer (terminus-setup-x86_64.exe) with NSIS..."
        makensis             -DVERSION="$VERSION"             -DSRCDIR="$ROOT"             -DEXEPATH="$WIN_BIN"             -DOUTFILE="$DIST_DIR/terminus-setup-x86_64.exe"             "$ROOT/misc/windows/installer.nsi"
        UPLOAD+=("$DIST_DIR/terminus-setup-x86_64.exe")
    else
        echo "release.sh: makensis not found; skipping NSIS installer" >&2
    fi

    # Build Windows MSI Package (.msi)
    if command -v wixl >/dev/null 2>&1; then
        echo "Building Windows MSI package (terminus-x86_64.msi) with wixl..."
        TMP_WXS="$(mktemp --suffix=.wxs)"
        sed -e "s#\${VERSION}#$VERSION#g" -e "s#\${EXEPATH}#$WIN_BIN#g" "$ROOT/misc/windows/terminus.wxs" > "$TMP_WXS"
        OUT_MSI="$DIST_DIR/terminus-x86_64.msi"
        wixl -a x64 "$TMP_WXS" -o "$OUT_MSI"

        # NOTE: wixl/msitools may leave the MSI string-table codepage as 0,
        # which Windows Installer rejects with “Impossible d'ouvrir ce package...”.
        # Patch it via _ForceCodepage=1252 using msibuild.
        if command -v msibuild >/dev/null 2>&1; then
            TMP_IDT="$(mktemp --suffix=.idt)"
            printf "\r\n\r\n1252\t_ForceCodepage\r\n" > "$TMP_IDT"
            msibuild "$OUT_MSI" -i "$TMP_IDT" >/dev/null 2>&1 || true
            rm -f "$TMP_IDT"
        fi

        rm -f "$TMP_WXS"
        UPLOAD+=("$OUT_MSI")
    else
        echo "release.sh: wixl not found; skipping MSI package" >&2
    fi

    echo "Windows installer artifacts written."
fi

echo "=== Checksums ==="
(cd "$DIST_DIR" && sha256sum "${UPLOAD[@]##*/}" > checksums.txt)

# A release built in several runs keeps the checksums of what this run did not
# rebuild. Failing to fetch them stops before anything is replaced.
if [[ "$BUILD_ONLY" == "0" ]] && command -v gh >/dev/null 2>&1 \
    && gh release view "$TAG" --repo "$REPO" >/dev/null 2>&1; then
    assets="$(gh release view "$TAG" --repo "$REPO" --json assets --jq '.assets[].name')"
    if grep -qx checksums.txt <<< "$assets"; then
        published="$(mktemp -d)"
        gh release download "$TAG" --repo "$REPO" --pattern checksums.txt --dir "$published"
        awk 'NR == FNR { rebuilt[$2]; print; next } !($2 in rebuilt)' \
            "$DIST_DIR/checksums.txt" "$published/checksums.txt" > "$published/merged"
        cp "$published/merged" "$DIST_DIR/checksums.txt"
        rm -rf "$published"
    else
        echo "release.sh: $TAG has no checksums.txt (interrupted upload?):" >&2
        echo "  only the files of this run get one; rebuild the other platform too." >&2
    fi
fi
UPLOAD+=("$DIST_DIR/checksums.txt")

if [[ "$BUILD_ONLY" == "1" ]]; then
    echo "Build complete (no publish). Artifacts:"
    ls -lah "${UPLOAD[@]}"
    exit 0
fi

echo "=== GitHub release: $TAG (repo $REPO) ==="
if ! command -v gh >/dev/null 2>&1; then
    echo "release.sh: 'gh' is required to publish (gh not found in PATH)" >&2
    exit 1
fi

gh_flags=(--repo "$REPO")
# Only `gh release create` knows these two.
create_flags=()
[[ "$DRAFT" == "1" ]] && create_flags+=(--draft)
[[ "$PRERELEASE" == "1" ]] && create_flags+=(--prerelease)

if gh release view "$TAG" "${gh_flags[@]}" >/dev/null 2>&1; then
    echo "Release $TAG exists; replacing its assets (--replace)."
    gh release upload "$TAG" "${UPLOAD[@]}" "${gh_flags[@]}" --clobber
else
    # `gh release create` cannot reuse an unpushed local tag, so push the
    # tag first when it exists (the prepare-release.sh ceremony tags before
    # releasing). When there is no tag yet, let gh create it at HEAD.
    if [[ -n "$(git tag -l "$TAG")" ]]; then
        echo "Pushing tag $TAG to $REPO..."
        git push "${GITHUB_REMOTE_URL}" "$TAG" || {
            echo "release.sh: failed to push tag $TAG" >&2
            exit 1
        }
    else
        gh_flags+=(--target "$(git rev-parse HEAD)")
    fi
    gh_flags+=("${create_flags[@]}")

    echo "Creating release $TAG."
    if [[ -n "$NOTES" ]]; then
        gh release create "$TAG" "${UPLOAD[@]}" --title "$TITLE" --notes "$NOTES" "${gh_flags[@]}"
    else
        gh release create "$TAG" "${UPLOAD[@]}" --title "$TITLE" --generate-notes "${gh_flags[@]}"
    fi
fi

echo "Done. Release: https://github.com/$REPO/releases/tag/$TAG"
