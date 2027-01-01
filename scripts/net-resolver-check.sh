#!/usr/bin/env bash
# Exercise the process boundary without an external DNS server or NSS ordering.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
ulimit -c 0
work="$root/target/net-resolver-check"
mkdir -p "$work"
stage=setup
log="$work"
printf 'NATIVE_RESOLVER_CHECK_RUNNING\n' > "$work/result"
report_failure() {
  local status=$?
  if (( status != 0 )); then
    printf 'NATIVE_RESOLVER_CHECK_FAIL stage=%s exit=%s\n' "$stage" "$status" > "$work/result"
    printf 'net-resolver-check: FAILED (%s, exit %s); log %s\n' "$stage" "$status" "$log" >&2
  fi
  exit "$status"
}
trap report_failure EXIT
# The oracle owns its test descriptors, not descriptors held by the CI runner.
run_isolated() {
  python3 - "$@" <<'PYTHON'
import subprocess
import sys
result = subprocess.run(sys.argv[1:], close_fds=True)
sys.exit(result.returncode if result.returncode >= 0 else 128 - result.returncode)
PYTHON
}
flags=(-std=c11 -D_GNU_SOURCE -Wall -Wextra -Werror -UNDEBUG
  -Wl,--wrap=getaddrinfo -Wl,--wrap=freeaddrinfo -Wl,--wrap=fork
  -Wl,--wrap=waitpid -Wl,--wrap=kill -Wl,--wrap=write
  -Wl,--wrap=syscall -Wl,--wrap=opendir -Wl,--wrap=poll -Wl,--wrap=__poll_chk)
fixture="$root/crates/slopic-core/tests/support/net_resolver_native.c"
sources=("$fixture" "$root/runtime/slop_rt_core.c" "$root/runtime/slop_rt_hosted.c")
for profile in dev release; do
  opt=-O0; hardening=(-Wp,-U_FORTIFY_SOURCE)
  [[ "$profile" == dev ]] || { opt=-O2; hardening=(); }
  stage="$profile native"; log="$work/$profile.log"
  # Fortify requires optimization; keep the genuine O0 fixture warning-clean.
  cc "${flags[@]}" "${hardening[@]}" "$opt" -g "${sources[@]}" -o "$work/$profile"
  run_isolated timeout 30s "$work/$profile" > "$work/$profile.log" 2>&1
  stage="$profile ASan/UBSan"; log="$work/$profile.asan.log"
  cc "${flags[@]}" "${hardening[@]}" "$opt" -g -fsanitize=address,undefined -fno-omit-frame-pointer \
    "${sources[@]}" -o "$work/$profile.asan"
  ASAN_OPTIONS=detect_leaks=1:abort_on_error=1 UBSAN_OPTIONS=halt_on_error=1 \
    run_isolated timeout 30s "$work/$profile.asan" > "$work/$profile.asan.log" 2>&1
  echo "net-resolver-check: $profile native and ASan/UBSan ... ok"
done
# Exercise the fortified entry even when local headers select plain poll.
stage="fortified poll ASan/UBSan"; log="$work/fortified.asan.log"
python3 - "$root" <<'PYTHON'
from pathlib import Path
import sys
root = Path(sys.argv[1])
source = (root / 'runtime/slop_rt_hosted.c').read_text()
anchor = '/* D-197: cancellation observes HUP only; readable bytes must not spin. */'
assert source.count(anchor) == 1
checked = (
    'extern int __poll_chk(struct pollfd *, nfds_t, int, size_t);\n'
    '#undef poll\n'
    '#define poll(sources, count, timeout) '
    '__poll_chk((sources), (count), (timeout), '
    '__builtin_dynamic_object_size((sources), 1))\n\n'
)
(root / 'target/net-resolver-check/fortified-hosted.c').write_text(
    source.replace(anchor, checked + anchor, 1))
PYTHON
cc "${flags[@]}" -O2 -g -fsanitize=address,undefined -fno-omit-frame-pointer \
  "$fixture" "$root/runtime/slop_rt_core.c" "$work/fortified-hosted.c" \
  -o "$work/fortified.asan"
ASAN_OPTIONS=detect_leaks=1:abort_on_error=1 UBSAN_OPTIONS=halt_on_error=1 \
  run_isolated timeout 30s "$work/fortified.asan" > "$work/fortified.asan.log" 2>&1
echo 'net-resolver-check: forced fortified poll ASan/UBSan ... ok'
stage="Valgrind availability"; log="$work"
if command -v valgrind >/dev/null 2>&1; then
  for profile in dev release; do
    stage="$profile Valgrind"; log="$work/$profile.valgrind.log"
    run_isolated timeout 60s valgrind --error-exitcode=99 --leak-check=full \
      --show-leak-kinds=all --errors-for-leak-kinds=all --track-fds=all \
      --child-silent-after-fork=yes "$work/$profile" > "$work/$profile.valgrind.log" 2>&1
  done
  echo 'net-resolver-check: both profiles Valgrind ... ok'
else
  echo 'net-resolver-check: Valgrind not run: tool missing' >&2
  [[ -z "${SLOPIUM_STRICT:-}" ]] || exit 1
fi
stage="AArch64/QEMU availability"; log="$work"
cross="$(command -v aarch64-unknown-linux-gnu-gcc || command -v aarch64-linux-gnu-gcc || true)"
if [[ -n "$cross" ]] && command -v qemu-aarch64 >/dev/null 2>&1; then
  for profile in dev release; do
    opt=-O0; hardening=(-Wp,-U_FORTIFY_SOURCE)
    [[ "$profile" == dev ]] || { opt=-O2; hardening=(); }
    stage="$profile AArch64/QEMU"; log="$work/$profile.arm.log"
    "$cross" "${flags[@]}" "${hardening[@]}" "$opt" "${sources[@]}" -o "$work/$profile.arm"
    run_isolated timeout 60s qemu-aarch64 "$work/$profile.arm" > "$work/$profile.arm.log" 2>&1
  done
  echo 'net-resolver-check: both profiles AArch64/QEMU ... ok'
else
  echo 'net-resolver-check: AArch64/QEMU not run: tools missing' >&2
  [[ -z "${SLOPIUM_STRICT:-}" ]] || exit 1
fi
stage="mutation generation"; log="$work"
python3 - "$root" <<'PY'
from pathlib import Path
import sys
root = Path(sys.argv[1])
source = (root / 'runtime/slop_rt_hosted.c').read_text()
controls = {
    'inherited-fds': ('if (!failure) failure = sl_resolver_close_inherited(3);',
                      'if (0 && !failure) failure = sl_resolver_close_inherited(3);'),
    'lost-cause': ('frame[4] = code == EAI_SYSTEM ? (uint64_t)saved : 0;',
                   'frame[4] = code == EAI_SYSTEM ? (uint64_t)(saved + 1) : 0;'),
    'forgotten-child': ('if (launched && sl_resolver_child) sl_resolver_stop();',
                        'if (launched && sl_resolver_child) sl_resolver_stop();\n'
                        '    sl_resolver_child = 0;'),
}
for name, (old, new) in controls.items():
    assert source.count(old) == 1, name
    (root / f'target/net-resolver-check/control-{name}.c').write_text(source.replace(old, new, 1))
PY
for control in inherited-fds lost-cause forgotten-child; do
  stage="$control negative control"; log="$work/control-$control.log"
  cc "${flags[@]}" -O1 "$fixture" "$root/runtime/slop_rt_core.c" \
    "$work/control-$control.c" -o "$work/control-$control"
  if run_isolated timeout 15s "$work/control-$control" > "$work/control-$control.log" 2>&1; then
    echo "net-resolver-check: control $control was not rejected" >&2
    exit 1
  else
    code=$?
    [[ "$code" == 134 ]] || { echo "net-resolver-check: unexpected control exit $code" >&2; exit 1; }
  fi
  echo "net-resolver-check: $control control rejected ... ok"
done
printf 'NATIVE_RESOLVER_CHECK_PASS\n' > "$work/result"
echo "net-resolver-check: complete; logs $work"
