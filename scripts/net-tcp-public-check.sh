#!/usr/bin/env bash
# D-200 whole public-operation allocation/FD ledgers and readiness-race controls.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
ulimit -c 0
out="$root/target/net-tcp-public-check"
mkdir -p "$out/src"
printf 'TCP_PUBLIC_CHECK_RUNNING\n' > "$out/result"
stage=setup
trap 'status=$?; if ((status)); then printf "TCP_PUBLIC_CHECK_FAILED stage=%s status=%s\n" "$stage" "$status" > "$out/result"; printf "net-tcp-public-check: %s failed (%s); logs %s\n" "$stage" "$status" "$out" >&2; fi' EXIT
skip() {
    printf 'net-tcp-public-check: %s not run: tools missing\n' "$1" >&2
    [[ -z "${SLOPIUM_STRICT:-}" ]]
}
compiler=(cargo run --quiet --manifest-path "$root/Cargo.toml" -p slopic --)
if [[ -n "${SLOPIC:-}" ]]; then compiler=("$SLOPIC"); fi
cp crates/slopic-core/tests/support/net_tcp_public.slp "$out/src/main.slp"
flags=(-std=c11 -O2 -g -Wall -Wextra -Werror -UNDEBUG -ffunction-sections -fdata-sections)
wrap=(-Wl,--gc-sections)
for call in sl_rt_alloc sl_rt_free sl_rt_fd_adopt socket pipe2 close bind accept4 \
            connect getsockname getpeername shutdown clock_gettime; do
    wrap+=("-Wl,--wrap=$call")
done
sources=(scripts/net-tcp-public-check.c runtime/slop_rt_core.c runtime/slop_rt_hosted.c)
run_ok() {
    local stem="$1"
    shift
    python3 - "$stem" "$@" <<'PYTHON'
import subprocess, sys
from pathlib import Path
stem = Path(sys.argv[1])
with Path(str(stem) + '.stdout').open('wb') as out, Path(str(stem) + '.stderr').open('wb') as err:
    try:
        result = subprocess.run(sys.argv[2:], stdout=out, stderr=err, close_fds=True, timeout=60)
    except subprocess.TimeoutExpired:
        raise SystemExit('public TCP oracle timed out; inspect its log')
Path(str(stem) + '.status').write_text(str(result.returncode) + '\n')
if result.returncode:
    raise SystemExit(f'public TCP oracle failed ({result.returncode}); inspect its log')
if Path(str(stem) + '.stderr').read_bytes():
    raise SystemExit('public TCP oracle wrote stderr; inspect its log')
PYTHON
}
for target in x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu; do
    runner=()
    if [[ "$target" = x86_64-* ]]; then
        cc="${SLOPIUM_HOST_CC:-cc}"
    else
        cc="${SLOPIUM_CC_AARCH64_UNKNOWN_LINUX_GNU:-aarch64-unknown-linux-gnu-cc}"
        qemu="${SLOPIUM_QEMU_AARCH64:-qemu-aarch64}"
        stage=cross-availability
        if ! command -v "$cc" >/dev/null 2>&1 || ! command -v "$qemu" >/dev/null 2>&1; then
            skip AArch64/QEMU
            continue
        fi
        runner=("$qemu")
        sysroot="$("$cc" -print-sysroot)"
        [[ -z "$sysroot" ]] || runner+=(-L "$sysroot")
    fi
    for profile in dev release; do
        optimize=()
        [[ "$profile" != release ]] || optimize=(--optimize)
        stem="$out/$target-$profile"
        stage="$target-$profile-object"
        "${compiler[@]}" "$out/src/main.slp" --source-root "$out/src" \
            --toolchain-dependency std --freestanding --library --target "$target" \
            --emit obj "${optimize[@]}" --output "$stem.o" > "$stem.compiler.log" 2>&1
        stage="$target-$profile-build"
        "$cc" "${flags[@]}" "$stem.o" "${sources[@]}" "${wrap[@]}" \
            -o "$stem" > "$stem.build.log" 2>&1
        stage="$target-$profile-run"
        run_ok "$stem" "${runner[@]}" "$stem"
        if [[ "$target/$profile" = x86_64-unknown-linux-gnu/dev ]]; then
            cp "$stem.stdout" "$out/costs.csv"
        fi
        cmp "$stem.stdout" "$out/costs.csv"
        printf 'net-tcp-public-check: %s/%s 27 operations, causes, budgets, fd0/reuse ... ok\n' "$target" "$profile"
        if [[ "$target" != x86_64-* ]]; then continue; fi
        stage="$profile-sanitized-build"
        "$cc" "${flags[@]}" -fsanitize=address,undefined -fno-omit-frame-pointer \
            -fno-pie -no-pie "$stem.o" "${sources[@]}" "${wrap[@]}" \
            -o "$stem.asan" > "$stem.asan.build.log" 2>&1
        stage="$profile-sanitized-run"
        ASAN_OPTIONS=detect_leaks=1:halt_on_error=1 UBSAN_OPTIONS=halt_on_error=1 \
            run_ok "$stem.asan" "$stem.asan"
        cmp "$stem.asan.stdout" "$out/costs.csv"
        for control in EXTRA_ALLOCATION LEAK_SOCKET; do
            stage="$profile-$control-build"
            "$cc" "${flags[@]}" "-DSL_TEST_$control" "$stem.o" "${sources[@]}" \
                "${wrap[@]}" -o "$stem.$control" > "$stem.$control.build.log" 2>&1
            stage="$profile-$control-run"
            python3 - "$stem.$control" <<'PYTHON'
import signal, subprocess, sys
from pathlib import Path
binary = Path(sys.argv[1])
with Path(str(binary) + '.log').open('wb') as log:
    result = subprocess.run([str(binary)], stdout=log, stderr=subprocess.STDOUT,
                            close_fds=True, timeout=30)
if result.returncode != -signal.SIGABRT:
    raise SystemExit('public TCP negative control did not reach its failing assertion')
PYTHON
        done
        stage="$profile-valgrind-availability"
        if command -v valgrind >/dev/null 2>&1; then
            stage="$profile-valgrind-build"
            "$cc" "${flags[@]}" "$stem.o" "${sources[@]}" scripts/descriptor-io-stdio.c \
                "${wrap[@]}" -o "$stem.valgrind" > "$stem.valgrind.build.log" 2>&1
            stage="$profile-valgrind-run"
            run_ok "$stem.valgrind" valgrind --error-exitcode=99 --leak-check=full \
                --show-leak-kinds=all --errors-for-leak-kinds=all --track-fds=all \
                --log-file="$stem.memory.log" "$stem.valgrind"
            cmp "$stem.valgrind.stdout" "$out/costs.csv"
        else
            skip Valgrind
        fi
    done
done
printf 'TCP_PUBLIC_AVAILABLE_CHECKS_PASS\n' > "$out/result"
printf 'net-tcp-public-check: all available public ledger cells passed; logs %s\n' "$out"
