#!/usr/bin/env python3
"""Check protocol rejection/timeout controls without Docker or a Rust build."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile

MOCK = r'''
import json,sys,time
mode=sys.argv[1]
def receive():
 header=sys.stdin.buffer.readline()
 if not header:sys.exit(0)
 size=int(header.split(b':',1)[1]);assert sys.stdin.buffer.readline()==b'\r\n'
 return json.loads(sys.stdin.buffer.read(size))
def reply(identifier,result):
 body=json.dumps({'jsonrpc':'2.0','id':identifier,'result':result}).encode()
 sys.stdout.buffer.write(f'Content-Length: {len(body)}\r\n\r\n'.encode()+body)
 sys.stdout.buffer.flush()
while True:
 message=receive();method=message['method']
 if method=='initialize':
  if mode=='bad-frame':sys.stdout.buffer.write(b'Content-Length: nope\r\n\r\n');sys.stdout.buffer.flush();time.sleep(30)
  if mode=='timeout':time.sleep(30)
  reply(message['id'],{'serverInfo':{'name':'slopium-lsp'},'capabilities':{'documentSymbolProvider':True}})
 elif method=='textDocument/documentSymbol':reply(message['id'],[{'name':'wrong' if mode=='wrong-symbol' else 'main'}])
 elif method=='shutdown':reply(message['id'],None)
 elif method=='exit':
  if mode=='hang-on-exit':time.sleep(30)
  sys.exit(0)
'''
with tempfile.TemporaryDirectory(prefix="slopium-lsp-check-test-") as temporary:
    server = Path(temporary) / "server.py"
    server.write_text(MOCK)
    for mode in ("success", "wrong-symbol", "bad-frame", "timeout", "hang-on-exit"):
        env = dict(os.environ, SLOPIUM_LSP_CHECK_TIMEOUT="1")
        result = subprocess.run([sys.executable, str(Path(__file__).with_name("container-lsp-check.py")),
                                 sys.executable, str(server), mode], env=env,
                                capture_output=True, text=True, timeout=8)
        assert (result.returncode == 0) == (mode == "success"), (mode, result.stderr)
        if mode == "wrong-symbol":assert "main symbol missing" in result.stderr
        if mode == "bad-frame":assert "invalid literal" in result.stderr
        if mode == "timeout":assert "timed out" in result.stderr
        if mode == "hang-on-exit":assert "timed out" in result.stderr
        print(f"container-lsp-check-test: {mode} ... ok")
