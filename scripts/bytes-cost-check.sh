#!/usr/bin/env bash
# Count actual public byte API operations, including Result/clone owners.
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
        echo "bytes-cost-check: retained diagnostics at $work" >&2
    fi
}
trap cleanup EXIT
mkdir "$work/src"
cp "$root/crates/slopic-core/tests/support/byte_buffer_cost.slp" "$work/src/main.slp"
flags=(-std=c11 -Wall -Wextra -Werror -UNDEBUG)
skip() {
    echo "bytes-cost-check: $* (not run)" >&2
    [[ -z "${SLOPIUM_STRICT:-}" ]] || exit 1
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
        obj="$work/$target-$profile.o"
        "${compiler[@]}" "$work/src/main.slp" --source-root "$work/src" \
            --toolchain-dependency core --freestanding --library --target "$target" \
            --emit obj "${optimize[@]}" --output "$obj"
        sources=("$obj" "$root/scripts/bytes-cost-check.c" "$root/runtime/slop_rt_core.c")
        "$cc" "${flags[@]}" -O2 "${sources[@]}" -o "$obj.native"
        timeout 30 "${runner[@]}" "$obj.native" >"$obj.csv"
        if [[ ! -f "$work/baseline.csv" ]]; then cp "$obj.csv" "$work/baseline.csv"; fi
        cmp "$obj.csv" "$work/baseline.csv"
        if [[ "$target" == x86_64-unknown-linux-gnu ]]; then
            "$cc" "${flags[@]}" -O1 -g -fsanitize=address,undefined -fno-omit-frame-pointer \
                "${sources[@]}" -o "$obj.asan"
            ASAN_OPTIONS=detect_leaks=1 UBSAN_OPTIONS=halt_on_error=1 \
                timeout 30 "$obj.asan" >"$obj.asan.csv"
            cmp "$obj.csv" "$obj.asan.csv"
            "$cc" "${flags[@]}" -O2 -DSL_TEST_EXTRA_ALLOCATION "${sources[@]}" -o "$obj.extra"
            if timeout 30 "$obj.extra" >"$obj.extra.stdout" 2>"$obj.extra.stderr"; then
                echo 'bytes-cost-check: extra-allocation control was not rejected' >&2; exit 1
            else status=$?; fi
            [[ "$status" == 134 ]]
            grep -Fq 'warm_calls == expected[mode] * 8' "$obj.extra.stderr"
            echo "bytes-cost-check: extra-allocation control $profile rejected ... ok"
            if command -v valgrind >/dev/null; then
                timeout 30 valgrind --quiet --leak-check=full --show-leak-kinds=all \
                    --errors-for-leak-kinds=all --error-exitcode=99 "$obj.native" >"$obj.valgrind.csv"
                cmp "$obj.csv" "$obj.valgrind.csv"
            else skip 'missing Valgrind'; fi
        fi
        echo "bytes-cost-check: ten API paths, allocator ledger and costs $target/$profile ... ok"
    done
done
cat "$work/baseline.csv"
