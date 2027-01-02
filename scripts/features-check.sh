#!/usr/bin/env bash
# Exercise actual manager/compiler inputs in a private store, not only graphs.
set -euo pipefail
workspace_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
compiler="${1:-$workspace_dir/target/debug/slopic}"
manager="${2:-$workspace_dir/target/debug/slopium}"
python3 - "$workspace_dir" "$compiler" "$manager" <<'PY'
import json
import os
import shutil
from pathlib import Path
import subprocess
import sys
import time
import tomllib

workspace, compiler, manager = map(Path, sys.argv[1:])
result = workspace / 'target/features-check' / f'{time.time_ns()}-{os.getpid()}'
result.mkdir(parents=True)
app, codec, transport = (result / name for name in ('app', 'codec', 'transport'))
env = dict(os.environ, SLOPIC=str(compiler), SLOPIUM_HOME=str(result / 'store'))
sequence = 0


def require(condition, message):
    if not condition:
        raise SystemExit(f'features-check: {message}; logs: {result}')


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)


def run(arguments, success=True):
    global sequence
    sequence += 1
    command = [str(manager), '--manifest-path', str(app / 'Slopium.toml'), *arguments]
    output = subprocess.run(command, env=env, capture_output=True, timeout=180)
    log = result / f'{sequence:02d}.log'
    log.write_bytes(output.stdout + output.stderr)
    require((output.returncode == 0) == success, f'unexpected result at step {sequence}')
    return (output.stdout + output.stderr).decode(errors='replace')


def locked_features():
    document = tomllib.loads((result / 'Slopium.lock').read_text())
    require(document['version'] == 3, 'wrong lock format')
    return {package['name']: package['features'] for package in document['package']}


def tests(profile, count, features=()):
    arguments = ['test', '-p', 'codec', '--frozen', *features] + (['--release'] if profile == 'release' else [])
    text = run(arguments)
    passed = [line for line in text.splitlines() if line.startswith('test ') and line.endswith(' ... ok')]
    require(len(passed) == count, f'wrong active test count in {profile}')


def builds_and_runs(profile, target=None, cc=None, runner=()):
    arguments = ['build', '--frozen'] + (['--release'] if profile == 'release' else [])
    if target is not None:
        arguments += ['--target', target, '--cc', cc]
    run(arguments)
    require('Fresh app' in run(arguments), f'artifact not fresh in {profile}')
    binaries = list((result / 'target').glob(f'{target or "*"}/{profile}/app'))
    require(len(binaries) == 1, f'missing artifact in {profile}')
    if target is not None:
        require(int.from_bytes(binaries[0].read_bytes()[18:20], 'little') == 183, 'cross output is not AArch64 ELF')
    program = subprocess.run([*runner, str(binaries[0])], env=env, capture_output=True, timeout=15)
    require(program.returncode == 0, f'wrong execution result in {target or "native"}/{profile}')


write(result / 'Slopium.toml', '[workspace]\nmembers = ["app", "codec"]\nexclude = ["transport"]\n')
base_manifest = '[package]\nname = "app"\nversion = "1.0.0"\nsource = "src"\nentry = "src/main.slp"\n[dependencies]\ncodec = { path = "../codec" }\n'
base_main = '(take codec:lib base)\n(fn main () -> i32 (base))\n'
write(app / 'Slopium.toml', base_manifest)
write(app / 'src/main.slp', base_main)
write(codec / 'Slopium.toml', '[package]\nname = "codec"\nversion = "1.0.0"\nsource = "src"\n[dependencies]\ntransport = { path = "../transport", optional = true }\n[features.client]\nmodules = ["client"]\ndependencies = ["transport"]\n')
write(codec / 'src/lib.slp', '(export base)\n(fn base () -> i32 0)\n(test "base component" true)\n')
write(codec / 'src/client.slp', '(unclosed disabled source')
write(codec / 'src/client/nested.slp', '(unclosed disabled descendant')
run(['check', '--offline'])
require(locked_features() == {'app': [], 'codec': []}, 'inactive edge entered lock')
require(not transport.exists(), 'disabled optional source unexpectedly exists')
for profile in ('dev', 'release'):
    builds_and_runs(profile)
    tests(profile, 1)

# The missing import keeps its original source span and an enabling-feature note.
write(app / 'src/main.slp', '(take codec:client extra)\n(fn main () -> i32 0)\n')
output = run(['check', '--frozen', '--diagnostic-format', 'json'], success=False)
diagnostics = []
for line in output.splitlines():
    try:
        value = json.loads(line)
    except json.JSONDecodeError:
        continue
    if isinstance(value, dict):
        diagnostics.append(value)
require(any(d.get('code') == 'SL0450' and d.get('span', {}).get('start') == 0
            and any('enable package feature `client`' in note for note in d.get('notes', []))
            for d in diagnostics), 'disabled import lost its diagnostic hint/span')

# A stale frozen request is rejected before the still-missing path is opened.
write(app / 'Slopium.toml', base_manifest.replace('path = "../codec"', 'path = "../codec", features = ["client"]'))
output = run(['check', '--frozen'], success=False)
require('SL1082' in output and 'out of date' in output, 'frozen feature growth did not fail as stale')
require(not transport.exists(), 'frozen request created an optional source')
write(transport / 'Slopium.toml', '[package]\nname = "transport"\nversion = "1.0.0"\nsource = "src"\n')
write(transport / 'src/lib.slp', '(export value)\n(fn value () -> i32 0)\n(test "optional transport" true)\n')
write(codec / 'src/client.slp', '(take transport:lib value)\n(export extra)\n(fn extra () -> i32 (value))\n(test "client component" true)\n')
write(codec / 'src/client/nested.slp', '(fn nested () -> i32 0)\n')
write(app / 'src/main.slp', '(take codec:client extra)\n(fn main () -> i32 (extra))\n')
run(['check', '--offline'])
require(locked_features() == {'app': [], 'codec': ['client'], 'transport': []}, 'enabled graph is wrong')
for profile in ('dev', 'release'):
    builds_and_runs(profile)
    tests(profile, 2)

# Removing a feature is also a lock change, and excludes it before parsing again.
write(app / 'Slopium.toml', base_manifest)
write(app / 'src/main.slp', base_main)
run(['check', '--frozen'], success=False)
write(codec / 'src/client.slp', '(unclosed disabled source again')
run(['check', '--offline'])
require(locked_features() == {'app': [], 'codec': []}, 'removed optional edge stayed active')
for profile in ('dev', 'release'):
    builds_and_runs(profile)
    tests(profile, 1)
# Root CLI selection is distinct from a dependency's incoming requests.
write(codec / 'src/client.slp', '(take transport:lib value)\n(export extra)\n(fn extra () -> i32 (value))\n(test "client component" true)\n')
write(codec / 'src/client/nested.slp', '(fn nested () -> i32 0)\n')
run(['check', '-p', 'codec', '--features', 'client', '--offline'])
require(locked_features() == {'app': [], 'codec': ['client'], 'transport': []}, 'root CLI did not enable client')
lock_path = result / 'Slopium.lock'
before = lock_path.read_bytes()
require(tomllib.loads(before.decode())['root-features'] == {'codec': {'features': ['client'], 'default-features': True}}, 'root intent missing from lock')
# Saved diagnostics must inherit the same root request even when aimed at app.
write(app / 'src/main.slp', '(take codec:client extra)\n(fn main () -> i32 (extra))\n')
run(['check', '--read-only', '--diagnostic-format', 'json'])
require(lock_path.read_bytes() == before, 'editor check rewrote selection')
write(app / 'src/main.slp', base_main)
run(['tree', '-p', 'codec', '--features', 'client', '--frozen'])
run(['verify', '--frozen'])
require(lock_path.read_bytes() == before, 'source verification discarded selection')
for profile in ('dev', 'release'):
    tests(profile, 2, ['--features', 'client'])
output = run(['check', '-p', 'codec', '--frozen'], success=False)
require('SL1082' in output and 'root features' in output, 'frozen root removal not refused')
run(['check', '-p', 'codec', '--all-features', '--no-default-features', '--offline'])
for profile in ('dev', 'release'):
    tests(profile, 2, ['--all-features', '--no-default-features'])
# Declining defaults selects the base, and an ordinary invocation resets CLI intent.
codec_manifest = (codec / 'Slopium.toml').read_text()
write(codec / 'Slopium.toml', codec_manifest.replace('[features.client]', '[features]\ndefault = ["client"]\n[features.client]'))
run(['check', '-p', 'codec', '--no-default-features', '--offline'])
require(locked_features() == {'app': [], 'codec': ['client'], 'transport': []}, 'root opt-out incorrectly undid incoming defaults')
write(app / 'Slopium.toml', base_manifest.replace('path = "../codec"', 'path = "../codec", default-features = false'))
run(['check', '-p', 'codec', '--no-default-features', '--offline'])
require(locked_features() == {'app': [], 'codec': []}, 'root default opt-out ignored')
for profile in ('dev', 'release'):
    tests(profile, 1, ['--no-default-features'])
run(['check', '-p', 'codec', '--offline'])
require(locked_features() == {'app': [], 'codec': ['client'], 'transport': []}, 'ordinary defaults became sticky opt-out')
require('root-features' not in tomllib.loads(lock_path.read_text()), 'ordinary defaults retained old root intent')
write(codec / 'Slopium.toml', codec_manifest)
write(app / 'Slopium.toml', base_manifest)
run(['check', '--offline'])
require(locked_features() == {'app': [], 'codec': []}, 'return to base graph failed')
# Feature ownership is logical: a target alias cannot bypass a disabled subtree.
aliased_manifest = codec_manifest + '\n[features.alias]\nmodules = ["arch-client"]\n'
for triple in ('x86_64-unknown-linux-gnu', 'aarch64-unknown-linux-gnu'):
    aliased_manifest += f'\n[target."{triple}".modules]\narch-client = "src/backend.slp"\n'
write(codec / 'Slopium.toml', aliased_manifest)
write(codec / 'src/backend.slp', '(unclosed disabled target alias')
run(['check', '--offline'])
for profile in ('dev', 'release'):
    builds_and_runs(profile)
write(codec / 'src/backend.slp', '(export alias-value)\n(fn alias-value () -> i32 9)\n(test "target alias component" true)\n')
write(app / 'Slopium.toml', base_manifest.replace('path = "../codec"', 'path = "../codec", features = ["alias"]'))
write(app / 'src/main.slp', '(take codec:arch-client alias-value)\n(fn main () -> i32 (if (= (alias-value) 9) 0 1))\n')
run(['check', '--offline'])
require(locked_features() == {'app': [], 'codec': ['alias']}, 'target alias activation is wrong')
for profile in ('dev', 'release'):
    builds_and_runs(profile)
    tests(profile, 2)
write(app / 'Slopium.toml', base_manifest)
write(app / 'src/main.slp', base_main)
write(codec / 'src/backend.slp', '(unclosed disabled target alias again')
run(['check', '--offline'])
require(locked_features() == {'app': [], 'codec': []}, 'removed target alias stayed active')

# Run the actual AArch64 build/link path too; native-only does not stand in for it.
cross_cc = os.environ.get('SLOPIUM_CC_AARCH64_UNKNOWN_LINUX_GNU', 'aarch64-unknown-linux-gnu-cc')
qemu = os.environ.get('SLOPIUM_QEMU_AARCH64', 'qemu-aarch64')
missing = [tool for tool in (cross_cc, qemu) if shutil.which(tool) is None]
if missing:
    print(f'features-check: AArch64 dev/release skipped; missing {", ".join(missing)}')
    require(not os.environ.get('SLOPIUM_STRICT'), 'strict mode refuses skipped AArch64 feature matrix')
else:
    target = 'aarch64-unknown-linux-gnu'
    write(codec / 'src/client.slp', '(unclosed disabled cross source')
    for profile in ('dev', 'release'):
        builds_and_runs(profile, target, cross_cc, [qemu])
    write(codec / 'src/client.slp', '(take transport:lib value)\n(export extra)\n(fn extra () -> i32 (+ (value) 7))\n')
    write(app / 'Slopium.toml', base_manifest.replace('path = "../codec"', 'path = "../codec", features = ["client"]'))
    write(app / 'src/main.slp', '(take codec:client extra)\n(fn main () -> i32 (if (= (extra) 7) 0 1))\n')
    run(['check', '--offline', '--target', target, '--cc', cross_cc])
    require(locked_features() == {'app': [], 'codec': ['client'], 'transport': []}, 'cross enabled graph is wrong')
    for profile in ('dev', 'release'):
        builds_and_runs(profile, target, cross_cc, [qemu])
    write(app / 'Slopium.toml', base_manifest)
    write(app / 'src/main.slp', base_main)
    write(codec / 'src/client.slp', '(unclosed disabled cross source again')
    run(['check', '--offline', '--target', target, '--cc', cross_cc])
    require(locked_features() == {'app': [], 'codec': []}, 'cross removed edge stayed active')
    for profile in ('dev', 'release'):
        builds_and_runs(profile, target, cross_cc, [qemu])
    print(f'features-check: AArch64 dev/release base/client/base execution and cache ... ok; logs: {result}')
print(f'features-check: native dev/release, active tests, frozen changes, cache, CLI/editor selection and hints ... ok; logs: {result}')
PY
