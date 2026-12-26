"""Make a deterministic, scratch-only OCI image for the native Ubuntu client."""
import argparse
from hashlib import sha256
import io
import json
from pathlib import Path
import struct
import tarfile

REPOSITORY = "127.0.0.1:5000/compute-pool/line-stats"


def encode(data):
    return json.dumps(data, sort_keys=True, separators=(",", ":")).encode()


def descriptor(data, kind):
    return {"size": len(data), "digest": "sha256:" + sha256(data).hexdigest(),
            "mediaType": "application/vnd.oci.image." + kind}


def checked_binary(path, arch):
    with path.open("rb") as source:
        data = source.read(30 * 1024 * 1024 + 1)
    if not 64 <= len(data) <= 30 * 1024 * 1024 or data[:6] != b"\x7fELF\x02\x01":
        raise ValueError("Expected a bounded Linux ELF64 binary")
    if int.from_bytes(data[18:20], "little") != {"amd64": 62, "arm64": 183}[arch]:
        raise ValueError("CPU executable is for a different architecture")
    offset, = struct.unpack_from("<Q", data, 32)
    size, count = struct.unpack_from("<HH", data, 54)
    if size != 56 or not count or offset + size * count > len(data):
        raise ValueError("Invalid ELF program headers")
    if any(struct.unpack_from("<I", data, offset + i * size)[0] == 3 for i in range(count)):
        raise ValueError("Scratch images require a statically linked executable")
    return data


def image(binary, arch):
    data = checked_binary(binary, arch)
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w", format=tarfile.USTAR_FORMAT) as archive:
        for directory, mode in (("work", 0o755), ("tmp", 0o1777)):
            entry = tarfile.TarInfo(directory)
            entry.type, entry.mode = tarfile.DIRTYPE, mode
            archive.addfile(entry)
        program = tarfile.TarInfo("work/line-stats")
        program.mode, program.size = 0o755, len(data)
        archive.addfile(program, io.BytesIO(data))
    layer = stream.getvalue()
    desc = descriptor(layer, "layer.v1.tar")
    config = encode({"os": "linux", "architecture": arch,
                     "config": {"User": "65532:65532", "Entrypoint": ["/work/line-stats"]},
                     "rootfs": {"type": "layers", "diff_ids": [desc["digest"]]}})
    manifest = encode({"schemaVersion": 2, "mediaType": "application/vnd.oci.image.manifest.v1+json",
                       "config": descriptor(config, "config.v1+json"), "layers": [desc]})
    return (REPOSITORY + "@sha256:" + sha256(manifest).hexdigest(),
            {"manifest.json": manifest, "config.json": config, "layer.tar": layer})


def bundle(root, profile, binary, arch):
    review = profile.get("bundled_cpu")
    if binary is None and review is None:
        return
    if not binary or not isinstance(review, dict) or review.get("purpose") != "catalog":
        raise ValueError("Provide both --line-stats and a signed bundled_cpu catalog review")
    reference, files = image(binary, arch)
    # The privileged client independently authenticates the publisher signature
    # against the installed site key before contacting Docker.
    template = json.loads(review["payload"])
    policy = profile["policy"]
    if (template["image"] != reference or template["kind"] != "line-stats"
            or reference not in policy["images"]
            or f"line-stats/{template['version']}" not in policy["templates"]):
        raise ValueError("CPU image does not match the reviewed template and provider policy")
    dest = root / "usr/share/corekarma/cpu"
    dest.mkdir(parents=True)
    for name, content in files.items():
        (dest / name).write_bytes(content)
        (dest / name).chmod(0o644)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("arch", choices=["amd64", "arm64"])
    args = parser.parse_args()
    print(image(args.binary, args.arch)[0])
