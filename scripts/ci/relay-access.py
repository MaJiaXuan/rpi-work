"""Check a release key or generate private Caddy fragments for the WorkrPi edge."""
import argparse
import base64
import hashlib
import hmac
import os
from pathlib import Path
import re
import zipfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--caddy-dir', type=Path)
    parser.add_argument('--upstream')
    parser.add_argument('--dart-file', type=Path)
    parser.add_argument('--verify', type=Path)
    args = parser.parse_args()
    password = os.environ.get('RPI_WORK_RELAY_PASSWORD', '')
    if not re.fullmatch('[0-9a-f]{64}', password):
        parser.error('RPI_WORK_RELAY_PASSWORD must be 32 random bytes encoded as lowercase hex')
    fingerprint = hashlib.sha256(password.encode()).hexdigest()
    if not hmac.compare_digest(fingerprint, os.environ.get('RPI_WORK_RELAY_SHA256', '')):
        parser.error('Relay password does not match the deployed fingerprint')
    if args.verify:
        if args.verify.suffix == '.apk':
            with zipfile.ZipFile(args.verify) as apk:
                binary = apk.read('lib/arm64-v8a/libapp.so')
        else:
            binary = args.verify.read_bytes()
        if password.encode() not in binary:
            parser.error('Packaged client is missing the deployed relay password')
    os.umask(0o077)
    if args.dart_file:
        if os.environ.get('GITHUB_ACTIONS') == 'true':
            # Flutter passes base64-encoded Dart defines to Gradle and Xcode.
            define = f'RPI_WORK_RELAY_PASSWORD={password}'.encode()
            print('::add-mask::' + base64.b64encode(define).decode(), flush=True)
        with args.dart_file.open('x') as f:
            f.write(f'RPI_WORK_RELAY_PASSWORD={password}\n')
    if args.caddy_dir:
        if not re.fullmatch(r'[a-zA-Z0-9.-]+:[0-9]+', args.upstream or ''):
            parser.error('Expected EasyTier upstream host:port')
        args.caddy_dir.mkdir(mode=0o700, parents=True, exist_ok=True)
        for name, upstream in [('bridge', '127.0.0.1:13034'), ('data', args.upstream)]:
            token = hashlib.sha256(f'workrpi-{name}-v1:{password}'.encode()).hexdigest()
            rule = (f'path /workrpi/v1/bridge\n    header Authorization "Bearer {token}"'
                    if name == 'bridge' else f'path /workrpi/v1/data/{token}')
            matcher = 'workrpi' + name.title()
            # The native EasyTier client only accepts a URL. Strip its bearer
            # path before proxying and suppress access logs for both paths.
            rewrite = '        rewrite /\n' if name == 'data' else ''
            with (args.caddy_dir / f'workrpi-{name}.inc').open('x') as f:
                f.write(f'''@{matcher} {{
    {rule}
    header Upgrade websocket
}}
handle @{matcher} {{
    log_skip
    reverse_proxy {upstream} {{
{rewrite}        header_up -Authorization
        stream_close_delay 5m
    }}
}}
''')


if __name__ == '__main__':
    main()
