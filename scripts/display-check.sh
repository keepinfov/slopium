#!/usr/bin/env bash
# Inspect real module-linked binaries; header discovery must not pull float code
# into integer-only printing. A float program is the positive symbol control.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
manager="${SLOPIUM:-$root/target/debug/slopium}"
export SLOPIC="${SLOPIC:-$root/target/debug/slopic}"
work="$(mktemp -d)"
cleanup() {
  status=$?
  if [[ "$status" == 0 ]]; then rm -rf "$work"; else
    echo "display-check: retained diagnostics at $work" >&2
  fi
}
trap cleanup EXIT
fail() { echo "display-check: $*" >&2; exit 1; }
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
    for kind in integer float; do
      project="$work/$target-$profile-$kind"
      mkdir -p "$project/src"
      cat >"$project/Slopium.toml" <<'TOML'
[package]
name = "display-link"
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
      value=42; expected=42
      if [[ "$kind" == float ]]; then value=0.1; expected=0.10000000000000001; fi
      printf '(take std:io println)\n(fn main () -> i32 (println &%s) 0)\n' "$value" >"$project/src/main.slp"
      "$manager" --manifest-path "$project/Slopium.toml" build "${flags[@]}" >/dev/null
      program="$project/target/$target/$profile/display-link"
      actual="$(timeout 30 "${runner[@]}" "$program")"
      [[ "$actual" == "$expected" ]] || fail "$target/$profile/$kind: wrong output $actual"
      nm "$program" >"$project/symbols"
      # Slopium symbol names encode canonical owner paths in hexadecimal.
      # Runtime f64 bit primitives alone are not evidence of a float formatter.
      if grep -Eq 'sl_fn_(636f72653a666c6f61743a|7374643a666c6f61743a)' "$project/symbols"; then has_float=yes; else has_float=no; fi
      if [[ "$kind" == integer ]]; then
        [[ "$has_float" == no ]] || fail "$target/$profile: integer printing linked float code"
      else
        [[ "$has_float" == yes ]] || fail "$target/$profile: positive float control has no formatter symbols"
      fi
      objects="$project/target/$target/$profile/objects"
      [[ -d "$objects" ]] || fail "module objects were not produced"
      count="$(find "$objects" -name '*.o' | wc -l)"
      (( count > 1 )) || fail "expected separate module objects"
      echo "display-check: $target/$profile/$kind ($count objects):"
      size "$program"
    done
    # Object generation alone does not execute the primitive boundary cases.
    # Run the same language harness on each target/profile, including QEMU.
    fixture="$root/tests/projects/pass/display/src/main.slp"
    harness="$work/$target-$profile-harness"
    harness_flags=(--source-root "$(dirname "$fixture")" --toolchain-dependency std
      --test --target "$target" --cc "$cc" --emit exe --output "$harness")
    [[ "$profile" != release ]] || harness_flags+=(--optimize)
    "$SLOPIC" "$fixture" "${harness_flags[@]}"
    if ! timeout 60 "${runner[@]}" "$harness" >"$harness.stdout" 2>"$harness.stderr"; then
      fail "$target/$profile: Display harness failed; diagnostics: $harness.stderr"
    fi
    expected_tests="$(grep -c '^[(]test ' "$fixture")"
    (( expected_tests > 0 )) || fail "Display harness has no declared tests"
    actual_tests="$(grep -c '^test main:.* \.\.\. ok$' "$harness.stdout" || true)"
    [[ "$actual_tests" == "$expected_tests" ]] ||
      fail "$target/$profile: incomplete Display harness; output: $harness.stdout"
    echo "display-check: $target/$profile language harness ($expected_tests tests) ... ok"
  done
done
