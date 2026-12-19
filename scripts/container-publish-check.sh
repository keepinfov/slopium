#!/usr/bin/env bash
# Rejected contexts must not reach network or registry commands.
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
scratch="$(mktemp -d)"
trap 'rm -rf -- "$scratch"' EXIT
mkdir "$scratch/bin"
cat > "$scratch/bin/docker" <<'MOCK'
#!/bin/sh
echo called > "$NETWORK_EVIDENCE"
exit 99
MOCK
cp "$scratch/bin/docker" "$scratch/bin/gh"
chmod +x "$scratch/bin/docker" "$scratch/bin/gh"
for scenario in outside-actions pull-request non-main foreign-repo no-token bad-variant; do
  actions=true; event=workflow_dispatch; ref=refs/heads/main; repo=keepinfov/slopium; token=not-a-real-token; variant=slim
  case "$scenario" in
    outside-actions) actions=false; reason='GitHub Actions is required' ;;
    pull-request) event=pull_request; reason='manual dispatch is required' ;;
    non-main) ref=refs/heads/topic; reason='only main may publish' ;;
    foreign-repo) repo=fixture/other; reason='unexpected repository' ;;
    no-token) token=''; reason='workflow registry token is missing' ;;
    bad-variant) variant=other; reason='unknown image variant' ;;
  esac
  if env -i PATH="$scratch/bin:$PATH" NETWORK_EVIDENCE="$scratch/network" \
    GITHUB_ACTIONS="$actions" GITHUB_EVENT_NAME="$event" GITHUB_REF="$ref" \
    GITHUB_REPOSITORY="$repo" GH_TOKEN="$token" CONTAINER_VARIANT="$variant" \
    bash "$root/scripts/container-publish.sh" > "$scratch/output" 2>&1; then
    echo "container-publish-check: accepted $scenario" >&2; exit 1
  fi
  grep -F "$reason" "$scratch/output" >/dev/null
  [[ ! -e "$scratch/network" ]]
  echo "container-publish-check: $scenario rejected without network ... ok"
done

python3 "$root/scripts/container-publish-check.py"
