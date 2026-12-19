#!/bin/sh
# Run inside the final image, with only this check and public fixtures mounted.
set -eu

fail() {
    echo "container-smoke: $*" >&2
    exit 1
}

[ "$(id -u)" != 0 ] || fail "the application checks must run without root"
mkdir -p "$HOME" "$SLOPIUM_HOME"
[ "$(slopium --version)" = "slopium $EXPECTED_VERSION" ] || fail "manager version mismatch"
slopic --info > /tmp/compiler-info.json
grep -Fx "  \"version\": \"$EXPECTED_VERSION\"," /tmp/compiler-info.json >/dev/null
for tool in cc as ld ar nm readelf strip git curl; do
    command -v "$tool" >/dev/null || fail "$tool is missing"
done
case "${IMAGE_VARIANT:-slim}" in
    slim) forbidden='cargo rustc rustup slopium-lsp gdb valgrind qemu-aarch64 aarch64-unknown-linux-gnu-cc' ;;
    full) forbidden='cargo rustc rustup' ;;
    *) fail 'unknown image variant' ;;
esac
for tool in $forbidden; do
    if command -v "$tool" >/dev/null; then
        fail "$tool does not belong in ${IMAGE_VARIANT:-slim}"
    fi
done
for path in /src /nix/store /usr/local/cargo /usr/local/rustup /work/.git /work/.notes; do
    [ ! -e "$path" ] || fail "builder/private path remains: $path"
done
[ -s /usr/share/doc/slopium/LICENSE ] || fail "project license is missing"
[ -s /etc/ssl/certs/ca-certificates.crt ] || fail "CA bundle is missing"
git --version
[ -x "$(git --exec-path)/git-remote-https" ] || fail "Git HTTPS helper is missing"
curl --version > /tmp/curl-version
cat /tmp/curl-version
grep -F https /tmp/curl-version >/dev/null
getconf GNU_LIBC_VERSION
cc --version

# Headers, startup objects and the native linker are needed even though Rust
# and the compiler source checkout are deliberately unavailable here.
cat > /tmp/native.c <<'C'
#include <stdio.h>
int main(void) { puts("native C linker"); return 0; }
C
cc /tmp/native.c -o /tmp/native
[ "$(/tmp/native)" = "native C linker" ] || fail "native C execution differs"

cd /tmp
slopium new hello
cd hello
cat > src/main.slp <<'SLP'
(take std:io println)

(fn main () -> i32
  (println &"container application")
  0)

(test "the container runs an actual test"
  (= (+ 20 22) 42))
SLP
slopium build
cp Slopium.lock /tmp/hello.lock
slopium fmt --check
slopium check --frozen
for profile in dev release; do
    set --
    [ "$profile" = dev ] || set -- --release
    slopium build --frozen "$@"
    [ "$(target/x86_64-unknown-linux-gnu/"$profile"/hello)" = "container application" ] ||
        fail "the $profile executable output differs"
    slopium run --frozen "$@" > /tmp/hello-run
    [ "$(tail -n 1 /tmp/hello-run)" = "container application" ] || fail "manager run differs"
    slopium test --frozen "$@" > /tmp/hello-tests
    cat /tmp/hello-tests
    grep -Fx 'test main:the container runs an actual test ... ok' /tmp/hello-tests >/dev/null
    cmp Slopium.lock /tmp/hello.lock
    echo "container-smoke: new/build/run/test $profile ... ok"
done

cat > /tmp/direct.slp <<'SLP'
(take std:io println)
(fn main () -> i32
  (println &"standalone compiler")
  0)
SLP
slopic /tmp/direct.slp -o /tmp/direct
[ "$(/tmp/direct)" = "standalone compiler" ] || fail "standalone compiler output differs"

# Preserve the committed registry's signatures and consumer lock. Populate the
# vendor tree explicitly, then remove the bootstrap store from the build path:
# a fresh frozen build must not succeed only because it hits a warm cache.
cd /tmp
cp -R /fixtures/tests/consumer /fixtures/tests/registry .
cd consumer
cp Slopium.lock /tmp/consumer.lock
slopium vendor --locked
cmp Slopium.lock /tmp/consumer.lock
# Archive verification deliberately needs the bootstrap store; unlike a build,
# `verify` does not use a vendor tree as a substitute for the signed archive.
slopium verify --frozen > /tmp/bootstrap-verify
cat /tmp/bootstrap-verify
grep -E '^geometry v1\.0\.0 +[[:xdigit:]]{64} +signed by ed25519:[[:xdigit:]]{64}$' /tmp/bootstrap-verify >/dev/null
mv "$SLOPIUM_HOME" "$SLOPIUM_HOME.bootstrap"
mkdir -p "$SLOPIUM_HOME"
for profile in dev release; do
    set --
    [ "$profile" = dev ] || set -- --release
    slopium build --frozen "$@"
    slopium run --frozen "$@" > /tmp/consumer-run
    [ "$(tail -n 1 /tmp/consumer-run)" = 100 ] || fail "frozen consumer output differs"
    cmp Slopium.lock /tmp/consumer.lock
    echo "container-smoke: signed vendored consumer $profile ... ok"
done
if slopium verify --frozen > /tmp/empty-store-verify 2>&1; then
    fail "archive verification unexpectedly found the bootstrap store"
fi
grep -F SL1011 /tmp/empty-store-verify >/dev/null
grep -F 'geometry v1.0.0' /tmp/empty-store-verify >/dev/null
cmp Slopium.lock /tmp/consumer.lock

if [ "${IMAGE_VARIANT:-slim}" = full ]; then
    sh /checks/full-smoke.sh
fi
echo 'container-smoke: all checks passed without root, networking or Rust'
