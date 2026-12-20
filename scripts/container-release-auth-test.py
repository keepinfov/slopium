#!/usr/bin/env python3
"""Exercise the shared credential paths without a registry or real credentials."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("container-release-auth.sh")


class RegistryHome(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="slopium-auth-test-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.original = self.root / "original"
        (self.original / ".docker").mkdir(parents=True)
        self.marker = self.original / ".docker/config.json"
        self.marker.write_text('{"original": true}\n')
        self.envfile = self.root / "env"
        self.envfile.touch()
        self.env = dict(os.environ, GITHUB_ACTIONS="true", RUNNER_TEMP=str(self.root),
                        HOME=str(self.original), GITHUB_ENV=str(self.envfile))
        self.env.pop("SLOPIUM_RELEASE_AUTH_HOME", None)

    def run_phase(self, phase, env=None, success=True):
        result = subprocess.run(["bash", str(SCRIPT), phase], env=env or self.env,
                                text=True, capture_output=True, timeout=10)
        self.assertEqual(result.returncode == 0, success, result.stderr)
        self.assertNotIn("fixture-only", result.stdout + result.stderr)
        self.assertEqual(self.marker.read_text(), '{"original": true}\n')
        return result

    def setup_home(self):
        self.run_phase("setup")
        values = dict(line.split("=", 1) for line in self.envfile.read_text().splitlines())
        self.assertEqual(set(values), {"HOME", "DOCKER_CONFIG", "SLOPIUM_RELEASE_AUTH_HOME"})
        self.env.update(values)
        home = Path(values["HOME"])
        self.assertEqual(values["DOCKER_CONFIG"], str(home / ".docker"))
        self.assertEqual(home.stat().st_mode & 0o777, 0o700)
        self.assertEqual((home / ".docker").stat().st_mode & 0o777, 0o700)
        return home

    def credentials(self, home):
        file = home / ".docker/config.json"
        file.write_text(json.dumps({"auths": {"ghcr.io": {"auth": "fixture-only"}}}))
        file.chmod(0o600)
        return file

    def test_workflow_contract(self):
        file = SCRIPT.parent.parent / ".github/workflows/container-release.yml"
        text = file.read_text()

        def validate(workflow):
            publisher = workflow.split("  publish:\n", 1)[1]
            required = ["scripts/container-release-auth.sh setup",
                        "scripts/container-release.sh prepare",
                        "scripts/container-release-auth.sh check",
                        "uses: actions/attest-build-provenance@v2",
                        "scripts/container-release.sh promote",
                        "scripts/container-release-auth.sh cleanup"]
            if any(value not in publisher for value in required):
                raise ValueError("publisher credential path is incomplete")
            indices = [publisher.index(value) for value in required]
            if indices != sorted(indices) or "if: inputs.operation == 'publish'" not in publisher:
                raise ValueError("publisher ordering or guard differs")
            probe = workflow.split("  registry-auth:\n", 1)[1].split("  publish:\n", 1)[0]
            if "packages: read" not in probe or any(value in probe for value in
                    ("packages: write", "id-token:", "attestations:", "docker push", "uses: actions/attest")):
                raise ValueError("probe write capability differs")
            if "if: inputs.operation == 'check-registry-auth'" not in probe:
                raise ValueError("probe guard differs")
            for value in ("scripts/container-release-auth.sh setup", "scripts/container-release-auth.sh check",
                          "scripts/container-release-auth.sh cleanup", "docker login", "os.homedir()"):
                if value not in probe:
                    raise ValueError("probe credential path is incomplete")

        validate(text)
        for before, after in (("scripts/container-release-auth.sh setup", "true"),
                              ("scripts/container-release-auth.sh check", "true"),
                              ("packages: read", "packages: write"),
                              ("if: inputs.operation == 'publish'", "if: always()")):
            with self.subTest(before=before):
                with self.assertRaises(ValueError):
                    validate(text.replace(before, after))

    def test_setup_check_cleanup(self):
        home = self.setup_home()
        self.run_phase("check", success=False)
        self.credentials(home)
        self.run_phase("check")
        self.run_phase("cleanup")
        self.assertFalse(home.exists())

    def test_context_and_cleanup_refusals(self):
        self.run_phase("setup", dict(self.env, GITHUB_ACTIONS="false"), success=False)
        self.run_phase("unknown", success=False)
        self.run_phase("cleanup")
        self.run_phase("cleanup", dict(self.env, SLOPIUM_RELEASE_AUTH_HOME=str(self.original)), success=False)
        lookalike = self.root / "slopium-release-home.foreign"
        lookalike.mkdir()
        self.run_phase("cleanup", dict(self.env, SLOPIUM_RELEASE_AUTH_HOME=str(lookalike)), success=False)
        self.assertTrue(lookalike.exists())
        link = self.root / "slopium-release-home.link"
        link.symlink_to(self.original)
        self.run_phase("cleanup", dict(self.env, SLOPIUM_RELEASE_AUTH_HOME=str(link)), success=False)

    def test_path_permission_and_data_refusals(self):
        home = self.setup_home()
        file = self.credentials(home)
        for field in ("HOME", "DOCKER_CONFIG", "SLOPIUM_RELEASE_AUTH_HOME"):
            with self.subTest(field=field):
                self.run_phase("check", dict(self.env, **{field: str(self.original)}), success=False)
        for path, mode in ((home, 0o755), (home / ".docker", 0o755), (file, 0o644)):
            with self.subTest(path=path):
                original = path.stat().st_mode & 0o777
                path.chmod(mode)
                self.run_phase("check", success=False)
                path.chmod(original)
        for text in ("not JSON", "[]", "{}", '{"auths":{"ghcr.io":{"auth":""}}}'):
            file.write_text(text)
            self.run_phase("check", success=False)
        file.unlink()
        file.symlink_to(self.marker)
        self.run_phase("check", success=False)
        file.unlink()
        (home / ".docker").rmdir()
        (home / ".docker").symlink_to(self.original / ".docker")
        self.run_phase("check", success=False)
        self.run_phase("cleanup")


if __name__ == "__main__":
    unittest.main()
