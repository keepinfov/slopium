#!/usr/bin/env python3
"""Exercise the real publisher orchestration with offline command doubles."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

SOURCE = Path(__file__).resolve().parent
MOCK = r'''#!/usr/bin/env python3
import json,os,sys
from pathlib import Path
name=Path(sys.argv[0]).name;args=sys.argv[1:];mode=os.environ['MODE'];state=Path(os.environ['STATE'])
with (state/'events').open('a') as f:f.write(json.dumps([name,*args])+'\n')
variant=os.environ['CONTAINER_VARIANT'];short=':edge' if variant=='full' else ':edge-slim'
sha=os.environ['GITHUB_SHA'];identity='sha256:'+'1'*64;digest='sha256:'+'2'*64
if name=='git':
 if args[0]=='rev-parse':print(sha)
elif name=='gh':
 if '/git/ref/' in args[1]:
  p=state/'reads';n=int(p.read_text())+1 if p.exists() else 1;p.write_text(str(n))
  limit={'moved-main':2,'moved-before-alias':3,'moved-between-aliases':4}.get(mode)
  print('f'*40 if limit and n>=limit else sha)
 else:
  names=['version','cargo','projects','verify','commits','slim']
  if mode!='codec-gate-missing':names.append('codecs')
  if variant=='full' and mode!='full-gate-missing':names.append('full')
  print(json.dumps({'check_runs':[{'name':n,'status':'completed','conclusion':'failure' if (mode=='red-ci' and n=='verify') or (mode=='full-gate-red' and n=='full') or (mode=='codec-gate-red' and n=='codecs') else 'success'} for n in names]}))
elif name=='docker':
 if args[0]=='login':
  assert sys.stdin.read()=='not-a-real-token'
 elif args[:2]==['image','inspect']:
  fmt=args[-1]
  if fmt=='{{.Id}}':print('sha256:'+'3'*64 if mode=='existing-different' and ':sha-' in args[2] else identity)
  elif fmt=='{{.Os}}/{{.Architecture}}':print('linux/amd64')
  else:print(sha)
 elif args[:3]==['buildx','imagetools','inspect']:
  if '--format' in args:
   print('sha256:'+'4'*64 if mode=='alias-mismatch' and args[3].endswith(short) else digest)
  elif mode=='registry-denied':print('unauthorized',file=sys.stderr);sys.exit(1)
  elif mode not in ('existing-different','existing-same'):print('manifest unknown',file=sys.stderr);sys.exit(1)
 elif args[:3]==['buildx','imagetools','create']:
  if mode=='alias-fails' and args[args.index('--tag')+1].endswith(short):sys.exit(23)
 elif args[0]=='run':print('slopium fixture')
elif name=='container-check.sh':
 assert args==['--variant',variant,'--image','slopium:publish-'+sha+'-'+variant]
 if mode=='smoke-fails':sys.exit(1)
else:sys.exit(99)
'''

MODES = (
    "success", "red-ci", "smoke-fails", "moved-main", "existing-different",
    "existing-same", "registry-denied", "moved-before-alias",
    "codec-gate-missing", "codec-gate-red",
    "moved-between-aliases", "alias-mismatch", "alias-fails",
)
with tempfile.TemporaryDirectory(prefix="slopium-publisher-test-") as temporary:
    root = Path(temporary)
    (root / "scripts").mkdir()
    (root / "bin").mkdir()
    shutil.copyfile(SOURCE / "container-publish.sh", root / "scripts/container-publish.sh")
    smoke = root / "scripts/container-check.sh"
    smoke.write_text(MOCK)
    smoke.chmod(0o755)
    for name in ("git", "gh", "docker"):
        command = root / "bin" / name
        command.write_text(MOCK)
        command.chmod(0o755)
    cases = [(variant, mode) for variant in ("slim", "full") for mode in MODES]
    cases += [("full", "full-gate-missing"), ("full", "full-gate-red")]
    for variant, mode in cases:
        state = root / (variant + "-" + mode)
        state.mkdir()
        config = state / "config"
        config.mkdir(mode=0o700)
        env = {
            "PATH": str(root / "bin") + os.pathsep + os.environ["PATH"],
            "STATE": str(state), "MODE": mode, "CONTAINER_VARIANT": variant,
            "GITHUB_ACTIONS": "true", "GITHUB_EVENT_NAME": "workflow_dispatch",
            "GITHUB_REF": "refs/heads/main", "GITHUB_REPOSITORY": "keepinfov/slopium",
            "GITHUB_SHA": "a" * 40, "GITHUB_ACTOR": "fixture",
            "GH_TOKEN": "not-a-real-token", "DOCKER_CONFIG": str(config),
            "GITHUB_STEP_SUMMARY": str(state / "summary"),
        }
        result = subprocess.run(["bash", str(root / "scripts/container-publish.sh")],
                                env=env, text=True, capture_output=True, timeout=30)
        assert (result.returncode == 0) == (mode in ("success", "existing-same")), (mode, result.stderr)
        events = [json.loads(line) for line in (state / "events").read_text().splitlines()]
        login = [i for i, x in enumerate(events) if x[:2] == ["docker", "login"]]
        push = [i for i, x in enumerate(events) if x[:2] == ["docker", "push"]]
        alias = [i for i, x in enumerate(events) if x[:4] == ["docker", "buildx", "imagetools", "create"]]
        image = "ghcr.io/keepinfov/slopium"
        tags = ("edge-slim-trixie", "edge-slim", "main-slim") if variant == "slim" else ("edge-trixie", "edge")
        expected = [image + ":" + tag for tag in tags]
        promoted = [events[i][events[i].index("--tag") + 1] for i in alias]
        assert all("not-a-real-token" not in arg for event in events for arg in event)
        if mode in ("success", "existing-same"):
            assert promoted == expected, (mode, promoted)
            build = next(x for x in events if x[:3] == ["docker", "buildx", "build"])
            assert build[build.index("--target") + 1] == variant
            assert next(i for i, x in enumerate(events) if x[0] == "container-check.sh") < login[0] < alias[0]
            if mode == "success":
                assert login[0] < push[0] < alias[0]
                assert events[push[0]][2] == image + ":sha-" + "a" * 40 + "-" + variant + "-trixie-amd64"
            else:
                assert not push
            for alias_index, i in enumerate(alias):
                assert events[i][-1] == image + "@sha256:" + "2" * 64
                assert any(x[:4] == ["docker", "buildx", "imagetools", "inspect"]
                           and x[4] == promoted[alias_index] for x in events[i + 1:])
            summary = (state / "summary").read_text()
            assert "sha256:" + "2" * 64 in summary
            assert all(ref in summary for ref in expected)
        else:
            assert not (state / "summary").exists()
            if mode in ("existing-different", "registry-denied"):
                assert login and not push and not alias
            elif mode == "moved-before-alias":
                assert login and push and not alias
            elif mode == "moved-between-aliases":
                assert login and push and promoted == expected[:1]
            elif mode in ("alias-mismatch", "alias-fails"):
                assert login and push and promoted == expected[:2]
            else:
                assert not login and not push and not alias
        print(f"container-publish-check: offline {variant}/{mode} orchestration ... ok")
