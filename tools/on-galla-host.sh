#!/usr/bin/env bash
set -euo pipefail

if [[ ${1:-} == --guest ]]; then
    [[ $# == 2 ]] || exit 2
    mapfile -d '' -t invocation < "$2"
    if ((${#invocation[@]} == 0)); then
        printf '%s\n' 'Missing Galla test guest invocation.' >&2
        exit 2
    fi
    env "${invocation[@]}"
    printf 'passed\n' > "$2"
    exit 0
fi

if (($# == 0)); then
    printf 'Usage: KVIST_GALLA=/path/to/galla bash %s command [args...]\n' "$0" >&2
    exit 2
fi

printf 'Galla test kernel: %s\n' "$(uname -sr)"
if diagnostic=$("${KVIST_GALLA:?Set KVIST_GALLA to the built runner}" --kvist-sandbox-probe-v1 2>&1); then
    exec "$@"
else
    status=$?
fi
printf '%s\n' "$diagnostic" >&2
if [[ -z ${KVIST_TEST_KERNEL:-} || $diagnostic != *"pathname socket isolation requires Linux Landlock ABI 9:"* ]]; then
    exit "$status"
fi

if [[ ! -r /dev/kvm || ! -w /dev/kvm ]]; then
    printf '%s\n' 'The ABI-capable Galla test guest requires access to /dev/kvm.' >&2
    exit 1
fi

# Expose the prepared CI checkout, Cargo cache, build and report paths at
# unchanged locations. Re-run the real probe in the guest without a fallback.
cargo_home=${CARGO_HOME:-$HOME/.cargo}
guest_env=(
    "PATH=$PATH" "CARGO_HOME=$cargo_home" "CARGO_TARGET_DIR=${CARGO_TARGET_DIR:?}"
    "RUSTUP_HOME=${RUSTUP_HOME:-$HOME/.rustup}"
    "CARGO_TERM_COLOR=${CARGO_TERM_COLOR:-auto}" "RUST_BACKTRACE=${RUST_BACKTRACE:-0}"
    "NEXTEST_EXPERIMENTAL_LIBTEST_JSON=${NEXTEST_EXPERIMENTAL_LIBTEST_JSON:-0}"
    "KVIST_GALLA=$KVIST_GALLA" KVIST_TEST_KERNEL=
)
if [[ -n ${RUSTUP_TOOLCHAIN:-} ]]; then
    guest_env+=("RUSTUP_TOOLCHAIN=$RUSTUP_TOOLCHAIN")
fi
# virtme-ng puts its command on the kernel command line, so pass the path
# rather than the potentially long PATH and test argv.
invocation=$(mktemp "${RUNNER_TEMP:?Set RUNNER_TEMP for CI reports}/kvist-galla.XXXXXXXX")
trap 'rm -f -- "$invocation"' EXIT
printf '%s\0' "${guest_env[@]}" bash tools/on-galla-host.sh "$@" > "$invocation"
vng --run "$KVIST_TEST_KERNEL" --append lsm=landlock \
    --memory 8G --cpus "$(nproc)" --network user --user "$(id -un)" \
    --cwd "$PWD" --rwdir "$PWD" --rwdir "$cargo_home" \
    --rwdir "$CARGO_TARGET_DIR" --rwdir "$RUNNER_TEMP" -- \
    bash tools/on-galla-host.sh --guest "$invocation"
if ! cmp -s "$invocation" <(printf 'passed\n'); then
    printf '%s\n' 'The Galla test guest did not report a successful test invocation.' >&2
    exit 1
fi
