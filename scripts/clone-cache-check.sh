#!/usr/bin/env bash
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
compiler="${SLOPIC:-$root/target/debug/slopic}"
manager="${SLOPIUM:-$root/target/debug/slopium}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
export SLOPIC="$compiler"
fail() { echo "clone-cache-check: $*" >&2; exit 1; }

if [[ "$#" == 0 ]]; then set -- x86_64-unknown-linux-gnu; fi
for target in "$@"; do
  case "$target" in
    x86_64-unknown-linux-gnu) cc=cc; runner=() ;;
    aarch64-unknown-linux-gnu)
      cc="${SLOPIUM_CC_AARCH64_UNKNOWN_LINUX_GNU:-aarch64-unknown-linux-gnu-cc}"
      runner=("${SLOPIUM_QEMU_AARCH64:-qemu-aarch64}" -L "$("$cc" -print-sysroot)") ;;
    *) fail "unsupported check target: $target" ;;
  esac
  for profile in dev release; do
    project="$work/$target-$profile"
    mkdir -p "$project/src"
    manifest="$project/Slopium.toml"
    cat >"$manifest" <<'TOML'
[package]
name = "clone-cache"
version = "0.1.0"
source = "src"
entry = "src/main.slp"

[dependencies]
core = { toolchain = true }
TOML
    cat >"$project/src/copy.slp" <<'SLP'
(take core:clone Clone)
(export duplicate)
(fn duplicate ((T : Clone)) ((value &T)) -> T (Clone:clone value))
SLP
    cp "$project/src/copy.slp" "$project/bounded.slp"
    cat >"$project/src/model.slp" <<'SLP'
(take core:string equals)
(export Packet make answer)
(struct Packet ((text String)))
(fn make () -> Packet (Packet :text "owned"))
(fn answer ((value &Packet)) -> i64
  (match value ((Packet :text text) (if (equals text &"owned") 42 1))))
SLP
    cat >"$project/src/main.slp" <<'SLP'
(take copy duplicate)
(take model make answer)
(fn main () -> i32
  (let value (make))
  (let copied (duplicate &value))
  (as i32 (answer &copied)))
SLP
    flags=(--target "$target" --cc "$cc")
    if [[ "$profile" == release ]]; then flags+=(--release); fi
    build() { "$manager" --manifest-path "$manifest" build "${flags[@]}"; }
    program="$project/target/$target/$profile/clone-cache"
    stamp="$project/target/$target/$profile/objects/clone-cache/6d61696e.slop-cache"
    check_answer() {
      local status
      if timeout 30 "${runner[@]}" "$program"; then status=0; else status=$?; fi
      [[ "$status" == 42 ]] || fail "$target/$profile: exit $status, wanted 42"
    }
    build >/dev/null
    check_answer
    before="$(cat "$stamp")"
    build >/dev/null
    [[ "$(cat "$stamp")" == "$before" ]] || fail "unchanged clone graph changed the object key"

    # The core-owned generic clone helper must see a consumer's new layout.
    cat >"$project/src/model.slp" <<'SLP'
(export Packet make answer)
(struct Packet ((items (List String))))
(fn make () -> Packet (Packet :items (list "a" "b")))
(fn answer ((value &Packet)) -> i64
  (match value ((Packet :items items) (if (= (len items) 2) 42 1))))
SLP
    build >/dev/null
    [[ "$(cat "$stamp")" != "$before" ]] || fail "changed owned fields left the consumer key unchanged"
    check_answer

    # A previous executable must not supply a now-undeclared generic proof.
    sed 's/((T : Clone))/(T)/' "$project/bounded.slp" >"$project/src/copy.slp"
    if build >"$project/unbounded.log" 2>&1; then fail "cached build accepted a removed Clone bound"; fi
    grep -Fq 'SL0452' "$project/unbounded.log" || fail "missing Clone bound lost its stable code"
    cp "$project/bounded.slp" "$project/src/copy.slp"
    build >/dev/null
    check_answer

    cat >"$project/src/imposter.slp" <<'SLP'
(take core:clone Clone)
(take model Packet)
(impl Clone Packet (fn clone ((value &Self)) -> Self (clone value)))
SLP
    if build >"$project/imposter.log" 2>&1; then fail "private user impl replaced structural Clone"; fi
    grep -Fq 'SL0452' "$project/imposter.log" || fail "user Clone impl lost its stable code"
    printf '\n' >"$project/src/imposter.slp"
    build >/dev/null
    check_answer
    echo "clone-cache-check: $target/$profile layout, hot reuse, bound removal and private impl ... ok"
  done
done
