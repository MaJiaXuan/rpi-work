"""Run the embedded extension against a real WorkrPi window and a local model fixture.

Usage: python3 tests/e2e/desktop-tools.py /absolute/work-desktop /absolute/rpi
       python3 tests/e2e/desktop-tools.py --native-browser   (macOS)
Requires a graphical session on macOS or Linux, Unix sockets and Python 3.11+.
"""

import base64
import http.client
import json
import os
import secrets
import socket
import subprocess
import sys
import tempfile
import threading
import time
import tomllib
import uuid
from contextlib import ExitStack
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


def until(probe, seconds=40):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        value = probe()
        if value:
            return value
        time.sleep(0.1)
    raise AssertionError("Timed out waiting for " + probe.__name__)


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=8)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def seed(desktop, env, project, root):
    address = str(root / "seed.sock")
    secret = secrets.token_hex(32)

    def api(route, data):
        with socket.socket(socket.AF_UNIX) as sock:
            sock.settimeout(25)
            sock.connect(address)
            connection = http.client.HTTPConnection("work-control.invalid")
            connection.sock = sock
            connection.request("POST", "/api/v1/" + route, body=json.dumps(data), headers={
                "Content-Type": "application/json", "x-rpi-node-control": secret, "x-rpi-web": "1",
            })
            response = connection.getresponse()
            body = response.read()
            assert response.status == 200, (route, response.status, body)
            return json.loads(body)

    with subprocess.Popen(
        [desktop, "--rpi-work-local-service"], cwd=project,
        env={**env, "RPI_WORK_LOCAL_CONTROL_ENDPOINT": address},
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
    ) as child:
        try:
            child.stdin.write(secret + "\n")
            child.stdin.flush()
            assert json.loads(child.stdout.readline())
            created = api("projects", {"name": "Desktop tools test", "path": str(project)})
            return api("sessions", {"projectId": created["project"]["id"]})["sessionId"]
        finally:
            child.stdin.close()
            stop(child)


class Model(BaseHTTPRequestHandler):
    def handle(self):
        try:
            super().handle()
        except (BrokenPipeError, ConnectionResetError):
            pass

    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.path == "/browser-check":
            self.server.page_visits += 1
        elif self.path in ("/ready", "/clicked", "/scrolled"):
            self.server.events.append(self.path)
            if self.path == "/scrolled":
                self.server.scrolled.set()
            self.send_response(204)
            self.end_headers()
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(b"""<!doctype html><meta name="viewport" content="width=device-width">
            <title>Browser check</title><style>*{box-sizing:border-box}body{margin:0;font:20px system-ui}
            section{height:100vh;padding:14px;background:#eff6fa;color:#19364a}section+section{background:#245142;color:white}
            button{height:48px;width:154px;border:0;border-radius:8px;background:#1c526c;color:white;font:inherit}
            </style><section><button onclick="fetch('/clicked')">Check position</button><h1>Browser check</h1></section>
            <section><h1>After scroll</h1></section><script>
            addEventListener('load',()=>fetch('/ready'));
            addEventListener('scroll',()=>{if(scrollY>100)fetch('/scrolled')},{once:true});
            </script>""")

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        tools = {item["function"]["name"] for item in body.get("tools", [])}
        if not {"desktop-tools", "desktop-docs"}.issubset(tools):
            self.send_error(400, "Bundled tools missing")
            return

        index = len(self.server.seen)
        outputs = [message for message in body["messages"] if message["role"] == "tool"]
        self.server.seen.append(outputs[-1]["content"] if outputs else None)
        if index and self.server.calls[index - 1][0] == "browser.screenshot":
            images = [part["image_url"]["url"] for message in body["messages"]
                      if isinstance(message.get("content"), list) for part in message["content"]
                      if part.get("type") == "image_url"]
            if images:
                prefix, data = images[-1].split(",", 1)
                assert prefix == "data:image/jpeg;base64"
                self.server.snapshots.append(base64.b64decode(data, validate=True))
        if index < len(self.server.calls):
            action, arguments = self.server.calls[index]
            if action == "browser.reload":
                until(lambda: self.server.events.count("/ready") >= 1)
            elif action == "browser.viewport" and arguments["mode"] == "mobile":
                until(lambda: self.server.events.count("/ready") >= 2)
            elif action == "browser.screenshot" and self.server.calls[index - 1][0] == "browser.scroll":
                self.server.scrolled.wait(timeout=3)
            delta = {"role": "assistant", "tool_calls": [{
                "index": 0, "id": f"call_{index}", "type": "function",
                "function": {"name": "desktop-tools", "arguments": json.dumps({
                    "action": action, "arguments": arguments,
                })},
            }]}
            reason = "tool_calls"
        else:
            delta = {"role": "assistant", "content": "complete"}
            reason = "stop"

        def chunk(delta, reason):
            return "data: " + json.dumps({
                "id": "fixture", "object": "chat.completion.chunk", "model": "test",
                "choices": [{"index": 0, "delta": delta, "finish_reason": reason}],
            }) + "\n\n"

        data = (chunk(delta, None) + chunk({}, reason) + "data: [DONE]\n\n").encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def check_results(server):
    shots = iter(server.snapshots)
    for (action, args), content in zip(server.calls, server.seen[1:], strict=True):
        if isinstance(content, list):
            content = "".join(part["text"] for part in content if part.get("type") == "text")
        try:
            result = json.loads(content)
        except ValueError as exc:
            raise AssertionError((action, content)) from exc
        if action == "capabilities":
            assert any(item["action"] == "mcp.add" for item in result["actions"])
        elif action == "files.open":
            assert result["path"] == "sample.txt"
        elif action == "files.tabs":
            assert "sample.txt" in result["paths"]
        elif action == "preferences.update":
            assert result["expandToolActivity"] is True and result["messageWidth"] == "narrow"
        elif action == "browser.open":
            assert result["status"] == "opened"
        elif action == "browser.reload":
            assert result["status"] == "reload_requested"
        elif action == "browser.viewport":
            assert result["mode"] == args["mode"] and result["status"] == "applied"
        elif action == "browser.screenshot":
            assert result["status"] == "captured" and 0 < result["width"] <= 390 and result["height"] > 0
            data = next(shots, b"")
            assert data.startswith(b"\xff\xd8") and data.endswith(b"\xff\xd9"), "Missing JPEG tool image"
            # The baseline JPEG SOF stores its actual height and width immediately after the precision byte.
            header = data.index(b"\xff\xc0") + 5
            assert int.from_bytes(data[header:header + 2], "big") == result["height"]
            assert int.from_bytes(data[header + 2:header + 4], "big") == result["width"]
        elif action == "browser.click":
            assert result["status"] == "clicked" and (result["x"], result["y"]) == (20, 20)
            assert "/clicked" in server.events
        elif action == "browser.scroll":
            assert result["status"] == "scroll_dispatched" and "/scrolled" in server.events
        elif action == "browser.annotate":
            assert result["status"] == ("selection_requested" if args["enabled"] else "cancelled")
        elif action == "browser.close":
            assert result["status"] == "closed" and server.page_visits >= 2
        elif action == "resources.list":
            assert result["bundled"] == ["desktop-tools"]
        elif action == "resources.install":
            assert result["status"] == "awaiting_trust"
        elif action in ("mcp.add", "mcp.update"):
            assert result == {"name": "example", "status": "saved"}
        elif action == "mcp.list":
            assert result["servers"] == [{"name": "example", "transport": "http"}]
        print("PASS", action, flush=True)
    assert len(server.snapshots) == 2 and server.snapshots[0] != server.snapshots[1], "Scroll produced identical screenshots"


def browser_fixture(stack):
    server = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    server.page_visits = 0
    server.events = []
    server.scrolled = threading.Event()
    server.snapshots = []
    stack.callback(server.server_close)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    stack.callback(server.shutdown)
    return server


def run_native_browser():
    repo = Path(__file__).resolve().parents[2]
    with tempfile.TemporaryDirectory() as directory, ExitStack() as stack:
        server = browser_fixture(stack)
        binary = Path(directory) / "verify-browser"
        subprocess.run(["xcrun", "clang", "-fobjc-arc", "-Iapps/work-desktop/src",
                        "tests/e2e/verify-browser-mac.m", "-framework", "AppKit", "-framework", "WebKit",
                        "-framework", "QuartzCore", "-framework", "CoreGraphics", "-o", binary], cwd=repo, check=True)
        fixture_key = secrets.token_hex(16)
        named_accounts = [str(uuid.uuid4()) for _ in range(2)]
        for phase in ("seed", "restore"):
            subprocess.run([binary, "apps/work-desktop/src/browser_gesture.js",
                            f"http://127.0.0.1:{server.server_port}/browser-check", fixture_key, phase, *named_accounts],
                           cwd=repo, check=True)
        assert "/clicked" in server.events and server.scrolled.wait(timeout=3), server.events


def run(desktop, rpi):
    with tempfile.TemporaryDirectory(prefix="wrdt-", dir="/tmp") as directory, ExitStack() as stack:
        root = Path(directory)
        agent, project, config, temp = (root / name for name in ("agent", "project", "config", "tmp"))
        for path in (agent, project, config, temp):
            path.mkdir(mode=0o700)
        (project / ".rpi/extensions").mkdir(parents=True)
        (project / "sample.txt").write_text("Desktop tools integration fixture")

        server = browser_fixture(stack)
        origin = f"http://127.0.0.1:{server.server_port}"
        (agent / "models.json").write_text(json.dumps({"providers": {"fixture": {
            "api": "openai-completions", "apiKey": "isolated-fixture", "baseUrl": origin + "/v1",
            "models": [{"id": "test", "input": ["text", "image"], "contextWindow": 131072, "maxTokens": 512}],
        }}}))
        (agent / "settings.json").write_text(json.dumps({
            "defaultProvider": "fixture", "defaultModel": "test", "retry": {"enabled": False},
        }))
        manifest = Path(__file__).resolve().parents[2] / "apps/work-desktop/Cargo.toml"
        version = tomllib.loads(manifest.read_text())["package"]["version"]
        (config / "changelog-seen").mkdir()
        (config / "changelog-seen" / version).touch()
        (config / "settings.json").write_text(json.dumps({
            "automaticUpdates": False, "showUpdateNotices": False,
        }))

        env = {
            key: value for key, value in os.environ.items()
            if not key.startswith(("RPI_", "WORK_"))
            and not key.upper().endswith(("_API_KEY", "_AUTH_TOKEN", "_PROXY"))
        }
        env.update(
            RPI_WORK_CONFIG_DIR=str(config), RPI_CODING_AGENT_DIR=str(agent),
            RPI_WORK_DATA_DIR=str(root / "data"), RPI_WORK_PROJECTS_ROOT=str(root),
            RPI_WORK_RPI_BIN=rpi, TMPDIR=str(temp), RPI_DISABLE_UPDATE_CHECK="1",
            RPI_OFFLINE="1", NO_PROXY="127.0.0.1,localhost",
        )
        session = seed(desktop, env, project, root)
        print("Created isolated project and session", flush=True)
        window = subprocess.Popen([desktop], env=env, cwd=project)
        stack.callback(stop, window)

        def extension():
            assert window.poll() is None
            return next((p for p in temp.glob("rpiw-*/libdesktop_tools.*")
                         if (p.parent / "desktop-tools/inbox").is_dir()), None)

        library = until(extension)
        print("Native workbench ready with embedded extension", flush=True)
        server.calls = [
            ("capabilities", {}),
            ("files.open", {"path": "sample.txt", "line": 1}),
            ("files.tabs", {}),
            ("preferences.update", {"changes": {"messageWidth": "narrow", "expandToolActivity": True}}),
            ("browser.open", {"url": origin + "/browser-check"}),
            ("browser.reload", {}),
            ("browser.viewport", {"mode": "mobile"}),
            ("browser.screenshot", {}),
            ("browser.click", {"x": 20, "y": 20}),
            ("browser.scroll", {"dy": 900}),
            ("browser.screenshot", {}),
            *([("browser.annotate", {"enabled": True}), ("browser.annotate", {"enabled": False})]
              if sys.platform == "darwin" else []),
            ("browser.viewport", {"mode": "fit"}),
            ("browser.close", {}),
            ("resources.list", {"kind": "extension"}),
            ("resources.install", {"kind": "extension", "name": "local-example", "source": str(library)}),
            ("mcp.add", {"name": "example", "url": origin + "/mcp"}),
            ("mcp.update", {"name": "example", "url": origin + "/updated"}),
            ("mcp.list", {}),
        ]
        server.seen = []
        # The caller uses the selected session ID and its own history directory.
        caller = subprocess.Popen(
            [desktop, "--mode", "rpc", "--session-id", session, "--session-dir", str(root / "test-caller"),
             "--provider", "fixture", "--model", "test"],
            env={**env, "RPI_WORK_DESKTOP_AGENT_LIBRARY": str(library)}, cwd=project,
            stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, text=True,
        )
        stack.callback(stop, caller)
        caller.stdin.write(json.dumps({"type": "prompt", "message": "Run the desktop integration checks."}) + "\n")
        caller.stdin.flush()
        stack.callback(caller.stdin.close)

        def completed():
            assert caller.poll() is None
            return len(server.seen) > len(server.calls)

        until(completed, 100)
        check_results(server)
        assert json.loads((agent / "mcp.json").read_text())["mcpServers"]["example"]["url"] == origin + "/updated"
        assert json.loads((config / "settings.json").read_text())["messageWidth"] == "narrow"


if __name__ == "__main__":
    if sys.argv[1:] == ["--native-browser"] and sys.platform == "darwin":
        run_native_browser()
    else:
        run(*(str(Path(path).resolve()) for path in sys.argv[1:]))
