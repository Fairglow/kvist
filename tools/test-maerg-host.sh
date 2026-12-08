#!/usr/bin/env bash
set -euo pipefail

if [[ $(uname -s) != Linux || -e /.galla-sandbox || -L /.galla-sandbox ]]; then
    printf '%s\n' 'Maerg host tests require outer Linux with working Bubblewrap; they cannot run inside Galla.' >&2
    exit 1
fi
if [[ -z ${KVIST_GALLA:-} || ! -f $KVIST_GALLA || -L $KVIST_GALLA || ! -x $KVIST_GALLA ]]; then
    printf '%s\n' 'Set KVIST_GALLA to an installed executable runner outside the worktree.' >&2
    exit 1
fi
KVIST_GALLA=$(realpath -- "$KVIST_GALLA")
worktree=$(git rev-parse --show-toplevel)
if [[ $KVIST_GALLA == "$worktree/"* ]]; then
    printf '%s\n' 'The outer-host runner must be installed outside the worktree.' >&2
    exit 1
fi
"$KVIST_GALLA" --kvist-sandbox-probe-v1 >/dev/null
export KVIST_GALLA KVIST_GALLA_TEST_BIN="$KVIST_GALLA"

for tool in go node python3 rustup; do
    if ! command -v "$tool" >/dev/null; then
        printf 'Maerg host tests require %s on the outer host PATH.\n' "$tool" >&2
        exit 1
    fi
done

status=0
cargo test --offline --locked -p kvist-maerg --lib \
    vendor_command::protected_tests:: -- --ignored || status=$?
cargo test --offline --locked --no-fail-fast -p kvist-maerg \
    --test dogfood_boundary --test language_offline_e2e --test sandbox_toolchain \
    -- --ignored --test-threads=1 || status=$?
cargo test --offline --locked -p kvist-maerg --test offline_cargo_verification_e2e \
    offline_cargo_verification_uses_pinned -- --ignored --test-threads=1 || status=$?
exit "$status"
