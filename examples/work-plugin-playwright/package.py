"""Build the WorkrPi plugin from a fixed list of files with stable ustar metadata."""

import argparse
import io
import tarfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent
FILES = (
    'plugin.json',
    'resources/playwright-offline/SKILL.md',
    'resources/playwright-offline/inspect.cjs',
    'resources/playwright-offline/examples/overview.html',
    'resources/playwright-offline/examples/details.html',
)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('output', type=Path)
    args = parser.parse_args()
    with tarfile.open(args.output, 'w', format=tarfile.USTAR_FORMAT) as archive:
        for name in FILES:
            data = (ROOT / name).read_bytes()
            info = tarfile.TarInfo(name)
            info.size = len(data)
            archive.addfile(info, io.BytesIO(data))


if __name__ == '__main__':
    main()
