#!/usr/bin/env python3
"""Verify App reply context against a local recording provider.

Usage: python3 tests/e2e/app-reply-context.py /path/to/rpi /path/to/desktop-extension [--shared-host]
"""
import base64
import http.server
import json
import os
import pathlib
import queue
import shutil
import struct
import subprocess
import sys
import tempfile
import threading
import time
import zlib


def sample_image():
    def chunk(tag, payload):
        return struct.pack(">I", len(payload)) + tag + payload + struct.pack(">I", zlib.crc32(tag + payload))

    png = bytes.fromhex("89504e470d0a1a0a")
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 2, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(bytes([0, 255, 0, 0])))
    png += chunk(b"IEND", b"")
    return {"type": "image", "mimeType": "image/png", "data": base64.b64encode(png).decode()}


def check(runtime, extension, shared_host=False):
    requests = queue.Queue()
    replies = queue.Queue()

    class Provider(http.server.BaseHTTPRequestHandler):
        def do_POST(self):
            requests.put(json.loads(self.rfile.read(int(self.headers["Content-Length"]))))
            frame = {"choices": [{"index": 0, "delta": {"content": "ok"}, "finish_reason": "stop"}]}
            body = f"data: {json.dumps(frame)}\n\ndata: [DONE]\n\n".encode()
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_):
            pass

    # macOS Unix sockets require a short absolute path. The fixture files are small.
    temp_dir = "/tmp" if shared_host and sys.platform == "darwin" else None
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server, tempfile.TemporaryDirectory(dir=temp_dir) as tmp:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        root = pathlib.Path(tmp)
        for name in ("project", "agent", "home", "sessions"):
            (root / name).mkdir()
        (root / "project/.rpi/extensions").mkdir(parents=True)
        (root / "agent/models.json").write_text(json.dumps({"providers": {"fixture": {
            "api": "openai-completions", "baseUrl": f"http://127.0.0.1:{server.server_port}/v1",
            "apiKey": "synthetic-test-key", "models": [{"id": "test", "input": ["text", "image"], "contextWindow": 131072, "maxTokens": 256}],
        }}}))
        env = {key: os.environ[key] for key in ("PATH", "SystemRoot", "WINDIR") if key in os.environ}
        env.update(HOME=str(root / "home"), USERPROFILE=str(root / "home"),
                   RPI_CODING_AGENT_DIR=str(root / "agent"), RPI_CODING_AGENT_SESSION_DIR=str(root / "sessions"))
        if shared_host:
            extensions = root / "extensions"
            extensions.mkdir()
            shutil.copyfile(extension, extensions / pathlib.Path(extension).name)
            env["RPI_EXTENSIONS_DIR"] = str(extensions)
            (root / "agent/host.json").write_text('{"areas":{"work":{"idleTimeoutSeconds":1}}}')
            client_args = ["--host=work"]
        else:
            client_args = ["--offline", "--no-context-files", "--no-skills", "--extension", extension,
                           "--tools", "read,desktop-docs,desktop-tools"]
        with subprocess.Popen([
            runtime, "--provider", "fixture", "--model", "test", "--mode", "rpc", *client_args,
        ], cwd=root / "project", env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as rpc:
            def read():
                for line in rpc.stdout:
                    if line.strip():
                        replies.put(json.loads(line))
                replies.put(None)

            threading.Thread(target=read, daemon=True).start()

            def wait(predicate):
                deadline = time.monotonic() + 20
                while True:
                    event = replies.get(timeout=max(0, deadline - time.monotonic()))
                    assert event is not None, "RPC process closed before the expected event"
                    if predicate(event):
                        return event

            def submit(**request):
                rpc.stdin.write(json.dumps(request) + "\n")
                rpc.stdin.flush()
                event = wait(lambda event: event.get("id") == request["id"] and event.get("type") == "response")
                assert event["success"], event
                return event["data"]

            def verify_request(hint=None):
                request = requests.get(timeout=15)
                names = {tool["function"]["name"] for tool in request["tools"]}
                assert {"read", "desktop-docs", "desktop-tools"} <= names, names
                assert not names & {"app-docs", "app-tools"}, names
                messages = str(request["messages"])
                if hint:
                    assert messages.count(hint) == 1, messages
                else:
                    assert "[Client context for this reply]" not in messages, messages
                return messages

            try:
                ready = wait(lambda event: event.get("type") == "ready")
                assert ready["replyContextVersion"] == 1
                submit(type="prompt", id="app", contentBlocks=[{"type": "text", "text": "Mobile message"}, sample_image()], replyContext="Mobile hint")
                assert "data:image/png;base64," in verify_request("Mobile hint")
                wait(lambda event: event.get("type") == "agent_settled")
                if "get_queue" in ready["supportedCommands"]:
                    submit(type="queue_message", id="queued", message="Queued mobile message", deliverAs="followUp", replyContext="Queued hint")
                    item = submit(type="get_queue", id="get")["items"][0]
                    assert item["message"]["replyContext"] == "Queued hint", item
                    assert item["message"]["content"] == "Queued mobile message", item
                submit(type="prompt", id="desktop", message="Desktop message")
                verify_request()
                if "get_queue" in ready["supportedCommands"]:
                    assert "Mobile hint" not in verify_request("Queued hint")
                wait(lambda event: event.get("type") == "agent_settled")
                submit(type="prompt", id="desktop-2", message="Next desktop message")
                verify_request()
                wait(lambda event: event.get("type") == "agent_settled")
            finally:
                rpc.terminate()
                server.shutdown()
    print("Verified App reply context, queued messages and independent desktop turns.")


if __name__ == "__main__":
    args = sys.argv[1:]
    shared_host = "--shared-host" in args
    if shared_host:
        args.remove("--shared-host")
    if len(args) != 2:
        sys.exit(__doc__)
    check(*(os.path.abspath(arg) for arg in args), shared_host=shared_host)
