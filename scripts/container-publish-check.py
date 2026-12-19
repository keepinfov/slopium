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
with (state/'events').open('a') as f:f.write(name+' '+(' '.join(args[:3]))+'\n')
sha=os.environ['GITHUB_SHA'];identity='sha256:'+'1'*64;digest='sha256:'+'2'*64
if name=='git':
 if args[0]=='rev-parse':print(sha)
elif name=='gh':
 if '/git/ref/' in args[1]:
  p=state/'reads';n=int(p.read_text())+1 if p.exists() else 1;p.write_text(str(n))
  print('f'*40 if mode=='moved-main' and n>=2 else sha)
 else:
  print(json.dumps({'check_runs':[{'name':n,'status':'completed','conclusion':'failure' if mode=='red-ci' and n=='verify' else 'success'} for n in ('version','cargo','projects','verify','commits','slim')]}))
elif name=='docker':
 if args[0]=='login':
  assert sys.stdin.read()=='not-a-real-token'
 elif args[:2]==['image','inspect']:
  fmt=args[-1]
  if fmt=='{{.Id}}':print('sha256:'+'3'*64 if mode=='existing-different' and ':sha-' in args[2] else identity)
  elif fmt=='{{.Os}}/{{.Architecture}}':print('linux/amd64')
  else:print(sha)
 elif args[:3]==['buildx','imagetools','inspect']:
  if '--format' in args:print(digest)
  elif mode!='existing-different':print('manifest unknown',file=sys.stderr);sys.exit(1)
 elif args[0]=='run':print('slopium fixture')
else:sys.exit(99)
'''

with tempfile.TemporaryDirectory(prefix="slopium-publisher-test-") as temporary:
    root = Path(temporary)
    (root / "scripts").mkdir()
    (root / "bin").mkdir()
    shutil.copyfile(SOURCE / "container-publish.sh", root / "scripts/container-publish.sh")
    smoke = root / "scripts/container-check.sh"
    smoke.write_text('#!/bin/sh\necho smoke >> "$STATE/events"\n[ "$MODE" != smoke-fails ]\n')
    smoke.chmod(0o755)
    for name in ("git", "gh", "docker"):
        command = root / "bin" / name
        command.write_text(MOCK)
        command.chmod(0o755)
    for mode in ("success", "red-ci", "smoke-fails", "moved-main", "existing-different"):
        state = root / mode
        state.mkdir()
        config = state / "config"
        config.mkdir(mode=0o700)
        env = {
            "PATH": str(root / "bin") + os.pathsep + os.environ["PATH"],
            "STATE": str(state), "MODE": mode,
            "GITHUB_ACTIONS": "true", "GITHUB_EVENT_NAME": "workflow_dispatch",
            "GITHUB_REF": "refs/heads/main", "GITHUB_REPOSITORY": "keepinfov/slopium",
            "GITHUB_SHA": "a" * 40, "GITHUB_ACTOR": "fixture",
            "GH_TOKEN": "not-a-real-token", "DOCKER_CONFIG": str(config),
            "GITHUB_STEP_SUMMARY": str(state / "summary"),
        }
        result = subprocess.run(["bash", str(root / "scripts/container-publish.sh")],
                                env=env, text=True, capture_output=True, timeout=30)
        assert (result.returncode == 0) == (mode == "success"), (mode, result.stderr)
        events = (state / "events").read_text().splitlines()
        login = [i for i, x in enumerate(events) if x.startswith("docker login")]
        push = [i for i, x in enumerate(events) if x.startswith("docker push")]
        alias = [i for i, x in enumerate(events) if x.startswith("docker buildx imagetools create")]
        if mode == "success":
            assert events.index("smoke") < login[0] < push[0] < alias[0]
            assert "sha256:" + "2" * 64 in (state / "summary").read_text()
        elif mode == "existing-different":
            assert login and not push and not alias
        else:
            assert not login and not push and not alias
        print(f"container-publish-check: offline {mode} orchestration ... ok")
