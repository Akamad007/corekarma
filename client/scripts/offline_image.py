"""Validate the Docker and OCI views of the single image in a Compute Pool kit."""
from contextlib import contextmanager
import gzip
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import tarfile
import tempfile
from typing import NamedTuple

from release_evidence import (
    DOC_DIR, MAX_NOTICES_BYTES, MAX_RUNTIME_BYTES, MAX_RUNTIME_MIB, MAX_SBOM_BYTES, NOTICES, SBOM,
    copy_bounded, elf_sha256, file_sha256, unique_fields, verify_evidence,
)


def require(condition, reason):
    if not condition:
        raise ValueError("invalid offline image: " + reason)


# Historical kits also use the general archive reader for upgrade checks.
MAX_COMPRESSED = 140 * 1024 * 1024
MAX_EXPANDED = 160 * 1024 * 1024
# Allow archive metadata and gzip overhead in addition to the runtime layer budget.
MAX_RELEASE_ARCHIVE_BYTES = MAX_RUNTIME_BYTES + 4 * 1024 * 1024
PROJECT_LICENSE = f"{DOC_DIR}/LICENSE"
DESKTOP_PRIVATE_DIRS = {"state", "run/compute-client"}
MANIFEST_CONFIG_MEDIA = {
    "application/vnd.oci.image.manifest.v1+json": "application/vnd.oci.image.config.v1+json",
    "application/vnd.docker.distribution.manifest.v2+json": "application/vnd.docker.container.image.v1+json",
}


def inspect_release_layer(layer, role, binary_path, arch, evidence, seen):
    allowed_files = {
        binary_path, f"{DOC_DIR}/{SBOM}", f"{DOC_DIR}/{NOTICES}",
        PROJECT_LICENSE, "etc/passwd", "etc/group",
    }
    allowed_dirs = {
        "usr", "usr/local", "usr/local/bin", "usr/share", "usr/share/doc", DOC_DIR,
        "etc", "run", "run/compute-client", "state", "tmp",
    }
    with tarfile.open(fileobj=layer, mode="r:") as tar:
        for entry in tar:
            if entry.isdir():
                require(entry.name in allowed_dirs, "unexpected scratch image directory")
                if role == "consumer":
                    if entry.name in DESKTOP_PRIVATE_DIRS:
                        require((entry.uid, entry.gid, entry.mode) == (10001, 10001, 0o700),
                                f"invalid desktop private directory ownership or permissions: {entry.name}")
                        seen.add(entry.name)
                    elif entry.name == "run":
                        require((entry.uid, entry.gid, entry.mode) == (0, 0, 0o755),
                                "invalid desktop run directory ownership or permissions")
                continue
            require(
                entry.name in allowed_files and entry.name not in seen
                and entry.isreg() and not entry.issparse() and entry.uid == 0 and entry.gid == 0
                and entry.mode & 0o7022 == 0,
                "unexpected or duplicate scratch image file",
            )
            seen.add(entry.name)
            with tar.extractfile(entry) as source:
                if entry.name == binary_path:
                    require(entry.mode & 0o111 == 0o111, "scratch image executable cannot run")
                    evidence["binary"] = elf_sha256(source, arch, MAX_RUNTIME_BYTES)
                elif entry.name == f"{DOC_DIR}/{SBOM}":
                    require(0 < entry.size <= MAX_SBOM_BYTES, "invalid release SBOM size")
                    evidence[SBOM] = source.read()
                elif entry.name == PROJECT_LICENSE:
                    expected = (Path(__file__).resolve().parents[1] / "LICENSE").read_bytes()
                    require(entry.size == len(expected) and source.read() == expected,
                            "project LICENSE differs from release checkout")
                elif entry.name == f"{DOC_DIR}/{NOTICES}":
                    require(source.read(2) == b"\x1f\x8b", "invalid release notice archive")
                    source.seek(0)
                    evidence[NOTICES] = file_sha256(source, MAX_NOTICES_BYTES)


@contextmanager
def open_image(path, limit):
    flags = os.O_RDONLY
    if os.name == "nt":
        # The legacy upgrade check reads images extracted into its private kit directory.
        meta = os.lstat(path)
        require(stat.S_ISREG(meta.st_mode) and not meta.st_file_attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT,
                "invalid archive file")
        flags |= os.O_BINARY
    else:
        flags |= os.O_NONBLOCK | os.O_NOFOLLOW
    with os.fdopen(os.open(path, flags), "rb") as source:
        meta = os.fstat(source.fileno())
        require(stat.S_ISREG(meta.st_mode) and meta.st_size <= limit, "invalid archive file")
        yield source


@contextmanager
def verified_image(path, tag, *, release=None):
    """Pin the exact bytes used for configuration checks, checksum and kit assembly."""
    limit = MAX_COMPRESSED if release is None else MAX_RELEASE_ARCHIVE_BYTES
    with open_image(path, limit) as source, tempfile.TemporaryDirectory() as directory:
        snapshot = Path(directory) / "image.tar.gz"
        digest = hashlib.sha256()
        with snapshot.open("xb") as staged:
            copy_bounded(source, staged, limit, digest)
        yield snapshot, inspect_image(snapshot, tag, release=release), digest.hexdigest()


@contextmanager
def new_kit(path):
    """Publish a fully written kit without replacing any previous output."""
    with tempfile.NamedTemporaryFile(dir=path.parent) as staged:
        yield staged
        staged.flush()
        os.fsync(staged.fileno())
        os.link(staged.name, path)


class ImageDetails(NamedTuple):
    config: dict
    ids: tuple[str, str]


def image_config(archive, tag, *, release=None):
    return inspect_image(archive, tag, release=release).config


def inspect_image(archive, tag, *, release=None):
    """Read Docker and OCI identities from the same bounded, verified scan."""
    packed_limit = MAX_COMPRESSED if release is None else MAX_RELEASE_ARCHIVE_BYTES
    expanded_limit = MAX_EXPANDED if release is None else MAX_RELEASE_ARCHIVE_BYTES
    with (open_image(archive, packed_limit) as source, gzip.GzipFile(fileobj=source) as compressed,
          tempfile.TemporaryFile() as expanded):
        copy_bounded(compressed, expanded, expanded_limit)
        expanded.seek(0)
        with tarfile.open(fileobj=expanded, mode="r:") as tar:
            return _config(tar, tag, release)


def _config(tar, tag, release):
    files = {}
    for entry in tar:
        require(entry.name not in files and len(files) < 64, "duplicate or excess entries")
        if entry.name in ("blobs", "blobs/sha256"):
            require(entry.isdir(), "invalid blob directory")
        else:
            require(entry.type in (tarfile.REGTYPE, tarfile.AREGTYPE)
                    and 0 <= entry.size <= 128 * 1024 * 1024, "invalid file")
            require(entry.name in ("oci-layout", "index.json", "manifest.json") or
                    re.fullmatch(r"blobs/sha256/[0-9a-f]{64}", entry.name), "unexpected file")
        files[entry.name] = entry

    def document(name):
        entry = files[name]
        require(entry.size <= 1024 * 1024, "oversized metadata")
        with tar.extractfile(entry) as stream:
            return json.load(stream, object_pairs_hook=unique_fields)

    used = set()

    def blob(descriptor, media_types):
        require(descriptor["mediaType"] in media_types and "urls" not in descriptor
                and "data" not in descriptor, "unsupported descriptor")
        digest = descriptor["digest"]
        require(re.fullmatch(r"sha256:[0-9a-f]{64}", digest), "invalid digest")
        name = "blobs/" + digest.replace(":", "/")
        require(files[name].size == descriptor["size"], "descriptor size mismatch")
        if name not in used:
            with tar.extractfile(files[name]) as stream:
                require(hashlib.file_digest(stream, "sha256").hexdigest() == digest[7:],
                        "blob digest mismatch")
            used.add(name)
        return name

    require(document("oci-layout") == {"imageLayoutVersion": "1.0.0"}, "unsupported layout")
    docker, = document("manifest.json")
    require(set(docker) == {"Config", "RepoTags", "Layers"}, "unsupported Docker manifest fields")
    require(docker["RepoTags"] == [tag], "unexpected Docker tag")
    index = document("index.json")
    require(index["schemaVersion"] == 2 and index["mediaType"] == "application/vnd.oci.image.index.v1+json",
            "unsupported index")
    image, = index["manifests"]
    require(image["annotations"].get("io.containerd.image.name") == "docker.io/library/" + tag
            and image["annotations"].get("org.opencontainers.image.ref.name") == tag.split(":")[1],
            "unexpected OCI tag")
    media = image["mediaType"]
    manifest = document(blob(image, MANIFEST_CONFIG_MEDIA))
    require(manifest["schemaVersion"] == 2 and manifest["mediaType"] == media, "unsupported manifest")
    config = blob(manifest["config"], {MANIFEST_CONFIG_MEDIA[media]})
    layers = [blob(layer, {"application/vnd.oci.image.layer.v1.tar+gzip",
                           "application/vnd.docker.image.rootfs.diff.tar.gzip"})
              for layer in manifest["layers"]]
    require(layers and docker["Config"] == config and docker["Layers"] == layers,
            "Docker and OCI image contents differ")
    require(used == {name for name in files if name.startswith("blobs/sha256/")}, "unreferenced blob")
    ids = (manifest["config"]["digest"], image["digest"])
    config = document(config)
    if "platform" in image:
        check_platform(image["platform"], config["architecture"])
    if release is not None:
        role, arch = release
        check_runtime(config, role, arch)
        binary_path, = config["config"]["Entrypoint"]
        binary_path = binary_path.lstrip("/")
        evidence, seen = {}, set()
    rootfs = config["rootfs"]
    require(rootfs["type"] == "layers" and len(rootfs["diff_ids"]) == len(layers), "invalid layer identities")
    remaining = MAX_EXPANDED if release is None else MAX_RUNTIME_BYTES
    for name, expected in zip(layers, rootfs["diff_ids"]):
        digest = hashlib.sha256()
        with tar.extractfile(files[name]) as raw, gzip.GzipFile(fileobj=raw) as contents:
            if release is None:
                remaining -= copy_bounded(contents, None, remaining, digest)
            else:
                with tempfile.TemporaryFile() as payload:
                    try:
                        remaining -= copy_bounded(contents, payload, remaining, digest)
                    except ValueError as error:
                        raise ValueError(f"Offline runtime layers exceed {MAX_RUNTIME_MIB} MiB.") from error
                    payload.seek(0)
                    inspect_release_layer(payload, role, binary_path, arch, evidence, seen)
        require("sha256:" + digest.hexdigest() == expected, "uncompressed layer digest mismatch")
    if release is not None:
        if role == "consumer":
            require(DESKTOP_PRIVATE_DIRS <= seen, "missing desktop private directory")
        require(PROJECT_LICENSE in seen, "missing project LICENSE")
        require(set(evidence) == {"binary", SBOM, NOTICES}, "missing scratch image release evidence")
        verify_evidence(evidence[SBOM], evidence[NOTICES], evidence["binary"], Path(binary_path).name, arch)
    return ImageDetails(config, ids)


def check_platform(platform, arch):
    # These single-architecture kits advertise the baseline Linux target.
    variants = {"amd64": ("", "v1"), "arm64": ("", "v8", "v8.0")}
    require(isinstance(platform, dict) and arch in variants
            and platform.get("os") == "linux" and platform.get("architecture") == arch
            and platform.get("variant", "") in variants[arch]
            and platform.get("os.version", "") == "" and platform.get("os.features", []) == []
            and platform.get("features", []) == [], "unexpected platform")


def check_runtime(config, role, arch):
    if role == "consumer":
        binary, command, env = "compute-cli", ["container-desktop"], ["HOME=/state"]
    elif role == "provider":
        binary, command = "compute-agent", ["run", "/state", "/run/compute-pool/worker.sock"]
        env = ["PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"]
    else:
        raise ValueError("unknown image role")
    check_platform(config, arch)
    require(config["config"] == {
        "User": "10001:10001", "WorkingDir": "/state", "Env": env,
        "Entrypoint": ["/usr/local/bin/" + binary], "Cmd": command,
    }, "unexpected runtime configuration")
