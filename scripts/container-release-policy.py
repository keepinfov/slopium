#!/usr/bin/env python3
"""Validate already-fetched release identity and source gates; never fetch data."""
import argparse
import json
import re
import sys

REQUIRED = {"version", "cargo", "projects", "verify", "commits", "slim", "full", "codecs"} | {
    f"codec-{target}-unknown-linux-gnu-{profile}"
    for target in ("x86_64", "aarch64") for profile in ("dev", "release")
}


def validate(data, sha, tag):
    if not re.fullmatch(r"[0-9a-f]{40}", sha) or not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag):
        raise ValueError("full source revision and stable release tag are required")
    ref, annotation, release = data["ref"], data["annotation"], data["release"]
    if ref["ref"] != "refs/tags/" + tag or ref["object"]["type"] != "tag":
        raise ValueError("an annotated release tag is required")
    if annotation["sha"] != ref["object"]["sha"] or annotation["tag"] != tag:
        raise ValueError("release annotation differs")
    if annotation["object"]["type"] != "commit" or annotation["object"]["sha"] != sha:
        raise ValueError("release tag does not name the checked source commit")
    if release["tag_name"] != tag or release["draft"] is not True or release["prerelease"] is not False:
        raise ValueError("the verified stable draft release must exist")
    checks = [c for c in data["checks"]["check_runs"] if c["name"] in REQUIRED]
    if len(checks) != len(REQUIRED) or {c["name"] for c in checks} != REQUIRED:
        raise ValueError("source checks are missing or ambiguous")
    if any(c["head_sha"] != sha or c["app"]["slug"] != "github-actions" or
           c["status"] != "completed" or c["conclusion"] != "success" for c in checks):
        raise ValueError("every exact-source gate must succeed")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--sha", required=True)
    p.add_argument("--tag", required=True)
    p.add_argument("directory")
    args = p.parse_args()
    from pathlib import Path
    data = {n: json.loads((Path(args.directory) / (n + ".json")).read_text())
            for n in ("ref", "annotation", "release", "checks")}
    validate(data, args.sha, args.tag)


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, TypeError, OSError) as error:
        sys.exit("container-release: " + str(error))
