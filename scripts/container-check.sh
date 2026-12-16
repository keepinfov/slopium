#!/usr/bin/env bash
# This gate needs a local amd64 Docker daemon. It never silently skips and it
# never logs into a registry or pushes an image.
set -euo pipefail

usage() {
  echo "usage: scripts/container-check.sh [--image LOCAL_IMAGE]"
}

image="slopium:container-check-$$"
build=true
case "$#:$*" in
  0:) ;;
  1:--help) usage; exit 0 ;;
  *)
    if [[ "$#" != 2 || "$1" != --image || -z "$2" || "$2" == -* ]]; then
      usage >&2
      exit 2
    fi
    image="$2"
    build=false
    ;;
esac

fail() {
  echo "container-check: $*" >&2
  exit 1
}

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
command -v docker >/dev/null || fail "Docker is required; this gate cannot skip"
case "$(docker info --format '{{.Architecture}}')" in
  amd64|x86_64) ;;
  *) fail "a native amd64 Docker daemon is required; ARM64 promotion is separate" ;;
esac

if "$build"; then
  docker buildx build --load --platform linux/amd64 \
    --file "$root/containers/Dockerfile.slim" --tag "$image" "$root"
fi
[[ "$(docker image inspect "$image" --format '{{.Os}}/{{.Architecture}}')" == linux/amd64 ]] ||
  fail "the local image must be linux/amd64"
version="$("$root/scripts/release-check.sh")"

scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
mkdir -p "$scratch/fixtures"
# Copy only tracked public fixture files, not a developer's ignored package
# store, build output or private registry configuration. The committed trust
# config is intentional; the broad Docker context excludes ordinary .slopium.
(cd "$root" && git ls-files -z -- tests/consumer tests/registry) > "$scratch/files"
(cd "$root" && tar --null -T "$scratch/files" -cf "$scratch/fixtures.tar")
tar -xf "$scratch/fixtures.tar" -C "$scratch/fixtures"
[[ -f "$scratch/fixtures/tests/consumer/.slopium/config.toml" ]] ||
  fail "the committed consumer trust configuration is missing"

docker run --rm --network none --read-only --cap-drop ALL \
  --security-opt no-new-privileges "$image" > "$scratch/help"
grep -F 'Usage: slopium' "$scratch/help" >/dev/null || fail "default command is not manager help"

docker run --rm --network none --read-only --cap-drop ALL \
  --security-opt no-new-privileges --user 10001:10001 --pids-limit 128 \
  --memory 1g --tmpfs /tmp:rw,exec,nosuid,size=512m --workdir /tmp \
  --env HOME=/tmp/home --env SLOPIUM_HOME=/tmp/store \
  --env "EXPECTED_VERSION=$version" \
  --mount "type=bind,src=$root/containers/smoke.sh,dst=/checks/smoke.sh,readonly" \
  --mount "type=bind,src=$scratch/fixtures,dst=/fixtures,readonly" \
  "$image" sh /checks/smoke.sh

docker image inspect "$image" --format 'container-check: {{.Id}} {{.Os}}/{{.Architecture}} Size={{.Size}} bytes'
echo "container-check: all checks passed ($image); nothing published"
