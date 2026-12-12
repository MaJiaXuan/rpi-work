"""Import the rpi-node SDK verbatim or check the pinned snapshot offline."""

import argparse
import hashlib
import tomllib
from pathlib import Path

vendor = Path(__file__).resolve().parents[2] / "apps/work-mobile/vendor"
pin = vendor / "rpi-node.sha256"
trees = ("rpi-node/src/connection", "rpi-node/dart/lib")
files = (
    "rpi-node/dart/pubspec.yaml", "rpi-node/dart/README.md",
    "rpi-node/dart/LICENSE", "rpi-node-discovery/src/remote.rs",
)


def sources(folder):
    paths = [folder / name for name in files]
    for tree in trees:
        paths.extend((folder / tree).rglob("*"))
    return {
        path.relative_to(folder): path.read_bytes()
        for path in paths if path.is_file()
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
    current = sources(vendor)
    if args.source:
        packages = args.source / "packages"
        for name in ("rpi-node", "rpi-node-discovery"):
            manifest = Path(name) / "Cargo.toml"
            upstream = tomllib.loads((packages / manifest).read_text(encoding="utf-8"))
            local = tomllib.loads((vendor / manifest).read_text(encoding="utf-8"))
            if any(upstream["package"][key] != local["package"][key] for key in ("name", "version")):
                parser.error(f"align {manifest} with the upstream package before importing")
        expected = sources(packages)
        required = (*files, "rpi-node/src/connection/mod.rs", "rpi-node/dart/lib/rpi_node.dart")
        if any(Path(name) not in expected for name in required):
            parser.error("missing rpi-node mobile SDK")
        if args.update:
            for relative, data in expected.items():
                target = vendor / relative
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(data)
            for relative in current.keys() - expected.keys():
                (vendor / relative).unlink()
            pin.write_text(digest(expected), encoding="utf-8")
            current = sources(vendor)
        if current != expected:
            parser.error("vendored SDK differs from the extension checkout")
    if not current or digest(current) != pin.read_text(encoding="utf-8"):
        parser.error("rpi-node mobile checksum mismatch")
    print("Verified rpi-node mobile SDK")


if __name__ == "__main__":
    main()
