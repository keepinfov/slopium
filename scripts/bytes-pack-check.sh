#!/usr/bin/env bash
# Validate the sized borrowed bridge independently of its checked Slopium caller.
set -euo pipefail
ulimit -c 0
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
sources=("$root/scripts/bytes-pack-check.c" "$root/runtime/slop_rt_core.c"
    "$root/runtime/slop_rt_hosted.c")
failures=(negative-count negative-used negative-length overflow short-count
    short-used null-words null-text huge-count)
skip() {
    echo "bytes-pack-check: $* (not run)" >&2
    [[ -z "${SLOPIUM_STRICT:-}" ]] || exit 1
}
check() {
    local binary="$1"; shift
    "$@" "$binary"
    for failure in "${failures[@]}"; do
        if "$@" "$binary" "$failure" >"$work/failure.out" 2>&1; then
            echo "bytes-pack-check: accepted $failure" >&2; exit 1
        else result=$?; fi
        [[ "$result" == 101 ]]
        grep -Fxq 'slopium runtime error: byte buffer append bounds' "$work/failure.out"
    done
}
for target in host aarch64; do
    cc=cc; execute=()
    if [[ "$target" == aarch64 ]]; then
        cc=aarch64-unknown-linux-gnu-cc
        if ! command -v "$cc" >/dev/null || ! command -v qemu-aarch64 >/dev/null; then
            skip 'missing AArch64 compiler or QEMU'; continue
        fi
        execute=(qemu-aarch64)
    fi
    for opt in 0 2; do
        out="$work/$target-O$opt"
        hardening=()
        [[ "$opt" != 0 ]] || hardening=(-Wp,-U_FORTIFY_SOURCE)
        "$cc" -std=c11 -D_POSIX_C_SOURCE=200809L -Wall -Wextra -Werror -UNDEBUG \
            "-O$opt" "${hardening[@]}" "${sources[@]}" -o "$out"
        check "$out" "${execute[@]}"
        if [[ "$target" == host && "$opt" == 2 ]]; then
            if command -v valgrind >/dev/null; then
                valgrind --quiet --leak-check=full --error-exitcode=99 "$out"
            else skip 'missing Valgrind'; fi
        fi
        echo "bytes-pack-check: exact bytes, retained spare guards and nine failures $target/O$opt ... ok"
    done
done
cc -std=c11 -D_POSIX_C_SOURCE=200809L -O1 -g -Wall -Wextra -Werror -UNDEBUG \
    -fsanitize=address,undefined -fno-omit-frame-pointer "${sources[@]}" -o "$work/asan"
ASAN_OPTIONS=detect_leaks=1 check "$work/asan"
echo 'bytes-pack-check: ASan/UBSan ... ok'
