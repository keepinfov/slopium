#!/usr/bin/env python3
"""Offline release-policy and real shell orchestration refusal controls."""
import copy
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("release_policy", ROOT / "container-release-policy.py")
policy = importlib.util.module_from_spec(spec)
spec.loader.exec_module(policy)
draft_spec = importlib.util.spec_from_file_location("release_draft", ROOT / "container-release-draft.py")
draft = importlib.util.module_from_spec(draft_spec)
draft_spec.loader.exec_module(draft)
SHA = "a" * 40
DIGEST = "sha256:" + "2" * 64
TAG = "v0.18.0"

EXPECTED_GATES = {"version", "cargo", "projects", "verify", "commits", "slim", "full", "codecs"} | {
    f"codec-{target}-unknown-linux-gnu-{profile}"
    for target in ("x86_64", "aarch64") for profile in ("dev", "release")
}


def data():
    return {
        "ref": {"ref": "refs/tags/" + TAG, "object": {"type": "tag", "sha": "b" * 40}},
        "annotation": {"sha": "b" * 40, "tag": TAG, "object": {"type": "commit", "sha": SHA}},
        "release": {"tag_name": TAG, "draft": True, "prerelease": False},
        "checks": {"check_runs": [{"name": n, "head_sha": SHA, "app": {"slug": "github-actions"},
                    "status": "completed", "conclusion": "success"} for n in sorted(EXPECTED_GATES)]},
    }


MOCK = r'''#!/usr/bin/env python3
import json,os,sys
from pathlib import Path
name=Path(sys.argv[0]).name;args=sys.argv[1:];state=Path(os.environ['STATE']);mode=os.environ['MODE']
with (state/'events').open('a') as f:f.write(json.dumps([name,*args])+'\n')
sha=os.environ['GITHUB_SHA'];digest='sha256:'+'2'*64;identity='sha256:'+'1'*64
fixture=json.loads((state/'policy.json').read_text())
if name=='git':
 if args[:2]==['rev-parse','HEAD']:print(sha)
 elif args[:2]==['status','--porcelain']:print('dirty' if mode=='dirty' else '',end='')
 elif args[:2]==['merge-base','--is-ancestor']:
  if mode=='not-main':sys.exit(1)
elif name=='gh':
 if args[:2]==['attestation','verify']:
  assert '--bundle-from-oci' in args and '--source-digest' in args and '--signer-digest' in args
  assert args[args.index('--source-digest')+1]==sha
  assert args[args.index('--source-ref')+1]==os.environ['GITHUB_REF']
  if mode=='bad-attestation':sys.exit(1)
 else:
  assert args[0]=='api'
  endpoint=args[-1]
  if endpoint=='repos/keepinfov/slopium/releases/123':
   print(json.dumps(dict(fixture['release'],id=123)));sys.exit(0)
  if '/git/ref/' in args[1]:
   p=state/'reads';n=int(p.read_text())+1 if p.exists() else 1;p.write_text(str(n))
   if mode=='moved-tag' and n>=2:fixture['ref']['object']['sha']='c'*40
   value=fixture['ref']
  elif '/git/tags/' in args[1]:value=fixture['annotation']
  elif '/releases/tags/' in args[1]:
   print('HTTP 404: by-tag lookup returns only published releases',file=sys.stderr);sys.exit(1)
  else:value=fixture['checks']
  print(json.dumps(value))
elif name=='release-check.sh':
 if mode=='wrong-version':sys.exit(1)
 if not args:print('0.18.0')
elif name=='container-check.sh':
 assert args[0]=='--variant'
 if mode=='smoke-fails':sys.exit(1)
elif name=='docker':
 if args[0]=='login':
  assert sys.stdin.read()=='fixture-token'
  (Path(os.environ['DOCKER_CONFIG'])/'config.json').write_text('{}')
 elif args[:2]==['image','inspect']:
  fmt=args[-1]
  if fmt=='{{.Id}}':print('sha256:'+'3'*64 if mode=='existing-different' and ':sha-' in args[2] else identity)
  elif fmt=='{{.Os}}/{{.Architecture}}':print('linux/arm64' if mode=='bad-platform' else 'linux/amd64')
  elif 'revision' in fmt:print('f'*40 if mode=='bad-source' else sha)
  else:print('0.19.0' if mode=='newer-stable' else '0.18.0')
 elif args[:3]==['buildx','imagetools','inspect']:
  ref=args[3]
  if '--format' in args:
   print('sha256:'+'4'*64 if mode in ('alias-mismatch','immutable-different') and not ':sha-' in ref else digest)
  elif ':sha-' in ref and mode in ('existing-same','existing-different'):pass
  elif ':sha-' not in ref and mode in ('immutable-different','newer-stable'):
   if mode=='newer-stable' and not ref.endswith((':slim',':slim-trixie',':latest',':trixie')):
    print('manifest unknown',file=sys.stderr);sys.exit(1)
  elif mode=='registry-denied':print('unauthorized',file=sys.stderr);sys.exit(1)
  else:print('manifest unknown',file=sys.stderr);sys.exit(1)
 elif args[:3]==['buildx','imagetools','create']:
  if mode=='alias-fails':sys.exit(1)
 elif args[0]=='run':print('slopium 0.18.0')
else:sys.exit(99)
'''


class ReleasePolicy(unittest.TestCase):
    def test_draft_identity(self):
        value = dict(data()["release"], id=123)
        draft.validate(value, "123", TAG)
        for field, wrong in (("id", 124), ("id", True), ("id", "123"),
                             ("tag_name", "v0.17.0"), ("draft", False),
                             ("draft", 1), ("prerelease", True), ("prerelease", None)):
            with self.subTest(field=field, wrong=wrong):
                invalid = dict(value)
                invalid[field] = wrong
                with self.assertRaises(ValueError):
                    draft.validate(invalid, "123", TAG)
        for missing in value:
            invalid = dict(value)
            del invalid[missing]
            with self.assertRaises(ValueError):
                draft.validate(invalid, "123", TAG)

    def test_draft_cli_routes_and_refusals(self):
        with tempfile.TemporaryDirectory(prefix="slopium-draft-api-") as temporary:
            directory = Path(temporary)
            gh = directory / "gh"
            gh.write_text("""#!/usr/bin/env python3
import json,os,sys
from pathlib import Path
Path(os.environ['CALLS']).write_text(json.dumps(sys.argv[1:]))
if sys.argv[1:]!=['api','--hostname','github.com','repos/keepinfov/slopium/releases/123']:
 print('HTTP 404: published releases only',file=sys.stderr);sys.exit(1)
mode=os.environ['MODE']
if mode=='missing':print('HTTP 404',file=sys.stderr);sys.exit(1)
if mode=='invalid-json':print('not JSON');sys.exit(0)
d={'id':123,'tag_name':'v0.18.0','draft':True,'prerelease':False}
if mode=='wrong-id':d['id']=124
if mode=='wrong-tag':d['tag_name']='v0.17.0'
if mode=='published':d['draft']=False
if mode=='prerelease':d['prerelease']=True
print(json.dumps(d))
""")
            gh.chmod(0o755)
            marker = directory / "calls"
            for mode in ("success", "missing", "invalid-json", "wrong-id", "wrong-tag", "published", "prerelease"):
                with self.subTest(mode=mode):
                    env = dict(os.environ, PATH=str(directory)+os.pathsep+os.environ['PATH'],
                               CALLS=str(marker), MODE=mode)
                    result = subprocess.run([sys.executable, str(ROOT / "container-release-draft.py"), "123", TAG],
                                            env=env, text=True, capture_output=True, timeout=10)
                    self.assertEqual(result.returncode == 0, mode == "success", result.stderr)
                    self.assertEqual(json.loads(marker.read_text()),
                                     ['api', '--hostname', 'github.com', 'repos/keepinfov/slopium/releases/123'])
                    if mode == "success":
                        draft.validate(json.loads(result.stdout), "123", TAG)
                    elif mode == "missing":
                        self.assertIn("HTTP 404", result.stderr)
            marker.unlink()
            for release_id, tag in (("", TAG), ("0", TAG), ("0123", TAG), ("../123", TAG),
                                    ("1"*21, TAG), ("123", "v0.18.0-rc.1"), ("123", "main")):
                env = dict(os.environ, PATH=str(directory)+os.pathsep+os.environ['PATH'],
                           CALLS=str(marker), MODE="success")
                result = subprocess.run([sys.executable, str(ROOT / "container-release-draft.py"), release_id, tag],
                                        env=env, text=True, capture_output=True, timeout=10)
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse(marker.exists())

    def test_exact_source(self):
        policy.validate(data(), SHA, TAG)

    def test_identity_refusals(self):
        edits = [
            lambda d: d['ref']['object'].update(type='commit'),
            lambda d: d['ref'].update(ref='refs/tags/v0.17.0'),
            lambda d: d['annotation'].update(sha='c'*40),
            lambda d: d['annotation'].update(tag='v0.17.0'),
            lambda d: d['annotation']['object'].update(sha='c'*40),
            lambda d: d['release'].update(draft=False),
            lambda d: d['release'].update(prerelease=True),
            lambda d: d['release'].update(tag_name='v0.17.0'),
        ]
        for edit in edits:
            with self.subTest(edit=edit):
                d=data();edit(d)
                with self.assertRaises(ValueError):policy.validate(d,SHA,TAG)

    def test_every_gate_is_mandatory(self):
        self.assertEqual(policy.REQUIRED, EXPECTED_GATES)
        for name in EXPECTED_GATES:
            for outcome in ('failure','cancelled','skipped','missing','duplicate','wrong-source','wrong-app','pending'):
                with self.subTest(name=name,outcome=outcome):
                    d=data();checks=d['checks']['check_runs'];c=next(c for c in checks if c['name']==name)
                    if outcome=='missing':checks.remove(c)
                    elif outcome=='duplicate':checks.append(copy.deepcopy(c))
                    elif outcome=='wrong-source':c['head_sha']='f'*40
                    elif outcome=='wrong-app':c['app']['slug']='other'
                    elif outcome=='pending':c['status']='in_progress'
                    else:c['conclusion']=outcome
                    with self.assertRaises(ValueError):policy.validate(d,SHA,TAG)

    def test_context_refusals_do_not_fetch(self):
        base = dict(os.environ, GITHUB_ACTIONS='true', GITHUB_EVENT_NAME='workflow_dispatch',
                    GITHUB_REF='refs/tags/'+TAG, GITHUB_SHA=SHA,
                    GITHUB_REPOSITORY='keepinfov/slopium', GH_TOKEN='fixture-token',
                    GITHUB_ACTOR='fixture', CONTAINER_VARIANT='slim')
        cases = [('GITHUB_ACTIONS','false','manual GitHub Actions'),
                 ('GITHUB_EVENT_NAME','pull_request','manual GitHub Actions'),
                 ('GITHUB_REF','refs/heads/main','dispatch the stable release tag'),
                 ('GITHUB_REF','refs/tags/v0.18.0-rc.1','dispatch the stable release tag'),
                 ('GITHUB_REPOSITORY','other/repo','unexpected repository'),
                 ('GITHUB_SHA','short','full source revision'),
                 ('GH_TOKEN','','registry identity'),
                 ('CONTAINER_VARIANT','other','unknown image variant')]
        for key,value,reason in cases:
            with self.subTest(key=key,value=value):
                env=dict(base);env[key]=value
                with tempfile.TemporaryDirectory(prefix='slopium-release-context-') as temporary:
                    directory=Path(temporary);marker=directory/'network'
                    for command in ('gh','docker'):
                        path=directory/command
                        path.write_text("#!/usr/bin/env python3\nfrom pathlib import Path\nimport os\nPath(os.environ['NETWORK_EVIDENCE']).write_text('called')\nraise SystemExit(99)\n")
                        path.chmod(0o755)
                    env['PATH']=str(directory)+os.pathsep+os.environ['PATH']
                    env['NETWORK_EVIDENCE']=str(marker)
                    result=subprocess.run(['bash',str(ROOT/'container-release.sh'),'prepare'],
                                          env=env,text=True,capture_output=True,timeout=10)
                    self.assertNotEqual(result.returncode,0)
                    self.assertIn(reason,result.stderr)
                    self.assertFalse(marker.exists())

    def test_real_orchestration(self):
        with tempfile.TemporaryDirectory(prefix='slopium-release-test-') as temporary:
            root=Path(temporary);(root/'scripts').mkdir();(root/'bin').mkdir()
            for name in ('container-release.sh','container-release-policy.py','container-release-draft.py'):
                shutil.copyfile(ROOT/name,root/'scripts'/name)
            for name in ('git','gh','docker','container-check.sh','release-check.sh'):
                p=root/('scripts' if name.endswith('.sh') else 'bin')/name
                p.write_text(MOCK);p.chmod(0o755)
            for variant in ('slim','full'):
                scenarios=[('prepare',m) for m in ('success','existing-same','existing-different','dirty','not-main','wrong-version','smoke-fails','moved-tag','red-ci','bad-platform','bad-source','registry-denied')]
                scenarios += [('promote',m) for m in ('success','bad-attestation','moved-tag','alias-mismatch','alias-fails','immutable-different','newer-stable')]
                for phase,mode in scenarios:
                    with self.subTest(variant=variant,phase=phase,mode=mode):
                        state=root/(variant+'-'+phase+'-'+mode);state.mkdir();config=state/'config';config.mkdir(mode=0o700)
                        d=data()
                        if mode=='red-ci':d['checks']['check_runs'][0]['conclusion']='failure'
                        (state/'policy.json').write_text(json.dumps(d))
                        env=dict(os.environ,PATH=str(root/'bin')+os.pathsep+os.environ['PATH'],STATE=str(state),MODE=mode,
                            GITHUB_ACTIONS='true',GITHUB_EVENT_NAME='workflow_dispatch',GITHUB_REF='refs/tags/'+TAG,
                            GITHUB_REPOSITORY='keepinfov/slopium',GITHUB_SHA=SHA,GITHUB_ACTOR='fixture',
                            GH_TOKEN='fixture-token',DOCKER_CONFIG=str(config),CONTAINER_VARIANT=variant,
                            RELEASE_ID='123',GITHUB_OUTPUT=str(state/'outputs'),GITHUB_STEP_SUMMARY=str(state/'summary'),RELEASE_DIGEST=DIGEST)
                        result=subprocess.run(['bash',str(root/'scripts/container-release.sh'),phase],env=env,text=True,capture_output=True,timeout=30)
                        success=mode in ('success','existing-same')
                        self.assertEqual(result.returncode==0,success,(phase,mode,result.stderr))
                        events=[json.loads(line) for line in (state/'events').read_text().splitlines()]
                        login=[i for i,e in enumerate(events) if e[:2]==['docker','login']]
                        push=[i for i,e in enumerate(events) if e[:2]==['docker','push']]
                        aliases=[i for i,e in enumerate(events) if e[:4]==['docker','buildx','imagetools','create']]
                        self.assertFalse(any('fixture-token' in a for e in events for a in e))
                        if phase=='prepare' and success:
                            smoke=next(i for i,e in enumerate(events) if e[0]=='container-check.sh')
                            self.assertLess(smoke,login[0]);self.assertFalse(aliases)
                            self.assertIn(DIGEST,(state/'outputs').read_text())
                        if phase=='prepare' and mode in ('smoke-fails','moved-tag','red-ci','bad-platform','bad-source','dirty','not-main','wrong-version'):
                            self.assertFalse(login or push or aliases)
                        if phase=='promote' and success:
                            attest=next(i for i,e in enumerate(events) if e[:3]==['gh','attestation','verify'])
                            self.assertLess(attest,aliases[0]);self.assertEqual(len(aliases),5)
                            tags=[events[i][events[i].index('--tag')+1].split(':')[-1] for i in aliases]
                            self.assertEqual(tags,['0.18.0-slim-trixie-amd64','0.18.0-slim-trixie','0.18.0-slim','slim-trixie','slim'] if variant=='slim' else ['0.18.0-trixie-amd64','0.18.0-trixie','0.18.0','trixie','latest'])
                            self.assertIn(DIGEST,(state/'summary').read_text())
                        if phase=='promote' and mode=='bad-attestation':self.assertFalse(aliases)
                        if not success:self.assertFalse((state/'summary').exists())


if __name__=='__main__':unittest.main()
