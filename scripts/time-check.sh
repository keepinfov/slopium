#!/usr/bin/env bash
# D-203: exact syscall arguments/errors without depending on signal timing.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
check() {
  local cc="$1" name="$2"
  shift 2
  local -a runner=("$@") flags=(-std=c11 -O2 -g -Wall -Wextra -Werror)
  for mode in wrap real; do
    local -a extra=()
    [[ "$mode" != wrap ]] || extra=(-DTIME_SLEEP_WRAP -Wl,--wrap=clock_nanosleep)
    "$cc" "${flags[@]}" "${extra[@]}" "$root/tests/runtime/time_sleep.c" \
      "$root/runtime/slop_rt_core.c" "$root/runtime/slop_rt_hosted.c" -o "$work/$name-$mode"
    "${runner[@]}" "$work/$name-$mode"
    if [[ "$name" == native ]]; then
      "$cc" "${flags[@]}" "${extra[@]}" -fno-pie -no-pie -fsanitize=address,undefined \
        "$root/tests/runtime/time_sleep.c" "$root/runtime/slop_rt_core.c" \
        "$root/runtime/slop_rt_hosted.c" -o "$work/$name-$mode-asan"
      ASAN_OPTIONS=detect_leaks=1:halt_on_error=1 UBSAN_OPTIONS=halt_on_error=1 \
        "$work/$name-$mode-asan"
      if command -v valgrind >/dev/null 2>&1; then
        valgrind --quiet --leak-check=full --show-leak-kinds=all \
          --errors-for-leak-kinds=all --error-exitcode=99 "$work/$name-$mode"
      elif [[ -n "${SLOPIUM_STRICT:-}" ]]; then
        echo "time-check: strict checks require valgrind" >&2; return 1
      else
        echo "time-check: valgrind not found; skipped" >&2
      fi
    fi
  done
  echo "time-check: $name wrapped and real monotonic sleep ... ok"
}
check cc native
cross="${SLOPIUM_CC_AARCH64_UNKNOWN_LINUX_GNU:-aarch64-unknown-linux-gnu-cc}"
qemu="${SLOPIUM_QEMU_AARCH64:-qemu-aarch64}"
if command -v "$cross" >/dev/null 2>&1 && command -v "$qemu" >/dev/null 2>&1; then
  sysroot="$("$cross" -print-sysroot)"
  run=("$qemu")
  [[ -z "$sysroot" ]] || run+=(-L "$sysroot")
  check "$cross" aarch64 "${run[@]}"
elif [[ -n "${SLOPIUM_STRICT:-}" ]]; then
  echo "time-check: strict checks require AArch64 GNU tools and QEMU" >&2; exit 1
else
  echo "time-check: AArch64 GNU tools or QEMU not found; skipped" >&2
fi
