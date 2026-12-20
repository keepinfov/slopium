#!/usr/bin/env bash
# Some attestation clients read HOME/.docker rather than DOCKER_CONFIG.
set -euo pipefail
fail() { echo "container-release-auth: $*" >&2; exit 1; }
[[ "${GITHUB_ACTIONS:-}" == true ]] || fail 'a GitHub Actions job is required'
[[ -n "${RUNNER_TEMP:-}" && -d "$RUNNER_TEMP" && ! -L "$RUNNER_TEMP" && "$RUNNER_TEMP" != *$'\n'* ]] ||
  fail 'a runner temporary directory is required'
case "${1:-}" in
  setup)
    [[ -n "${GITHUB_ENV:-}" && -f "$GITHUB_ENV" && ! -L "$GITHUB_ENV" ]] || fail 'the job environment file is required'
    home="$(mktemp -d "$RUNNER_TEMP/slopium-release-home.XXXXXX")"
    chmod 700 "$home"
    mkdir -m 700 "$home/.docker"
    printf 'slopium-registry-home\n' > "$home/.slopium-release-auth"
    chmod 600 "$home/.slopium-release-auth"
    printf '%s\n' "HOME=$home" "DOCKER_CONFIG=$home/.docker" "SLOPIUM_RELEASE_AUTH_HOME=$home" >> "$GITHUB_ENV"
    ;;
  check)
    python3 - <<'PY'
import json
import os
import stat
from pathlib import Path

def fail(message):
    raise SystemExit("container-release-auth: " + message)

home = Path(os.environ.get("SLOPIUM_RELEASE_AUTH_HOME", ""))
runner = Path(os.environ["RUNNER_TEMP"])
if home.parent != runner or not home.name.startswith("slopium-release-home."):
    fail("unexpected private home")
if home.is_symlink() or not home.is_dir() or stat.S_IMODE(home.stat().st_mode) != 0o700:
    fail("private home permissions differ")
if os.environ.get("HOME") != str(home) or os.environ.get("DOCKER_CONFIG") != str(home / ".docker"):
    fail("Docker and attestation credential paths differ")
config = home / ".docker"
if config.is_symlink() or not config.is_dir() or stat.S_IMODE(config.stat().st_mode) != 0o700:
    fail("private Docker directory permissions differ")
file = config / "config.json"
if file.is_symlink() or not file.is_file() or stat.S_IMODE(file.stat().st_mode) != 0o600:
    fail("private credential file permissions differ")
try:
    credentials = json.loads(file.read_text())["auths"]["ghcr.io"]["auth"]
except (OSError, ValueError, KeyError, TypeError):
    fail("GHCR credentials are missing or malformed")
if not isinstance(credentials, str) or not credentials:
    fail("GHCR credentials are missing or malformed")
print("container-release-auth: private HOME and Docker credential paths agree")
PY
    ;;
  cleanup)
    home="${SLOPIUM_RELEASE_AUTH_HOME:-}"
    [[ -n "$home" ]] || exit 0
    [[ "$home" == "$RUNNER_TEMP"/slopium-release-home.* && "${home%/*}" == "$RUNNER_TEMP" && ! -L "$home" ]] ||
      fail 'refusing to clean an unexpected home'
    [[ -d "$home" && -f "$home/.slopium-release-auth" && ! -L "$home/.slopium-release-auth" ]] ||
      fail 'refusing to clean an unmarked home'
    rm -rf -- "$home"
    ;;
  *) fail 'use setup, check or cleanup' ;;
esac
