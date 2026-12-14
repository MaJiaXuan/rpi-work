"""Run the desktop's ignored real_worktree_sessions test with loopback-only provider settings.
Pass a built work-desktop test executable and an absolute rpi binary as arguments.
"""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import threading
import time

calls = []
parallel = threading.Barrier(2, timeout=12)


class Model(BaseHTTPRequestHandler):
    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        task = str(req['messages'][-1]['content'])
        calls.append(task)
        if '[rpi-agent-flow/review/' in task:
            assert not req.get('tools'), 'coordinator received tools'
            if 'followup-result' in task:
                report = json.dumps({'summary': 'all clear'})
            elif 'review-result' in task:
                report = json.dumps({'summary': 'consider follow-up', 'next': {'role': 'followup', 'task': 'followup-task', 'deps': [3]}})
            else:
                assert 'Clarify acceptance?' in task and 'beta-result' in task
                report = json.dumps({'summary': 'answer needed', 'replies': [{'worker': 1, 'text': 'answer-fixture'}]})
        elif 'followup-task' in task:
            report = 'followup-result'
        elif 'uncertain-task' in task:
            report = 'uncertain-result'
        elif 'resume-task' in task:
            assert 'beta-result' in task
            report = 'resume-result'
        elif 'extra-task' in task or 'steer-fixture' in task:
            report = 'extra-result'
        elif 'answer-fixture' in task:
            report = 'alpha-result'
        elif 'review-task' in task:
            if 'alpha-result' not in task or 'beta-result' not in task:
                self.send_error(400, 'missing worker report')
                return
            report = 'review-result'
        else:
            parallel.wait()
            report = 'QUESTION: Clarify acceptance?' if 'alpha-task' in task else 'beta-result'
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.end_headers()
        prefix = ' ' if report.startswith('{') else 'QUESTION: ' if report.startswith('QUESTION:') else 'working '
        chunks = [({'role': 'assistant'}, None), ({'content': prefix}, None)]
        if 'extra-task' in task:
            # Keep the provider busy while the native host coalesces small deltas.
            chunks.extend([({'content': '... '}, None)] * 60)
        chunks.extend([({'content': report.removeprefix('QUESTION: ')}, None), ({}, 'stop')])
        try:
            for delta, reason in chunks:
                data = {'id': 'fixture', 'object': 'chat.completion.chunk', 'model': 'fixture',
                        'choices': [{'index': 0, 'delta': delta, 'finish_reason': reason}]}
                self.wfile.write(f'data: {json.dumps(data)}\n\n'.encode())
                self.wfile.flush()
                if delta.get('content') == '... ':
                    time.sleep(.08)
                elif delta.get('content') == prefix:
                    time.sleep(.35)
            self.wfile.write(b'data: [DONE]\n\n')
        except (BrokenPipeError, ConnectionResetError):
            if 'extra-task' not in task:
                raise


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as tmp, ThreadingHTTPServer(('127.0.0.1', 0), Model) as server:
        root = Path(tmp).resolve()
        agent = root / 'agent'
        agent.mkdir()
        threading.Thread(target=server.serve_forever,daemon=True).start()
        provider = {'api':'openai-completions','baseUrl':f'http://127.0.0.1:{server.server_port}/v1',
                    'apiKey':'fixture','models':[{'id':'fixture','name':'fixture'}]}
        (agent/'models.json').write_text(json.dumps({'providers':{'fixture':provider}}))
        (agent/'settings.json').write_text(json.dumps({'defaultProvider':'fixture','defaultModel':'fixture'}))
        env = dict(PATH=os.environ['PATH'], HOME=str(root), TMPDIR=str(root),
                   RPI_WORK_CONFIG_DIR=str(root/'config'),RPI_CODING_AGENT_DIR=str(agent),FLOW_FIXTURE_RPI=str(Path(sys.argv[2]).resolve(strict=True)))
        subprocess.run([str(Path(sys.argv[1]).resolve(strict=True)), 'data::agent_flow::tests::real_worktree_sessions',
                        '--exact','--ignored','--nocapture'],cwd=root,env=env,check=True,timeout=75)
        calls.clear()
        subprocess.run([str(Path(sys.argv[1]).resolve(strict=True)), 'data::agent_flow::tests::restart_worktree_sessions',
                        '--exact','--ignored','--nocapture'],cwd=root,env=env,check=True,timeout=45)
        assert len(calls) == 4, 'restart must dispatch only the one waiting task'
        calls.clear()
        subprocess.run([str(Path(sys.argv[1]).resolve(strict=True)), 'data::agent_flow::tests::coordinator_rounds',
                        '--exact','--ignored','--nocapture'],cwd=root,env=env,check=True,timeout=75)
        assert sum('[rpi-agent-flow/review/' in task for task in calls) == 3
        assert len(calls) == 9, 'six worker prompts and three reviews'
        server.shutdown()
