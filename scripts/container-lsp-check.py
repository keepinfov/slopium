#!/usr/bin/env python3
"""Check real LSP framing and behavior through a supplied stdio command."""
import json
import os
import selectors
import subprocess
import sys
import tempfile
import time


def check(command, timeout):
    with tempfile.TemporaryFile() as errors:
        process = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                   stderr=errors, bufsize=0)
        selector = selectors.DefaultSelector()
        selector.register(process.stdout, selectors.EVENT_READ)
        buffer = bytearray()

        def send(message):
            body = json.dumps({"jsonrpc": "2.0", **message}).encode()
            process.stdin.write(f"Content-Length: {len(body)}\r\n\r\n".encode() + body)
            process.stdin.flush()

        def receive():
            deadline = time.monotonic() + timeout

            def more():
                remaining = deadline - time.monotonic()
                if remaining <= 0 or not selector.select(remaining):
                    raise RuntimeError("LSP response timed out")
                data = os.read(process.stdout.fileno(), 65536)
                if not data:
                    raise RuntimeError("LSP stdout closed before a response")
                buffer.extend(data)
                if len(buffer) > 2 * 1024 * 1024:
                    raise RuntimeError("LSP response exceeds check limit")

            while b"\r\n\r\n" not in buffer:
                if len(buffer) > 8192:
                    raise RuntimeError("LSP header exceeds check limit")
                more()
            header, _, _ = buffer.partition(b"\r\n\r\n")
            lengths = [int(line.split(b":", 1)[1]) for line in header.split(b"\r\n")
                       if line.lower().startswith(b"content-length:")]
            if len(lengths) != 1 or not 0 < lengths[0] <= 1024 * 1024:
                raise RuntimeError("invalid LSP Content-Length")
            begin = len(header) + 4
            end = begin + lengths[0]
            while len(buffer) < end:
                more()
            message = json.loads(buffer[begin:end])
            del buffer[:end]
            return message

        def response(identifier):
            deadline = time.monotonic() + timeout
            for _ in range(100):
                if time.monotonic() >= deadline:
                    raise RuntimeError("LSP request timed out")
                message = receive()
                if message.get("id") == identifier:
                    if "error" in message:
                        raise RuntimeError(f"LSP request failed: {message['error']}")
                    return message["result"]
            raise RuntimeError("too many unrelated LSP messages")

        try:
            send({"id": 1, "method": "initialize", "params": {
                "processId": None, "rootUri": None, "capabilities": {}}})
            initialized = response(1)
            assert initialized["serverInfo"]["name"] == "slopium-lsp"
            assert initialized["capabilities"]["documentSymbolProvider"] is True
            send({"method": "initialized", "params": {}})
            uri = "file:///tmp/container-lsp.slp"
            send({"method": "textDocument/didOpen", "params": {"textDocument": {
                "uri": uri, "languageId": "slopium", "version": 1,
                "text": "(fn main () -> i32 0)\n"}}})
            send({"id": 2, "method": "textDocument/documentSymbol",
                  "params": {"textDocument": {"uri": uri}}})
            assert any(symbol["name"] == "main" for symbol in response(2)), "main symbol missing"
            send({"id": 3, "method": "shutdown", "params": None})
            assert response(3) is None
            send({"method": "exit", "params": None})
            process.stdin.close()
            assert process.wait(timeout=timeout) == 0, "LSP did not exit successfully"
        except Exception:
            if process.poll() is None:
                process.kill()
            process.wait(timeout=5)
            errors.seek(0, os.SEEK_END)
            errors.seek(max(0, errors.tell() - 4096))
            print(errors.read().decode(errors="replace"), file=sys.stderr)
            raise
        finally:
            selector.close()
            process.stdout.close()
            if not process.stdin.closed:
                process.stdin.close()


if __name__ == "__main__":
    try:
        timeout = float(os.environ.get("SLOPIUM_LSP_CHECK_TIMEOUT", "15"))
        if not sys.argv[1:] or not 0 < timeout <= 60:
            raise RuntimeError("a stdio command and a timeout in (0, 60] are required")
        check(sys.argv[1:], timeout)
        print("container-lsp-check: initialize, document symbol and shutdown ... ok")
    except Exception as error:
        print(f"container-lsp-check: {error}", file=sys.stderr)
        sys.exit(1)
