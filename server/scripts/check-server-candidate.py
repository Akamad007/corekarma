#!/usr/bin/env python3
"""Compare a freshly authenticated, extracted server kit with this checkout before Docker access."""

import argparse
import importlib.util
from pathlib import Path
import tarfile

spec = importlib.util.spec_from_file_location("pack", Path(__file__).with_name("package-container.py"))
pack = importlib.util.module_from_spec(spec)
spec.loader.exec_module(pack)
oci = pack.oci
require = oci.require


def server_evidence(evidence, platform):
    # A kit retains the selected platform's evidence, not the entire BuildKit export.
    # Check the signed receipt's links here. Full provenance validation runs at packaging.
    receipt = oci.document((evidence / "server-sbom-receipt.json").read_bytes())
    record = receipt["platforms"][platform]
    provenance = record["provenance"]
    expected = {
        "index": receipt["release_index_digest"],
        "image": record["manifest_digest"],
        "attestation": record["attestation_manifest_digest"],
        "spdx-statement": record["spdx_statement_digest"],
        "provenance-statement": provenance["statement_digest"],
    }
    if provenance["attestation_manifest_digest"] != expected["attestation"]:
        expected["provenance-attestation"] = provenance["attestation_manifest_digest"]
    else:
        require(not (evidence / "server-provenance-attestation.json").exists(), "unexpected provenance manifest")
    documents = {}
    for name, digest in expected.items():
        documents[name] = (evidence / f"server-{name}.json").read_bytes()
        require(oci.digest(documents[name]) == digest, f"server {name} differs from signed receipt")
    return record, documents


def compare_images(archive, entries, size):
    # image_source already verified each blob digest. Check both image-store layouts,
    # including the classic Docker manifest which is not content-addressed.
    members = archive.getmembers()
    require(len(members) == len(entries) and archive.fileobj.seek(0, 2) == size,
            "unexpected image archive size or file count")
    for member, (info, data) in zip(members, entries, strict=True):
        require(member.name == info.name and member.size == info.size, "unexpected image archive layout")
        if not isinstance(data, pack.Layer):
            with archive.extractfile(member) as stream:
                require(stream.read() == data, f"image metadata mismatch in {info.name}")


def check_candidate(kit, root=pack.ROOT):
    release = oci.document((kit / "release.json").read_bytes())
    platform = release["platform"]
    evidence = kit / "evidence"
    record, documents = server_evidence(evidence, platform)
    compose = (root / "compose.container.yaml").read_text()
    files, layers = [], {}
    with pack.image_source(kit / "images.tar") as (source, sizes, docs):
        docs[record["manifest_digest"]] = documents["image"]
        config = oci.document(docs[oci.document(documents["image"])["config"]["digest"]])
        runtime = oci.runtime_evidence(config, oci.document(documents["spdx-statement"])["predicate"])
        require(runtime == {k: record[k] for k in ("runtime", "debian_packages") if k in record},
                "coordinator runtime differs from signed receipt")
        server = pack.coordinator(source, sizes, docs, record, platform, root, files, layers)
        postgres = pack.postgres_descriptor(
            (evidence / "postgres-index.json").read_bytes(), pack.postgres_pin(compose), platform)
        raw = (evidence / "postgres-image.json").read_bytes()
        require(oci.digest(raw) == postgres["digest"] and len(raw) == postgres["size"],
                "PostgreSQL manifest differs from pinned platform")
        docs[postgres["digest"]] = raw
        pg = pack.docker_image(source, sizes, docs, postgres["digest"], platform, "postgres", files, layers)
        expected, entries, size = pack.portable_images(files, release["version"], platform, server, pg)
        compare_images(source, entries, size)
    for name, data in pack.installation_files(root, compose, expected).items():
        require((kit / name).read_bytes() == data, f"{name} differs from this release checkout")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("kit", type=Path)
    args = parser.parse_args()
    try:
        check_candidate(args.kit)
    except (OSError, EOFError, KeyError, ValueError, TypeError, AttributeError, tarfile.TarError) as exc:
        parser.exit(1, f"Server candidate rejected: {exc}\n")
    print("PASS server build inputs, portable images, PostgreSQL pin and installation files match checkout")
