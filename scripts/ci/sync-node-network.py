"""Import the rpi-node SDK verbatim or check the pinned snapshot offline."""

import argparse
import hashlib
from pathlib import Path

vendor = Path(__file__).resolve().parents[2] / "apps/work-mobile/vendor"
package = vendor / "rpi_node_network"
pin = vendor / "rpi_node_network.sha256"


def sources(folder):
    return {
        path.relative_to(folder): path.read_bytes()
        for path in folder.rglob("*")
        if path.is_file()
        and path.relative_to(folder).parts[0] in {
            "src", "lib", "Cargo.toml", "pubspec.yaml", "README.md", "LICENSE"
        }
    }


def digest(files):
    return "".join(
        f"{hashlib.sha256(files[path]).hexdigest()}  {path.as_posix()}\n"
        for path in sorted(files)
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, help="rpi-extension checkout")
    parser.add_argument("--update", action="store_true", help="import from --source")
    args = parser.parse_args()
    if args.update and not args.source:
        parser.error("--update requires --source")
    current = sources(package)
    if args.source:
        expected = sources(args.source / "packages/rpi-node-network")
        if Path("src/lib.rs") not in expected or Path("lib/rpi_node_network.dart") not in expected:
            parser.error("missing rpi-node-network SDK")
        if args.update:
            for relative, data in expected.items():
                target = package / relative
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(data)
            for relative in current.keys() - expected.keys():
                (package / relative).unlink()
            pin.write_text(digest(expected), encoding="utf-8")
            current = sources(package)
        if current != expected:
            parser.error("vendored SDK differs from the extension checkout")
    if not current or digest(current) != pin.read_text(encoding="utf-8"):
        parser.error("rpi-node-network checksum mismatch")
    print("Verified rpi-node-network SDK")


if __name__ == "__main__":
    main()
