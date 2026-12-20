#!/usr/bin/env bash
# Tag-context provenance must describe the checked release, not dispatch main.
set -euo pipefail
fail() { echo "container-release: $*" >&2; exit 1; }
[[ "${GITHUB_ACTIONS:-}" == true && "${GITHUB_EVENT_NAME:-}" == workflow_dispatch ]] ||
  fail 'a manual GitHub Actions release dispatch is required'
[[ "${GITHUB_REPOSITORY:-}" == keepinfov/slopium ]] || fail 'unexpected repository'
[[ "${GITHUB_REF:-}" =~ ^refs/tags/v[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail 'dispatch the stable release tag'
[[ "${GITHUB_SHA:-}" =~ ^[0-9a-f]{40}$ ]] || fail 'full source revision is required'
[[ -n "${GH_TOKEN:-}" && -n "${GITHUB_ACTOR:-}" ]] || fail 'workflow registry identity is missing'
variant="${CONTAINER_VARIANT:-slim}"
case "$variant" in slim|full) ;; *) fail 'unknown image variant' ;; esac
phase="${1:-}"
case "$phase" in prepare|promote) ;; *) fail 'use prepare or promote' ;; esac
[[ -n "${DOCKER_CONFIG:-}" && -d "$DOCKER_CONFIG" && ! -L "$DOCKER_CONFIG" && "$(stat -c %a "$DOCKER_CONFIG")" == 700 ]] ||
  fail 'a private isolated Docker config is required'
if [[ "$phase" == prepare ]]; then
  [[ ! -e "$DOCKER_CONFIG/config.json" ]] || fail 'prepare requires a fresh Docker config'
fi
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
[[ "$(git rev-parse HEAD)" == "$GITHUB_SHA" && -z "$(git status --porcelain)" ]] || fail 'checkout identity differs or is dirty'
tag="${GITHUB_REF#refs/tags/}"
version="${tag#v}"
scripts/release-check.sh --check-release "$tag"
[[ "$(scripts/release-check.sh)" == "$version" ]] || fail 'manifest version differs'
git merge-base --is-ancestor "$GITHUB_SHA" origin/main || fail 'release source is not integrated into main'
scratch="$(mktemp -d)"
trap 'rm -rf -- "$scratch"' EXIT
image="ghcr.io/$GITHUB_REPOSITORY"
revision="$image:sha-$GITHUB_SHA-release-$variant-trixie-amd64"
require_release() {
  gh api "repos/$GITHUB_REPOSITORY/git/ref/tags/$tag" > "$scratch/ref.json"
  local annotation
  annotation="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["object"]["sha"])' "$scratch/ref.json")"
  [[ "$annotation" =~ ^[0-9a-f]{40}$ ]] || fail 'invalid annotation identity'
  gh api "repos/$GITHUB_REPOSITORY/git/tags/$annotation" > "$scratch/annotation.json"
  python3 scripts/container-release-draft.py "${RELEASE_ID:-}" "$tag" > "$scratch/release.json"
  gh api "repos/$GITHUB_REPOSITORY/commits/$GITHUB_SHA/check-runs?per_page=100&filter=latest" > "$scratch/checks.json"
  python3 scripts/container-release-policy.py --sha "$GITHUB_SHA" --tag "$tag" "$scratch"
}
exists() {
  if docker buildx imagetools inspect "$1" > /dev/null 2> "$scratch/registry-error"; then return 0; fi
  grep -Eiq 'not found|manifest unknown' "$scratch/registry-error" || {
    cat "$scratch/registry-error" >&2; fail 'cannot inspect registry identity';
  }
  return 1
}
verify_image() {
  [[ "$(docker image inspect "$1" --format '{{.Os}}/{{.Architecture}}')" == linux/amd64 ]] || fail 'unexpected image platform'
  [[ "$(docker image inspect "$1" --format '{{index .Config.Labels "org.opencontainers.image.revision"}}')" == "$GITHUB_SHA" ]] || fail 'unexpected image source'
  [[ "$(docker image inspect "$1" --format '{{index .Config.Labels "org.opencontainers.image.version"}}')" == "$version" ]] || fail 'unexpected image version'
}
require_release
if [[ "$phase" == prepare ]]; then
  [[ -n "${GITHUB_OUTPUT:-}" ]] || fail 'workflow outputs are missing'
  local_image="slopium:release-$GITHUB_SHA-$variant"
  docker buildx build --load --provenance=false --platform linux/amd64 \
    --target "$variant" --file containers/Dockerfile.slim --tag "$local_image" \
    --label "org.opencontainers.image.revision=$GITHUB_SHA" \
    --label "org.opencontainers.image.version=$version" .
  scripts/container-check.sh --variant "$variant" --image "$local_image"
  verify_image "$local_image"
  local_id="$(docker image inspect "$local_image" --format '{{.Id}}')"
  require_release
  printf '%s' "$GH_TOKEN" | docker login ghcr.io --username "$GITHUB_ACTOR" --password-stdin
  if exists "$revision"; then
    docker pull --platform linux/amd64 "$revision"
    [[ "$(docker image inspect "$revision" --format '{{.Id}}')" == "$local_id" ]] || fail 'release revision already exists with different bytes'
  else
    docker tag "$local_image" "$revision"
    docker push "$revision"
  fi
  digest="$(docker buildx imagetools inspect "$revision" --format '{{.Manifest.Digest}}')"
  [[ "$digest" =~ ^sha256:[0-9a-f]{64}$ ]] || fail 'invalid registry digest'
  docker pull --platform linux/amd64 "$image@$digest"
  verify_image "$image@$digest"
  [[ "$(docker image inspect "$image@$digest" --format '{{.Id}}')" == "$local_id" ]] || fail 'remote image differs'
  [[ "$(docker run --rm --network none --read-only --cap-drop ALL --security-opt no-new-privileges "$image@$digest" slopium --version)" == "slopium $version" ]] || fail 'remote binary version differs'
  printf '%s\n' "image=$image" "digest=$digest" "revision=$revision" >> "$GITHUB_OUTPUT"
  exit 0
fi
[[ "${RELEASE_DIGEST:-}" =~ ^sha256:[0-9a-f]{64}$ && -n "${GITHUB_STEP_SUMMARY:-}" ]] || fail 'verified digest and summary are required'
digest="$RELEASE_DIGEST"
[[ "$(docker buildx imagetools inspect "$revision" --format '{{.Manifest.Digest}}')" == "$digest" ]] || fail 'prepared revision moved'
docker pull --platform linux/amd64 "$image@$digest"
verify_image "$image@$digest"
# Established verification binds the digest to this exact tag-context workflow.
gh attestation verify "oci://$image@$digest" --repo "$GITHUB_REPOSITORY" \
  --bundle-from-oci --signer-workflow "$GITHUB_REPOSITORY/.github/workflows/container-release.yml" \
  --signer-digest "$GITHUB_SHA" --source-digest "$GITHUB_SHA" \
  --source-ref "$GITHUB_REF" --deny-self-hosted-runners
case "$variant" in
  slim) exact=("$version-slim-trixie-amd64" "$version-slim-trixie" "$version-slim"); moving=(slim-trixie slim) ;;
  full) exact=("$version-trixie-amd64" "$version-trixie" "$version"); moving=(trixie latest) ;;
esac
for alias in "${exact[@]}" "${moving[@]}"; do
  require_release
  if exists "$image:$alias"; then
    old="$(docker buildx imagetools inspect "$image:$alias" --format '{{.Manifest.Digest}}')"
    if [[ " ${exact[*]} " == *" $alias "* ]]; then
      [[ "$old" == "$digest" ]] || fail "immutable version alias differs: $alias"
    else
      docker pull --platform linux/amd64 "$image:$alias"
      previous="$(docker image inspect "$image:$alias" --format '{{index .Config.Labels "org.opencontainers.image.version"}}')"
      python3 -c '
import re,sys
a,b=sys.argv[1:]
if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+",a):sys.exit(1)
if tuple(map(int,a.split(".")))>tuple(map(int,b.split("."))):sys.exit(1)
' "$previous" "$version" ||
        fail 'refusing to downgrade a stable alias'
    fi
  fi
  docker buildx imagetools create --prefer-index=false --tag "$image:$alias" "$image@$digest"
  [[ "$(docker buildx imagetools inspect "$image:$alias" --format '{{.Manifest.Digest}}')" == "$digest" ]] || fail "alias readback differs: $alias"
done
{
  printf '%s\n' "## Verified amd64 $variant release" '' "- Tag: $tag" "- Source: $GITHUB_SHA" "- Digest: $image@$digest"
  for alias in "${exact[@]}"; do printf '%s\n' "- Alias: $alias"; done
  for alias in "${moving[@]}"; do printf '%s\n' "- Moving alias: $alias"; done
  printf '%s\n' 'OCI provenance verified before promotion. No ARM64, musl, Alpine or byte-reproducibility claim.'
} >> "$GITHUB_STEP_SUMMARY"
