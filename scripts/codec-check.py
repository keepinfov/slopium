#!/usr/bin/env python3
"""Check real pinned codec sources without networking in the ordinary test gate."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import socket
import threading
import time
import struct
import subprocess
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parent.parent
FIXTURE = ROOT / "tests/codecs"
CONSUMER_TESTS = 19
CLIENT_TESTS = 6
CLIENT_CASES = ("json", "binary", "chunked", "timeout", "cancel")
TARGETS = {"x86_64-unknown-linux-gnu": 62, "aarch64-unknown-linux-gnu": 183}


def validate_lock(manifest, pins, lock, *, client=False):
    root = "codec-client-consumer" if client else "codec-consumer"
    if manifest["package"]["name"] != root:
        raise ValueError("unexpected codec consumer name")
    if lock.get("version") != 3 or lock.get("root-features"):
        raise ValueError("codec graphs require format 3 without root feature intent")
    packages = lock["package"]
    names = [p["name"] for p in packages]
    if len(names) != len(set(names)) or set(names) != {
        "core", "std", root, "jsonlop", "httplop"
    }:
        raise ValueError("unexpected or duplicate package in codec graph")
    by_name = {p["name"]: p for p in packages}
    for name, package in by_name.items():
        expected = ["client"] if client and name == "httplop" else []
        if package.get("features") != expected:
            raise ValueError(f"{name}: unexpected effective features")
    if manifest["dependencies"]["httplop"].get("features", []) != (["client"] if client else []):
        raise ValueError("HTTP client must be an explicit, separate dependency request")
    if set(pins) != {"jsonlop", "httplop"}:
        raise ValueError("expected exactly two codec source pins")
    if not isinstance(pins["httplop"].get("client-tests"), int) or pins["httplop"]["client-tests"] <= 0:
        raise ValueError("expected enabled HTTP test count must be positive")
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
    if passed != expected or any(line.startswith("test ") and not line.endswith(" ... ok")
                                 for line in output.splitlines()):
        raise ValueError(f"expected {expected} passing tests, observed {passed}")


def summary(pins):
    return (f"{pins['jsonlop']['tests']} JSON + {pins['httplop']['tests']} HTTP "
            f"+ {CONSUMER_TESTS} consumer tests passed")


def client_summary(pins):
    return (f"{pins['httplop']['client-tests']} enabled HTTP + {CLIENT_TESTS} client tests "
            f"+ {len(CLIENT_CASES)} public loopback cases passed")


def client_loopback(invocation, run, directory, scale):
    for case in CLIENT_CASES:
        stop = threading.Event()
        failures = []
        observations = []
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen(1)
            listener.settimeout(0.1)
            port = listener.getsockname()[1]
            body = b"a\0\xff" if case == "binary" else b""
            method = "POST" if body else "GET"
            expected = (f"{method} / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n"
                        "Connection: close\r\n").encode()
            expected += b"Content-Length: 3\r\n\r\n" + body if body else b"\r\n"

            def peer():
                try:
                    while not stop.is_set():
                        try:
                            connection, _ = listener.accept()
                            break
                        except socket.timeout:
                            continue
                    else:
                        return
                    with connection:
                        if case == "cancel":
                            raise ValueError("pre-cancelled send opened a connection")
                        connection.settimeout(8 * scale)
                        received = bytearray()
                        while len(received) < len(expected):
                            part = connection.recv(len(expected) - len(received))
                            if not part:
                                raise ValueError("request closed prematurely")
                            received.extend(part)
                        if received != expected:
                            raise ValueError("public request bytes differ")
                        observations.append("request")
                        if case == "chunked":
                            response = (b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n"
                                        b"1\r\na\r\n2\r\n\0\xff\r\n0\r\nX-End: yes\r\n\r\n")
                        else:
                            response_body = b'{"ok":"ready"}' if case == "json" else b"a\0\xff"
                            response = (f"HTTP/1.1 200 OK\r\nContent-Length: {len(response_body)}"
                                        "\r\n\r\n").encode() + response_body
                        try:
                            if case in ("chunked", "timeout"):
                                for byte in response:
                                    if stop.wait((0.1 if case == "timeout" else 0.001) * scale):
                                        break
                                    connection.sendall(bytes([byte]))
                            else:
                                connection.sendall(response)
                            if connection.recv(1) != b"":
                                raise ValueError("unexpected request suffix")
                        except (ConnectionResetError, BrokenPipeError):
                            pass
                        observations.append("closed")
                except BaseException as error:
                    failures.append(str(error))

            thread = threading.Thread(target=peer, daemon=True)
            thread.start()
            started = time.monotonic()
            budget = int((0.3 if case == "timeout" else 5) * scale * 1_000_000_000)
            try:
                output = run([*invocation, str(port), case, str(budget)], directory)
                if output:
                    raise ValueError(f"{case}: unexpected client output")
            finally:
                stop.set()
                thread.join(timeout=10 * scale)
            if thread.is_alive() or failures:
                raise ValueError(f"{case}: client peer failed: {failures}")
            if observations != ([] if case == "cancel" else ["request", "closed"]):
                raise ValueError(f"{case}: incomplete request/socket cleanup observation")
            if case == "timeout" and time.monotonic() - started > 3 * scale:
                raise ValueError("client deadline was restarted")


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
            print(f"codec-check: {Path(cwd).relative_to(scratch)}: "
                  f"{Path(command[0]).name} {' '.join(map(str, command[1:]))}", flush=True)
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
        packages = [(directory, name, count, []) for directory, name, count in packages]
        client_consumer = consumer / "client"
        client_manifest = tomllib.loads((client_consumer / "Slopium.toml").read_text())
        # This is a separate graph: create its own manager-resolved lock first.
        run([str(manager), "check"], client_consumer)
        client_lock = client_consumer / "Slopium.lock"
        validate_lock(client_manifest, pins, tomllib.loads(client_lock.read_text()), client=True)
        packages += [(scratch / "httplop", "httplop", pins["httplop"]["client-tests"],
                      ["--features", "client"]),
                     (client_consumer, "codec-client-consumer", CLIENT_TESTS, [])]
        invocation = []
        if cross:
            sysroot = subprocess.check_output([cc, "-print-sysroot"], env=env, text=True).strip()
            invocation = [qemu] + (["-L", sysroot] if sysroot else [])
        for directory, name, expected_tests, features in packages:
            # Library locks belong to their own graphs; resolve only in a copy.
            run([str(manager), "check", "--offline", *features], directory)
            package_lock = directory / "Slopium.lock"
            before = package_lock.read_bytes()
            if name == "httplop":
                selected = next(p["features"] for p in tomllib.loads(before.decode())["package"]
                                if p["name"] == "httplop")
                if selected != (["client"] if features else []):
                    raise ValueError("upstream HTTP suite has the wrong effective selection")
            run([str(manager), "fmt", "--check"], directory)
            command = [str(manager), "test", "--frozen", "--target", args.target, *features]
            if args.profile == "release":
                command.append("--release")
            if cc:
                command.extend(("--cc", cc))
            output = run(command, directory, allow_cross_exec_error=cross)
            executable = directory / "target" / args.target / args.profile / (name + "-tests")
            check_elf(executable, args.target)
            if cross:
                output = run([*invocation, str(executable)], directory)
            count_tests(output, expected_tests)
            if package_lock.read_bytes() != before:
                raise ValueError(f"{name}: frozen test changed the lock")
        # Build the actual separate feature consumer, not a copied path dependency.
        frozen = client_lock.read_bytes()
        command = [str(manager), "build", "--frozen", "--target", args.target]
        if args.profile == "release":
            command.append("--release")
        if cc:
            command.extend(("--cc", cc))
        run(command, client_consumer)
        binary = client_consumer / "target" / args.target / args.profile / "codec-client-consumer"
        check_elf(binary, args.target)
        client_loopback([*invocation, str(binary)], run, client_consumer, 4 if cross else 1)
        if client_lock.read_bytes() != frozen:
            raise ValueError("client execution changed the frozen lock")
        validate_lock(client_manifest, pins, tomllib.loads(client_lock.read_text()), client=True)
        validate_lock(manifest, pins, tomllib.loads(lock.read_text()))
        print(f"codec-check: {args.target}/{args.profile}: {summary(pins)}; {client_summary(pins)}")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, subprocess.SubprocessError) as error:
        raise SystemExit(f"codec-check: {error}") from error
