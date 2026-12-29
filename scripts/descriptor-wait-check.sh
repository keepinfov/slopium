#!/usr/bin/env bash
# Independent native faults and real public waiting operations (D-197).
set -euo pipefail
ulimit -c 0
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
mkdir -p "$root/target"
work="$(mktemp -d "$root/target/descriptor-wait.XXXXXX")"
trap 'echo "descriptor-wait-check: artifacts retained in $work"' EXIT
skip() {
  echo "descriptor-wait-check: $* not run: tools missing" >&2
  [[ -z "${SLOPIUM_STRICT:-}" ]]
}
run_isolated() {
  python3 - "$@" <<'PYTHON'
import subprocess,sys
r=subprocess.run(sys.argv[1:],close_fds=True)
sys.exit(r.returncode if r.returncode>=0 else 128-r.returncode)
PYTHON
}
compiler=(cargo run --quiet --manifest-path "$root/Cargo.toml" -p slopic --)
if [[ -n "${SLOPIC:-}" ]]; then compiler=("$SLOPIC"); fi
flags=(-std=c11 -D_POSIX_C_SOURCE=200809L -Wall -Wextra -Werror -UNDEBUG)
wrap=(-Wl,--wrap=poll -Wl,--wrap=__poll_chk -Wl,--wrap=clock_gettime -Wl,--wrap=fcntl -Wl,--wrap=fstat)
public_wrap=(-Wl,--wrap=sl_rt_io_wait -Wl,--wrap=pipe2 -Wl,--wrap=read
  -Wl,--wrap=write -Wl,--wrap=close -Wl,--wrap=sl_rt_alloc -Wl,--wrap=sl_rt_free)
mkdir "$work/src"
cp "$root/crates/slopic-core/tests/support/descriptor_wait_public.slp" "$work/src/main.slp"
python3 - "$root/runtime/slop_rt_hosted.c" "$work" <<'PYTHON'
from pathlib import Path
import sys
s=Path(sys.argv[1]).read_text()
changes={
 'cancel-bytes':('{enabled ? (int)cancellation : -1, 0, 0}','{enabled ? (int)cancellation : -1, POLLIN, 0}'),
 'reset-deadline':('int64_t remaining = deadline - nanos;','int64_t remaining = deadline;'),
 'floor-timeout':('remaining / 1000000 + (remaining % 1000000 != 0)','remaining / 1000000'),
}
for name,(before,after) in changes.items():
 assert s.count(before)==1,name
 Path(sys.argv[2],name+'.c').write_text(s.replace(before,after))
PYTHON
for target in x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu; do
  if [[ "$target" == x86_64-* ]]; then cc=cc; runner=();
  else
    cc=aarch64-unknown-linux-gnu-cc
    if ! command -v "$cc" >/dev/null || ! command -v qemu-aarch64 >/dev/null; then
      skip "$target"; continue
    fi
    sysroot="$("$cc" -print-sysroot)"; runner=(qemu-aarch64)
    [[ -z "$sysroot" ]] || runner+=(-L "$sysroot")
  fi
  for profile in dev release; do
    optimize=(); level=1
    if [[ "$profile" == release ]]; then optimize=(--optimize); level=2; fi
    oracle="$work/$target-$profile-oracle"
    "$cc" "${flags[@]}" -O"$level" "$root/scripts/descriptor-wait-check.c" \
      "$root/runtime/slop_rt_core.c" "$root/runtime/slop_rt_hosted.c" "${wrap[@]}" -o "$oracle"
    run_isolated timeout 30 "${runner[@]}" "$oracle" >"$oracle.log" 2>&1
    grep -Fxq 'descriptor-wait-check: native wait assertions ... ok' "$oracle.log"
    echo "descriptor-wait-check: $target/$profile native faults ... ok"
    obj="$work/$target-$profile.o"
    "${compiler[@]}" "$root/tests/projects/pass/descriptor-wait/src/main.slp" \
      --source-root "$root/tests/projects/pass/descriptor-wait/src" --toolchain-dependency std \
      --target "$target" --emit obj "${optimize[@]}" --output "$obj"
    public="$work/$target-$profile-public"
    "$cc" "${flags[@]}" -O"$level" "$obj" "$root/runtime/slop_rt_core.c" \
      "$root/runtime/slop_rt_hosted.c" -o "$public"
    run_isolated timeout 30 "${runner[@]}" "$public" >"$public.out" 2>"$public.err"
    cmp "$root/tests/projects/pass/descriptor-wait/expected.stdout" "$public.out"; test ! -s "$public.err"
    echo "descriptor-wait-check: $target/$profile public API ... ok"
    costs_obj="$work/$target-$profile-costs.o"
    "${compiler[@]}" "$work/src/main.slp" --source-root "$work/src" --toolchain-dependency std \
      --freestanding --library --target "$target" --emit obj "${optimize[@]}" --output "$costs_obj"
    costs="$work/$target-$profile-costs"
    "$cc" "${flags[@]}" -O"$level" "$costs_obj" "$root/scripts/descriptor-wait-public-check.c" \
      "$root/runtime/slop_rt_core.c" "$root/runtime/slop_rt_hosted.c" "${public_wrap[@]}" -o "$costs"
    run_isolated timeout 30 "${runner[@]}" "$costs" >"$costs.csv" 2>"$costs.err"; test ! -s "$costs.err"
    if [[ ! -f "$work/costs.csv" ]]; then cp "$costs.csv" "$work/costs.csv"; fi
    cmp "$costs.csv" "$work/costs.csv"
    echo "descriptor-wait-check: $target/$profile 23 public faults/costs and fd0 ledger ... ok"
    if [[ "$target" != x86_64-* ]]; then continue; fi
    negative="$costs-extra"
    "$cc" "${flags[@]}" -O"$level" -DSL_TEST_EXTRA_ALLOCATION "$costs_obj" \
      "$root/scripts/descriptor-wait-public-check.c" "$root/runtime/slop_rt_core.c" \
      "$root/runtime/slop_rt_hosted.c" "${public_wrap[@]}" -o "$negative"
    status=0; run_isolated timeout 30 "$negative" >"$negative.out" 2>"$negative.err" || status=$?
    [[ "$status" == 134 ]]; grep -Fq 'measured_calls == expected_calls[mode]' "$negative.err"
    echo "descriptor-wait-check: $profile extra-allocation control rejected ... ok"
    for mutation in cancel-bytes reset-deadline floor-timeout; do
      executable="$work/$profile-$mutation"
      "$cc" "${flags[@]}" -O"$level" "$root/scripts/descriptor-wait-check.c" \
        "$root/runtime/slop_rt_core.c" "$work/$mutation.c" "${wrap[@]}" -o "$executable"
      status=0; run_isolated timeout 15 "$executable" >"$executable.out" 2>"$executable.err" || status=$?
      [[ "$status" == 134 ]]
      if [[ "$mutation" == cancel-bytes ]]; then
        grep -Fq 'sources[1].events == 0' "$executable.err"
      else grep -Fq 'timeout == timeouts[main_calls - 1]' "$executable.err"; fi
      echo "descriptor-wait-check: $profile $mutation control rejected ... ok"
    done
    if command -v valgrind >/dev/null; then
      printf '%s\n' '#include <stdio.h>' 'int main(void) { puts("stdio baseline ok"); return 0; }' > "$work/stdio-main.c"
      for control in baseline leaks; do
        executable="$work/$profile-stdio-$control"; extra=()
        [[ "$control" != leaks ]] || extra=(-DSL_TEST_STDIO_LEAKS)
        "$cc" "${flags[@]}" -O"$level" "${extra[@]}" "$work/stdio-main.c" \
          "$root/scripts/descriptor-io-stdio.c" -o "$executable"
        status=0
        run_isolated timeout 60 valgrind --error-exitcode=99 --leak-check=full \
          --show-leak-kinds=all --errors-for-leak-kinds=all --track-fds=all \
          --xml=yes --xml-file="$executable.xml" "$executable" \
          >"$executable.out" 2>"$executable.err" || status=$?
        if [[ "$control" == baseline ]]; then [[ "$status" == 0 ]]; else [[ "$status" == 99 ]]; fi
        python3 - "$executable.xml" "$control" <<'PYTHON'
import sys,xml.etree.ElementTree as ET
errors=ET.parse(sys.argv[1]).getroot().findall('error')
if sys.argv[2]=='baseline':assert not errors
else:
 assert len(errors)==2
 assert all(e.findtext('kind')=='FdNotClosed' for e in errors)
 fds=[int(e.findtext('fd')) for e in errors]
 assert 0 in fds and any(fd>=3 for fd in fds)
PYTHON
        echo "descriptor-wait-check: $profile stdio $control ... ok"
      done
    fi
    for mode in oracle public costs; do
      sources=("$obj"); extra=()
      if [[ "$mode" == oracle ]]; then sources=("$root/scripts/descriptor-wait-check.c"); extra=("${wrap[@]}"); fi
      if [[ "$mode" == costs ]]; then sources=("$costs_obj" "$root/scripts/descriptor-wait-public-check.c"); extra=("${public_wrap[@]}"); fi
      executable="$work/$profile-$mode-asan"
      "$cc" "${flags[@]}" -O"$level" -g -fsanitize=address,undefined -fno-omit-frame-pointer \
        -fno-pie -no-pie "${sources[@]}" "$root/runtime/slop_rt_core.c" \
        "$root/runtime/slop_rt_hosted.c" "${extra[@]}" -o "$executable"
      ASAN_OPTIONS="detect_leaks=${SLOPIUM_ASAN_DETECT_LEAKS:-1}:halt_on_error=1" \
        UBSAN_OPTIONS=halt_on_error=1 run_isolated timeout 60 "$executable" >"$executable.out" 2>"$executable.err"
      if [[ "$mode" == public ]]; then cmp "$root/tests/projects/pass/descriptor-wait/expected.stdout" "$executable.out"; fi
      if [[ "$mode" == costs ]]; then cmp "$work/costs.csv" "$executable.out"; fi
      test ! -s "$executable.err"
      echo "descriptor-wait-check: $profile/$mode ASan/UBSan ... ok"
      if command -v valgrind >/dev/null; then
        executable="$work/$profile-$mode-valgrind"
        "$cc" "${flags[@]}" -O"$level" -g -DSL_TEST_VALGRIND_STDIO "${sources[@]}" \
          "$root/scripts/descriptor-io-stdio.c" "$root/runtime/slop_rt_core.c" \
          "$root/runtime/slop_rt_hosted.c" "${extra[@]}" -o "$executable"
        run_isolated timeout 90 valgrind --error-exitcode=99 --leak-check=full \
          --show-leak-kinds=all --errors-for-leak-kinds=all --track-fds=all \
          --log-file="$executable.%p.memory.log" "$executable" >"$executable.out" 2>"$executable.err"
        if [[ "$mode" == public ]]; then cmp "$root/tests/projects/pass/descriptor-wait/expected.stdout" "$executable.out"; fi
        if [[ "$mode" == costs ]]; then cmp "$work/costs.csv" "$executable.out"; fi
        test ! -s "$executable.err"
        echo "descriptor-wait-check: $profile/$mode Valgrind ... ok"
      else skip "$profile/$mode Valgrind"; fi
    done
  done
done
cat "$work/costs.csv"
echo 'descriptor-wait-check: all available waiting checks passed'
