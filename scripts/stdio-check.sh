#!/usr/bin/env bash
# Checked stdio, single-write records and public typed errors (D-205).
set -euo pipefail
ulimit -c 0
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
mkdir -p "$root/target"
work="$(mktemp -d "$root/target/stdio-check.XXXXXX")"
cleanup() {
  status=$?
  if [[ "$status" == 0 ]]; then rm -rf "$work";
  else echo "stdio-check: failed artifacts retained in $work" >&2; fi
}
trap cleanup EXIT
skip() {
  echo "stdio-check: $* not run: tools missing" >&2
  [[ -z "${SLOPIUM_STRICT:-}" ]]
}
compiler=(cargo run --quiet --manifest-path "$root/Cargo.toml" -p slopic --)
[[ -z "${SLOPIC:-}" ]] || compiler=("$SLOPIC")
flags=(-std=c11 -g -Wall -Wextra -Werror -UNDEBUG)
wrap=(-DSTDIO_WRAP -Wl,--wrap=fflush -Wl,--wrap=write -Wl,--wrap=pipe -Wl,--wrap=fork)
public_wrap=(-Wl,--wrap=fflush -Wl,--wrap=write -Wl,--wrap=sl_rt_alloc)
# Explicit source roots test this checkout, even with an externally supplied CLI.
sdk=(--dependency "std=$root/std/std" --dependency "core=$root/std/core")
fixture="$root/tests/projects/pass/stdio"
run_isolated() {
  python3 - "$@" <<'PYTHON'
import subprocess
import sys
result = subprocess.run(sys.argv[1:], close_fds=True)
sys.exit(result.returncode if result.returncode >= 0 else 128 - result.returncode)
PYTHON
}
for target in x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu; do
  if [[ "$target" == x86_64-* ]]; then cc=cc; runner=();
  else
    cc="${SLOPIUM_CC_AARCH64_UNKNOWN_LINUX_GNU:-aarch64-unknown-linux-gnu-cc}"
    qemu="${SLOPIUM_QEMU_AARCH64:-qemu-aarch64}"
    if ! command -v "$cc" >/dev/null || ! command -v "$qemu" >/dev/null; then
      skip "$target"; continue
    fi
    sysroot="$("$cc" -print-sysroot)"; runner=("$qemu")
    [[ -z "$sysroot" ]] || runner+=(-L "$sysroot")
  fi
  for profile in dev release; do
    opt=(); level=1
    [[ "$profile" != release ]] || { opt=(--optimize); level=2; }
    obj="$work/$target-$profile.o"
    "${compiler[@]}" "$root/tests/runtime/stdio/main.slp" \
      --source-root "$root/tests/runtime/stdio" "${sdk[@]}" --library --freestanding \
      --target "$target" --emit obj "${opt[@]}" -o "$obj"
    fixture_obj="$work/$target-$profile-fixture.o"
    "${compiler[@]}" "$fixture/src/main.slp" --source-root "$fixture/src" \
      "${sdk[@]}" --target "$target" --emit obj "${opt[@]}" -o "$fixture_obj"
    for mode in wrap real public fixture; do
      extra=(); sources=("$root/scripts/stdio-check.c")
      [[ "$mode" != wrap ]] || extra=("${wrap[@]}")
      if [[ "$mode" == public ]]; then sources=("$obj" "$root/scripts/stdio-public-check.c"); extra=("${public_wrap[@]}"); fi
      [[ "$mode" != fixture ]] || sources=("$fixture_obj")
      exe="$work/$target-$profile-$mode"
      "$cc" "${flags[@]}" -O"$level" "${sources[@]}" "$root/runtime/slop_rt_core.c" \
        "$root/runtime/slop_rt_hosted.c" "${extra[@]}" -o "$exe"
      timeout 60 "${runner[@]}" "$exe" >"$exe.out" 2>"$exe.err"
      test ! -s "$exe.err"
      if [[ "$mode" == fixture ]]; then cmp "$fixture/expected.stdout" "$exe.out";
      else test ! -s "$exe.out"; fi
      if [[ "$mode" == public ]]; then
        timeout 30 "${runner[@]}" "$exe" streams >"$exe.out" 2>"$exe.err"
        test ! -s "$exe.out"
        printf 'error\0\377true\n-7\n' >"$work/streams.expected"
        cmp "$work/streams.expected" "$exe.err"
      fi
      echo "stdio-check: $target/$profile/$mode ... ok"
      if [[ "$target" == x86_64-* ]]; then
        "$cc" "${flags[@]}" -O"$level" -fno-pie -no-pie -fsanitize=address,undefined \
          -fno-omit-frame-pointer "${sources[@]}" "$root/runtime/slop_rt_core.c" \
          "$root/runtime/slop_rt_hosted.c" "${extra[@]}" -o "$exe-asan"
        ASAN_OPTIONS=detect_leaks=1:halt_on_error=1 UBSAN_OPTIONS=halt_on_error=1 \
          timeout 60 "$exe-asan" >"$exe.out" 2>"$exe.err"
        test ! -s "$exe.err"
        [[ "$mode" != fixture ]] || cmp "$fixture/expected.stdout" "$exe.out"
        if [[ "$mode" == public ]]; then
          ASAN_OPTIONS=detect_leaks=1:halt_on_error=1 UBSAN_OPTIONS=halt_on_error=1 \
            timeout 30 "$exe-asan" streams >"$exe.out" 2>"$exe.err"
          test ! -s "$exe.out"
          cmp "$work/streams.expected" "$exe.err"
        fi
        echo "stdio-check: $profile/$mode ASan/UBSan ... ok"
        if command -v valgrind >/dev/null; then
          "$cc" "${flags[@]}" -O"$level" -DSL_TEST_VALGRIND_STDIO \
            "${sources[@]}" "$root/scripts/descriptor-io-stdio.c" \
            "$root/runtime/slop_rt_core.c" "$root/runtime/slop_rt_hosted.c" \
            "${extra[@]}" -o "$exe-vg"
          run_isolated timeout 90 valgrind --error-exitcode=99 --leak-check=full \
            --show-leak-kinds=all --errors-for-leak-kinds=all --track-fds=all \
            --log-file="$exe.memory.log" "$exe-vg" >"$exe.out" 2>"$exe.err"
          test ! -s "$exe.err"
          [[ "$mode" != fixture ]] || cmp "$fixture/expected.stdout" "$exe.out"
          if [[ "$mode" == public ]]; then
            run_isolated timeout 90 valgrind --error-exitcode=99 --leak-check=full \
              --show-leak-kinds=all --errors-for-leak-kinds=all --track-fds=all \
              --log-file="$exe.streams.memory.log" "$exe-vg" streams >"$exe.out" 2>"$exe.err"
            test ! -s "$exe.out"
            cmp "$work/streams.expected" "$exe.err"
          fi
          echo "stdio-check: $profile/$mode Valgrind ... ok"
        else skip "$profile/$mode Valgrind"; fi
      fi
    done
    if [[ "$target" == x86_64-* ]]; then
      for control in no-flush truncated-record; do
        broken="$work/$profile-$control.c"
        python3 - "$root/runtime/slop_rt_hosted.c" "$broken" "$control" <<'PYTHON'
from pathlib import Path
import sys
source = Path(sys.argv[1]).read_text()
if sys.argv[3] == "no-flush":
    before = "if (sl_rt_stdio_flush(1) < 0 || sl_rt_stdio_flush(2) < 0)"
    after = "if (0)"
else:
    before = "return sl_rt_io_write(descriptor, record, length + 1, 0, length + 1);"
    after = "return sl_rt_io_write(descriptor, record, length + 1, 0, length);"
assert source.count(before) == 1
Path(sys.argv[2]).write_text(source.replace(before, after))
PYTHON
        exe="$work/$profile-$control"
        "$cc" "${flags[@]}" -O"$level" "$root/scripts/stdio-check.c" \
          "$root/runtime/slop_rt_core.c" "$broken" "${wrap[@]}" -o "$exe"
        status=0
        run_isolated timeout 30 "$exe" >"$exe.out" 2>"$exe.err" || status=$?
        [[ "$status" == 134 ]]
        if [[ "$control" == no-flush ]]; then reason='flush_calls == 2';
        else reason='count == sizeof payload'; fi
        grep -Fq "$reason" "$exe.err"
        echo "stdio-check: $profile/$control negative control rejected ... ok"
      done
    fi
  done
done
echo 'stdio-check: all available stdio checks passed'
