#!/usr/bin/env python3
"""Check real pinned codec sources without networking in the ordinary test gate."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parent.parent
FIXTURE = ROOT / "tests/codecs"
CONSUMER_TESTS = 19
TARGETS = {"x86_64-unknown-linux-gnu": 62, "aarch64-unknown-linux-gnu": 183}


def validate_lock(manifest, pins, lock):
    packages = lock["package"]
    names = [p["name"] for p in packages]
    if len(names) != len(set(names)) or set(names) != {
        "core", "std", "codec-consumer", "jsonlop", "httplop"
    }:
        raise ValueError("unexpected or duplicate package in codec graph")
    by_name = {p["name"]: p for p in packages}
    if set(pins) != {"jsonlop", "httplop"}:
        raise ValueError("expected exactly two codec source pins")
    for name, pin in pins.items():
        dep = manifest["dependencies"][name]
        expected = f"git+{dep['git']}?rev={dep['rev']}#{dep['rev']}"
        if len(dep["rev"]) != 40 or any(c not in "0123456789abcdef" for c in dep["rev"]):
            raise ValueError("codec revisions must be full commit IDs")
        if pin["source"] != expected or by_name[name]["source"] != expected:
            raise ValueError(f"{name}: source does not match the manifest pin")
        if len(pin["checksum"]) != 64 or any(c not in "0123456789abcdef" for c in pin["checksum"]):
            raise ValueError(f"{name}: invalid archive digest")
        if by_name[name].get("checksum") != pin["checksum"]:
            raise ValueError(f"{name}: archive digest differs from reviewed source")
        if not isinstance(pin["tests"], int) or pin["tests"] <= 0:
            raise ValueError(f"{name}: expected test count must be positive")
    if any(by_name[name]["source"] != "toolchain" for name in ("core", "std")):
        raise ValueError("standard libraries must come from the tested toolchain")


def copy_test_package(source, destination):
    shutil.copytree(source, destination)
    # Store files stay immutable; the test graph must follow the tested toolchain.
    for path in (destination, *destination.rglob("*")):
        path.chmod(path.stat().st_mode | 0o200)


def check_elf(path, target):
    with path.open("rb") as stream:
        header = stream.read(20)
    if len(header) != 20 or header[:6] != b"\x7fELF\x02\x01":
        raise ValueError("test output is not a little-endian ELF64 executable")
    if struct.unpack_from("<H", header, 18)[0] != TARGETS[target]:
        raise ValueError("test executable has the wrong target architecture")


def count_tests(output, expected):
    passed = sum(line.startswith("test ") and line.endswith(" ... ok") for line in output.splitlines())
    if passed != expected:
        raise ValueError(f"expected {expected} passing tests, observed {passed}")


def summary(pins):
    return (f"{pins['jsonlop']['tests']} JSON + {pins['httplop']['tests']} HTTP "
            f"+ {CONSUMER_TESTS} consumer tests passed")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", choices=TARGETS, required=True)
    parser.add_argument("--profile", choices=("dev", "release"), required=True)
    args = parser.parse_args()
    manager = Path(os.environ.get("SLOPIUM", ROOT / "target/debug/slopium")).resolve()
    compiler = Path(os.environ.get("SLOPIC", ROOT / "target/debug/slopic")).resolve()
    if not manager.is_file() or not compiler.is_file():
        raise ValueError("build the checked-out slopium/slopic binaries first")
    cross = args.target == "aarch64-unknown-linux-gnu"
    qemu = shutil.which("qemu-aarch64") if cross else None
    cc = shutil.which("aarch64-unknown-linux-gnu-cc") if cross else None
    if cross and (not qemu or not cc):
        raise ValueError("AArch64 requires QEMU and the GNU cross C driver; no successful skip")
    pins = json.loads((FIXTURE / "sources.json").read_text())
    manifest = tomllib.loads((FIXTURE / "Slopium.toml").read_text())
    with tempfile.TemporaryDirectory(prefix="slopium-codecs-") as temporary:
        scratch = Path(temporary)
        home = scratch / "home"
        consumer = scratch / "consumer"
        shutil.copytree(FIXTURE, consumer, ignore=shutil.ignore_patterns("target", "Slopium.lock"))
        env = dict(os.environ, SLOPIUM_HOME=str(home), SLOPIC=str(compiler),
                   SLOPIUM_VERIFY_MIR="1", GIT_TERMINAL_PROMPT="0")

        def run(command, cwd=consumer, allow_cross_exec_error=False):
            result = subprocess.run(command, cwd=cwd, env=env, text=True,
                                    capture_output=True, timeout=180)
            print(result.stdout, end="", flush=True)
            print(result.stderr, end="", flush=True)
            if result.returncode:
                expected = "slopium: cannot execute tests: Exec format error (os error 8)"
                if not (allow_cross_exec_error and result.returncode == 1
                        and result.stderr.strip() == expected):
                    raise ValueError(f"command failed with exit {result.returncode}: {command[0]}")
            return result.stdout

        run([str(manager), "check"])
        lock = consumer / "Slopium.lock"
        validate_lock(manifest, pins, tomllib.loads(lock.read_text()))
        for name, pin in pins.items():
            archive = home / "archives" / (pin["checksum"] + ".sl.tar")
            if hashlib.sha256(archive.read_bytes()).hexdigest() != pin["checksum"]:
                raise ValueError(f"{name}: stored archive does not match its pin")
        run([str(manager), "verify"])
        packages = []
        for name, pin in pins.items():
            destination = scratch / name
            copy_test_package(home / "store" / pin["checksum"], destination)
            packages.append((destination, name, pin["tests"]))
        packages.append((consumer, "codec-consumer", CONSUMER_TESTS))
        for directory, name, expected_tests in packages:
            # Library locks belong to their own graphs; resolve only in a copy.
            run([str(manager), "check", "--offline"], directory)
            package_lock = directory / "Slopium.lock"
            before = package_lock.read_bytes()
            run([str(manager), "fmt", "--check"], directory)
            command = [str(manager), "test", "--frozen", "--target", args.target]
            if args.profile == "release":
                command.append("--release")
            if cc:
                command.extend(("--cc", cc))
            output = run(command, directory, allow_cross_exec_error=cross)
            executable = directory / "target" / args.target / args.profile / (name + "-tests")
            check_elf(executable, args.target)
            if cross:
                sysroot = subprocess.check_output([cc, "-print-sysroot"], env=env, text=True).strip()
                invocation = [qemu] + (["-L", sysroot] if sysroot else []) + [str(executable)]
                output = run(invocation, directory)
            count_tests(output, expected_tests)
            if package_lock.read_bytes() != before:
                raise ValueError(f"{name}: frozen test changed the lock")
        validate_lock(manifest, pins, tomllib.loads(lock.read_text()))
        print(f"codec-check: {args.target}/{args.profile}: {summary(pins)}")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, subprocess.SubprocessError) as error:
        raise SystemExit(f"codec-check: {error}") from error
