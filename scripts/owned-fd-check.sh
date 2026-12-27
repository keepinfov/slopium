#!/usr/bin/env bash
# Keep the resource path/allocator oracle under native memory tools too. The
# Rust matrix separately requires both architectures when SLOPIUM_STRICT is set.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
ulimit -c 0
cargo test -q -p slopic-core --test owned_descriptors descriptor_paths_close_once_without_an_owner_box
work="$root/target/owned-fd-native"
source_file="$root/crates/slopic-core/tests/support/owned_fd_native.c"
flags=(-std=c11 -D_POSIX_C_SOURCE=200809L -Wall -Wextra -Werror -UNDEBUG
  -Wl,--wrap=close -Wl,--wrap=sl_rt_alloc -Wl,--wrap=sl_rt_free)
# Close only descriptors inherited from the runner, before the fixture starts.
# Valgrind owns its diagnostic stream independently of the child's stdio.
run_isolated() {
  python3 - "$@" <<'PYTHON'
import subprocess
import sys

result = subprocess.run(sys.argv[1:], close_fds=True)
sys.exit(result.returncode if result.returncode >= 0 else 128 - result.returncode)
PYTHON
}
memory_flags=(--error-exitcode=99 --leak-check=full --show-leak-kinds=all
  --errors-for-leak-kinds=all --track-fds=all)
for profile in false true; do
  executable="$work/x86_64-unknown-linux-gnu-$profile"
  cc "${flags[@]}" -O1 -g -fsanitize=address,undefined -fno-omit-frame-pointer \
    "$executable.o" "$source_file" "$root/runtime/slop_rt_core.c" \
    "$root/runtime/slop_rt_hosted.c" -o "$executable.asan"
  ASAN_OPTIONS=detect_leaks=1:abort_on_error=1 \
    UBSAN_OPTIONS=halt_on_error=1 timeout 30s "$executable.asan"
  if command -v valgrind >/dev/null 2>&1; then
    cc "${flags[@]}" -g -DSL_TEST_VALGRIND_STDIO \
      "$executable.o" "$source_file" "$root/runtime/slop_rt_core.c" \
      "$root/runtime/slop_rt_hosted.c" -o "$executable.valgrind"
    run_isolated timeout 30s valgrind "${memory_flags[@]}" "$executable.valgrind"
    # The same checker must reject fixture-created leaks, including fd 0.
    cc "${flags[@]}" -g -DSL_TEST_VALGRIND_STDIO -DSL_TEST_VALGRIND_LEAK \
      "$executable.o" "$source_file" "$root/runtime/slop_rt_core.c" \
      "$root/runtime/slop_rt_hosted.c" -o "$executable.leaked"
    report="$executable.leaked.xml"
    if run_isolated timeout 30s valgrind "${memory_flags[@]}" --xml=yes \
        "--xml-file=$report" "$executable.leaked"; then
      echo 'owned-fd-check: intentional descriptor leaks were not rejected' >&2
      exit 1
    else
      result=$?
      [[ "$result" == 99 ]] || exit "$result"
    fi
    python3 - "$report" <<'PYTHON'
import sys
import xml.etree.ElementTree as ET

errors = ET.parse(sys.argv[1]).getroot().findall("error")
assert len(errors) == 2, "expected exactly two descriptor leak reports"
assert all(error.findtext("kind") == "FdNotClosed" for error in errors)
descriptors = [int(error.findtext("fd")) for error in errors]
assert 0 in descriptors and any(fd >= 3 for fd in descriptors), descriptors
print("owned-fd-check: ordinary and fd0 leak controls rejected ... ok")
PYTHON
  else
    echo 'owned-fd-check: Valgrind not run: tool missing' >&2
    if [[ -n "${SLOPIUM_STRICT:-}" ]]; then exit 1; fi
  fi
done
echo 'owned-fd-check: native resource/allocator assertions and ASan/UBSan ... ok'
