"""Exercise project sessions in a default desktop test build, without a team plugin."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading


class RejectPrompt(BaseHTTPRequestHandler):
    def do_POST(self):
        self.server.prompts += 1
        self.send_error(400, 'No model request expected')


if __name__ == '__main__':
    test = ('restricted_session_with_native_ipc' if sys.argv[3:] == ['--ipc']
            else 'data::project_session::tests::project_session_reuse')
    with tempfile.TemporaryDirectory() as tmp, ThreadingHTTPServer(('127.0.0.1', 0), RejectPrompt) as server:
        root = Path(tmp).resolve()
        agent = root / 'agent'
        agent.mkdir()
        server.prompts = 0
        threading.Thread(target=server.serve_forever, daemon=True).start()
        provider = {'api': 'openai-completions', 'baseUrl': f'http://127.0.0.1:{server.server_port}/v1',
                    'apiKey': 'fixture', 'models': [{'id': key, 'name': key} for key in ('fixture', 'analyst')]}
        (agent / 'models.json').write_text(json.dumps({'providers': {'fixture': provider}}))
        settings = agent / 'settings.json'
        settings.write_text(json.dumps({'defaultProvider': 'fixture', 'defaultModel': 'fixture'}))
        env = dict(PATH=os.environ['PATH'], HOME=str(root), TMPDIR=str(root),
                   RPI_WORK_CONFIG_DIR=str(root / 'config'), RPI_CODING_AGENT_DIR=str(agent),
                   PROJECT_FIXTURE_RPI=str(Path(sys.argv[2]).resolve(strict=True)))
        result = subprocess.run([str(Path(sys.argv[1]).resolve(strict=True)),
                                 test, '--exact', '--ignored'],
                                cwd=root, env=env, text=True, stdout=subprocess.PIPE, timeout=60)
        print(result.stdout)
        result.check_returncode()
        assert '1 passed' in result.stdout and server.prompts == 0
        assert json.loads(settings.read_text())['defaultModel'] == 'fixture'
        server.shutdown()
