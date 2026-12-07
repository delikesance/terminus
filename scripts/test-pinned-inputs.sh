#!/usr/bin/env bash
# What a release or CI runs must be named by content, not by a movable name.
set -uo pipefail
cd "$(dirname "$0")/.."
status=0
report() {
    echo "FAIL: $1" >&2
    echo "$2" >&2
    status=1
}

# Actions: a full commit id (a tag or branch can be moved).
loose="$(grep -HnE '^\s*(- )?uses:' .github/workflows/*.yml |
    grep -vE 'uses: +\./|@[0-9a-f]{40}( |$)')"
[[ -z "$loose" ]] || report "actions not pinned to a commit" "$loose"

# Container images: a digest.
loose="$(grep -HnE '^FROM |IMAGE:-' misc/*.Dockerfile scripts/release.sh |
    grep -v '@sha256:[0-9a-f]\{64\}')"
[[ -z "$loose" ]] || report "images not pinned to a digest" "$loose"

# No installer script fetched and run unchecked.
loose="$(grep -HnE 'sh\.rustup\.rs|curl[^|]*\| *(ba)?sh' misc/*.Dockerfile)"
[[ -z "$loose" ]] || report "unverified download in an image build" "$loose"

[[ "$status" == 0 ]] && echo "pinned inputs: ok"
exit "$status"
