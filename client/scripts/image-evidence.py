#!/usr/bin/env python3
"""Describe a released executable using the Cargo invocation that produced it."""
import argparse
import gzip
import json
import tarfile
from pathlib import Path
from build_inputs import SOURCE_PROPERTY, build_inputs_sha256

from cargo_inventory import compiled_graph, compiler_records, rust_notices, sha256
from cargo_notices import cargo_notices
from sbom import build


def build_inventory(metadata, messages, binary, digest):
    compiled, package_id, executable = compiler_records(messages, binary.name)
    if sha256(executable) != digest:
        raise ValueError("Packaged executable differs from the Cargo artifact")
    inventory = compiled_graph(metadata, compiled)
    return inventory, next(p for p in inventory["packages"] if p["id"] == package_id)


def named_notice(value):
    name, separator, source = value.partition("=")
    if not separator or not source or not name or name in (".", "..") or "/" in name or "\\" in name:
        raise argparse.ArgumentTypeError("expected a plain notice filename and source path: NAME=FILE")
    return name, Path(source)


def write_notices(output, packages, rust_docs, extra):
    def add(archive, name, path):
        item = tarfile.TarInfo(name)
        item.size = path.stat().st_size
        with path.open("rb") as source:
            archive.addfile(item, source)

    with output.open("wb") as raw, gzip.GzipFile(filename="", fileobj=raw, mode="wb", mtime=0) as zipped:
        with tarfile.open(fileobj=zipped, mode="w|") as archive:
            for name, path in sorted(extra.items()):
                add(archive, name, path)
            for p in sorted(packages, key=lambda p: p["id"]):
                for relative, path in cargo_notices(p):
                    add(archive, f'cargo/{p["name"]}-{p["version"]}/{relative}', path)
            if rust_docs:
                for name, path in rust_notices(rust_docs):
                    add(archive, name, path)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--metadata", type=Path, required=True)
    parser.add_argument("--messages", type=Path, required=True)
    parser.add_argument("--target", required=True)
    parser.add_argument("--rust-docs", type=Path)
    parser.add_argument("--notice", type=named_notice, action="append", default=[])
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--without-frontend", action="store_true")
    args = parser.parse_args()
    metadata = json.loads(args.metadata.read_bytes())
    with args.binary.open("rb") as binary:
        if binary.read(4) != b"\x7fELF":
            parser.error("Expected a Linux ELF executable")
    digest = sha256(args.binary)
    with args.messages.open() as lines:
        inventory, package = build_inventory(metadata, map(json.loads, lines), args.binary, digest)
    bom = build(inventory, include_frontend=False) if args.without_frontend else build(inventory)
    args.out.mkdir(parents=True, exist_ok=True)
    notices = args.out / "notices.tar.gz"
    extra = dict(args.notice)
    if len(extra) != len(args.notice):
        parser.error("duplicate extra notice filename")
    write_notices(notices, inventory["packages"], args.rust_docs, extra)
    binary_ref = "compute-pool:executable:" + args.binary.name
    scope = ("Application build inventory: packages emitted by this Cargo build, including build scripts "
             "and proc macros; dependency edges from locked metadata for the native build target. "
             "Excludes base-image OS packages, Rust toolchain internals and system libraries.")
    if not args.without_frontend:
        scope += " Includes the embedded browser bundle dependencies."
    properties = {
        SOURCE_PROPERTY: build_inputs_sha256(Path(metadata["workspace_root"])),
        "compute-pool:target-triple": args.target,
        "compute-pool:notices-sha256": sha256(notices),
        "compute-pool:cargo-lock-sha256": sha256(Path(metadata["workspace_root"]) / "Cargo.lock"),
        "compute-pool:inventory-scope": scope,
    }
    bom["metadata"] = {
        "component": {"type": "application", "bom-ref": binary_ref, "name": args.binary.name,
                      "version": package["version"], "hashes": [{"alg": "SHA-256", "content": digest}]},
        "properties": [{"name": name, "value": value} for name, value in properties.items()],
    }
    bom["dependencies"].append({"ref": binary_ref, "dependsOn": [f'pkg:cargo/{package["name"]}@{package["version"]}']})
    (args.out / "SBOM.cdx.json").write_text(json.dumps(bom, separators=(",", ":")) + "\n")


if __name__ == "__main__":
    main()
