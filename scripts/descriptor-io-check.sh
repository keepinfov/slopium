#!/usr/bin/env bash
# Real public owners and independently injected native syscall paths (`D-196`).
set -euo pipefail
ulimit -c 0
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
mkdir -p "$root/target"
work="$(mktemp -d "$root/target/descriptor-io.XXXXXX")"
cleanup() {
  status=$?
  if [[ "$status" == 0 ]]; then rm -rf "$work";
  else echo "descriptor-io-check: failed artifacts retained in $work" >&2; fi
}
trap cleanup EXIT
skip() {
  echo "descriptor-io-check: $* not run: tools missing" >&2
  [[ -z "${SLOPIUM_STRICT:-}" ]]
}
compiler=(cargo run --quiet --manifest-path "$root/Cargo.toml" -p slopic --)
if [[ -n "${SLOPIC:-}" ]]; then compiler=("$SLOPIC"); fi
run_isolated() {
  python3 - "$@" <<'PYTHON'
import subprocess
import sys
result = subprocess.run(sys.argv[1:], close_fds=True)
sys.exit(result.returncode if result.returncode >= 0 else 128 - result.returncode)
PYTHON
}
flags=(-std=c11 -D_POSIX_C_SOURCE=200809L -Wall -Wextra -Werror -UNDEBUG)
wrap=(-Wl,--wrap=pipe2 -Wl,--wrap=read -Wl,--wrap=write -Wl,--wrap=sigprocmask -Wl,--wrap=sigpending -Wl,--wrap=sigtimedwait)
fixture="$root/tests/projects/pass/descriptor-io"
mkdir "$work/src"
cp "$root/crates/slopic-core/tests/support/descriptor_io_public.slp" "$work/src/main.slp"
public_wrap=(-Wl,--wrap=pipe2 -Wl,--wrap=read -Wl,--wrap=write
  -Wl,--wrap=sigprocmask -Wl,--wrap=sigpending -Wl,--wrap=close
  -Wl,--wrap=sl_rt_alloc -Wl,--wrap=sl_rt_free)
for target in x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu; do
  if [[ "$target" == x86_64-* ]]; then
    cc=cc; runner=()
  else
    cc=aarch64-unknown-linux-gnu-cc
    if ! command -v "$cc" >/dev/null || ! command -v qemu-aarch64 >/dev/null; then
      skip "$target"; continue
    fi
    sysroot="$("$cc" -print-sysroot)"
    runner=(qemu-aarch64)
    [[ -z "$sysroot" ]] || runner+=(-L "$sysroot")
  fi
  # Fortified C headers still require optimization for a dev Slopium object.
  for profile in dev release; do
    optimize=(); level=1
    if [[ "$profile" == release ]]; then optimize=(--optimize); level=2; fi
    oracle="$work/$target-$profile-oracle"
    "$cc" "${flags[@]}" -O"$level" "$root/scripts/descriptor-io-check.c" \
      "$root/runtime/slop_rt_core.c" "$root/runtime/slop_rt_hosted.c" \
      "${wrap[@]}" -o "$oracle"
    timeout 30 "${runner[@]}" "$oracle" >"$oracle.log" 2>&1
    grep -Fxq 'descriptor-io-check: syscall, bounds, binary, signal and fd0 assertions ... ok' "$oracle.log"
    echo "descriptor-io-check: $target/$profile syscall oracle ... ok"
    obj="$work/$target-$profile.o"
    "${compiler[@]}" "$fixture/src/main.slp" --source-root "$fixture/src" \
      --toolchain-dependency std --target "$target" --emit obj "${optimize[@]}" --output "$obj"
    public="$work/$target-$profile-public"
    "$cc" "${flags[@]}" -O"$level" "$obj" "$root/runtime/slop_rt_core.c" \
      "$root/runtime/slop_rt_hosted.c" -o "$public"
    timeout 30 "${runner[@]}" "$public" >"$public.out" 2>"$public.err"
    cmp "$fixture/expected.stdout" "$public.out"
    test ! -s "$public.err"
    echo "descriptor-io-check: $target/$profile public API ... ok"
    costs_obj="$work/$target-$profile-costs.o"
    "${compiler[@]}" "$work/src/main.slp" --source-root "$work/src" \
      --toolchain-dependency std --freestanding --library --target "$target" --emit obj \
      "${optimize[@]}" --output "$costs_obj"
    costs="$work/$target-$profile-costs"
    "$cc" "${flags[@]}" -O"$level" "$costs_obj" "$root/scripts/descriptor-io-public-check.c" \
      "$root/runtime/slop_rt_core.c" "$root/runtime/slop_rt_hosted.c" "${public_wrap[@]}" -o "$costs"
    timeout 30 "${runner[@]}" "$costs" >"$costs.csv" 2>"$costs.err"
    test ! -s "$costs.err"
    if [[ ! -f "$work/costs.csv" ]]; then cp "$costs.csv" "$work/costs.csv"; fi
    cmp "$costs.csv" "$work/costs.csv"
    echo "descriptor-io-check: $target/$profile 23 public faults/costs and fd0 ledger ... ok"
    if [[ "$target" == x86_64-* ]]; then
      if command -v valgrind >/dev/null; then
        printf '%s\n' '#include <stdio.h>' 'int main(void) { puts("stdio baseline ok"); return 0; }' > "$work/stdio-main.c"
        for control in baseline leaks; do
          executable="$work/$profile-stdio-$control"
          extra=()
          [[ "$control" != leaks ]] || extra=(-DSL_TEST_STDIO_LEAKS)
          "$cc" "${flags[@]}" -O"$level" -g "${extra[@]}" "$work/stdio-main.c" \
            "$root/scripts/descriptor-io-stdio.c" -o "$executable"
          status=0
          run_isolated timeout 60 valgrind --error-exitcode=99 --leak-check=full \
            --show-leak-kinds=all --errors-for-leak-kinds=all --track-fds=all \
            --xml=yes --xml-file="$executable.xml" "$executable" \
            >"$executable.out" 2>"$executable.err" || status=$?
          if [[ "$control" == baseline ]]; then [[ "$status" == 0 ]];
          else [[ "$status" == 99 ]]; fi
          grep -Fxq 'stdio baseline ok' "$executable.out"
          python3 - "$executable.xml" "$control" <<'PYTHON'
import sys
import xml.etree.ElementTree as ET
errors = ET.parse(sys.argv[1]).getroot().findall("error")
if sys.argv[2] == "baseline":
    assert not errors, "stdio baseline must leave no errors"
else:
    assert len(errors) == 2, "expected exactly ordinary and fd0 leaks"
    assert all(error.findtext("kind") == "FdNotClosed" for error in errors)
    descriptors = [int(error.findtext("fd")) for error in errors]
    assert 0 in descriptors and any(fd >= 3 for fd in descriptors)
PYTHON
          if [[ "$control" == baseline ]]; then
            echo "descriptor-io-check: $profile stdio baseline ... ok"
          else
            echo "descriptor-io-check: $profile stdio ordinary/fd0 leak controls rejected ... ok"
          fi
        done
      fi
      negative="$costs-extra"
      "$cc" "${flags[@]}" -O"$level" -DSL_TEST_EXTRA_ALLOCATION "$costs_obj" \
        "$root/scripts/descriptor-io-public-check.c" "$root/runtime/slop_rt_core.c" \
        "$root/runtime/slop_rt_hosted.c" "${public_wrap[@]}" -o "$negative"
      if timeout 30 "$negative" >"$negative.out" 2>"$negative.err"; then
        echo "descriptor-io-check: extra-allocation control was not rejected" >&2; exit 1
      else status=$?; fi
      [[ "$status" == 134 ]]
      grep -Fq 'measured_calls == expected_calls[mode]' "$negative.err"
      echo "descriptor-io-check: $profile extra-allocation control rejected ... ok"
      for mode in oracle public costs; do
        sources=("$obj"); extra=()
        if [[ "$mode" == oracle ]]; then sources=("$root/scripts/descriptor-io-check.c"); extra=("${wrap[@]}"); fi
        if [[ "$mode" == costs ]]; then
          sources=("$costs_obj" "$root/scripts/descriptor-io-public-check.c"); extra=("${public_wrap[@]}")
        fi
        executable="$work/$profile-$mode-asan"
        "$cc" "${flags[@]}" -O"$level" -g -fsanitize=address,undefined -fno-omit-frame-pointer \
          "${sources[@]}" "$root/runtime/slop_rt_core.c" "$root/runtime/slop_rt_hosted.c" \
          "${extra[@]}" -o "$executable"
        ASAN_OPTIONS=detect_leaks=1:halt_on_error=1 UBSAN_OPTIONS=halt_on_error=1 \
          timeout 30 "$executable" >"$executable.out" 2>"$executable.err"
        if [[ "$mode" == public ]]; then cmp "$fixture/expected.stdout" "$executable.out"; test ! -s "$executable.err"; fi
        if [[ "$mode" == costs ]]; then cmp "$work/costs.csv" "$executable.out"; test ! -s "$executable.err"; fi
        echo "descriptor-io-check: $profile/$mode ASan/UBSan ... ok"
        if command -v valgrind >/dev/null; then
          executable="$work/$profile-$mode-valgrind"
          "$cc" "${flags[@]}" -O"$level" -g -DSL_TEST_VALGRIND_STDIO "${sources[@]}" \
            "$root/scripts/descriptor-io-stdio.c" \
            "$root/runtime/slop_rt_core.c" "$root/runtime/slop_rt_hosted.c" \
            "${extra[@]}" -o "$executable"
          run_isolated timeout 60 valgrind --error-exitcode=99 --leak-check=full --show-leak-kinds=all \
            --errors-for-leak-kinds=all --track-fds=all --log-file="$executable.memory.log" \
            "$executable" >"$executable.out" 2>"$executable.err"
          if [[ "$mode" == public ]]; then cmp "$fixture/expected.stdout" "$executable.out"; test ! -s "$executable.err"; fi
          if [[ "$mode" == costs ]]; then cmp "$work/costs.csv" "$executable.out"; test ! -s "$executable.err"; fi
          echo "descriptor-io-check: $profile/$mode Valgrind ... ok"
        else skip "$profile/$mode Valgrind"; fi
      done
    fi
  done
done
cat "$work/costs.csv"
echo 'descriptor-io-check: all available descriptor I/O checks passed' 
