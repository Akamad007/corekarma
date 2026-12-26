#!/usr/bin/env python3
"""Inspect a locally built or signature-verified native archive without extracting it."""

import argparse
import hashlib
import json
import tarfile
from pathlib import Path, PurePosixPath

from check_bundled_docs import check_file_links

WORKSPACE = {"compute-client", "compute-server", "compute-protocol", "compute-workloads"}
SBOM = "SBOM.cdx.json"


def check_graph(bom, programs, files):
    components = bom["components"]
    refs = {item["bom-ref"] for item in components}
    graph = bom["dependencies"]
    if (len(refs) != len(components) or len(graph) != len(refs)
            or {node["ref"] for node in graph} != refs
            or any(dep not in refs for node in graph for dep in node["dependsOn"])):
        raise ValueError("Incomplete or ambiguous CycloneDX dependency graph")
    notices = {name.split("/")[1] for name in files if name.startswith("notices/") and files[name]}
    apps = {}
    crates = 0
    for item in components:
        name = item["name"]
        if item["type"] == "application":
            if name in apps:
                raise ValueError("Duplicate application")
            apps[name] = item["hashes"]
        if item["bom-ref"].startswith("pkg:cargo/"):
            crates += 1
            if name not in WORKSPACE and f'{name}-{item["version"]}' not in notices:
                raise ValueError(f"Missing Cargo notice for {name}")
    if not crates or not programs or apps != programs:
        raise ValueError("Application inventory differs from packaged binaries")
    targets = [prop["value"] for prop in bom["metadata"]["properties"]
               if prop["name"] == "compute-pool:target-triple"]
    if len(targets) != 1:
        raise ValueError("Expected one native target")
    if targets[0].endswith("-musl") and not files.get("notices/musl-COPYRIGHT"):
        raise ValueError("Missing musl copyright")
    if not files.get("notices/rust/COPYRIGHT-library.html") or not any(
            key.startswith("notices/rust/licenses/") and size for key, size in files.items()):
        raise ValueError("Missing Rust runtime notices")
    return targets[0], crates


def inspect(path):
    files = {}
    documents = {}
    programs = {}
    bom = None
    with tarfile.open(path, "r|gz") as archive:
        for entry in archive:
            name = entry.name
            member = PurePosixPath(name)
            if (not entry.isfile() or name in files or member.is_absolute() or ".." in member.parts
                    or not member.parts or str(member) != name or "\\" in name):
                raise ValueError("Unexpected native archive member")
            files[name] = entry.size
            documents[name] = ""
            if name.startswith("bin/"):
                if len(member.parts) != 2 or entry.mode != 0o755:
                    raise ValueError("Invalid native program path or permissions")
                digest = hashlib.file_digest(archive.extractfile(entry), "sha256").hexdigest()
                programs[member.name] = [{"alg": "SHA-256", "content": digest}]
            elif name == SBOM:
                bom = json.load(archive.extractfile(entry))
            elif name.endswith(".md") and not name.startswith("notices/"):
                documents[name] = archive.extractfile(entry).read().decode()
    if bom is None:
        raise ValueError("Missing CycloneDX inventory")
    check_file_links(documents)
    target, crates = check_graph(bom, programs, files)
    print(f"Checked {target}, {crates} Cargo packages, {', '.join(sorted(programs))}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    try:
        inspect(parser.parse_args().archive)
    except (OSError, ValueError, EOFError, KeyError, TypeError, tarfile.TarError) as error:
        parser.exit(1, f"Native archive check failed: {error}\n")
