"""Offline release checks for the managed WorkrPi edge."""
import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
import zipfile

SCRIPT = Path(__file__).resolve().parents[2] / 'scripts/ci/relay-access.py'
KEY = '0' * 64
FINGERPRINT = hashlib.sha256(KEY.encode()).hexdigest()


class RelayAccessTest(unittest.TestCase):
    def check_key(self, *args, key=KEY, fingerprint=FINGERPRINT, success=True):
        result = subprocess.run(
            [sys.executable, SCRIPT, *args], capture_output=True, text=True,
            env={**os.environ, 'GITHUB_ACTIONS': 'false',
                 'RPI_WORK_RELAY_PASSWORD': key, 'RPI_WORK_RELAY_SHA256': fingerprint},
        )
        self.assertEqual(result.returncode == 0, success, result.stderr)
        self.assertNotIn(KEY, result.stdout + result.stderr)

    def test_missing_or_mismatched_keys_fail_closed(self):
        self.check_key(key='', success=False)
        self.check_key(key='1' * 64, success=False)
        self.check_key(fingerprint='', success=False)

    def test_private_edge_and_client_build_inputs(self):
        with tempfile.TemporaryDirectory() as name:
            root = Path(name)
            self.check_key('--dart-file', root / 'client.env', '--caddy-dir', root,
                           '--upstream', '127.0.0.1:21172')
            self.assertEqual((root / 'client.env').read_text(), f'RPI_WORK_RELAY_PASSWORD={KEY}\n')
            for scope, expected in [
                ('bridge', 'Bearer 3b51a67d0c131e8be4f2f2050ce39fd8a73f267d3517a0885f9ee0d19a8ba82c'),
                ('data', '/workrpi/v1/data/6417325bb538ae3a863cad94f8a54de8f0261e7f2079409dff1a258ffb875a10'),
            ]:
                path = root / f'workrpi-{scope}.inc'
                text = path.read_text()
                self.assertIn(expected, text)
                self.assertNotIn(KEY, text)
                self.assertIn('log_skip', text)
                if os.name != 'nt':
                    self.assertEqual(path.stat().st_mode & 0o077, 0)

    def test_verify_actual_client_payload(self):
        with tempfile.TemporaryDirectory() as name:
            binary = Path(name) / 'desktop'
            apk = Path(name) / 'client.apk'
            for valid in [False, True]:
                binary.write_bytes(KEY.encode() if valid else b'wrong')
                with zipfile.ZipFile(apk, 'w') as archive:
                    archive.writestr('assets/decoy', KEY)
                    archive.write(binary, 'lib/arm64-v8a/libapp.so')
                for path in [binary, apk]:
                    self.check_key('--verify', path, success=valid)


if __name__ == '__main__':
    unittest.main()
