#!/usr/bin/env python3
"""Offline controls for the pinned-codec identity and execution checks."""
import copy
import importlib.util
import json
from pathlib import Path
import struct
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest

# Keep ordinary verification from creating source-tree bytecode artifacts.
sys.dont_write_bytecode = True

SPEC = importlib.util.spec_from_file_location("codec_check", Path(__file__).with_name("codec-check.py"))
CHECK = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(CHECK)


class CodecChecks(unittest.TestCase):
    def setUp(self):
        self.manifest = tomllib.loads((CHECK.FIXTURE / "Slopium.toml").read_text())
        self.pins = json.loads((CHECK.FIXTURE / "sources.json").read_text())
        self.lock = {"version": 3,
                     "package": [{"name": name, "source": "toolchain", "features": []}
                                 for name in ("core", "std")]
                     + [{"name": "codec-consumer", "source": "path+.", "features": []}]
                     + [dict(name=name, source=p["source"], checksum=p["checksum"], features=[])
                        for name, p in self.pins.items()]}

    def test_summary_uses_reviewed_test_counts(self):
        self.assertEqual(CHECK.summary(self.pins),
                         "88 JSON + 113 HTTP + 19 consumer tests passed")
        pins = copy.deepcopy(self.pins)
        pins["httplop"]["tests"] = 114
        self.assertEqual(CHECK.summary(pins), "88 JSON + 114 HTTP + 19 consumer tests passed")

    def test_exact_pins(self):
        CHECK.validate_lock(self.manifest, self.pins, self.lock)

    def test_client_summary_has_separate_reviewed_counts(self):
        self.assertEqual(CHECK.client_summary(self.pins),
                         "169 enabled HTTP + 6 client tests + 5 public loopback cases passed")
        pins = copy.deepcopy(self.pins)
        pins["httplop"]["client-tests"] = 170
        self.assertIn("170 enabled HTTP", CHECK.client_summary(pins))

    def test_client_requires_explicit_feature_and_same_source(self):
        manifest = tomllib.loads((CHECK.FIXTURE / "client/Slopium.toml").read_text())
        lock = copy.deepcopy(self.lock)
        next(p for p in lock["package"] if p["name"] == "codec-consumer")["name"] = "codec-client-consumer"
        http = next(p for p in lock["package"] if p["name"] == "httplop")
        http["features"] = ["client"]
        CHECK.validate_lock(manifest, self.pins, lock, client=True)
        for mode in ("missing", "extra", "duplicate", "wrong-request", "changed-source", "changed-digest"):
            with self.subTest(mode=mode):
                changed = copy.deepcopy(lock)
                request = copy.deepcopy(manifest)
                package = next(p for p in changed["package"] if p["name"] == "httplop")
                if mode == "missing":
                    package["features"] = []
                elif mode == "extra":
                    package["features"] += ["other"]
                elif mode == "duplicate":
                    package["features"] += ["client"]
                elif mode == "wrong-request":
                    request["dependencies"]["httplop"]["features"] = []
                elif mode == "changed-source":
                    package["source"] = "path+elsewhere"
                else:
                    package["checksum"] = "0" * 64
                with self.assertRaises(ValueError):
                    CHECK.validate_lock(request, self.pins, changed, client=True)

    def test_pure_graph_rejects_activation_and_legacy_locks(self):
        for mode in ("active", "missing-features", "legacy", "sticky-request"):
            with self.subTest(mode=mode):
                lock = copy.deepcopy(self.lock)
                http = next(p for p in lock["package"] if p["name"] == "httplop")
                if mode == "active":
                    http["features"] = ["client"]
                elif mode == "missing-features":
                    del http["features"]
                elif mode == "legacy":
                    lock["version"] = 2
                else:
                    lock["root-features"] = {"httplop": {"features": ["client"]}}
                with self.assertRaises(ValueError):
                    CHECK.validate_lock(self.manifest, self.pins, lock)

    def test_enabled_count_is_required(self):
        for value in (None, 0, "169"):
            with self.subTest(value=value):
                pins = copy.deepcopy(self.pins)
                pins["httplop"]["client-tests"] = value
                with self.assertRaises(ValueError):
                    CHECK.validate_lock(self.manifest, pins, self.lock)

    def test_extra_failed_test_is_not_hidden_by_success_count(self):
        with self.assertRaises(ValueError):
            CHECK.count_tests("test a ... ok\ntest b ... FAILED\n", 1)

    def test_loopback_requires_real_peer_observations(self):
        with self.assertRaisesRegex(ValueError, "incomplete request/socket cleanup"):
            CHECK.client_loopback([], lambda *args: "", CHECK.FIXTURE, 1)

    def test_no_bytecode_in_checkout(self):
        with tempfile.TemporaryDirectory(prefix="slopium-codec-clean-") as temporary:
            root = Path(temporary)
            scripts = root / "scripts"
            scripts.mkdir()
            unit = scripts / Path(__file__).name
            shutil.copy2(__file__, unit)
            shutil.copy2(CHECK.ROOT / "scripts/codec-check.py", scripts)
            shutil.copytree(CHECK.FIXTURE, root / "tests/codecs",
                            ignore=shutil.ignore_patterns("target", "Slopium.lock"))
            # Ignore caller settings that could hide the old import side effect.
            result = subprocess.run([sys.executable, "-E", str(unit),
                                     "CodecChecks.test_exact_pins"],
                                    text=True, capture_output=True, timeout=10)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(list(root.rglob("*.pyc")), [])

    def test_only_disposable_copy_is_writable(self):
        with tempfile.TemporaryDirectory(prefix="slopium-codec-modes-") as temporary:
            root = Path(temporary)
            source = root / "store"
            source.mkdir()
            lock = source / "Slopium.lock"
            lock.write_text("old toolchain lock\n")
            lock.chmod(0o444)
            nested = source / "src"
            nested.mkdir()
            module = nested / "lib.slp"
            module.write_text("(export)\n")
            module.chmod(0o444)
            nested.chmod(0o555)
            source.chmod(0o555)
            try:
                before = {p.relative_to(source): (p.stat().st_mode, p.read_bytes() if p.is_file() else None)
                          for p in (source, nested, module, lock)}
                destination = root / "tests"
                CHECK.copy_test_package(source, destination)
                for path in (destination, *destination.rglob("*")):
                    self.assertTrue(path.stat().st_mode & 0o200, str(path))
                copied_lock = destination / "Slopium.lock"
                self.assertEqual(copied_lock.read_bytes(), lock.read_bytes())
                copied_lock.write_text("current toolchain lock\n")
                (destination / "target").mkdir()
                after = {p.relative_to(source): (p.stat().st_mode, p.read_bytes() if p.is_file() else None)
                         for p in (source, nested, module, lock)}
                self.assertEqual(before, after)
            finally:
                source.chmod(0o755)
                nested.chmod(0o755)

    def test_bad_graphs(self):
        for mode in ("missing", "extra", "duplicate", "wrong-stdlib"):
            with self.subTest(mode=mode):
                lock = copy.deepcopy(self.lock)
                if mode == "missing":
                    lock["package"].pop()
                elif mode == "extra":
                    lock["package"].append({"name": "unexpected", "source": "path+."})
                elif mode == "duplicate":
                    lock["package"].append(lock["package"][0])
                else:
                    lock["package"][0]["source"] = "path+elsewhere"
                with self.assertRaises(ValueError):
                    CHECK.validate_lock(self.manifest, self.pins, lock)

    def test_changed_source_and_digest(self):
        for field, value in (("source", "path+elsewhere"), ("checksum", "0" * 64)):
            with self.subTest(field=field):
                lock = copy.deepcopy(self.lock)
                lock["package"][-1][field] = value
                with self.assertRaises(ValueError):
                    CHECK.validate_lock(self.manifest, self.pins, lock)

    def test_short_revision_and_changed_manifest(self):
        for field, value in (("rev", "a" * 8), ("rev", "b" * 40), ("git", "https://example.invalid/repo")):
            with self.subTest(field=field, value=value):
                manifest = copy.deepcopy(self.manifest)
                manifest["dependencies"]["jsonlop"][field] = value
                with self.assertRaises(ValueError):
                    CHECK.validate_lock(manifest, self.pins, self.lock)

    def test_malformed_pin(self):
        for field, value in (("checksum", "no-digest"), ("tests", 0)):
            with self.subTest(field=field):
                pins = copy.deepcopy(self.pins)
                pins["jsonlop"][field] = value
                with self.assertRaises(ValueError):
                    CHECK.validate_lock(self.manifest, pins, self.lock)

    def test_test_count_is_not_a_successful_skip(self):
        CHECK.count_tests("test a ... ok\ntest b ... ok\n", 2)
        for output in ("", "skipped\n", "test a ... ok\n", "test a ... FAILED\n"):
            with self.assertRaises(ValueError):
                CHECK.count_tests(output, 2)

    def test_wrong_or_missing_target_output(self):
        with tempfile.TemporaryDirectory(prefix="slopium-codec-elf-") as directory:
            path = Path(directory) / "test"
            header = bytearray(20)
            header[:6] = b"\x7fELF\x02\x01"
            struct.pack_into("<H", header, 18, 62)
            path.write_bytes(header)
            CHECK.check_elf(path, "x86_64-unknown-linux-gnu")
            with self.assertRaises(ValueError):
                CHECK.check_elf(path, "aarch64-unknown-linux-gnu")
            path.write_bytes(b"not an ELF")
            with self.assertRaises(ValueError):
                CHECK.check_elf(path, "x86_64-unknown-linux-gnu")


if __name__ == "__main__":
    unittest.main()
