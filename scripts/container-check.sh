#!/usr/bin/env bash
# This gate needs a local amd64 Docker daemon. It never silently skips and it
# never logs into a registry or pushes an image.
set -euo pipefail

usage() {
  echo "usage: scripts/container-check.sh [--variant slim|full] [--image LOCAL_IMAGE]"
}

variant=slim
image=""
seen_variant=false
while [[ "$#" -gt 0 ]]; do
  case "$1" in
    --help) usage; exit 0 ;;
    --variant)
      [[ "$#" -ge 2 && "$seen_variant" == false ]] || { usage >&2; exit 2; }
      variant="$2"; seen_variant=true; shift 2 ;;
    --image)
      [[ "$#" -ge 2 && -z "$image" && -n "$2" && "$2" != -* ]] || { usage >&2; exit 2; }
      image="$2"; shift 2 ;;
    *) usage >&2; exit 2 ;;
  esac
done
[[ "$variant" == slim || "$variant" == full ]] || { usage >&2; exit 2; }
build=false
if [[ -z "$image" ]]; then image="slopium:container-check-$variant-$$"; build=true; fi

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
    --target "$variant" --file "$root/containers/Dockerfile.slim" --tag "$image" "$root"
fi
[[ "$(docker image inspect "$image" --format '{{.Os}}/{{.Architecture}}')" == linux/amd64 ]] ||
  fail "the local image must be linux/amd64"
version="$("$root/scripts/release-check.sh")"

scratch="$(mktemp -d)"
lsp_container=""
cleanup() {
  if [[ -n "$lsp_container" ]]; then docker rm -f "$lsp_container" >/dev/null 2>&1 || true; fi
  rm -rf "$scratch"
}
trap cleanup EXIT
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
  --env "EXPECTED_VERSION=$version" --env "IMAGE_VARIANT=$variant" \
  --mount "type=bind,src=$root/containers/smoke.sh,dst=/checks/smoke.sh,readonly" \
  --mount "type=bind,src=$root/containers/full-smoke.sh,dst=/checks/full-smoke.sh,readonly" \
  --mount "type=bind,src=$scratch/fixtures,dst=/fixtures,readonly" \
  "$image" sh /checks/smoke.sh

if [[ "$variant" == full ]]; then
  command -v python3 >/dev/null || fail "Python 3 is required for the LSP protocol check"
  # Retain the exact created ID so failure cleanup cannot remove another container.
  lsp_container="$(docker create --network none --read-only --cap-drop ALL \
    --security-opt no-new-privileges --user 10001:10001 --pids-limit 64 \
    --memory 256m --tmpfs /tmp:rw,exec,nosuid,size=64m --workdir /tmp \
    --env HOME=/tmp/home --env SLOPIUM_HOME=/tmp/store --interactive \
    "$image" sh -eu -c 'mkdir -p "$HOME" "$SLOPIUM_HOME"; exec slopium-lsp')"
  python3 "$root/scripts/container-lsp-check.py" docker start --attach --interactive "$lsp_container"
  docker rm "$lsp_container" >/dev/null
  lsp_container=""
fi

docker image inspect "$image" --format 'container-check: {{.Id}} {{.Os}}/{{.Architecture}} Size={{.Size}} bytes'
echo "container-check: all checks passed ($image); nothing published"
