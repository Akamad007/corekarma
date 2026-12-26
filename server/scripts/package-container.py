#!/usr/bin/env python3
"""Package a single-platform, air-gapped coordinator and PostgreSQL installation."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, contextmanager
from dataclasses import dataclass
import gzip
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import struct
import subprocess
import sys
import tarfile
import tempfile
from build_inputs import SOURCE_LABEL, build_inputs_sha256
from offline_kit_limits import check_kit_size
from package_docs import external_postgres, with_commands
from server_kit import ROOT as KIT_ROOT, SOURCE_FILES, check_support_files, file_info

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("oci", Path(__file__).with_name("check-oci-sbom.py"))
oci = importlib.util.module_from_spec(spec)
spec.loader.exec_module(oci)
require = oci.require
COORDINATOR_LAYER_BUDGET = 64 * oci.MIB
STATIC_COORDINATOR_BUDGET = 32 * oci.MIB
IMAGE_ARCHIVE_BUDGET = 2 * 1024 * oci.MIB
LAYER_FORMATS = {
    "application/vnd.oci.image.layer.v1.tar": "application/vnd.oci.image.layer.v1.tar",
    "application/vnd.oci.image.layer.v1.tar+gzip": "application/vnd.oci.image.layer.v1.tar+gzip",
    "application/vnd.docker.image.rootfs.diff.tar.gzip": "application/vnd.oci.image.layer.v1.tar+gzip",
}


def add_file(archive, name, stream, size):
    archive.addfile(file_info(name, size), stream)


def add_bytes(archive, name, data):
    add_file(archive, name, io.BytesIO(data), len(data))


def json_bytes(value):
    return (json.dumps(value, sort_keys=True, indent=2) + "\n").encode()


def blob_name(digest):
    require(re.fullmatch(r"sha256:[0-9a-f]{64}", digest), "invalid SHA-256 digest")
    return "blobs/sha256/" + digest[7:]


def source_identity(source):
    stat = os.fstat(source.fileno())
    return stat.st_dev, stat.st_ino, stat.st_size, stat.st_mtime_ns, stat.st_ctime_ns


@contextmanager
def image_source(path):
    # Keep the descriptor used by the OCI verifier, even if the pathname changes.
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NONBLOCK), "rb") as source:
        original = source_identity(source)
        sizes, documents = oci.read_archive_stream(source)
        require(source_identity(source) == original, "OCI input changed during verification")
        source.seek(0)
        with tarfile.open(fileobj=source, mode="r:") as archive:
            yield archive, sizes, documents
        require(source_identity(source) == original, "OCI input changed during packaging")


@contextmanager
def layer_reader(source, entry, compressed):
    with source.extractfile(entry) as raw:
        if compressed:
            with gzip.GzipFile(fileobj=raw) as decompressed:
                yield decompressed
        else:
            yield raw


class HashReader:
    def __init__(self, stream):
        self.stream = stream
        self.checksum = hashlib.sha256()

    def read(self, size):
        data = self.stream.read(size)
        self.checksum.update(data)
        return data

    def verify(self, digest):
        require("sha256:" + self.checksum.hexdigest() == digest, "root filesystem layer digest mismatch")


@dataclass(frozen=True)
class Layer:
    source: tarfile.TarFile
    entry: tarfile.TarInfo
    media_type: str
    digest: str
    diff_id: str
    expanded_size: int

    def write(self, archive, info):
        with self.source.extractfile(self.entry) as stream:
            reader = HashReader(stream)
            archive.addfile(info, reader)
            require(not reader.read(1), "root filesystem layer length changed")
            reader.verify(self.digest)


def static_elf_digest(stream, architecture):
    reader = HashReader(stream)
    header = reader.read(64 * 1024)
    require(len(header) >= 64 and header[:7] == b"\x7fELF\x02\x01\x01", "expected a Linux ELF64 executable")
    executable, machine = struct.unpack_from("<HH", header, 16)
    require(executable in (2, 3) and machine == {"amd64": 62, "arm64": 183}[architecture],
            "coordinator executable architecture mismatch")
    offset = struct.unpack_from("<Q", header, 32)[0]
    entry_size, count = struct.unpack_from("<HH", header, 54)
    require(offset >= 64 and entry_size == 56 and count > 0 and offset + entry_size * count <= len(header),
            "invalid ELF program header table")
    kinds = {struct.unpack_from("<I", header, offset + entry_size * i)[0] for i in range(count)}
    require(1 in kinds and kinds.isdisjoint({2, 3}), "coordinator must be statically linked")
    while reader.read(oci.MIB):
        pass
    return reader.checksum.hexdigest()


def check_static_layer(layer, config, architecture, cargo_lock):
    require(config.get("User") == "10001:10001" and config.get("WorkingDir") == "/state",
            "expected an unprivileged static coordinator")
    executable = "usr/local/bin/compute-server"
    docs = "usr/share/doc/compute-pool/"
    expected = {executable, docs + "LICENSE", docs + "SBOM.cdx.json", docs + "notices.tar.gz"}
    required_dirs = {
        "run": (0, 0, 0o755),
        "run/secrets": (0, 0, 0o755),
        "sbin": (0, 0, 0o755),
        "state": (10001, 10001, 0o700),
    }
    directories = {".", "", *required_dirs} | {
        str(parent) for path in expected for parent in Path(path).parents
    }
    present = set()
    present_dirs = set()
    with layer_reader(layer.source, layer.entry, layer.media_type.endswith("+gzip")) as stream:
        with tarfile.open(fileobj=stream, mode="r|") as archive:
            for entry in archive:
                path = entry.name.removeprefix("./").rstrip("/")
                if entry.isdir() and path in directories:
                    if path in required_dirs:
                        require(
                            path not in present_dirs and (entry.uid, entry.gid, entry.mode) == required_dirs[path],
                            f"invalid static coordinator directory: {path}",
                        )
                        present_dirs.add(path)
                    continue
                require(entry.isfile() and not entry.issparse() and path in expected and path not in present
                        and entry.size > 0, f"unexpected static coordinator entry: {path}")
                present.add(path)
                with archive.extractfile(entry) as contents:
                    if path == executable:
                        binary_sha = static_elf_digest(contents, architecture)
                    elif path == docs + "SBOM.cdx.json":
                        require(entry.size <= 8 * oci.MIB, "coordinator SBOM exceeds 8 MiB")
                        inventory = oci.document(contents.read())
                    elif path == docs + "notices.tar.gz":
                        notices_sha = hashlib.file_digest(contents, "sha256").hexdigest()
    require(present_dirs == required_dirs.keys() and present == expected, "incomplete static coordinator filesystem")
    subject = inventory["metadata"]["component"]
    properties = inventory["metadata"]["properties"]
    build = {item["name"]: item["value"] for item in properties}
    target = {"amd64": "x86_64", "arm64": "aarch64"}[architecture] + "-unknown-linux-musl"
    require(len(build) == len(properties) and subject["name"] == "compute-server"
            and subject["hashes"] == [{"alg": "SHA-256", "content": binary_sha}]
            and build.get("compute-pool:notices-sha256") == notices_sha
            and build.get("compute-pool:cargo-lock-sha256") == hashlib.sha256(cargo_lock.read_bytes()).hexdigest()
            and build.get("compute-pool:target-triple") == target,
            "static coordinator SBOM differs from the executable, notices or lockfile")


def docker_image(source, sizes, documents, manifest_digest, platform, kind, files, known_layers):
    """Verify and size all layers before streaming the portable docker-load archive."""
    manifest = oci.document(documents[manifest_digest])
    config_id = manifest["config"]["digest"]
    config_bytes = documents[config_id]
    require(manifest["schemaVersion"] == 2 and manifest["config"]["mediaType"] in oci.CONFIG
            and manifest["config"]["size"] == len(config_bytes), "invalid image config descriptor")
    config = oci.document(config_bytes)
    require(f'{config["os"]}/{config["architecture"]}' == platform, "image config platform differs")
    if kind == "server":
        require(config["config"].get("Entrypoint") == ["/usr/local/bin/compute-server"],
                "expected coordinator entrypoint")
    require(config["rootfs"]["type"] == "layers", "unsupported image root filesystem")
    diff_ids = config["rootfs"]["diff_ids"]
    require(0 < len(diff_ids) == len(manifest["layers"]) <= 128, "invalid image layer count")
    config_name = blob_name(config_id)
    files.append((config_name, config_bytes))
    paths, portable_layers = [], []
    expanded_bytes = 0
    check_budget = kind == "server"
    labels = config["config"].get("Labels") or {}
    static_coordinator = check_budget and labels.get(oci.RUNTIME_LABEL) == "static-musl"
    budget = STATIC_COORDINATOR_BUDGET if static_coordinator else COORDINATOR_LAYER_BUDGET
    budget_error = f"coordinator image layers exceed {budget // oci.MIB} MiB uncompressed"
    for layer, diff_id in zip(manifest["layers"], diff_ids):
        blob_name(diff_id)
        require(layer["mediaType"] in LAYER_FORMATS, "export OCI layers with gzip or uncompressed tar")
        require(sizes.get(layer["digest"]) == layer["size"], "invalid OCI layer descriptor")
        name = blob_name(layer["digest"])
        media_type = LAYER_FORMATS[layer["mediaType"]]
        existing = known_layers.get(name)
        if existing is None:
            try:
                entry = source.getmember(name)
            except KeyError:
                entry = source.getmember("./" + name)
            require(entry.isreg() and not entry.issparse() and entry.size == layer["size"],
                    "invalid OCI layer descriptor")
            size = 0
            with layer_reader(source, entry, media_type.endswith("+gzip")) as stream:
                reader = HashReader(stream)
                for block in iter(lambda: reader.read(oci.MIB), b""):
                    size += len(block)
                    require(size <= 1024 * oci.MIB, "layer exceeds 1 GiB")
                    require(not check_budget or expanded_bytes + size <= budget, budget_error)
                reader.verify(diff_id)
            existing = Layer(source, entry, media_type, layer["digest"], diff_id, size)
            known_layers[name] = existing
            files.append((name, existing))
        else:
            require((media_type, diff_id, layer["size"]) ==
                    (existing.media_type, existing.diff_id, existing.entry.size),
                    "repeated layer has inconsistent descriptor or expanded digest")
        expanded_bytes += existing.expanded_size
        require(not check_budget or expanded_bytes <= budget, budget_error)
        paths.append(name)
        portable_layers.append({"mediaType": media_type, "size": layer["size"], "digest": layer["digest"]})
    portable = json_bytes({
        "schemaVersion": 2, "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "config": {"mediaType": "application/vnd.oci.image.config.v1+json", "size": len(config_bytes), "digest": config_id},
        "layers": portable_layers,
    })
    manifest_id = oci.digest(portable)
    tag = f"localhost/compute-pool-release/{kind}:{manifest_id[7:]}"
    files.append((blob_name(manifest_id), portable))
    descriptor = {"mediaType": "application/vnd.oci.image.manifest.v1+json", "digest": manifest_id, "size": len(portable),
                  "annotations": {"io.containerd.image.name": tag, "org.opencontainers.image.ref.name": tag}}
    identity = {"config": config_id, "manifest": manifest_id, "layers": diff_ids}
    return identity, descriptor, {"Config": config_name, "RepoTags": [tag], "Layers": paths}


def image_entries(files):
    def pad(length, block):
        return length + (-length % block)

    entries = [(file_info(name, data.entry.size if isinstance(data, Layer) else len(data)), data)
               for name, data in files]
    headers = sum(len(info.tobuf()) for info, _ in entries)
    contents = headers + sum(pad(info.size, tarfile.BLOCKSIZE) for info, _ in entries)
    total = pad(contents + 2 * tarfile.BLOCKSIZE, tarfile.RECORDSIZE)
    require(total <= IMAGE_ARCHIVE_BUDGET, "image archive exceeds 2 GiB")
    expanded = headers + sum(pad(data.expanded_size if isinstance(data, Layer) else info.size, tarfile.BLOCKSIZE)
                             for info, data in entries)
    require(pad(expanded + 2 * tarfile.BLOCKSIZE, tarfile.RECORDSIZE) <= IMAGE_ARCHIVE_BUDGET,
            "expanded image archive exceeds 2 GiB")
    return entries, total


def write_images(stream, entries):
    with stream, tarfile.open(fileobj=stream, mode="w|") as archive:
        for info, data in entries:
            if isinstance(data, Layer):
                data.write(archive, info)
            else:
                archive.addfile(info, io.BytesIO(data))


def add_images(kit, name, entries, size):
    # The pipe bounds memory while both nested archives use Python's tar writer.
    read_fd, write_fd = os.pipe()
    with os.fdopen(write_fd, "wb") as output, ThreadPoolExecutor(max_workers=1) as writer:
        produce = writer.submit(write_images, output, entries)
        with os.fdopen(read_fd, "rb") as images:
            try:
                add_file(kit, name, images, size)
                require(not images.read(1), "image archive exceeds its planned size")
            except BaseException:
                images.close()
                try:
                    produce.result()
                except BrokenPipeError:
                    pass
                raise
        produce.result()


def postgres_pin(compose):
    match = re.search(r"(?m)^    image: postgres@(sha256:[0-9a-f]{64})$", compose)
    require(match, "expected an immutable PostgreSQL image in Compose")
    return match[1]


def postgres_descriptor(pg_index, expected_pin, platform):
    require(len(pg_index) <= oci.MIB and oci.digest(pg_index) == expected_pin,
            "PostgreSQL index differs from the Compose pin")
    os_name, arch = platform.split("/")
    pg_refs = [r for r in oci.document(pg_index)["manifests"]
               if (r.get("platform", {}).get("os"), r.get("platform", {}).get("architecture")) == (os_name, arch)]
    require(len(pg_refs) == 1 and pg_refs[0]["mediaType"] in oci.MANIFEST, "expected one PostgreSQL platform image")
    blob_name(pg_refs[0]["digest"])
    return pg_refs[0]


def fetch_postgres(directory, platform, root=ROOT):
    registry = "docker://docker.io/library/postgres@"
    pin = postgres_pin((root / "compose.container.yaml").read_text())
    index = subprocess.check_output(["skopeo", "inspect", "--raw", registry + pin])
    desc = postgres_descriptor(index, pin, platform)
    path, archive = directory / "postgres-index.json", directory / "postgres.oci.tar"
    path.write_bytes(index)
    subprocess.run(["skopeo", "copy", "--preserve-digests", registry + desc["digest"],
                    "oci-archive:" + str(archive)], check=True)
    return path, archive


def coordinator(server_source, sizes, docs, record, platform, root, files, known_layers):
    manifest = oci.document(docs[record["manifest_digest"]])
    config = oci.document(docs[manifest["config"]["digest"]])
    labels = config["config"].get("Labels")
    require(isinstance(labels, dict) and labels.get(SOURCE_LABEL) == build_inputs_sha256(root),
            "coordinator image build inputs differ from this release checkout; rebuild with POOL_SOURCE_SHA256")
    image = docker_image(
        server_source, sizes, docs, record["manifest_digest"], platform, "server", files, known_layers)
    if record.get("runtime") == "static-musl":
        layers = [known_layers[blob_name(item["digest"])] for item in manifest["layers"]]
        require(1 <= len(layers) <= 2, "expected one static coordinator payload layer")
        check_static_layer(layers[0], config["config"], platform.split("/")[1], root / "Cargo.lock")
        # BuildKit can emit an empty layer for WORKDIR after the state directory was copied.
        for layer in layers[1:]:
            require(1024 <= layer.expanded_size <= tarfile.RECORDSIZE, "unexpected extra static coordinator layer")
            with layer_reader(layer.source, layer.entry, layer.media_type.endswith("+gzip")) as stream:
                require(not any(stream.read()), "unexpected extra static coordinator layer")
    return image


def portable_images(files, version, platform, server_image, pg_image):
    server_id, server_ref, server_item = server_image
    pg_id, pg_ref, pg_item = pg_image
    release = {"format": 2, "version": version, "platform": platform,
               "images": {"server": server_id, "postgres": pg_id}}
    files.extend((
        ("oci-layout", b'{"imageLayoutVersion":"1.0.0"}'),
        ("index.json", json_bytes({"schemaVersion": 2, "manifests": [server_ref, pg_ref]})),
        ("manifest.json", json_bytes([server_item, pg_item])),
    ))
    entries, size = image_entries(files)
    check_kit_size(size)
    return release, entries, size


def installation_files(root, compose, release):
    pin = postgres_pin(compose)
    # Classic and containerd stores can report different local IDs for the same portable image.
    # The launcher supplies the ID it verified. Direct Compose inspection needs no launcher state.
    def image_selector(service):
        return "${POOL_RELEASE_" + service.upper() + "_ID:-" + release["images"][service]["config"] + "}"
    require(compose.count("    image: ${POOL_SERVER_IMAGE:-compute-pool-server:local}\n") == 2
            and compose.count("    build: .\n") == 1, "unsupported source Compose image configuration")
    compose = compose.replace("    image: postgres@" + pin, "    image: " + image_selector("postgres"))
    compose = compose.replace("${POOL_SERVER_IMAGE:-compute-pool-server:local}", image_selector("server"))
    compose = compose.replace("    build: .\n", "")
    return {
        **{name: (root / name).read_bytes() for name in SOURCE_FILES},
        "compose.container.yaml": compose.encode(),
        "compose.external.yaml": (root / "compose.external.yaml").read_bytes(),
        "external-postgres.md": external_postgres(root),
        "release.json": json_bytes(release),
        "INSTALL.md": with_commands(root, (root / "docs/container-bundle.md").read_bytes(), docker=True),
        "docker-rollback.md": (root / "docs/docker-rollback.md").read_bytes(),
    }


def pack(server, server_index, pg_index_file, pg, platform, output_dir, version, root=ROOT):
    require(re.fullmatch(r"[0-9A-Za-z][0-9A-Za-z._-]{0,63}", version), "invalid release version")
    output = output_dir / f"compute-pool-server-{version}-{platform.replace('/', '-')}.tar.gz"
    if os.path.lexists(output):
        raise FileExistsError(f"Release archive already exists: {output}")
    compose = (root / "compose.container.yaml").read_text()
    pin = postgres_pin(compose)
    with tempfile.TemporaryDirectory(dir=output_dir) as temp, ExitStack() as sources:
        temp = Path(temp)
        server_source, sizes, docs = sources.enter_context(image_source(server))
        receipt = oci.verify_data(sizes, docs, [platform], server_index, require_provenance=True)
        record = receipt["platforms"][platform]
        provenance = record["provenance"]
        files, known_layers = [], {}
        server_image = coordinator(server_source, sizes, docs, record, platform, root, files, known_layers)
        if pg_index_file is None:
            pg_index_file, pg = fetch_postgres(temp, platform, root)
        require(pg_index_file.stat().st_size <= oci.MIB, "PostgreSQL index exceeds 1 MiB")
        pg_index = pg_index_file.read_bytes()
        pg_source_ref = postgres_descriptor(pg_index, pin, platform)
        pg_manifest = pg_source_ref["digest"]
        pg_source, pg_sizes, pg_docs = sources.enter_context(image_source(pg))
        require(pg_sizes.get(pg_manifest) == pg_source_ref["size"], "PostgreSQL image differs pinned platform manifest")
        pg_image = docker_image(
            pg_source, pg_sizes, pg_docs, pg_manifest, platform, "postgres", files, known_layers)
        release, entries, size = portable_images(files, version, platform, server_image, pg_image)
        prefix = KIT_ROOT + "/"
        with open(temp / "kit", "xb") as raw, gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0, compresslevel=3) as zipped, tarfile.open(fileobj=zipped, mode="w|") as kit:
            support = {
                **installation_files(root, compose, release),
                "evidence/server-sbom-receipt.json": json_bytes(receipt),
                "evidence/server-index.json": docs.get(server_index, docs["index.json"]),
                "evidence/server-image.json": docs[record["manifest_digest"]],
                "evidence/server-attestation.json": docs[record["attestation_manifest_digest"]],
                "evidence/server-spdx-statement.json": docs[record["spdx_statement_digest"]],
                "evidence/server-provenance-statement.json": docs[provenance["statement_digest"]],
                "evidence/postgres-index.json": pg_index,
                "evidence/postgres-image.json": pg_docs[pg_manifest],
            }
            if provenance["attestation_manifest_digest"] != record["attestation_manifest_digest"]:
                support["evidence/server-provenance-attestation.json"] = docs[provenance["attestation_manifest_digest"]]
            check_support_files({name: len(data) for name, data in support.items()})
            for name, data in support.items():
                add_bytes(kit, prefix + name, data)
            add_images(kit, prefix + "images.tar", entries, size)
        check_kit_size((temp / "kit").stat().st_size)
        sources.close()
        os.link(temp / "kit", output)
    return output


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("server-oci", "output-dir"):
        parser.add_argument("--" + option, type=Path, required=True)
    parser.add_argument("--fetch-postgres", action="store_true", help="use Skopeo to fetch the pinned PostgreSQL platform")
    parser.add_argument("--postgres-index", type=Path)
    parser.add_argument("--postgres-oci", type=Path)
    parser.add_argument("--expect-server-index", required=True)
    parser.add_argument("--version", required=True, help="release version or source revision")
    parser.add_argument("--platform", choices=("linux/amd64", "linux/arm64"), required=True)
    args = parser.parse_args()
    if (args.fetch_postgres and (args.postgres_index or args.postgres_oci)
            or not args.fetch_postgres and not (args.postgres_index and args.postgres_oci)):
        parser.error("select --fetch-postgres or supply both --postgres-index and --postgres-oci")
    try:
        print(pack(args.server_oci, args.expect_server_index, args.postgres_index, args.postgres_oci,
                   args.platform, args.output_dir, args.version))
    except (OSError, EOFError, KeyError, ValueError, TypeError, subprocess.CalledProcessError, tarfile.TarError) as exc:
        sys.exit(f"Unable to package Docker release: {exc}")
