#!/usr/bin/env bash
# D-200 native TCP foundation; public SDK and cross-target acceptance are separate.
set -euo pipefail
workspace_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$workspace_dir"
ulimit -c 0
out="$workspace_dir/target/net-tcp-check"
mkdir -p "$out"
printf 'RUNNING\n' > "$out/result"
stage=initialization
trap 'status=$?; if [[ "$status" != 0 ]]; then printf "FAILED stage=%s status=%s\n" "$stage" "$status" > "$out/result"; printf "net-tcp-check: %s failed (%s); logs: %s\n" "$stage" "$status" "$out" >&2; fi' EXIT
# nix develop can export a cross CC; these host oracles execute directly.
compiler="${SLOPIUM_HOST_CC:-cc}"
common=(-std=c11 -g -Wall -Wextra -Werror -ffunction-sections -fdata-sections)
link=(-Wl,--gc-sections -Wl,--wrap=close -Wl,--wrap=connect)
fixture=crates/slopic-core/tests/support/net_tcp_native.c
# Pass the dev-only undefine through to cpp after compiler-wrapper defines.
for profile in dev release; do
    flags=(-O0 -Wp,-U_FORTIFY_SOURCE)
    if [[ "$profile" = release ]]; then flags=(-O2); fi
    for mode in normal sanitized; do
        stage="$profile-$mode-build"
        extra=()
        if [[ "$mode" = sanitized ]]; then
            extra=(-fsanitize=address,undefined -fno-omit-frame-pointer -fno-pie -no-pie)
        fi
        binary="$out/$profile-$mode"
        "$compiler" "${common[@]}" "${flags[@]}" "${extra[@]}" \
            runtime/slop_rt_hosted.c "$fixture" "${link[@]}" -o "$binary" \
            > "$out/$stage.log" 2>&1
        stage="$profile-$mode-run"
        ASAN_OPTIONS=detect_leaks=1 python3 - "$binary" <<'PY'
import subprocess, sys
from pathlib import Path
binary = Path(sys.argv[1])
log_path = binary.with_suffix('.log')
with log_path.open('wb') as log:
    result = subprocess.run([str(binary)], stdout=log, stderr=subprocess.STDOUT,
                            close_fds=True, timeout=20)
if result.returncode:
    raise SystemExit('native oracle failed; inspect its log')
if log_path.read_bytes() != b'native TCP ok\n':
    raise SystemExit('native oracle output mismatch; inspect its log')
PY
    done
done
faults=crates/slopic-core/tests/support/net_tcp_faults.c
fault_link=(-Wl,--gc-sections)
for call in socket close setsockopt bind listen accept4 connect getsockname \
            getpeername getsockopt shutdown poll __poll_chk clock_gettime; do
    fault_link+=("-Wl,--wrap=$call")
done
for profile in dev release; do
    flags=(-O0 -Wp,-U_FORTIFY_SOURCE)
    if [[ "$profile" = release ]]; then flags=(-O2); fi
    for mode in normal sanitized; do
        stage="faults-$profile-$mode-build"
        extra=()
        if [[ "$mode" = sanitized ]]; then
            extra=(-fsanitize=address,undefined -fno-omit-frame-pointer -fno-pie -no-pie)
        fi
        binary="$out/faults-$profile-$mode"
        "$compiler" "${common[@]}" "${flags[@]}" "${extra[@]}" \
            runtime/slop_rt_hosted.c "$faults" "${fault_link[@]}" -o "$binary" \
            > "$out/$stage.log" 2>&1
        stage="faults-$profile-$mode-run"
        ASAN_OPTIONS=detect_leaks=1:halt_on_error=1 UBSAN_OPTIONS=halt_on_error=1 \
            python3 - "$binary" <<'PYTHON'
import subprocess, sys
from pathlib import Path
binary = Path(sys.argv[1])
with binary.with_suffix('.log').open('wb') as log:
    result = subprocess.run([str(binary)], stdout=log, stderr=subprocess.STDOUT,
                            close_fds=True, timeout=20)
if result.returncode:
    raise SystemExit('TCP fault oracle failed; inspect its log')
if binary.with_suffix('.log').read_bytes() != b'TCP faults ok\n':
    raise SystemExit('TCP fault oracle output mismatch; inspect its log')
PYTHON
    done
done
stage=fortified-generation
python3 - <<'PYTHON'
from pathlib import Path
source = Path('runtime/slop_rt_hosted.c').read_text()
anchor = '/* D-197: cancellation observes HUP only; readable bytes must not spin. */'
assert source.count(anchor) == 1
checked = ('extern int __poll_chk(struct pollfd *, nfds_t, int, size_t);\n'
           '#undef poll\n'
           '#define poll(sources, count, timeout) '
           '__poll_chk((sources), (count), (timeout), '
           '__builtin_dynamic_object_size((sources), 1))\n\n')
Path('target/net-tcp-check/fortified-hosted.c').write_text(source.replace(anchor, checked + anchor, 1))
PYTHON
stage=fortified-build
"$compiler" "${common[@]}" -O2 -fsanitize=address,undefined -fno-omit-frame-pointer \
    -fno-pie -no-pie "$out/fortified-hosted.c" "$faults" "${fault_link[@]}" \
    -o "$out/faults-fortified" > "$out/fortified-build.log" 2>&1
stage=fortified-run
ASAN_OPTIONS=detect_leaks=1:halt_on_error=1 UBSAN_OPTIONS=halt_on_error=1 \
    python3 - "$out/faults-fortified" <<'PYTHON'
import subprocess, sys
from pathlib import Path
binary = Path(sys.argv[1])
with binary.with_suffix('.log').open('wb') as log:
    result = subprocess.run([str(binary)], stdout=log, stderr=subprocess.STDOUT,
                            close_fds=True, timeout=20)
if result.returncode or binary.with_suffix('.log').read_bytes() != b'TCP faults ok\n':
    raise SystemExit('fortified TCP oracle failed; inspect its log')
PYTHON
stage=control-generation
python3 - <<'PY'
from pathlib import Path
source = Path('runtime/slop_rt_hosted.c').read_text()
start = source.index('    struct sockaddr_storage peer;\n', source.index('int64_t sl_rt_net_connect('))
end = source.index('    checked = sl_resolver_check', start)
Path('target/net-tcp-check/no-peer-proof.c').write_text(source[:start] + source[end:])
rollback = '''static int64_t sl_net_rollback(int descriptor, int error) {
    close(descriptor);
    return sl_io_failure(error);
}'''
assert source.count(rollback) == 1
Path('target/net-tcp-check/no-rollback-close.c').write_text(source.replace(
    rollback, rollback.replace('    close(descriptor);', '    (void)descriptor;'), 1))
PY
for mutation in no-peer-proof no-rollback-close; do
    stage="$mutation-build"
    "$compiler" "${common[@]}" -O2 "$out/$mutation.c" "$fixture" \
        "${link[@]}" -o "$out/$mutation" > "$out/$stage.log" 2>&1
    stage="$mutation-run"
    python3 - "$out/$mutation" <<'PY'
import signal, subprocess, sys
from pathlib import Path
binary = Path(sys.argv[1])
with binary.with_suffix('.log').open('wb') as log:
    result = subprocess.run([str(binary)], stdout=log, stderr=subprocess.STDOUT,
                            close_fds=True, timeout=20)
if result.returncode != -signal.SIGABRT:
    raise SystemExit('mutation did not reach the expected failing assertion')
PY
done
# These cells are mandatory in strict CI; a host-only pass is not cross execution.
skip() {
    printf 'net-tcp-check: %s not run: tools missing\n' "$1" >&2
    [[ -z "${SLOPIUM_STRICT:-}" ]]
}
stage=valgrind-availability
if command -v valgrind >/dev/null 2>&1; then
    # Account for inherited stdio only, and prove that ordinary/fd0 leaks still fail.
    printf '%s\n' '#include <stdio.h>' 'int main(void) { puts("stdio baseline ok"); return 0; }' > "$out/stdio-main.c"
    for control in baseline leaks; do
        stage="stdio-$control-build"
        extra=()
        [[ "$control" != leaks ]] || extra=(-DSL_TEST_STDIO_LEAKS)
        "$compiler" "${common[@]}" -O2 -UNDEBUG "${extra[@]}" "$out/stdio-main.c" \
            scripts/descriptor-io-stdio.c -o "$out/stdio-$control" > "$out/$stage.log" 2>&1
        stage="stdio-$control-valgrind"
        python3 - "$out/stdio-$control" "$control" <<'PYTHON'
import subprocess, sys
import xml.etree.ElementTree as ET
from pathlib import Path
binary = Path(sys.argv[1]); control = sys.argv[2]
with binary.with_suffix('.stdout').open('wb') as out, binary.with_suffix('.stderr').open('wb') as err:
    result = subprocess.run(['valgrind', '--error-exitcode=99', '--leak-check=full',
        '--show-leak-kinds=all', '--errors-for-leak-kinds=all', '--track-fds=all',
        '--xml=yes', '--xml-file=' + str(binary.with_suffix('.xml')), str(binary)],
        stdout=out, stderr=err, close_fds=True, timeout=60)
errors = ET.parse(binary.with_suffix('.xml')).getroot().findall('error')
if control == 'baseline':
    assert result.returncode == 0 and not errors, 'stdio baseline must leave no errors'
else:
    assert result.returncode == 99 and len(errors) == 2, 'expected ordinary/fd0 leak errors'
    assert all(error.findtext('kind') == 'FdNotClosed' for error in errors)
    descriptors = [int(error.findtext('fd')) for error in errors]
    assert 0 in descriptors and any(fd >= 3 for fd in descriptors)
assert binary.with_suffix('.stdout').read_bytes() == b'stdio baseline ok\n'
assert not binary.with_suffix('.stderr').read_bytes()
PYTHON
    done
    for profile in dev release; do
        for oracle in native faults; do
            binary="$out/$oracle-$profile-valgrind"
            source="$fixture"; extra=("${link[@]}"); expected='native TCP ok'
            if [[ "$oracle" = faults ]]; then source="$faults"; extra=("${fault_link[@]}"); expected='TCP faults ok'; fi
            flags=(-O0 -Wp,-U_FORTIFY_SOURCE)
            if [[ "$profile" = release ]]; then flags=(-O2); fi
            stage="$oracle-$profile-valgrind-build"
            "$compiler" "${common[@]}" "${flags[@]}" -UNDEBUG "$source" \
                runtime/slop_rt_hosted.c scripts/descriptor-io-stdio.c "${extra[@]}" \
                -o "$binary" > "$out/$stage.log" 2>&1
            stage="$oracle-$profile-valgrind"
            python3 - "$binary" "$expected" <<'PYTHON'
import subprocess, sys
from pathlib import Path
binary = Path(sys.argv[1]); expected = (sys.argv[2] + '\n').encode()
with binary.with_suffix('.valgrind.stdout').open('wb') as out, binary.with_suffix('.valgrind.stderr').open('wb') as err:
    result = subprocess.run(['valgrind', '--error-exitcode=99', '--leak-check=full',
        '--show-leak-kinds=all', '--errors-for-leak-kinds=all', '--track-fds=all',
        '--log-file=' + str(binary.with_suffix('.valgrind.log')), str(binary)],
        stdout=out, stderr=err, close_fds=True, timeout=60)
if result.returncode or binary.with_suffix('.valgrind.stdout').read_bytes() != expected:
    raise SystemExit('TCP Valgrind oracle failed; inspect its log')
if binary.with_suffix('.valgrind.stderr').read_bytes():
    raise SystemExit('TCP Valgrind oracle wrote stderr; inspect its log')
PYTHON
        done
    done
else
    skip Valgrind
fi
stage=cross-availability
cross="${SLOPIUM_CC_AARCH64_UNKNOWN_LINUX_GNU:-}"
if [[ -z "$cross" ]]; then
    cross="$(command -v aarch64-unknown-linux-gnu-cc || command -v aarch64-unknown-linux-gnu-gcc || command -v aarch64-linux-gnu-gcc || true)"
fi
qemu="${SLOPIUM_QEMU_AARCH64:-qemu-aarch64}"
if [[ -n "$cross" ]] && command -v "$cross" >/dev/null 2>&1 && command -v "$qemu" >/dev/null 2>&1; then
    sysroot="$("$cross" -print-sysroot)"
    for profile in dev release; do
        flags=(-O0 -Wp,-U_FORTIFY_SOURCE)
        if [[ "$profile" = release ]]; then flags=(-O2); fi
        for oracle in native faults; do
            source="$fixture"; extra=("${link[@]}"); expected='native TCP ok'
            if [[ "$oracle" = faults ]]; then source="$faults"; extra=("${fault_link[@]}"); expected='TCP faults ok'; fi
            binary="$out/$oracle-$profile-arm"
            stage="$oracle-$profile-arm-build"
            "$cross" "${common[@]}" "${flags[@]}" runtime/slop_rt_hosted.c "$source" \
                "${extra[@]}" -o "$binary" > "$out/$stage.log" 2>&1
            stage="$oracle-$profile-arm-run"
            python3 - "$binary" "$qemu" "$sysroot" "$expected" <<'PYTHON'
import subprocess, sys
from pathlib import Path
binary = Path(sys.argv[1]); command = [sys.argv[2]]
if sys.argv[3]: command += ['-L', sys.argv[3]]
with binary.with_suffix('.log').open('wb') as log:
    result = subprocess.run(command + [str(binary)], stdout=log, stderr=subprocess.STDOUT,
                            close_fds=True, timeout=60)
if result.returncode or binary.with_suffix('.log').read_bytes() != (sys.argv[4] + '\n').encode():
    raise SystemExit('AArch64 TCP oracle failed; inspect its log')
PYTHON
        done
    done
else
    skip AArch64/QEMU
fi
printf 'NATIVE_TCP_FOCUSED_PASS\n' > "$out/result"
printf 'net-tcp-check: native/fault dev/release, ASan/UBSan, fortified poll and two negative controls passed\n'
