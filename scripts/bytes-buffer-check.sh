#!/usr/bin/env bash
# Exercise real public owners through both entry paths and memory tools.
set -euo pipefail
ulimit -c 0
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# Cargo's test harness does not create target/debug/slopic on a clean checkout.
compiler=(cargo run --quiet --manifest-path "$root/Cargo.toml" -p slopic --)
if [[ -n "${SLOPIC:-}" ]]; then compiler=("$SLOPIC"); fi
work="$(mktemp -d)"
cleanup() {
    status=$?
    if [[ "$status" == 0 ]]; then rm -rf "$work"; else
        echo "bytes-buffer-check: retained diagnostics at $work" >&2
    fi
}
trap cleanup EXIT
fixture="$root/tests/projects/pass/byte-buffer"
skip() {
    echo "bytes-buffer-check: $* (not run)" >&2
    [[ -z "${SLOPIUM_STRICT:-}" ]] || exit 1
}
check_output() {
    if [[ "$mode" == main ]]; then
        cmp "$fixture/expected.stdout" "$1"
    else
        [[ "$(grep -c '^test .* \.\.\. ok$' "$1")" == 8 ]]
        ! grep -Fq FAILED "$1"
    fi
}
for target in x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu; do
    cc=cc; runner=()
    if [[ "$target" == aarch64-unknown-linux-gnu ]]; then
        cc=aarch64-unknown-linux-gnu-cc
        if ! command -v "$cc" >/dev/null || ! command -v qemu-aarch64 >/dev/null; then
            skip 'missing AArch64 compiler or QEMU'; continue
        fi
        runner=(qemu-aarch64 -L "$("$cc" -print-sysroot)")
    fi
    for profile in dev release; do
        optimize=()
        [[ "$profile" != release ]] || optimize=(--optimize)
        for mode in main harness; do
            entry=()
            [[ "$mode" != harness ]] || entry=(--test)
            obj="$work/$target-$profile-$mode.o"
            "${compiler[@]}" "$fixture/src/main.slp" --source-root "$fixture/src" \
                --toolchain-dependency std --target "$target" --emit obj \
                "${entry[@]}" "${optimize[@]}" --output "$obj"
            sources=("$obj" "$root/runtime/slop_rt_core.c" "$root/runtime/slop_rt_hosted.c")
            "$cc" -std=c11 -D_POSIX_C_SOURCE=200809L -O2 "${sources[@]}" -o "$obj.native"
            timeout 30 "${runner[@]}" "$obj.native" >"$obj.stdout"
            check_output "$obj.stdout"
            echo "bytes-buffer-check: $target/$profile/$mode ... ok"
            if [[ "$target" == x86_64-unknown-linux-gnu ]]; then
                "$cc" -std=c11 -D_POSIX_C_SOURCE=200809L -O1 -g \
                    -fsanitize=address,undefined -fno-omit-frame-pointer \
                    "${sources[@]}" -o "$obj.asan"
                ASAN_OPTIONS=detect_leaks=1:halt_on_error=1 UBSAN_OPTIONS=halt_on_error=1 \
                    timeout 30 "$obj.asan" >"$obj.asan.stdout"
                check_output "$obj.asan.stdout"
                cmp "$obj.stdout" "$obj.asan.stdout"
                echo "bytes-buffer-check: $profile/$mode ASan/UBSan ... ok"
                if command -v valgrind >/dev/null; then
                    timeout 30 valgrind --quiet --leak-check=full --show-leak-kinds=all \
                        --errors-for-leak-kinds=all --error-exitcode=99 \
                        "$obj.native" >"$obj.valgrind.stdout"
                    check_output "$obj.valgrind.stdout"
                    cmp "$obj.stdout" "$obj.valgrind.stdout"
                    echo "bytes-buffer-check: $profile/$mode Valgrind ... ok"
                else skip 'missing Valgrind'; fi
            fi
        done
    done
done
