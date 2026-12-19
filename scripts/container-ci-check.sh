#!/usr/bin/env bash
# Test config isolation and cleanup without Docker, registry access or secrets.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
scratch="$(mktemp -d)"
trap 'rm -rf -- "$scratch"' EXIT
mkdir "$scratch/original"
printf '{"fixture":"must remain unchanged"}\n' > "$scratch/original/config.json"
cp "$scratch/original/config.json" "$scratch/expected"
export DOCKER_CONFIG="$scratch/original"
export ORIGINAL_CONFIG="$DOCKER_CONFIG"
export CONFIG_EVIDENCE="$scratch/evidence"
for expected in 0 23; do
  export EXPECTED_EXIT="$expected"
  actual=0
  # The child expands its isolated environment, not this parent shell.
  # shellcheck disable=SC2016
  "$root/scripts/container-ci.sh" bash -eu -c '
    [[ "$DOCKER_CONFIG" != "$ORIGINAL_CONFIG" ]]
    [[ -d "$DOCKER_CONFIG" && ! -e "$DOCKER_CONFIG/config.json" ]]
    [[ "$(stat -c %a "$DOCKER_CONFIG")" == 700 ]]
    printf "%s\n" "$DOCKER_CONFIG" > "$CONFIG_EVIDENCE"
    printf "temporary fixture\n" > "$DOCKER_CONFIG/config.json"
    exit "$EXPECTED_EXIT"
  ' || actual=$?
  [[ "$actual" == "$expected" ]]
  [[ ! -e "$(cat "$CONFIG_EVIDENCE")" ]]
  [[ "$DOCKER_CONFIG" == "$ORIGINAL_CONFIG" ]]
  cmp "$DOCKER_CONFIG/config.json" "$scratch/expected"
  echo "container-ci-check: isolated config, cleanup and exit $expected ... ok"
done
