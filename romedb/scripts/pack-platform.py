#!/usr/bin/env python3
"""Pack the Node addon, the romedb command and the C library for a system other than Linux x64.

Usage: pack-platform.py TARGET BUILD_FOLDER OUTPUT_FOLDER [--license FILE]...
"""
import argparse
import hashlib
import io
import json
from pathlib import Path
import subprocess
import tarfile
import zipfile

ROOT = Path(__file__).resolve().parents[2]
NODE = ROOT / "romedb/bindings/node"
LINUX_X64 = "x86_64-unknown-linux-gnu"
TARGETS = {
    "aarch64-apple-darwin": {
        "platform": "darwin", "arch": "arm64", "title": "macOS on Apple silicon",
        "addon": "libromedb_node.dylib", "command": "romedb", "library": "libromedb_c.dylib",
    },
    "aarch64-unknown-linux-gnu": {
        "platform": "linux", "arch": "arm64", "libc": "glibc", "title": "Linux ARM64",
        "addon": "libromedb_node.so", "command": "romedb", "library": "libromedb_c.so",
    },
    "x86_64-pc-windows-gnullvm": {
        "platform": "win32", "arch": "x64", "title": "Windows x64",
        "addon": "romedb_node.dll", "command": "romedb.exe", "library": "romedb_c.dll",
    },
}
NOTICES = ["LICENSE.md", "THIRD_PARTY_NOTICES.md", "THIRD_PARTY_CRATE_NOTICES.md", "RUST-LIBRARY-NOTICES.html"]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", choices=TARGETS)
    parser.add_argument("build", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--license", type=Path, action="append", default=[])
    args = parser.parse_args()
    target = TARGETS[args.target]
    version = json.loads((ROOT / "romedb/release.json").read_text())["version"]
    system = f"{target['platform']}-{target['arch']}"
    notices = {name: (NODE / name).read_bytes() for name in NOTICES}
    notices["SYSTEM_NOTICES.md"] = system_notices(args.target, args.license).encode()
    args.output.mkdir(parents=True, exist_ok=True)

    addon = (args.build / target["addon"]).read_bytes()
    package = args.output / f"romedb-node-{system}-{version}.tgz"
    write_tar(package, "package", {
        "package.json": (json.dumps(manifest(target, system, version), indent=2) + "\n").encode(),
        "README.md": readme(target, system).encode(),
        "romedb.node": addon,
        **notices,
    }, set())

    folder = f"romedb-{version}-{system}"
    programs = {f"bin/{target['command']}": target["command"], f"lib/{target['library']}": target["library"]}
    files = {
        **{name: (args.build / built).read_bytes() for name, built in programs.items()},
        "include/romedb.h": (ROOT / "romedb/bindings/c/include/romedb.h").read_bytes(),
        **notices,
    }
    if target["platform"] == "win32":
        archive = args.output / f"{folder}.zip"
        write_zip(archive, folder, files)
    else:
        archive = args.output / f"{folder}.tar.gz"
        write_tar(archive, folder, files, set(programs))
    for path in [package, archive]:
        checksum = hashlib.sha256(path.read_bytes()).hexdigest()
        Path(f"{path}.sha256").write_text(f"{checksum}  {path.name}\n")
        print(f"{path.name} {path.stat().st_size / 1e6:.1f} MB {checksum}")


def system_notices(target, licenses):
    """The licenses of the libraries that the Linux x64 notices do not have."""
    known = {(name, version) for name, version, _, _ in packages(LINUX_X64)}
    parts = [f"# Libraries only in the build for {TARGETS[target]['title']}\n"]
    for name, version, license, folder in packages(target):
        if (name, version) in known:
            continue
        texts = sorted(path for path in folder.iterdir() if path.is_file()
                       and path.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "UNLICENSE", "NOTICE")))
        if not texts and license == "BSL-1.0":
            texts = [ROOT / "licenses/bsl-1.0.md"]
        if not texts:
            raise SystemExit(f"{name} {version} has no license text ({license})")
        parts.append(f"## {name} {version}\n")
        parts += [f"### {path.name}\n\n```text\n{path.read_text().rstrip()}\n```\n" for path in texts]
    for path in licenses:
        parts.append(f"## {path.name}\n\n```text\n{path.read_text(errors='replace').rstrip()}\n```\n")
    return "\n".join(parts)


def packages(target):
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target], cwd=ROOT))
    details = {(p["name"], p["version"]): (p["license"], Path(p["manifest_path"]).parent) for p in metadata["packages"]}
    tree = subprocess.check_output(
        ["cargo", "tree", "--locked", "-e", "normal,build", "--target", target, "-p", "romedb-node",
         "-p", "romedb-cli", "-p", "romedb-c", "--prefix", "none", "--format", "{p}"], cwd=ROOT, text=True)
    found = set()
    for line in tree.splitlines():
        if line.strip():
            name, version = line.split()[:2]
            found.add((name, version.removeprefix("v")))
    return [(name, version, *details[name, version]) for name, version in sorted(found)]


def manifest(target, system, version):
    package = {
        "name": "@romedb/node",
        "version": f"{version}-{system}",
        "description": f"The RomeDB engine for {target['title']}. @romedb/node {version} depends on it.",
        "main": "romedb.node",
        "os": [target["platform"]],
        "cpu": [target["arch"]],
        "engines": {"node": ">=22"},
        "license": "MIT",
        "homepage": "https://romedb.com",
        "repository": {"type": "git", "url": "git+https://github.com/romedb/romedb.git", "directory": "romedb/bindings/node"},
        "files": ["romedb.node", *NOTICES, "SYSTEM_NOTICES.md"],
    }
    if "libc" in target:
        package["libc"] = [target["libc"]]
    return package


def readme(target, system):
    return (f"# @romedb/node for {system}\n\nThe RomeDB engine for {target['title']}. Do not install this version "
            "yourself: `npm install @romedb/node` brings the one for your system.\n\n"
            "Documentation: https://romedb.com/docs/clients/node\n")


def write_tar(path, folder, files, programs):
    with tarfile.open(path, "w:gz", compresslevel=9) as archive:
        for name, data in files.items():
            entry = tarfile.TarInfo(f"{folder}/{name}")
            entry.size = len(data)
            entry.mode = 0o755 if name in programs else 0o644
            entry.mtime = 499162500
            archive.addfile(entry, io.BytesIO(data))


def write_zip(path, folder, files):
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
        for name, data in files.items():
            archive.writestr(zipfile.ZipInfo(f"{folder}/{name}", (2026, 1, 1, 0, 0, 0)), data, zipfile.ZIP_DEFLATED)


if __name__ == "__main__":
    main()
