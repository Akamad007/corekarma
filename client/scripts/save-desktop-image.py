"""Assemble a single-platform Docker-load archive from a verified Scratch rootfs."""
import argparse
from contextlib import nullcontext
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import stat
import tarfile
import tempfile

from offline_image import new_kit
from release_evidence import MAX_RUNTIME_BYTES, MAX_RUNTIME_MIB, copy_bounded


OCI = "application/vnd.oci.image."


def json_bytes(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":")).encode()


def add_file(archive, path, data, size):
    member = tarfile.TarInfo(path)
    member.size = size
    archive.addfile(member, data)


def blob_path(descriptor):
    return "blobs/sha256/" + descriptor["digest"].removeprefix("sha256:")


def add_document(archive, kind, value):
    data = json_bytes(value)
    desc = {"mediaType": OCI + kind, "size": len(data),
            "digest": "sha256:" + hashlib.sha256(data).hexdigest()}
    add_file(archive, blob_path(desc), io.BytesIO(data), len(data))
    return desc


def assemble(role, arch, rootfs, output, *, compress=False):
    if role == "provider":
        tag = f"compute-pool-provider:offline-{arch}"
        binary = "compute-agent"
        env = ["PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"]
        command = ["run", "/state", "/run/compute-pool/worker.sock"]
    else:
        tag = f"compute-pool-client:offline-{arch}"
        binary, env, command = "compute-cli", ["HOME=/state"], ["container-desktop"]
    platform = {"os": "linux", "architecture": arch}
    diff = hashlib.sha256()
    with tempfile.TemporaryFile(dir=output.parent) as layer:
        with os.fdopen(os.open(rootfs, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW), "rb") as source:
            info = os.fstat(source.fileno())
            if not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= MAX_RUNTIME_BYTES:
                raise ValueError(f"expected a regular rootfs tar of at most {MAX_RUNTIME_MIB} MiB")
            with gzip.GzipFile(filename="", fileobj=layer, mode="wb", compresslevel=6, mtime=0) as compressed:
                copy_bounded(source, compressed, MAX_RUNTIME_BYTES, diff)
        size = layer.tell()
        layer.seek(0)
        desc = {"mediaType": OCI + "layer.v1.tar+gzip", "size": size,
                "digest": "sha256:" + hashlib.file_digest(layer, "sha256").hexdigest()}
        layer.seek(0)
        with (
            new_kit(output) as staged,
            (gzip.GzipFile(filename="", fileobj=staged, mode="wb", compresslevel=6, mtime=0)
             if compress else nullcontext(staged)) as stream,
            tarfile.open(fileobj=stream, mode="w|", format=tarfile.USTAR_FORMAT) as tar,
        ):
            add_file(tar, blob_path(desc), layer, size)
            config = add_document(tar, "config.v1+json", {
                **platform,
                "rootfs": {"type": "layers", "diff_ids": ["sha256:" + diff.hexdigest()]},
                "history": [{"created_by": f"Compute Pool {role} rootfs"}],
                "config": {"User": "10001:10001", "WorkingDir": "/state", "Env": env,
                           "Entrypoint": ["/usr/local/bin/" + binary], "Cmd": command},
            })
            manifest = add_document(tar, "manifest.v1+json", {
                "schemaVersion": 2, "mediaType": OCI + "manifest.v1+json", "config": config, "layers": [desc],
            })
            manifest.update(platform=platform, annotations={
                "io.containerd.image.name": "docker.io/library/" + tag,
                "org.opencontainers.image.ref.name": tag.split(":")[1],
            })
            for name, value in {
                "oci-layout": {"imageLayoutVersion": "1.0.0"},
                "index.json": {"schemaVersion": 2, "mediaType": OCI + "index.v1+json", "manifests": [manifest]},
                "manifest.json": [{"Config": blob_path(config), "RepoTags": [tag], "Layers": [blob_path(desc)]}],
            }.items():
                data = json_bytes(value)
                add_file(tar, name, io.BytesIO(data), len(data))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gzip", action="store_true", help="Write a gzip-compressed Docker-load archive")
    parser.add_argument("--role", choices=["desktop", "provider"], default="desktop")
    parser.add_argument("architecture", choices=["amd64", "arm64"])
    parser.add_argument("rootfs", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    try:
        assemble(args.role, args.architecture, args.rootfs, args.output, compress=args.gzip)
    except (OSError, ValueError) as error:
        parser.exit(1, f"Unable to assemble {args.role} image: {error}\n")
