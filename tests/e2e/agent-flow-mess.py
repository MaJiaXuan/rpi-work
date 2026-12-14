"""Exercise the real Mess A2A adapter and desktop batch on loopback only.
Usage: python3 tests/e2e/agent-flow-mess.py <desktop-test-bin> <rpi> <rpi-mess>
"""
import contextlib
import http.client
import json
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import threading
import time
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile
from urllib.parse import urlsplit


@contextlib.contextmanager
def serve(binary, env, listen='127.0.0.1:0', *extra):
    proc = subprocess.Popen([binary, 'serve', '--listen', listen, *extra], env=env,
                            stdout=subprocess.PIPE, text=True)
    try:
        line = proc.stdout.readline()
        assert line, 'Mess failed to start'
        yield json.loads(line)
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait()


class Model(BaseHTTPRequestHandler):
    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        text = str(request['messages'][-1]['content'])
        assert not request.get('tools')
        self.server.calls.append(text)
        result = 'Reviewed fixture' if 'Incoming room task: Review the public fixture' in text else 'Ready'
        if 'peer-question-fixture' in text:
            assert '#1 reviewer' in text
            result = 'QUESTION: #1 Which format?'
        elif 'Which format?' in text:
            result = 'Use JSON'
        elif 'Use JSON' in text:
            result = 'Implemented JSON'
        for marker, reply in [('auto-start','QUESTION: #1\nround-one'),
                              ('round-one','ANSWER: first-reply'),
                              ('first-reply','QUESTION: #1 round-two'),
                              ('round-two','ANSWER: second-reply'),
                              ('second-reply','QUESTION: #1 round-three'),
                              ('round-three','ANSWER: third-reply'),
                              ('third-reply','QUESTION: #1 round-three'),
                              ('pause-start','QUESTION: #1 slow-helper'),
                              ('slow-helper','ANSWER: paused-reply')]:
            if marker in text:
                if marker == 'slow-helper':
                    time.sleep(1)
                result = reply
                break
        self.send_response(200)
        self.send_header('Content-Type','text/event-stream')
        self.end_headers()
        for delta, reason in [({'role':'assistant'},None),({'content':result},None),({},'stop')]:
            data = {'id':'fixture','object':'chat.completion.chunk','model':'fixture',
                    'choices':[{'index':0,'delta':delta,'finish_reason':reason}]}
            self.wfile.write(f'data: {json.dumps(data)}\n\n'.encode())
        self.wfile.write(b'data: [DONE]\n\n')


def main(test, rpi, mess):
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp).resolve()
        env = dict(PATH=os.environ['PATH'], HOME=str(root), TMPDIR=str(root),
                   RPI_MESS_STATE_DIR=str(root/'mess'), RPI_WORK_CONFIG_DIR=str(root/'config'),
                   FLOW_FIXTURE_RPI=rpi)
        def command(*args, state=None):
            result = subprocess.run([mess, *args], env=dict(env, RPI_MESS_STATE_DIR=str(state)) if state else env, capture_output=True, timeout=15)
            if result.returncode:
                raise RuntimeError('Mess command failed: ' + args[0])
            return json.loads(result.stdout)
        room = command('create', 'Flow fixture')['id']
        with serve(mess, env) as info:
            origin = info['origin']
            def join(name, *flags):
                invite = command('invite', room, *flags)['invite']
                return command('join', origin, invite, name)['member']['id']
            human = join('Reviewer')
            agent = join('Flow', '--agent')
            for n in (1, 2):
                invite = command('invite', room, '--agent')['invite']
                command('join', origin, invite, f'Peer {n}', state=root/'mess'/'agent-flow'/f'worker-{n}')
        secret = secrets.token_hex(32)
        def rpc(method, params):
            connection = http.client.HTTPConnection('127.0.0.1', urlsplit(origin).port, timeout=12)
            try:
                body = json.dumps(dict(jsonrpc='2.0', id='fixture', method=method, params=params))
                connection.request('POST', '/a2a', body=body, headers={'Content-Type':'application/json',
                                   'A2A-Version':'1.0', 'Authorization':'Bearer ' + secret})
                response = connection.getresponse()
                assert response.status == 200
                return json.loads(response.read())['result']
            finally:
                connection.close()
        server_env = dict(env, RPI_MESS_A2A_TOKEN=secret)
        with serve(mess, server_env, info['listen'], '--a2a-room', room, '--a2a-agent', agent,
                   '--a2a-sender', human):
            params = {'message':{'messageId':'flow-fixture', 'role':'ROLE_USER',
                        'parts':[{'text':'Review the public fixture'}]}, 'configuration':{'returnImmediately':True}}
            task = rpc('SendMessage', params)['task']
            assert task['status']['state'] == 'TASK_STATE_SUBMITTED'
            assert task == rpc('SendMessage', params)['task']
            with ThreadingHTTPServer(('127.0.0.1',0),Model) as model:
                model.calls = []
                threading.Thread(target=model.serve_forever,daemon=True).start()
                config = root/'agent'
                config.mkdir()
                provider = {'api':'openai-completions','baseUrl':f'http://127.0.0.1:{model.server_port}/v1',
                            'apiKey':'fixture','models':[{'id':'fixture','name':'fixture'}]}
                (config/'models.json').write_text(json.dumps({'providers':{'fixture':provider}}))
                (config/'settings.json').write_text(json.dumps({'defaultProvider':'fixture','defaultModel':'fixture'}))
                try:
                    subprocess.run([test,'data::agent_flow::tests::mess_a2a_room','--exact','--ignored','--nocapture'],
                                   env=dict(env,FLOW_ROOM=room,FLOW_AGENT=agent,FLOW_FIXTURE_MESS=mess,RPI_CODING_AGENT_DIR=str(config)),
                                   cwd=root,check=True,timeout=60)
                    assert not list(root.glob('rpi-flow-mess-*'))
                    assert len(model.calls) == 14, len(model.calls)
                    assert all('external-trigger' not in t for t in model.calls)
                    assert all('ANSWER:' in model.calls[i] for i in (6,8,10,13))
                    assert 'room-ready-fixture' in model.calls[0]
                    assert 'Incoming room task: Review the public fixture' in model.calls[2]
                    assert 'Which format?' in model.calls[3] and 'Use JSON' in model.calls[4]
                finally:
                    model.shutdown()
            final = rpc('GetTask',{'id':task['id']})
            assert final['status']['state'] == 'TASK_STATE_COMPLETED'
            assert final['artifacts'][0]['parts'][0]['text'] == 'Reviewed fixture'
            assert rpc('SendMessage',params)['task']==final
            assert len(command('tasks', room)['tasks']) == 2
            print('Mess A2A submission, deduplication, agent claim, GetTask and manual and automatic peer exchanges, budget, loop prevention and revocation passed')


if __name__=='__main__':
    main(*(str(Path(arg).resolve(strict=True)) for arg in sys.argv[1:]))
