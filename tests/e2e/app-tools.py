#!/usr/bin/env python3
"""Verify mixed-client tool selection against a local recording provider.

Usage: python3 tests/e2e/app-tools.py /path/to/rpi /path/to/desktop-extension [--shared-host]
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
import uuid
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
    tool_calls = queue.Queue()

    class Provider(http.server.BaseHTTPRequestHandler):
        def do_POST(self):
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            requests.put(request)
            latest = request["messages"][-1]
            if latest["role"] == "user" and "Queued mobile turn" in str(latest["content"]):
                call = ("app-tools", {"action": "capabilities"})
            else:
                try:
                    call = tool_calls.get_nowait()
                except queue.Empty:
                    call = None
            if call is None:
                choice = {"delta": {"content": "ok"}, "finish_reason": "stop"}
            else:
                name, arguments = call
                choice = {"delta": {"tool_calls": [{
                    "index": 0, "id": f"call_{uuid.uuid4().hex}", "type": "function",
                    "function": {"name": name, "arguments": json.dumps(arguments)},
                }]}, "finish_reason": "tool_calls"}
            frame = {"choices": [{"index": 0, **choice}]}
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
        (root / "project/guide.md").write_text("title\nbody\n")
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
                           "--tools", "read,desktop-docs,desktop-tools,app-docs,app-tools"]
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

            def tools_for(app):
                request = requests.get(timeout=15)
                names = {tool["function"]["name"] for tool in request["tools"]}
                app_tools = {"app-docs", "app-tools"}
                desktop_tools = {"desktop-docs", "desktop-tools"}
                assert "read" in names, names
                assert names & (app_tools | desktop_tools) == (app_tools if app else desktop_tools), names
                system = [message["content"] for message in request["messages"] if message["role"] == "system"]
                assert ("<rpi_work_app>" if app else "<rpi_work_desktop>") in str(system)
                assert ("<rpi_work_desktop>" if app else "<rpi_work_app>") not in str(system)
                return request

            def tool_outputs(request):
                return [str(message["content"]) for message in request["messages"] if message["role"] == "tool"]

            try:
                ready = wait(lambda event: event.get("type") == "ready")
                assert ready["clientSurfaceVersion"] == 1
                assert ready["clientVersion"] is True
                tool_calls.put(("app-tools", {"action": "files.resolve", "arguments": {"path": "guide.md", "line": 2}}))
                tool_calls.put(("app-tools", {"action": "sessions.resolve"}))
                submit(type="prompt", id="app", contentBlocks=[{"type": "text", "text": "Mobile turn"}, sample_image()], clientSurface="app", clientVersion="0.1.67")
                image_request = tools_for(app=True)
                assert "data:image/png;base64," in str(image_request["messages"])
                result = tools_for(app=True)
                assert any("guide.md#L2" in content for content in tool_outputs(result)), result
                result = tools_for(app=True)
                assert any("workrpi://session/" in content for content in tool_outputs(result)), result
                wait(lambda event: event.get("type") == "agent_settled")
                submit(type="queue_message", id="queued", message="Queued mobile turn", deliverAs="followUp", clientSurface="app", clientVersion="0.1.68")
                pending = submit(type="get_queue", id="get")["items"]
                assert pending[0]["message"]["clientSurface"] == "app", pending
                assert pending[0]["message"]["clientVersion"] == "0.1.68", pending
                submit(type="prompt", id="desktop", message="Desktop turn")
                tools_for(app=False)
                tools_for(app=True)
                queued_outputs = tool_outputs(tools_for(app=True))
                assert any("0.1.68" in content and "sessionLinks" in content for content in queued_outputs), queued_outputs
                wait(lambda event: event.get("type") == "agent_settled")
                tool_calls.put(("app-tools", {"action": "capabilities"}))
                submit(type="prompt", id="app-version", message="Read this version", clientSurface="app", clientVersion="0.1.69")
                tools_for(app=True)
                outputs = tool_outputs(tools_for(app=True))
                assert any("0.1.69" in content and "markdownPreview" in content for content in outputs), outputs
                wait(lambda event: event.get("type") == "agent_settled")
                tool_calls.put(("app-docs", {}))
                submit(type="prompt", id="desktop-2", message="Next desktop turn")
                tools_for(app=False)
                blocked = tools_for(app=False)
                assert any(
                    "Tool app-docs not found" in str(message["content"])
                    for message in blocked["messages"] if message["role"] == "tool"
                ), blocked["messages"]
                wait(lambda event: event.get("type") == "agent_settled")
            finally:
                rpc.terminate()
                server.shutdown()
    print("Verified App, queued App, and desktop tool sets in one native session.")


if __name__ == "__main__":
    args = sys.argv[1:]
    shared_host = "--shared-host" in args
    if shared_host:
        args.remove("--shared-host")
    if len(args) != 2:
        sys.exit(__doc__)
    check(*(os.path.abspath(arg) for arg in args), shared_host=shared_host)
