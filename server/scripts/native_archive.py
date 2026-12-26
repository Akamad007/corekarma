"""Check native Linux builds, enrich their CycloneDX graph and publish atomically."""

import argparse
import gzip
import hashlib
import io
import json
import os
import stat
import tarfile
import tempfile
from pathlib import Path

from cargo_inventory import compiled_graph, compiler_records, rust_notices, sha256
from cargo_notices import cargo_notices
from native_ui import verify_ui

MACHINES = {"aarch64": 183, "x86_64": 62}
TARGETS = [arch + "-unknown-linux-" + abi for arch in MACHINES for abi in ("gnu", "musl")]


def inventory(members, args, metadata):
    compiled = set()
    programs = {}
    for member, path in sorted(members.items()):
        if not member.startswith("bin/"):
            continue
        name = path.name
        with open_regular(path) as stream:
            header = stream.read(20)
        if (header[:6] != b"\x7fELF\x02\x01" or len(header) != 20 or
                int.from_bytes(header[18:20], "little") != MACHINES[args.target.split("-")[0]]):
            raise ValueError(f"Expected a 64-bit Linux ELF for {args.target}: {name}")
        with open_regular(path.with_suffix(".jsonl")) as lines:
            ids, package, executable = compiler_records(map(json.loads, lines), name)
        if executable.parts[-3:] != (args.target, "release", name):
            raise ValueError(f"Expected {name} from the requested Cargo release target")
        digest = path.with_suffix(".sha256").read_text().strip()
        if sha256(executable) != digest:
            raise ValueError(f"Cargo artifact changed after build: {name}")
        programs[name] = (package, digest)
        compiled.update(ids)
    return compiled_graph(metadata, compiled), programs


def add_programs(bom, metadata, programs, target):
    packages = {p["id"]: p for p in metadata["packages"]}
    for name, (package_id, digest) in programs.items():
        package = packages[package_id]
        ref = "compute-pool:executable:" + name
        bom["components"].append({
            "type": "application", "name": name, "version": package["version"], "bom-ref": ref,
            "hashes": [{"alg": "SHA-256", "content": digest}],
        })
        crate = f'pkg:cargo/{package["name"]}@{package["version"]}'
        bom["dependencies"].append({"ref": ref, "dependsOn": [crate]})
    bom["metadata"] = {"properties": [
        {"name": "compute-pool:target-triple", "value": target},
        {"name": "compute-pool:inventory-scope", "value":
            "Cargo artifacts across the packaged programs, including build scripts and macros. "
            "Edges use locked normal and build dependencies among those packages. "
            "Toolchain internals and system libraries are outside this graph."},
    ]}


def publish(args, members, metadata, programs, bom):
    add_programs(bom, metadata, programs, args.target)
    members["SBOM.cdx.json"] = (json.dumps(bom, indent=2) + "\n").encode()
    for name, path in rust_notices(args.rust_docs):
        members["notices/" + name] = path
    if args.target.endswith("-musl"):
        path = args.musl_copyright
        if not path or not path.is_file() or not path.stat().st_size:
            raise ValueError("Provide the target musl copyright file with --musl-copyright")
        members["notices/musl-COPYRIGHT"] = path
    for dependency in metadata["packages"]:
        for relative, notice in cargo_notices(dependency):
            member = f'notices/{dependency["name"]}-{dependency["version"]}/{relative}'
            if ".." in member.split("/") or "\\" in member or member in members:
                raise ValueError(f"Invalid or duplicate dependency notice path: {member}")
            members[member] = notice.resolve(strict=True)
    return write_archive(args.output, members, programs)


def main(package):
    parser = argparse.ArgumentParser(description="Package staged Linux builds from scripts/build-native.sh")
    parser.add_argument("binaries", type=Path)
    parser.add_argument("metadata", type=Path)
    parser.add_argument("output", type=Path, help="fresh destination archive")
    parser.add_argument("--target", choices=TARGETS, required=True)
    parser.add_argument("--rust-docs", type=Path, required=True)
    parser.add_argument("--musl-copyright", type=Path)
    args = parser.parse_args()
    try:
        digest = package(args, json.loads(args.metadata.read_bytes()))
    except (OSError, ValueError, KeyError, TypeError) as error:
        parser.exit(1, f"Could not package release: {error}\n")
    print(f"{digest}  {args.output.name}")


class CheckedReader:
    """Verify precisely the bytes copied into the tar file."""

    def __init__(self, stream):
        self.stream = stream
        self.digest = hashlib.sha256()

    def read(self, size):
        chunk = self.stream.read(size)
        self.digest.update(chunk)
        return chunk


def open_regular(path):
    # A build output can be a symlink to unrelated files in a reused staging directory.
    if not stat.S_ISREG(path.lstat().st_mode):
        raise ValueError(f"Expected a regular file: {path.name}")
    flags = getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
    return open(path, "rb", opener=lambda name, mode: os.open(name, mode | flags))


def write_archive(output, members, programs):
    # Finish the whole archive before making it visible; competing or repeated builds cannot overwrite it.
    with tempfile.TemporaryDirectory(dir=output.parent) as temporary:
        candidate = Path(temporary) / "archive"
        with candidate.open("xb") as raw, gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0) as compressed:
            with tarfile.open(fileobj=compressed, mode="w|") as archive:
                for name, source in sorted(members.items()):
                    info = tarfile.TarInfo(name)
                    info.mode = 0o755 if name.startswith("bin/") else 0o644
                    with (io.BytesIO(source) if isinstance(source, bytes) else open_regular(source)) as stream:
                        if isinstance(source, bytes):
                            info.size = len(source)
                        else:
                            status = os.fstat(stream.fileno())
                            if not stat.S_ISREG(status.st_mode):
                                raise ValueError(f"Expected a regular file: {name}")
                            info.size = status.st_size
                            if name.startswith("bin/"):
                                program = name.removeprefix("bin/")
                                verify_ui(program, stream)
                                checked = CheckedReader(stream)
                                archive.addfile(info, checked)
                                if checked.digest.hexdigest() != programs[program][1]:
                                    raise ValueError(f"Packaged executable differs from build: {program}")
                                continue
                        archive.addfile(info, stream)
        with candidate.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        os.link(candidate, output)
    return digest
