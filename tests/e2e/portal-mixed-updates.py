"""Exercise a mixed Update All sequence through the real node and native installer.

Usage: python3 tests/e2e/portal-mixed-updates.py /absolute/portal_workflow /absolute/rpi
"""
import concurrent.futures
import hashlib
import http.cookiejar
import http.server
import io
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import zipfile


NAMES = ('batch-blocked', 'batch-unavailable', 'batch-success')
REPOSITORY = 'https://github.com/fixture/resources'
OLD, NEW = '1.0.0', '1.1.0'


def fixture_assets():
    assets = {}
    for name in NAMES:
        for version in (OLD, NEW):
            destination = f'/fixture/resources/releases/download/{name}-v{version}'
            asset = f'{name}-{version}.zip'
            manifest = {
                'schema_version': 1, 'name': name, 'version': version,
                'agent': {'instructions': ['instructions.md'], 'tools': ['read']},
            }
            archive = io.BytesIO()
            with zipfile.ZipFile(archive, 'w') as bundle:
                bundle.writestr('rpi-package.json', json.dumps(manifest))
                bundle.writestr('instructions.md', f'# Fixture {name} {version}\n')
            payload = archive.getvalue()
            assets[f'{destination}/release.json'] = json.dumps({
                'schema_version': 1, 'name': name, 'version': version, 'asset': asset,
                'bytes': len(payload), 'sha256': hashlib.sha256(payload).hexdigest(),
            }).encode()
            if (name, version) != ('batch-unavailable', NEW):
                assets[f'{destination}/{asset}'] = payload
    return assets


def main(host, native):
    root = pathlib.Path(tempfile.mkdtemp(prefix='workrpi-portal-batch-')).resolve()
    agent = root / 'agent'
    agent.mkdir()
    offers = {name: OLD for name in NAMES}
    assets = fixture_assets()
    missing_asset = threading.Event()
    downloads = []

    class Catalog(http.server.BaseHTTPRequestHandler):
        def log_message(self, *_):
            pass

        def do_CONNECT(self):
            # The missing archive exercises fallback. Keep all external HTTPS
            # attempts inside the fixture instead of waiting on public mirrors.
            self.send_error(502)

        def do_GET(self):
            path = urllib.parse.urlsplit(self.path).path
            name = path.rsplit('/', 1)[-1]
            if path.startswith('/api/packages/') and name in offers:
                data = json.dumps({
                    'name': name, 'version': offers[name], 'type': 'package',
                    'repository': REPOSITORY, 'buildMode': 'prebuilt',
                }).encode()
            else:
                data = assets.get(path)
            if data is None:
                if path.endswith('/batch-unavailable-v1.1.0/batch-unavailable-1.1.0.zip'):
                    missing_asset.set()
                self.send_error(404)
                return
            if path.endswith('.zip'):
                downloads.append(name)
            self.send_response(200)
            self.send_header('Content-Length', str(len(data)))
            self.end_headers()
            self.wfile.write(data)

    with http.server.ThreadingHTTPServer(('127.0.0.1', 0), Catalog) as catalog:
        threading.Thread(target=catalog.serve_forever, daemon=True).start()
        mirror = f'http://127.0.0.1:{catalog.server_port}'
        env = {
            'PATH': os.defpath, 'HOME': str(root), 'USERPROFILE': str(root), 'TMPDIR': str(root),
            'RPI_CODING_AGENT_DIR': str(agent), 'RPI_DISABLE_UPDATE_CHECK': '1',
            'WORK_PORTAL_TEST_ROOT': str(root), 'WORK_PORTAL_NATIVE_BIN': str(native),
            'WORK_PORTAL_NATIVE_SHA256': hashlib.sha256(native.read_bytes()).hexdigest(),
            'RPI_WORK_PACKAGES_PORTAL_URL': mirror, 'RPI_WORK_PACKAGE_RELEASES_URL': mirror,
            'HTTPS_PROXY': mirror, 'NO_PROXY': '127.0.0.1,localhost',
        }
        with (root / 'host.log').open('w') as log, subprocess.Popen(
            [host], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log, text=True,
        ) as child:
            try:
                verify(child, offers, missing_asset, root, downloads)
                print(f'PASS mixed portal updates, with scope, version and installed-content readback. Evidence {root}')
            finally:
                if child.poll() is None:
                    child.stdin.write('\n')
                    child.stdin.flush()
                    try:
                        child.wait(timeout=15)
                    except subprocess.TimeoutExpired:
                        child.kill()
                        child.wait()
                catalog.shutdown()


def verify(child, offers, missing_asset, root, downloads):
    ready = json.loads(child.stdout.readline())
    project = f"projects/{ready['projectId']}"
    opener = urllib.request.build_opener(
        urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()), urllib.request.ProxyHandler({}),
    )

    def api(path, body=None, expected=200):
        request = urllib.request.Request(
            f"{ready['url']}/api/v1/{path}", data=None if body is None else json.dumps(body).encode(),
            headers={'Content-Type': 'application/json', 'x-rpi-web': '1'},
        )
        try:
            with opener.open(request, timeout=45) as response:
                status, value = response.status, json.load(response)
        except urllib.error.HTTPError as error:
            status, value = error.code, json.load(error)
        assert status == expected, (path, status, value)
        return value

    def resources():
        return {row['name']: row for row in api(f'{project}/native-resources')['resources']
                if row['name'] in NAMES and row['facts'].get('installed')}

    api('auth', {'password': 'portal-loopback-only'})
    scopes = {'batch-blocked': 'global', 'batch-unavailable': 'project', 'batch-success': 'project'}
    installs = {name: {'name': name, 'version': OLD, 'repository': REPOSITORY, 'kind': 'package',
                       'scope': scopes[name], 'trusted': True} for name in NAMES}
    for request in installs.values():
        if os.name == 'posix' and request['name'] == 'batch-success':
            install_after_scope_release(api, ready['projectId'], request, root, downloads)
        else:
            receipt = api(f'{project}/portal/install', request)
            assert receipt['native']['success'], receipt

    before = resources()
    assert set(before) == set(NAMES), before
    api(f'{project}/native-resource-config', {
        'operationId': 'pin-batch-item', 'expectedRevision': 0,
        'target': {'mainPackage': before['batch-blocked']['reference'], 'skills': [],
                   'extensions': [], 'tools': {'mode': 'default'}},
    })
    offers.update(dict.fromkeys(NAMES, NEW))
    for name, expected in zip(NAMES, (409, 502, 200), strict=True):
        result = api(f'{project}/portal/install', {
            **installs[name], 'version': NEW,
            'update': {'reference': before[name]['reference'], 'version': OLD},
        }, expected)
        if expected == 200:
            assert result['native']['success'] and result['native']['observation']['operation'] == 'update', result
        elif expected == 409:
            assert 'referenced' in result['error'], result
        else:
            assert missing_asset.is_set() and result['code'] == 'portal_acquisition_failed', result

    after = resources()
    assert set(after) == set(NAMES), after
    for name, resource in after.items():
        version = NEW if name == 'batch-success' else OLD
        assert resource['scope'] == scopes[name] and resource['facts']['version'] == version, resource
        assert (resource['reference'] != before[name]['reference']) == (version == NEW), resource
        assert (pathlib.Path(resource['facts']['path']) / 'instructions.md').read_text() == f'# Fixture {name} {version}\n'


def install_after_scope_release(api, project_id, request, root, downloads):
    import fcntl

    # Simulate an independent editor holding the same project lease as RPI.
    lock = root / 'project' / '.rpi' / '.resource-lease'
    lock.parent.mkdir(exist_ok=True)
    with concurrent.futures.ThreadPoolExecutor(max_workers=1) as pool, lock.open('a+b') as lease:
        fcntl.flock(lease, fcntl.LOCK_SH)
        for cancel, key in [(True, 'a'), (False, 'b')]:
            url = 'portal/downloads/' + key * 64
            start = len(downloads)
            write = pool.submit(api, url, {'project': project_id, 'request': request})
            deadline = time.monotonic() + 15
            while api(url) != 'waitingForScope':
                assert not write.done(), write.result()
                assert time.monotonic() < deadline, 'native scope wait never reported'
                time.sleep(0.05)
            assert not (lock.parent / 'packages' / request['name']).exists()
            if cancel:
                assert api(url + '/cancel', {}) == 'cancelled'
                assert write.result(timeout=5) is None
            else:
                fcntl.flock(lease, fcntl.LOCK_UN)
                receipt = write.result(timeout=15)
                assert receipt['native']['success'], receipt
            assert api(url) is None
            assert len(downloads) == start + 1, downloads
    print('PASS project lease cancellation and automatic retry without a second download')


if __name__ == '__main__':
    main(*(pathlib.Path(arg).resolve(strict=True) for arg in sys.argv[1:]))
