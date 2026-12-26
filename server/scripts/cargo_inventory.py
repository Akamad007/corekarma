"""Map one successful Cargo invocation to its compiled packages and executable."""

import hashlib
import stat
from pathlib import Path


def sha256(path):
    if not stat.S_ISREG(path.lstat().st_mode):
        raise ValueError(f"Expected regular file: {path.name}")
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def compiler_records(messages, name):
    """Reject merged logs, failed builds and missing or ambiguous executables."""
    compiled = set()
    executable = None
    finished = False
    for message in messages:
        if finished:
            raise ValueError("Unexpected records after Cargo build completion")
        if message["reason"] == "compiler-artifact":
            package = message["package_id"]
            compiled.add(package)
            target = message["target"]
            if "bin" in target["kind"] and message["executable"]:
                if executable or target["name"] != name:
                    raise ValueError(f"Expected a single Cargo binary named {name}")
                executable = (package, Path(message["executable"]))
        elif message["reason"] == "build-finished":
            if message["success"] is not True:
                raise ValueError(f"Cargo build failed for {name}")
            finished = True
    if not finished or not executable:
        raise ValueError(f"Expected one successful Cargo build of {name}")
    return compiled, *executable


def compiled_graph(metadata, compiled):
    packages = [p for p in metadata["packages"] if p["id"] in compiled]
    if {p["id"] for p in packages} != compiled:
        raise ValueError("Cargo build has packages missing from its locked metadata")
    nodes = []
    for node in metadata["resolve"]["nodes"]:
        if node["id"] in compiled:
            deps = [d for d in node["deps"] if d["pkg"] in compiled
                    and any(k["kind"] in (None, "build") for k in d["dep_kinds"])]
            nodes.append({"id": node["id"], "deps": deps})
    if {n["id"] for n in nodes} != compiled:
        raise ValueError("Compiled Cargo packages are missing from the resolved graph")
    return {"packages": packages, "resolve": {"nodes": nodes}}


def rust_notices(root):
    licenses = sorted((root / "licenses").glob("*.txt"))
    if not licenses:
        raise ValueError("Rust toolchain library license texts are missing")
    for path in [root / "COPYRIGHT-library.html", *licenses]:
        if path.is_symlink() or not path.is_file() or not path.stat().st_size:
            raise ValueError(f"Missing Rust toolchain notice: {path.name}")
        yield "rust/" + path.relative_to(root).as_posix(), path
