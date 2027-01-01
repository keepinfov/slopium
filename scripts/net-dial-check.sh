#!/usr/bin/env bash
# D-202 public hostname orchestration, whole-operation budgets and mutations.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
ulimit -c 0
out="$root/target/net-dial-check"
mkdir -p "$out"
printf 'DIAL_CHECK_RUNNING\n' >"$out/result"
stage=objects
trap 's=$?; if ((s)); then printf "DIAL_CHECK_FAILED stage=%s status=%s\n" "$stage" "$s" >"$out/result"; printf "net-dial-check: %s failed (%s); logs %s\n" "$stage" "$s" "$out" >&2; fi' EXIT
cargo test --quiet --manifest-path "$root/Cargo.toml" -p slopic-core --test net_dial \
    public_dial_oracles_compile_for_profiles_targets_and_mutations -- --exact \
    >"$out/objects.log" 2>&1
skip() {
    printf 'net-dial-check: %s not run: tools missing\n' "$1" >&2
    [[ -z "${SLOPIUM_STRICT:-}" ]]
}
flags=(-std=c11 -O2 -g -Wall -Wextra -Werror -UNDEBUG -ffunction-sections -fdata-sections)
wrap=(-Wl,--gc-sections)
for call in sl_rt_alloc sl_rt_free sl_rt_fd_adopt close sl_rt_last_error sl_rt_net_resolve sl_rt_net_connect; do
    wrap+=("-Wl,--wrap=$call")
done
sources=(scripts/net-dial-check.c runtime/slop_rt_core.c runtime/slop_rt_hosted.c)
run_cell() {
    local stem="$1" expected="$2"
    shift 2
    python3 - "$stem" "$expected" "$@" <<'PYTHON'
import signal, subprocess, sys
from pathlib import Path
stem=Path(sys.argv[1]); expected=sys.argv[2]
with Path(str(stem)+'.stdout').open('wb') as out, Path(str(stem)+'.stderr').open('wb') as err:
    result=subprocess.run(sys.argv[3:],stdout=out,stderr=err,close_fds=True,timeout=60)
Path(str(stem)+'.status').write_text(str(result.returncode)+'\n')
wanted=0 if expected=='ok' else -signal.SIGABRT
if result.returncode != wanted:
    raise SystemExit('dial oracle status mismatch; inspect its logs')
if expected=='ok' and Path(str(stem)+'.stderr').read_bytes():
    raise SystemExit('dial oracle wrote stderr; inspect its logs')
PYTHON
}
for target in x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu; do
    runner=()
    if [[ "$target" = x86_64-* ]]; then
        compiler="${SLOPIUM_HOST_CC:-cc}"
    else
        compiler="${SLOPIUM_CC_AARCH64_UNKNOWN_LINUX_GNU:-aarch64-unknown-linux-gnu-cc}"
        qemu="${SLOPIUM_QEMU_AARCH64:-qemu-aarch64}"
        stage=cross-availability
        if ! command -v "$compiler" >/dev/null 2>&1 || ! command -v "$qemu" >/dev/null 2>&1; then
            skip AArch64/QEMU
            continue
        fi
        runner=("$qemu")
        sysroot="$("$compiler" -print-sysroot)"
        [[ -z "$sysroot" ]] || runner+=(-L "$sysroot")
    fi
    for profile in dev release; do
        stem="$out/$target-$profile-normal"
        stage="$target-$profile-build"
        "$compiler" "${flags[@]}" "$stem.o" "${sources[@]}" "${wrap[@]}" -o "$stem" >"$stem.build.log" 2>&1
        stage="$target-$profile-run"
        run_cell "$stem" ok "${runner[@]}" "$stem"
        if [[ "$target/$profile" = x86_64-unknown-linux-gnu/dev ]]; then cp "$stem.stdout" "$out/costs.csv"; fi
        cmp "$stem.stdout" "$out/costs.csv"
        printf 'net-dial-check: %s/%s 30 public cases, causes, budgets, fd0/reuse ... ok\n' "$target" "$profile"
        [[ "$target" = x86_64-* ]] || continue
        stage="$profile-sanitized-build"
        "$compiler" "${flags[@]}" -fsanitize=address,undefined -fno-omit-frame-pointer -fno-pie -no-pie \
            "$stem.o" "${sources[@]}" "${wrap[@]}" -o "$stem.asan" >"$stem.asan.build.log" 2>&1
        stage="$profile-sanitized-run"
        ASAN_OPTIONS=detect_leaks=1:halt_on_error=1 UBSAN_OPTIONS=halt_on_error=1 run_cell "$stem.asan" ok "$stem.asan"
        cmp "$stem.asan.stdout" "$out/costs.csv"
        for mutation in reset-budget mixed-domain; do
            control="$out/$target-$profile-$mutation"
            stage="$profile-$mutation-build"
            "$compiler" "${flags[@]}" "$control.o" "${sources[@]}" "${wrap[@]}" -o "$control" >"$control.build.log" 2>&1
            stage="$profile-$mutation-run"
            run_cell "$control" reject "$control"
        done
        stage="$profile-valgrind-availability"
        if command -v valgrind >/dev/null 2>&1; then
            stage="$profile-valgrind-build"
            "$compiler" "${flags[@]}" "$stem.o" "${sources[@]}" scripts/descriptor-io-stdio.c \
                "${wrap[@]}" -o "$stem.valgrind" >"$stem.valgrind.build.log" 2>&1
            stage="$profile-valgrind-run"
            run_cell "$stem.valgrind" ok valgrind --error-exitcode=99 --leak-check=full \
                --show-leak-kinds=all --errors-for-leak-kinds=all --track-fds=all \
                --log-file="$stem.memory.log" "$stem.valgrind"
            cmp "$stem.valgrind.stdout" "$out/costs.csv"
        else
            skip Valgrind
        fi
    done
done
printf 'DIAL_AVAILABLE_CHECKS_PASS\n' >"$out/result"
printf 'net-dial-check: available public memory/cross/mutation cells passed; logs %s\n' "$out"
