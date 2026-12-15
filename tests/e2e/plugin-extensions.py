"""Exercise WorkrPi's install and cleanup paths with private native snapshots (macOS/Linux)."""
import io
import json
import os
from pathlib import Path
import platform
import subprocess
import sys
import tarfile
import tempfile


def fixture(root, label, version, library, target):
    plugin = dict(schemaVersion=2, id='fixture', name='Fixture', version=version,
                  engines={'work': '*'})
    resource = dict(kind='extension', name='test-extension', version=version)
    files = {}
    if library:
        path = 'resources/' + library.name
        resource['source'] = dict(type='prebuilt', targets={target: path})
        plugin['resources'] = [resource]
        files[path] = library.read_bytes()
    else:
        plugin.update(id='consumer', version='1.0.0', dependencies=[resource])
    files['plugin.json'] = json.dumps(plugin).encode()
    with tarfile.open(root / (label + '.tar'), 'w', format=tarfile.USTAR_FORMAT) as archive:
        for path, data in files.items():
            info = tarfile.TarInfo(path)
            info.size = len(data)
            archive.addfile(info, io.BytesIO(data))


def main(binary, runtime):
    mac = sys.platform == 'darwin'
    target = ('macos' if mac else 'linux') + '-' + platform.machine().replace('arm64', 'aarch64')
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory).resolve()
        (root / 'agent').mkdir()
        for i, (label, version) in enumerate([('old', '0.7.10'), ('new', '0.7.11'),
                                               ('rebuilt', '0.7.11'), ('latest', '0.7.12')]):
            library = root / ('test.dylib' if mac else 'test.so')
            subprocess.run(['cc', '-dynamiclib' if mac else '-shared', '-fPIC', '-x', 'c', '-',
                            '-o', str(library)], check=True, text=True,
                           input=f'int fixture(void) {{ return {i}; }}\n')
            fixture(root, label, version, library, target)
        fixture(root, 'consumer', '^0.7', None, target)
        env = dict(HOME=str(root), TMPDIR=str(root), PATH=os.environ['PATH'],
                   WORK_EXTENSION_FIXTURE=str(root), RPI_CODING_AGENT_DIR=str(root / 'agent'),
                   RPI_WORK_HOME=str(root / 'work'), RPI_WORK_CONFIG_DIR=str(root / 'config'),
                   RPI_WORK_DATA_DIR=str(root / 'data'), RPI_WORK_RPI_BIN=str(Path(runtime).resolve(strict=True)))
        result = subprocess.run([str(Path(binary).resolve(strict=True)), '--ignored', 'local_extension_lifecycle',
                                 '--nocapture'], cwd=root, env=env, text=True, stdout=subprocess.PIPE, timeout=90)
        print(result.stdout)
        result.check_returncode()
        assert '1 passed;' in result.stdout


if __name__ == '__main__':
    main(*sys.argv[1:])
