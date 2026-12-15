"""Run the embedded extension against a real WorkrPi window and a local model fixture.

Usage: python3 tests/e2e/desktop-tools.py [--browser-only] /absolute/work-desktop /absolute/rpi
       python3 tests/e2e/desktop-tools.py --native-browser   (macOS)
Requires a graphical session on macOS, Windows or Linux and Python 3.11+.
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
from contextlib import ExitStack, contextmanager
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


@contextmanager
def control_channel(address):
    if os.name == "nt":
        # The local service accepts HTTP over a byte-mode named pipe on Windows.
        with open(address, "r+b", buffering=0) as pipe:
            class PipeSocket:
                def sendall(self, data):
                    if pipe.write(data) != len(data):
                        raise OSError("Incomplete local service request")

                def makefile(self, mode):
                    return pipe

            yield PipeSocket()
    else:
        with socket.socket(socket.AF_UNIX) as sock:
            sock.settimeout(25)
            sock.connect(address)
            yield sock


def seed(desktop, env, project, root):
    address = rf"\\.\pipe\workrpi-{uuid.uuid4()}" if os.name == "nt" else str(root / "seed.sock")
    secret = secrets.token_hex(32)

    def api(route, data):
        with control_channel(address) as sock:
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
            ready = child.stdout.readline()
            assert ready and json.loads(ready), "Local service did not start"
            created = api("projects", {"name": "Desktop tools test", "path": str(project)})
            return api("sessions", {"projectId": created["project"]["id"]})["sessionId"]
        finally:
            child.stdin.close()
            stop(child)


FORM = b"""<!doctype html><meta name="viewport" content="width=device-width"><title>Tools</title>
    <form id="form"><input id="field" required><br>
    <select id="choice"><option value="a">A<option value="b">B</select>
    <input id="check" type="checkbox"><button id="apply" type="button">Apply</button></form>
    <a href="/next" id="download">Download</a><div id="result">Empty</div><div style="height:1800px"></div><div id="end">End</div>
    <script>
    console.error('fixture error');
    const find = id => document.getElementById(id);
    find('apply').onclick = () => find('result').textContent = 'Clicked';
    find('form').onsubmit = event => {
        event.preventDefault();
        if (find('result').textContent === 'Clicked' && find('field').value === 'Example'
            && find('choice').value === 'b' && find('check').checked) {
            find('result').textContent = 'Submitted';
        }
    };
    </script>"""


class Model(BaseHTTPRequestHandler):
    def handle(self):
        try:
            super().handle()
        except (BrokenPipeError, ConnectionResetError):
            pass

    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.path in ("/form", "/next"):
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.end_headers()
            self.wfile.write(b"""<!doctype html><title>Tools</title><h2 id="next">Next</h2>"""
                             if self.path == "/next" else FORM)
            return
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
        result = previous = None
        outputs = [message for message in body["messages"] if message["role"] == "tool"]
        content = outputs[-1]["content"] if outputs else None
        # Resolve runtime-generated IDs from the same tool replies a model receives.
        if index:
            previous = self.server.calls[index - 1][0]
            try:
                result = tool_result(content)
                if previous == "browser.list":
                    self.server.first_tab = result["active"]
                elif previous == "browser.create_profile":
                    self.server.profile = result["profile"]
            except (KeyError, TypeError, ValueError):
                self.server.failure = (index, previous, content)
                self.send_error(400, "Invalid tool reply")
                return
        if previous == "browser.screenshot":
            images = [part["image_url"]["url"] for message in body["messages"]
                      if isinstance(message.get("content"), list) for part in message["content"]
                      if part.get("type") == "image_url"]
            if images:
                prefix, data = images[-1].split(",", 1)
                assert prefix == "data:image/jpeg;base64"
                self.server.snapshots.append(base64.b64decode(data, validate=True))
        self.server.seen.append(result)
        if index < len(self.server.calls):
            action, arguments = self.server.calls[index]
            if callable(arguments):
                arguments = arguments()
                self.server.calls[index] = (action, arguments)
            if action == "browser.info":
                # Let WebKit attach after navigation or a layout change before querying geometry.
                time.sleep(1)
            if action == "browser.reload":
                time.sleep(1)
            if os.environ.get("WORK_TEST_PROGRESS"):
                print(index, action, result.get("ready") if previous == "browser.info" else "", flush=True)
            if action == "browser.download_status":
                until(lambda: list((self.server.project / "downloads").glob("*.bin")), 15)
            elif action == "browser.reload":
                until(lambda: self.server.events.count("/ready") >= 1)
            elif action == "browser.viewport" and arguments["mode"] == "mobile":
                until(lambda: self.server.events.count("/ready") >= 2)
            elif action == "browser.screenshot" and previous == "browser.scroll":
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


EXPECTED_STATUS = {
    "commands.run": "dispatched", "settings.open": "opened", "settings.close": "closed",
    "sessions.open": "selected", "files.save": "unchanged", "files.close": "close_requested",
    "git.open": "opened", "changes.open": "opened", "browser.navigate": "navigation_requested",
    "browser.back": "navigation_requested", "browser.forward": "navigation_requested",
    "browser.wait_for": "visible", "browser.focus": "focused", "browser.fill": "filled",
    "browser.select_option": "selected", "browser.set_checked": "checked",
    "browser.click_element": "clicked", "browser.submit": "submit_requested",
    "browser.scroll_into_view": "scrolled_into_view", "browser.upload_status": "idle",
    "browser.press": "press_dispatched", "browser.hover": "hover_dispatched", "browser.download": "pending",
}


def tool_result(content):
    if isinstance(content, list):
        content = "".join(part["text"] for part in content if part.get("type") == "text")
    return json.loads(content)


def check_results(server):
    shots = iter(server.snapshots)
    for (action, args), result in zip(server.calls, server.seen[1:], strict=True):
        if action in EXPECTED_STATUS:
            assert result["status"] == EXPECTED_STATUS[action], (action, result)
        elif action == "workspace.state":
            assert result["session"] == server.session and result["project"]
        elif action == "projects.list":
            assert any(p["name"] == "Desktop tools test" for p in result["projects"])
        elif action == "sessions.list":
            assert any(s["id"] == server.session for s in result["sessions"])
        elif action == "preferences.get":
            assert result["messageWidth"] == "narrow" and result["expandToolActivity"] is True
        elif action == "browser.info":
            assert result["visible"] and isinstance(result["ready"], bool), result
            if result["ready"] and result["url"] and result["url"].endswith("/form"):
                server.saw_ready_form = True
        elif action == "browser.permissions":
            assert getattr(server, "saw_ready_form", False)
            assert not result["paused"] and result["uploadGrant"] is None
            assert "browser.upload_file" in result["enabled"]
        elif action == "browser.download_status":
            assert result["status"] == "saved", result
            saved = server.project / result["path"]
            assert saved.parent == server.project / "downloads"
            assert saved.stat().st_size == result["bytes"] and b'id="next"' in saved.read_bytes()
        elif action == "browser.elements":
            assert any(e["role"] == "textbox" and e["selector"] for e in result["elements"]), result
        elif action == "browser.read_text":
            assert result["text"] == {"#result": "Submitted", "#end": "End"}[args["selector"]], result
        elif action == "browser.console_errors":
            assert any(e["message"] == "fixture error" for e in result["errors"]), result
        elif action == "browser.create_profile":
            assert result["name"] == args["name"] and result["profile"] != "default"
        elif action == "browser.tile":
            assert result["count"] == len(set(result["profiles"])) == args["count"]
            expected = [server.profile, "default"] if args["count"] == 2 else ["default"]
            assert result["profiles"] == expected, result
        elif action == "browser.select":
            assert result["id"] == server.first_tab and result["status"] == "selected"
        elif action == "browser.list":
            assert len(result["tabs"]) == 1 and result["active"] == result["tabs"][0]
        elif action == "browser.profiles":
            assert "default" in result["profiles"]
        elif action == "resources.status":
            assert not result["pending"]
        elif action == "capabilities":
            available = {item["action"] for item in result["actions"]}
            assert {action for action, _ in server.calls} <= available
            sections = [section["id"] for section in result["settings"]]
            assert sections[sections.index("settings-configuration") + 1] == "settings-agents"
            assert "settings-feature-entries" not in sections
            assert {"settings-desktop-tools", "settings-chat-integrations"} <= set(sections)
        elif action == "sessions.info":
            assert result["id"] == server.session and result["projectId"] and not result["archived"]
        elif action == "plugins.panels":
            assert any(p["plugin"] == "review-workbench-panel" and p["panel"] == "review-guide"
                       and p["scope"] == "project" for p in result["panels"])
        elif action == "plugins.permissions":
            assert result["enabled"] and result["grants"] == [] and "source" not in result
        elif action in ("plugins.open_panel", "sessions.resources"):
            assert result["status"] == "open_requested"
        elif action == "files.list":
            assert any(e["path"] == "sample.txt" for e in result["entries"])
            assert not any(e["path"] in (".git", ".rpi") for e in result["entries"])
        elif action == "files.search":
            assert any(h["path"] == "sample.txt" for h in result["hits"])
        elif action == "files.resolve":
            linked = args["path"] != "sample.txt"
            assert result["linkPath"] == args["path"] + ":1" and result["worktree"] == linked, result
            assert result["path"] == "sample.txt" and result["absolutePath"].endswith("/sample.txt"), result
        elif action == "files.read":
            assert result["content"].endswith("fixture updated") and result["nextOffset"] is None
        elif action == "git.status":
            assert any(f["path"] == "sample.txt" and f["unstaged"] for f in result["files"])
        elif action == "git.diff":
            assert "+Desktop tools integration fixture updated" in result["content"]
        elif action == "git.history":
            assert result["entries"][0]["commit"]["subject"] == "Desktop fixture"
        elif action == "files.open_history":
            assert result["status"] == "open_requested" and result["compare"]
        elif action == "files.open":
            assert result["path"] == "sample.txt" and result["linkPath"] == args["path"] + ":1", result
            assert result["status"] == "open_requested", result
        elif action == "files.tabs":
            assert "sample.txt" in result["paths"]
        elif action == "preferences.update":
            assert result["expandToolActivity"] is True and result["messageWidth"] == "narrow"
        elif action == "browser.open":
            assert result["status"] == "opened" and result["profile"] == args.get("profile", "default")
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
        else:
            raise AssertionError(("Missing check", action))
        print("PASS", action, flush=True)
    if any(name == "browser.screenshot" for name, _ in server.calls):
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


def run(desktop, rpi, *, browser_only=False, project_only=False):
    with tempfile.TemporaryDirectory(prefix="wrdt-") as directory, ExitStack() as stack:
        root = Path(directory).resolve()
        agent, project, config, temp = (root / name for name in ("agent", "project", "config", "tmp"))
        for path in (agent, project, config, temp):
            path.mkdir(mode=0o700)
        (project / ".rpi/extensions").mkdir(parents=True)
        (project / "sample.txt").write_text("Desktop tools integration fixture")
        def git(*args):
            subprocess.run(["git", "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
                            "-c", "commit.gpgsign=false", *args], cwd=project, check=True)
        git("init", "-q")
        git("add", "sample.txt")
        git("commit", "-qm", "Desktop fixture")
        checkout = root / "linked checkout"
        git("worktree", "add", "--detach", str(checkout))
        other = (checkout / "sample.txt").as_posix()
        (project / "sample.txt").write_text("Desktop tools integration fixture updated")

        server = browser_fixture(stack)
        server.project = project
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
        # The fixture uses an existing declarative tab without granting any host actions.
        panel = manifest.parents[2] / "examples/work-plugin-rich-panel/plugin.json"
        (config / "gpui-plugin-archives-v2.json").write_text(json.dumps({"records": [{
            "manifest": json.loads(panel.read_text()), "enabled": True, "sha256": "a" * 64,
        }]}))
        (config / "changelog-seen").mkdir()
        (config / "changelog-seen" / version).touch()
        # Use a one-shot caller. A persistent Host can outlive the fixture and
        # its secondary socket exceeds SUN_LEN under standard macOS TMPDIRs.
        (config / "gpui-host.json").write_text(json.dumps({"enabled": False}))
        (config / "settings.json").write_text(json.dumps({
            "automaticUpdates": False, "showUpdateNotices": False,
            "featureEntries": {"chatIntegrations": False, "goal": True},
        }))

        env = {
            key: value for key, value in os.environ.items()
            if not key.startswith(("RPI_", "WORK_"))
            and not key.upper().endswith(("_API_KEY", "_AUTH_TOKEN", "_PROXY"))
        }
        env.update(
            # Messaging profiles resolve USERPROFILE before HOME, independently of the model directory.
            USERPROFILE=str(root),
            RPI_WORK_HOME=str(root / "work"), RPI_WORK_CONFIG_DIR=str(config), RPI_CODING_AGENT_DIR=str(agent),
            RPI_WORK_DATA_DIR=str(root / "data"), RPI_WORK_PROJECTS_ROOT=str(root),
            RPI_WORK_RPI_BIN=rpi, TMPDIR=str(temp), TEMP=str(temp), TMP=str(temp),
            RPI_NODE_EASYTIER="0", RPI_DISABLE_UPDATE_CHECK="1",
            RPI_OFFLINE="1", NO_PROXY="127.0.0.1,localhost",
        )
        session = seed(desktop, env, project, root)
        print("Created isolated project and session", flush=True)
        window = subprocess.Popen([desktop], env=env, cwd=project)
        stack.callback(stop, window)

        def extension():
            assert window.poll() is None
            library = "desktop_tools.dll" if os.name == "nt" else "libdesktop_tools.*"
            return next((p for p in temp.glob(f"rpiw-*/{library}")
                         if (p.parent / "desktop-tools/inbox").is_dir()), None)

        library = until(extension)
        print("Native workbench ready with embedded extension", flush=True)
        server.session = session
        server.calls = [
            ("capabilities", {}),
            ("workspace.state", {}),
            ("projects.list", {}),
            ("sessions.list", {}),
            ("sessions.info", {}),
            ("plugins.panels", {}),
            ("plugins.permissions", {"id": "review-workbench-panel"}),
            ("plugins.open_panel", {"plugin": "review-workbench-panel", "panel": "review-guide"}),
            ("sessions.resources", {}),
            ("settings.close", {}),
            ("files.list", {}),
            ("files.search", {"query": "integration fixture"}),
            ("files.search", {"query": "sample", "mode": "fileName"}),
            ("files.resolve", {"path": "sample.txt", "line": 1}),
            ("files.resolve", {"path": other, "line": 1}),
            ("files.open", {"path": other, "line": 1}),
            ("files.read", {"path": "sample.txt", "offset": 0}),
            ("git.status", {}),
            ("git.diff", {"path": "sample.txt", "staged": False}),
            ("git.history", {"path": "sample.txt"}),
            ("files.open_history", {"path": "sample.txt", "compare": True}),
            ("sessions.open", {"id": session}),
            ("commands.run", {"id": "workbench.settings.open"}),
            ("settings.open", {"section": "settings-appearance"}),
            ("settings.open", {"section": "settings-agents"}),
            ("settings.open", {"section": "settings-desktop-tools"}),
            ("settings.open", {"section": "settings-chat-integrations"}),
            ("settings.open", {"section": "settings-general"}),
            ("settings.close", {}),
            ("files.open", {"path": "sample.txt", "line": 1}),
            ("files.tabs", {}),
            ("preferences.update", {"changes": {"messageWidth": "narrow", "expandToolActivity": True}}),
            ("preferences.get", {}),
            ("files.save", {}),
            ("files.close", {}),
            ("changes.open", {}),
            ("git.open", {}),
            ("browser.open", {"url": origin + "/browser-check"}),
            ("browser.list", {}),
            ("browser.profiles", {}),
            ("browser.info", {}),
            ("browser.reload", {}),
            ("browser.viewport", {"mode": "mobile"}),
            ("browser.info", {}),
            ("browser.wait_for", {"selector": "button", "timeout_ms": 10000}),
            ("browser.screenshot", {}),
            ("browser.click", {"x": 20, "y": 20}),
            ("browser.scroll", {"dy": 900}),
            ("browser.screenshot", {}),
            *([("browser.annotate", {"enabled": True}), ("browser.annotate", {"enabled": False})]
              if sys.platform == "darwin" else []),
            ("browser.viewport", {"mode": "fit"}),
            ("browser.navigate", {"url": origin + "/form"}),
            ("browser.info", {}),
            ("browser.wait_for", {"selector": "#field"}),
            ("browser.info", {}),
            ("browser.permissions", {}),
            ("browser.press", {"selector": "#field", "key": "Shift+Tab"}),
            ("browser.hover", {"selector": "#apply"}),
            ("browser.download", {"selector": "#download"}),
            ("browser.download_status", {}),
            ("browser.upload_status", {}),
            ("browser.elements", {}),
            ("browser.console_errors", {}),
            ("browser.focus", {"selector": "#field"}),
            ("browser.fill", {"selector": "#field", "text": "Example"}),
            ("browser.select_option", {"selector": "#choice", "value": "b"}),
            ("browser.set_checked", {"selector": "#check", "checked": True}),
            ("browser.click_element", {"selector": "#apply"}),
            ("browser.submit", {"selector": "#form"}),
            ("browser.read_text", {"selector": "#result"}),
            ("browser.scroll_into_view", {"selector": "#end"}),
            ("browser.read_text", {"selector": "#end"}),
            ("browser.scroll_into_view", {"selector": "#field"}),
            ("browser.navigate", {"url": origin + "/next"}),
            ("browser.info", {}),
            ("browser.wait_for", {"selector": "#next"}),
            ("browser.back", {}),
            ("browser.info", {}),
            ("browser.wait_for", {"selector": "#field"}),
            ("browser.forward", {}),
            ("browser.info", {}),
            ("browser.wait_for", {"selector": "#next"}),
            ("browser.create_profile", {"name": "Test account"}),
            ("browser.open", lambda: {"url": origin + "/form", "profile": server.profile}),
            ("browser.info", {}),
            ("browser.wait_for", {"selector": "#field", "timeout_ms": 10000}),
            ("browser.tile", {"count": 2}),
            ("browser.select", lambda: {"id": server.first_tab}),
            ("browser.info", {}),
            ("browser.wait_for", {"selector": "#next"}),
            ("browser.tile", {"count": 1}),
            ("browser.close", {}),
            ("browser.close", {}),
            ("resources.status", {}),
            ("resources.list", {"kind": "extension"}),
            ("resources.install", {"kind": "extension", "name": "local-example", "source": str(library)}),
            ("mcp.add", {"name": "example", "url": origin + "/mcp"}),
            ("mcp.update", {"name": "example", "url": origin + "/updated"}),
            ("mcp.list", {}),
        ]
        if browser_only:
            # The library is unpacked before the native workbench's first layout.
            # The full suite spends this time on settings and project checks.
            time.sleep(2)
            server.calls = [call for call in server.calls
                            if call[0] == "capabilities" or call[0].startswith("browser.")]
        if project_only:
            server.calls = server.calls[:server.calls.index(("git.open", {})) + 1]
        server.seen = []
        server.failure = None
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
            assert server.failure is None, server.failure
            assert window.poll() is None, "Workbench exited during tool dispatch"
            assert caller.poll() is None, f"Caller exited after {len(server.seen)} calls"
            return len(server.seen) > len(server.calls)

        until(completed, 100)
        check_results(server)
        if not browser_only and not project_only:
            assert json.loads((agent / "mcp.json").read_text())["mcpServers"]["example"]["url"] == origin + "/updated"
            assert json.loads((config / "settings.json").read_text())["messageWidth"] == "narrow"
        print(f"PASS {len(server.calls)} calls across {len({name for name, _ in server.calls})} actions")


if __name__ == "__main__":
    if sys.argv[1:] == ["--native-browser"] and sys.platform == "darwin":
        run_native_browser()
    else:
        browser_only = sys.argv[1:2] == ["--browser-only"]
        project_only = sys.argv[1:2] == ["--project-only"]
        paths = sys.argv[2:] if browser_only or project_only else sys.argv[1:]
        run(*(str(Path(path).resolve()) for path in paths), browser_only=browser_only, project_only=project_only)
