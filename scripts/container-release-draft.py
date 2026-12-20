#!/usr/bin/env python3
"""Read an explicitly identified stable draft without a published-tag lookup."""
import argparse
import json
import re
import subprocess
import sys


def identity(release_id, tag):
    if not re.fullmatch(r"[1-9][0-9]{0,19}", release_id):
        raise ValueError("a positive numeric release ID is required")
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag):
        raise ValueError("a stable release tag is required")


def validate(release, release_id, tag):
    identity(release_id, tag)
    if type(release.get("id")) is not int or release["id"] != int(release_id):
        raise ValueError("release ID differs")
    if release.get("tag_name") != tag or release.get("draft") is not True or release.get("prerelease") is not False:
        raise ValueError("the exact stable draft release is required")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("release_id")
    parser.add_argument("tag")
    args = parser.parse_args()
    identity(args.release_id, args.tag)
    # The by-tag endpoint deliberately hides drafts, even from the owner.
    result = subprocess.run(["gh", "api", "--hostname", "github.com",
                             f"repos/keepinfov/slopium/releases/{args.release_id}"],
                            text=True, capture_output=True, timeout=60, check=True)
    release = json.loads(result.stdout)
    validate(release, args.release_id, args.tag)
    print(json.dumps(release))


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as error:
        status = re.search(r"HTTP [0-9]{3}", error.stderr or "")
        detail = " (" + status.group() + ")" if status else ""
        sys.exit("container-release-draft: GitHub lookup failed" + detail)
    except (ValueError, KeyError, TypeError, AttributeError, OSError, subprocess.SubprocessError) as error:
        sys.exit("container-release-draft: " + str(error))
