"""Exercise desktop.agent.run with an isolated rpi and one loopback model."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading


class Model(BaseHTTPRequestHandler):
    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        self.server.requests.append(request)
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.end_headers()
        for delta, reason in [({'role': 'assistant'}, None), ({'content': 'panel-result'}, None), ({}, 'stop')]:
            data = {'id': 'fixture', 'object': 'chat.completion.chunk', 'model': 'fixture',
                    'choices': [{'index': 0, 'delta': delta, 'finish_reason': reason}]}
            self.wfile.write(f'data: {json.dumps(data)}\n\n'.encode())
        self.wfile.write(b'data: [DONE]\n\n')


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as tmp, ThreadingHTTPServer(('127.0.0.1', 0), Model) as server:
        root = Path(tmp).resolve()
        agent = root / 'agent'
        agent.mkdir()
        server.requests = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        provider = {'api': 'openai-completions', 'baseUrl': f'http://127.0.0.1:{server.server_port}/v1',
                    'apiKey': 'fixture', 'models': [{'id': 'fixture', 'name': 'fixture'}]}
        (agent / 'models.json').write_text(json.dumps({'providers': {'fixture': provider}}))
        (agent / 'settings.json').write_text(json.dumps({'defaultProvider': 'fixture', 'defaultModel': 'fixture'}))
        env = dict(PATH=os.environ['PATH'], HOME=str(root), TMPDIR=str(root),
                   RPI_WORK_CONFIG_DIR=str(root / 'config'), RPI_CODING_AGENT_DIR=str(agent),
                   PROJECT_FIXTURE_RPI=str(Path(sys.argv[2]).resolve(strict=True)))
        test = 'data::plugin_project::tests::agent_uses_an_empty_tool_list_and_returns_only_public_text'
        result = subprocess.run([str(Path(sys.argv[1]).resolve(strict=True)), test, '--exact', '--ignored'],
                                cwd=root, env=env, text=True, stdout=subprocess.PIPE, timeout=90)
        print(result.stdout)
        result.check_returncode()
        assert '1 passed' in result.stdout and len(server.requests) == 1
        assert not server.requests[0].get('tools')
        assert 'panel-fixture' in str(server.requests[0]['messages'][-1]['content'])
        server.shutdown()
