#!/usr/bin/env bash
# Real module-linked formatting, cache invalidation and float isolation.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
manager="${SLOPIUM:-$root/target/debug/slopium}"
export SLOPIC="${SLOPIC:-$root/target/debug/slopic}"
work="$(mktemp -d)"
cleanup() {
  status=$?
  if [[ "$status" == 0 ]]; then rm -rf "$work"; else
    echo "literal-format-check: retained evidence at $work" >&2
  fi
}
trap cleanup EXIT
fail() { echo "literal-format-check: $*" >&2; exit 1; }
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
    flags=(--target "$target" --cc "$cc")
    [[ "$profile" != release ]] || flags+=(--release)
    for kind in integer float cache; do
      project="$work/$target-$profile-$kind"
      mkdir -p "$project/src"
      cat >"$project/Slopium.toml" <<'TOML'
[package]
name = "literal-format-check"
version = "0.1.0"
source = "src"
entry = "src/main.slp"

[dependencies]
std = { toolchain = true }

[profile.dev]
strip = false

[profile.release]
strip = false
TOML
      if [[ "$kind" == cache ]]; then
        cat >"$project/src/model.slp" <<'SLP'
(export Label new)
(struct Label ((value i64)))
(fn new () -> Label (Label :value 42))
SLP
        implementation='(take std:fmt Display write) (take std:builder Builder) (take model Label) (impl Display Label (fn fmt ((value &Self) (out &mut Builder)) -> unit (write out &"A")))'
        printf '%s\n' "$implementation" >"$project/src/implementation.slp"
        printf '(take model new)\n(take std:io println)\n(fn main () -> i32 (let value (new)) (println &(format "({})" value)) 0)\n' >"$project/src/main.slp"
        expected='(A)'
      else
        value=42; expected=42
        if [[ "$kind" == float ]]; then value=0.1; expected=0.10000000000000001; fi
        printf '(take std:io println)\n(fn main () -> i32 (println &(format "{}" %s)) 0)\n' "$value" >"$project/src/main.slp"
      fi
      build() { "$manager" --manifest-path "$project/Slopium.toml" build "${flags[@]}"; }
      program="$project/target/$target/$profile/literal-format-check"
      check_answer() {
        [[ "$(timeout 30 "${runner[@]}" "$program")" == "$1" ]] || fail "$target/$profile/$kind: wrong output"
      }
      build >"$project/build.log" 2>&1 || fail "$target/$profile/$kind: build failed; $project/build.log"
      check_answer "$expected"
      nm "$program" >"$project/symbols"
      if grep -Eq 'sl_fn_(636f72653a666c6f61743a|7374643a666c6f61743a)' "$project/symbols"; then has_float=yes; else has_float=no; fi
      if [[ "$kind" == float ]]; then
        [[ "$has_float" == yes ]] || fail "positive float control has no formatter symbols"
      else
        [[ "$has_float" == no ]] || fail "$kind formatting linked float code"
      fi
      count="$(find "$project/target/$target/$profile/objects" -name '*.o' | wc -l)"
      (( count > 1 )) || fail "expected separate module objects"
      echo "literal-format-check: $target/$profile/$kind ($count objects):"
      size "$program"
      if [[ "$kind" == cache ]]; then
        stamp="$project/target/$target/$profile/objects/literal-format-check/6d61696e.slop-cache"
        before="$(cat "$stamp")"
        build >/dev/null
        [[ "$(cat "$stamp")" == "$before" ]] || fail "unchanged format graph changed the object key"
        printf '%s\n' "${implementation/\"A\"/\"B\"}" >"$project/src/implementation.slp"
        build >/dev/null
        check_answer '(B)'
        [[ "$(cat "$stamp")" != "$before" ]] || fail "format helper reused an old implementation body"
        printf '\n' >"$project/src/implementation.slp"
        if build >"$project/missing.log" 2>&1; then fail "cached format accepted removed Display"; fi
        grep -Fq 'SL0452' "$project/missing.log" || fail "removed Display lost its code"
        printf '%s\n' "$implementation" >"$project/src/implementation.slp"
        printf '%s\n' "$implementation" >"$project/src/private.slp"
        if build >"$project/duplicate.log" 2>&1; then fail "cached format ignored a private duplicate"; fi
        grep -Fq 'SL0452' "$project/duplicate.log" || fail "duplicate Display lost its code"
        echo "literal-format-check: $target/$profile cache body/removal/private-duplicate ... ok"
      fi
    done
    source="$root/tests/projects/pass/literal-format/src/main.slp"
    harness="$work/$target-$profile-harness"
    opts=(--source-root "$(dirname "$source")" --toolchain-dependency std --test --target "$target" --cc "$cc" --emit exe --output "$harness")
    [[ "$profile" != release ]] || opts+=(--optimize)
    "$SLOPIC" "$source" "${opts[@]}"
    timeout 60 "${runner[@]}" "$harness" >"$harness.stdout" 2>"$harness.stderr" || fail "language harness failed; $harness.stderr"
    expected_tests="$(grep -c '^[(]test ' "$source")"
    (( expected_tests > 0 )) || fail "no declared language tests"
    actual_tests="$(grep -c '^test main:.* \.\.\. ok$' "$harness.stdout" || true)"
    [[ "$actual_tests" == "$expected_tests" ]] || fail "incomplete language harness; $harness.stdout"
    echo "literal-format-check: $target/$profile language harness ($expected_tests tests) ... ok"
  done
done
