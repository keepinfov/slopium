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
        self.lock = {"package": [{"name": name, "source": "toolchain"} for name in ("core", "std")]
                     + [{"name": "codec-consumer", "source": "path+."}]
                     + [dict(name=name, source=p["source"], checksum=p["checksum"])
                        for name, p in self.pins.items()]}

    def test_exact_pins(self):
        CHECK.validate_lock(self.manifest, self.pins, self.lock)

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
