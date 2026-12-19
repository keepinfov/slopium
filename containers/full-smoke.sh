#!/bin/sh
# Run after the shared non-root/offline application and consumer checks.
set -eu
fail() { echo "container-full-smoke: $*" >&2; exit 1; }
[ "${IMAGE_VARIANT:-}" = full ] || fail 'the full variant must be explicit'
for tool in slopium-lsp gdb valgrind qemu-aarch64 aarch64-unknown-linux-gnu-cc aarch64-linux-gnu-as; do
    command -v "$tool" >/dev/null || fail "$tool is missing"
done
[ -x /usr/aarch64-linux-gnu/lib/ld-linux-aarch64.so.1 ] || fail 'guest loader is missing'
[ "$(aarch64-unknown-linux-gnu-cc -dumpmachine)" = aarch64-linux-gnu ] || fail 'cross driver differs'

mkdir -p /tmp/debug-source
cat > /tmp/debug-source/arith.slp <<'SLP'
(fn triple ((n i64)) -> i64
  (let doubled (+ n n))
  (+ doubled n))
(export triple)
SLP
cat > /tmp/debug-source/main.slp <<'SLP'
(take std:io println-i64)
(fn main () -> i32
  (let seed 7)
  (let result (triple seed))
  (println-i64 result)
  0)
(take arith triple)
SLP
cd /tmp/debug-source
slopic main.slp --source-root . --toolchain-dependency std --debug -o program
[ "$(./program)" = 21 ] || fail 'debug program output differs'
# Do not request personality/ASLR changes or host-attach privileges.
gdb -batch -nx -ex 'set disable-randomization off' \
    -ex 'break arith.slp:2' -ex run -ex backtrace -ex next -ex 'info line' \
    -ex continue ./program > /tmp/gdb-session 2>&1
cat /tmp/gdb-session
grep -E 'at .*arith\.slp:2' /tmp/gdb-session >/dev/null || fail 'source breakpoint did not stop'
grep -F '(let doubled (+ n n))' /tmp/gdb-session >/dev/null || fail 'source is unavailable'
grep -E 'at .*main\.slp:4' /tmp/gdb-session >/dev/null || fail 'caller frame is missing'
grep -E 'Line 3 of "[^"]*arith\.slp"' /tmp/gdb-session >/dev/null || fail 'source stepping differs'
echo 'container-full-smoke: source breakpoint, backtrace and stepping ... ok'

valgrind --error-exitcode=99 --leak-check=full --show-leak-kinds=all \
    --errors-for-leak-kinds=all --log-file=/tmp/valgrind-session \
    /tmp/direct > /tmp/valgrind-output
cat /tmp/valgrind-session
[ "$(cat /tmp/valgrind-output)" = 'standalone compiler' ] || fail 'Valgrind execution differs'
grep -F 'ERROR SUMMARY: 0 errors' /tmp/valgrind-session >/dev/null || fail 'memory check failed'
echo 'container-full-smoke: actual application under Valgrind ... ok'

cd /tmp/hello
for profile in dev release; do
    set --
    [ "$profile" = dev ] || set -- --release
    slopium build --frozen --target aarch64-unknown-linux-gnu "$@"
    binary="target/aarch64-unknown-linux-gnu/$profile/hello"
    readelf -h "$binary" > /tmp/cross-header
    grep -E 'Machine:.*AArch64' /tmp/cross-header >/dev/null || fail 'not an AArch64 executable'
    [ "$(qemu-aarch64 -L /usr/aarch64-linux-gnu "$binary")" = 'container application' ] ||
        fail "AArch64 $profile execution differs"
    cmp Slopium.lock /tmp/hello.lock
    echo "container-full-smoke: AArch64 $profile with guest sysroot ... ok"
done
