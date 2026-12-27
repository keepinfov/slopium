#!/usr/bin/env bash
# Fault injection changes only the test object, never the shipped runtime ABI.
set -euo pipefail
ulimit -c 0
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
build() {
    local cc="$1" out="$2"; shift 2
    "$cc" -std=c11 -D_POSIX_C_SOURCE=200809L -Wall -Wextra -Werror -UNDEBUG \
        "$@" -Dclose=sl_test_close -c "$root/runtime/slop_rt_hosted.c" -o "$out-hosted.o"
    "$cc" -std=c11 -D_POSIX_C_SOURCE=200809L -Wall -Wextra -Werror -UNDEBUG \
        "$@" "$root/scripts/fd-close-check.c" "$root/runtime/slop_rt_core.c" \
        "$out-hosted.o" -o "$out"
}
for target in host aarch64; do
    cc=cc; execute=()
    if [[ "$target" == aarch64 ]]; then
        cc=aarch64-unknown-linux-gnu-cc
        if ! command -v "$cc" >/dev/null || ! command -v qemu-aarch64 >/dev/null; then
            echo 'fd-close-check: missing AArch64 compiler or QEMU; not run' >&2
            [[ -z "${SLOPIUM_STRICT:-}" ]] || exit 1
            continue
        fi
        execute=(qemu-aarch64)
    fi
    for opt in 0 2; do
        out="$work/$target-O$opt"
        hardening=()
        [[ "$opt" != 0 ]] || hardening=(-Wp,-U_FORTIFY_SOURCE)
        build "$cc" "$out" "-O$opt" "${hardening[@]}"
        timeout 30s "${execute[@]}" "$out" </dev/null
        echo "fd-close-check: $target/O$opt ... ok"
        if [[ "$target" == host && "$opt" == 2 ]]; then
            if command -v valgrind >/dev/null; then
                timeout 60s valgrind --quiet --leak-check=full \
                    --show-leak-kinds=all --errors-for-leak-kinds=all --track-fds=yes \
                    --error-exitcode=99 "$out" </dev/null
                echo 'fd-close-check: Valgrind ... ok'
            else
                echo 'fd-close-check: missing Valgrind; not run' >&2
                [[ -z "${SLOPIUM_STRICT:-}" ]] || exit 1
            fi
        fi
    done
done
build cc "$work/asan" -O1 -g -fsanitize=address,undefined -fno-omit-frame-pointer
ASAN_OPTIONS=detect_leaks="${SLOPIUM_ASAN_DETECT_LEAKS:-0}":halt_on_error=1 \
    UBSAN_OPTIONS=halt_on_error=1 timeout 30s "$work/asan" </dev/null
echo 'fd-close-check: ASan/UBSan ... ok'
