"""Check the release inventory against the executable and notices shipped beside it."""

import hashlib
import json
from pathlib import Path
import struct
from build_inputs import SOURCE_PROPERTY, build_inputs_sha256
from sbom import build as build_sbom


DOC_DIR = "usr/share/doc/compute-pool"
SBOM = "SBOM.cdx.json"
NOTICES = "notices.tar.gz"
MAX_RUNTIME_MIB = 32
MAX_RUNTIME_BYTES = MAX_RUNTIME_MIB * 1024 * 1024
MAX_SBOM_BYTES = 4 * 1024 * 1024
MAX_NOTICES_BYTES = 32 * 1024 * 1024
MACHINES = {"amd64": ("x86_64", 62), "arm64": ("aarch64", 183)}


def unique_fields(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("duplicate JSON field")
    return result


def copy_bounded(source, destination, limit, digest=None):
    remaining = limit
    while chunk := source.read(min(1024 * 1024, remaining + 1)):
        if len(chunk) > remaining:
            raise ValueError("archive exceeds byte limit")
        if destination is not None:
            destination.write(chunk)
        if digest is not None:
            digest.update(chunk)
        remaining -= len(chunk)
    return limit - remaining


def file_sha256(source, limit):
    digest = hashlib.sha256()
    copy_bounded(source, None, limit, digest)
    return digest.hexdigest()


ELF_HEADER = struct.Struct("<16sHHIQQQIHHHHHH")
PROGRAM_HEADER = struct.Struct("<IIQQQQQQ")
DYNAMIC_ENTRY = struct.Struct("<qQ")


def elf_sha256(source, arch, limit):
    size = source.seek(0, 2)
    if not ELF_HEADER.size <= size <= limit:
        raise ValueError("invalid executable size")
    source.seek(0)
    ident, kind, machine, version, entry, table, _, _, ehsize, phsize, count, *_ = ELF_HEADER.unpack(
        source.read(ELF_HEADER.size)
    )
    if ident[:7] != b"\x7fELF\x02\x01\x01" or machine != MACHINES[arch][1]:
        raise ValueError("unexpected executable architecture")
    if (kind not in (2, 3) or version != 1 or ehsize != ELF_HEADER.size or
            phsize != PROGRAM_HEADER.size or not 1 <= count <= 256 or
            not ehsize <= table <= size - count * phsize):
        raise ValueError("invalid executable program header table")
    source.seek(table)
    headers = source.read(count * phsize)
    executable_entry = False
    for segment, flags, offset, address, _, filesz, memsz, align in PROGRAM_HEADER.iter_unpack(headers):
        if offset + filesz > size:
            raise ValueError("executable segment exceeds file")
        if segment == 1:  # PT_LOAD
            if filesz > memsz or (align > 1 and (align & (align - 1) or address % align != offset % align)):
                raise ValueError("invalid executable load segment")
            if flags & 1 and address <= entry < address + filesz:
                executable_entry = True
        elif segment == 3:  # PT_INTERP
            raise ValueError("scratch executable requires a dynamic loader")
        elif segment == 2:  # A static PIE can have a PT_DYNAMIC relocation table.
            if not 0 < filesz <= 65536 or filesz % DYNAMIC_ENTRY.size:
                raise ValueError("invalid executable dynamic table")
            source.seek(offset)
            for tag, _ in DYNAMIC_ENTRY.iter_unpack(source.read(filesz)):
                if tag == 0:  # DT_NULL
                    break
                if tag == 1:  # DT_NEEDED
                    raise ValueError("scratch executable requires shared libraries")
            else:
                raise ValueError("unterminated executable dynamic table")
    if not executable_entry:
        raise ValueError("executable entry point is outside file-backed executable segments")
    source.seek(0)
    return file_sha256(source, limit)


def verify_evidence(sbom, notices_sha256, binary_sha256, binary, arch):
    if not sbom or len(sbom) > MAX_SBOM_BYTES:
        raise ValueError("invalid release SBOM size")
    try:
        document = json.loads(sbom, object_pairs_hook=unique_fields)
        metadata = document["metadata"]
        subject = metadata["component"]
        entries = metadata["properties"]
        properties = {entry["name"]: entry["value"] for entry in entries}
    except (KeyError, TypeError, ValueError) as exc:
        raise ValueError("invalid release SBOM metadata") from exc
    if document.get("bomFormat") != "CycloneDX" or not isinstance(subject, dict) or len(properties) != len(entries):
        raise ValueError("invalid release SBOM metadata")
    if subject.get("type") != "application" or subject.get("name") != binary or subject.get("hashes") != [
        {"alg": "SHA-256", "content": binary_sha256},
    ]:
        raise ValueError("release SBOM executable mismatch")
    if properties.get("compute-pool:target-triple") != MACHINES[arch][0] + "-unknown-linux-musl":
        raise ValueError("release SBOM target mismatch")
    if properties.get("compute-pool:notices-sha256") != notices_sha256:
        raise ValueError("release SBOM notices mismatch")
    scope = properties.get("compute-pool:inventory-scope")
    lock = properties.get("compute-pool:cargo-lock-sha256")
    if not isinstance(scope, str) or not scope.strip():
        raise ValueError("missing release SBOM scope")
    root = Path(__file__).resolve().parents[1]
    if lock != hashlib.sha256((root / "Cargo.lock").read_bytes()).hexdigest():
        raise ValueError("release SBOM Cargo.lock differs from checkout")
    if properties.get(SOURCE_PROPERTY) != build_inputs_sha256(root):
        raise ValueError("release SBOM Docker build inputs differ from checkout")
    expected = build_sbom({"packages": [], "resolve": {"nodes": []}}, include_frontend=binary == "compute-cli")
    components = document.get("components")
    if not isinstance(components, list) or not all(isinstance(c, dict) for c in components):
        raise ValueError("missing release SBOM components")
    client_ref = "pkg:cargo/compute-client@" + str(subject.get("version", ""))
    if sum(c.get("bom-ref") == client_ref and c.get("purl") == client_ref for c in components) != 1:
        raise ValueError("missing client package in release SBOM")
    assets = [c for c in components if c.get("type") == "file" or str(c.get("purl", "")).startswith("pkg:npm/")]
    if sorted(assets, key=lambda c: str(c.get("bom-ref"))) != expected["components"]:
        raise ValueError("release SBOM browser assets differ from checkout or image role")
