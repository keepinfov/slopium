#!/usr/bin/env bash
# Only a trusted manual workflow may publish an image already checked locally.
set -euo pipefail
fail() { echo "container-publish: $*" >&2; exit 1; }
[[ "${GITHUB_ACTIONS:-}" == true ]] || fail 'GitHub Actions is required'
[[ "${GITHUB_EVENT_NAME:-}" == workflow_dispatch ]] || fail 'manual dispatch is required'
[[ "${GITHUB_REF:-}" == refs/heads/main ]] || fail 'only main may publish'
[[ "${GITHUB_REPOSITORY:-}" == keepinfov/slopium ]] || fail 'unexpected repository'
[[ -n "${GH_TOKEN:-}" ]] || fail 'workflow registry token is missing'
variant="${CONTAINER_VARIANT:-slim}"
case "$variant" in slim|full) ;; *) fail 'unknown image variant' ;; esac
[[ "${GITHUB_SHA:-}" =~ ^[0-9a-f]{40}$ ]] || fail 'a full source revision is required'
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
[[ "$(git rev-parse HEAD)" == "$GITHUB_SHA" ]] || fail 'checkout revision differs'
[[ -z "$(git status --porcelain)" ]] || fail 'checkout must be clean'
[[ -n "${DOCKER_CONFIG:-}" && -d "$DOCKER_CONFIG" && ! -e "$DOCKER_CONFIG/config.json" ]] ||
  fail 'a fresh isolated Docker config is required'
[[ "$(stat -c %a "$DOCKER_CONFIG")" == 700 ]] || fail 'Docker config must be private'
[[ -n "${GITHUB_STEP_SUMMARY:-}" ]] || fail 'workflow summary is missing'

require_green_main() {
  [[ "$(gh api "repos/$GITHUB_REPOSITORY/git/ref/heads/main" --jq .object.sha)" == "$GITHUB_SHA" ]] ||
    fail 'main moved; dispatch again after its CI completes'
  gh api "repos/$GITHUB_REPOSITORY/commits/$GITHUB_SHA/check-runs?per_page=100&filter=latest" |
    python3 -c '
import json,sys
required={"version","cargo","projects","verify","commits","slim","codecs"}
if sys.argv[1]=="full":required.add("full")
checks=[x for x in json.load(sys.stdin)["check_runs"] if x["name"] in required]
if len(checks)!=len(required) or {x["name"] for x in checks}!=required or any(x["status"]!="completed" or x["conclusion"]!="success" for x in checks):
    sys.exit("container-publish: all required source CI checks must pass before publication")
' "$variant"
}
require_green_main
image="ghcr.io/$GITHUB_REPOSITORY"
revision="$image:sha-$GITHUB_SHA-$variant-trixie-amd64"
case "$variant" in
  slim) aliases=("$image:edge-slim-trixie" "$image:edge-slim" "$image:main-slim") ;;
  full) aliases=("$image:edge-trixie" "$image:edge") ;;
esac
local_image="slopium:publish-$GITHUB_SHA-$variant"
docker buildx build --load --provenance=false --platform linux/amd64 \
  --target "$variant" --file containers/Dockerfile.slim --tag "$local_image" \
  --label "org.opencontainers.image.revision=$GITHUB_SHA" .
scripts/container-check.sh --variant "$variant" --image "$local_image"
local_id="$(docker image inspect "$local_image" --format '{{.Id}}')"
[[ "$(docker image inspect "$local_image" --format '{{.Os}}/{{.Architecture}}')" == linux/amd64 ]] ||
  fail 'only linux/amd64 is validated'
require_green_main
# The token only reaches a private client config after the smoke gate succeeds.
printf '%s' "$GH_TOKEN" | docker login ghcr.io --username "$GITHUB_ACTOR" --password-stdin
manifest_error="$DOCKER_CONFIG/manifest-error"
if docker buildx imagetools inspect "$revision" > /dev/null 2> "$manifest_error"; then
  docker pull --platform linux/amd64 "$revision"
  [[ "$(docker image inspect "$revision" --format '{{.Id}}')" == "$local_id" ]] ||
    fail 'the revision tag exists with different bytes; refusing to overwrite'
else
  grep -Eiq 'not found|manifest unknown' "$manifest_error" || { cat "$manifest_error" >&2; fail 'cannot check revision tag'; }
  docker tag "$local_image" "$revision"
  docker push "$revision"
fi
digest="$(docker buildx imagetools inspect "$revision" --format '{{.Manifest.Digest}}')"
[[ "$digest" =~ ^sha256:[0-9a-f]{64}$ ]] || fail 'registry digest is invalid'
# Pull by digest to verify the registry result, not just the local tag.
docker pull --platform linux/amd64 "$image@$digest"
[[ "$(docker image inspect "$image@$digest" --format '{{.Id}}')" == "$local_id" ]] ||
  fail 'remote image differs from the checked image'
[[ "$(docker image inspect "$image@$digest" --format '{{index .Config.Labels "org.opencontainers.image.revision"}}')" == "$GITHUB_SHA" ]] ||
  fail 'remote source revision differs'
docker run --rm --network none --read-only --cap-drop ALL \
  --security-opt no-new-privileges "$image@$digest" slopium --version
# Registry tags are promoted sequentially, not atomically. Stop before the next
# alias on a moved main or failed write/read; never report partial promotion as complete.
for alias in "${aliases[@]}"; do
  require_green_main
  docker buildx imagetools create --prefer-index=false --tag "$alias" "$image@$digest"
  [[ "$(docker buildx imagetools inspect "$alias" --format '{{.Manifest.Digest}}')" == "$digest" ]] ||
    fail "preview alias digest differs: $alias"
done
{
  printf '%s\n' "## Verified amd64 $variant preview" '' \
    "- Source: \`$GITHUB_SHA\`" "- Revision: \`$revision\`"
  for alias in "${aliases[@]}"; do printf '%s\n' "- Alias: \`$alias\`"; done
  printf '%s\n' "- Digest: \`$image@$digest\`" ''
  if [[ "$variant" == slim ]]; then
    printf '%s\n' 'The main-slim alias is deprecated; use edge-slim-trixie or edge-slim.'
  fi
  printf '%s\n' 'No release, ARM64, signature or anonymous-access claim. Package visibility is unchanged.'
} >> "$GITHUB_STEP_SUMMARY"
echo "container-publish: $image@$digest ($revision)"
