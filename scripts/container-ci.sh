#!/usr/bin/env bash
# CI pulls public bases anonymously; never inherit a runner's registry login.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
config="$(mktemp -d)"
trap 'rm -rf -- "$config"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
export DOCKER_CONFIG="$config"
if [[ "$#" == 0 ]]; then
  set -- "$root/scripts/container-check.sh"
fi
"$@"
