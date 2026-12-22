#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
compiler="${SLOPIC:-$root/target/debug/slopic}"
manager="${SLOPIUM:-$root/target/debug/slopium}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
export SLOPIC="$compiler"
fail() { echo "trait-cache-check: $*" >&2; exit 1; }

if [[ "$#" == 0 ]]; then set -- x86_64-unknown-linux-gnu; fi
for target in "$@"; do
  case "$target" in
    x86_64-unknown-linux-gnu) cc=cc; runner=(); selected=1 ;;
    aarch64-unknown-linux-gnu)
      cc="${SLOPIUM_CC_AARCH64_UNKNOWN_LINUX_GNU:-aarch64-unknown-linux-gnu-cc}"
      runner=("${SLOPIUM_QEMU_AARCH64:-qemu-aarch64}" -L "$("$cc" -print-sysroot)")
      selected=2 ;;
    *) fail "unsupported check target: $target" ;;
  esac
  for profile in dev release; do
    project="$work/$target-$profile"
    mkdir -p "$project/src"
    manifest="$project/Slopium.toml"
    cat >"$manifest" <<'TOML'
[package]
name = "trait-cache"
version = "0.1.0"
source = "src"
entry = "src/main.slp"
TOML
    cat >"$project/src/protocol.slp" <<'SLP'
(export Value read)
(trait Value (fn value ((receiver &Self)) -> i64))
(fn read ((T : Value)) ((receiver &T)) -> i64 (Value:value receiver))
SLP
    cat >"$project/src/main.slp" <<'SLP'
(take protocol read)
(fn main () -> i32 (as i32 (read &0)))
SLP
    implementation='(take protocol Value) (impl Value i64 (fn value ((receiver &Self)) -> i64 42))'
    printf '%s\n' "$implementation" >"$project/src/implementation.slp"
    flags=(--target "$target" --cc "$cc")
    if [[ "$profile" == release ]]; then flags+=(--release); fi
    build() { "$manager" --manifest-path "$manifest" build "${flags[@]}"; }
    program="$project/target/$target/$profile/trait-cache"
    stamp="$project/target/$target/$profile/objects/trait-cache/6d61696e.slop-cache"
    check_answer() {
      local expected="$1" status
      if timeout 30 "${runner[@]}" "$program"; then status=0; else status=$?; fi
      [[ "$status" == "$expected" ]] || fail "$target/$profile: exit $status, wanted $expected"
    }
    build >/dev/null
    check_answer 42
    before="$(cat "$stamp")"
    build >/dev/null
    [[ "$(cat "$stamp")" == "$before" ]] || fail "unchanged trait graph changed the object key"
    printf '%s\n' "${implementation/42/43}" >"$project/src/implementation.slp"
    build >/dev/null
    [[ "$(cat "$stamp")" != "$before" ]] || fail "implementation edit left the consumer key unchanged"
    check_answer 43

    # The previously successful executable must not make a missing or private
    # duplicate implementation disappear behind an already fresh object.
    printf '\n' >"$project/src/implementation.slp"
    if build >"$project/missing.log" 2>&1; then fail "cached build accepted a removed implementation"; fi
    grep -Fq 'SL0452' "$project/missing.log" || { cat "$project/missing.log" >&2; fail "missing bound lost its code"; }
    printf '%s\n' "$implementation" >"$project/src/implementation.slp"
    printf '%s\n' "$implementation" >"$project/src/private.slp"
    if build >"$project/duplicate.log" 2>&1; then fail "private duplicate escaped coherence"; fi
    grep -Fq 'SL0452' "$project/duplicate.log" || { cat "$project/duplicate.log" >&2; fail "duplicate lost its code"; }
    printf '\n' >"$project/src/private.slp"
    printf '\n' >"$project/src/implementation.slp"

    # Both files implement the same pair; only the manager-selected module may
    # participate in coherence, code generation or the cache interface.
    mkdir "$project/src/arch"
    printf '%s\n' "${implementation/42/1}" >"$project/src/arch/x86.slp"
    printf '%s\n' "${implementation/42/2}" >"$project/src/arch/arm.slp"
    cat >>"$manifest" <<'TOML'

[target."x86_64-unknown-linux-gnu"]
modules = { arch = "src/arch/x86.slp" }

[target."aarch64-unknown-linux-gnu"]
modules = { arch = "src/arch/arm.slp" }
TOML
    build >/dev/null
    check_answer "$selected"
    echo "trait-cache-check: $target/$profile body edit, removal, private duplicate and selected module ... ok"
  done
done
