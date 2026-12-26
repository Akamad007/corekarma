#!/usr/bin/env python3
"""Verify BuildKit SPDX attestations in a local OCI release archive."""
import argparse
import gzip
import hashlib
import json
import os
import re
import stat
import sys
import tarfile
from pathlib import Path
from urllib.parse import unquote

INDEX = {"application/vnd.oci.image.index.v1+json", "application/vnd.docker.distribution.manifest.list.v2+json"}
MANIFEST = {"application/vnd.oci.image.manifest.v1+json", "application/vnd.docker.distribution.manifest.v2+json"}
CONFIG = {"application/vnd.oci.image.config.v1+json", "application/vnd.docker.container.image.v1+json"}
PREDICATE = "https://spdx.dev/Document"
SLSA_V1 = "https://slsa.dev/provenance/v1"
SLSA_V02 = "https://slsa.dev/provenance/v0.2"
ATTESTATION = "application/vnd.docker.attestation.manifest.v1+json"
RUNTIME_LABEL = "io.compute-pool.runtime"
MIB = 1024 * 1024


def require(condition, message):
    if not condition:
        raise ValueError(message)


def unique_fields(pairs):
    obj = dict(pairs)
    require(len(pairs) == len(obj), "duplicate JSON field")
    return obj


def document(raw):
    return json.loads(raw, object_pairs_hook=unique_fields)


def digest(raw):
    return "sha256:" + hashlib.sha256(raw).hexdigest()


class BoundedStream:
    """Bound decompression including tar headers, padding and skipped entries."""
    def __init__(self, stream):
        self.stream = stream
        self.remaining = 2 * 1024 * MIB

    def read(self, size):
        data = self.stream.read(min(self.remaining + 1, size))
        self.remaining -= len(data)
        require(self.remaining >= 0, "expanded archive exceeds 2 GiB")
        return data


def read_archive(path):
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NONBLOCK), "rb") as source:
        return read_archive_stream(source)


def read_archive_stream(source):
    sizes, documents, seen = {}, {}, set()
    json_size = 0
    info = os.fstat(source.fileno())
    require(stat.S_ISREG(info.st_mode) and info.st_size <= 2 * 1024 * MIB, "expected a regular archive under 2 GiB")
    compressed = source.peek(2)[:2] == b"\x1f\x8b"
    stream = gzip.GzipFile(fileobj=source) if compressed else source
    with tarfile.open(fileobj=BoundedStream(stream), mode="r|") as archive:
        for entry in archive:
            name = entry.name.removeprefix("./")
            require(name not in seen and len(seen) < 2048, "duplicate or excessive archive entries")
            seen.add(name)
            if entry.isdir():
                require(name in (".", "", "blobs", "blobs/sha256"), "unexpected archive directory")
                continue
            require(entry.isreg() and not entry.issparse() and entry.size >= 0, "unexpected archive entry")
            is_blob = re.fullmatch(r"blobs/sha256/([a-f0-9]{64})", name)
            require(is_blob or name in {"index.json", "oci-layout", "manifest.json"}, "unexpected archive file")
            with archive.extractfile(entry) as data:
                first = data.read(4096)
                keep = name in {"index.json", "oci-layout"} or bool(is_blob and first.lstrip().startswith(b"{"))
                if keep:
                    json_size += entry.size
                    require(entry.size <= 80 * MIB and json_size <= 128 * MIB, "OCI metadata exceeds size budget")
                captured = bytearray(first) if keep else None
                checksum = hashlib.sha256(first)
                for part in iter(lambda: data.read(MIB), b""):
                    checksum.update(part)
                    if keep:
                        captured.extend(part)
            key = name
            if is_blob:
                require(checksum.hexdigest() == is_blob[1], "OCI blob digest mismatch")
                key = "sha256:" + is_blob[1]
                sizes[key] = entry.size
            if keep:
                documents[key] = captured
    require(document(documents["oci-layout"]) == {"imageLayoutVersion": "1.0.0"}, "unsupported OCI layout")
    return sizes, documents


def verify(path, platforms, expected_index=None, *, require_provenance=False):
    return verify_data(*read_archive(path), platforms, expected_index, require_provenance=require_provenance)


def check_buildkit_provenance(kind, predicate):
    require(isinstance(predicate, dict), "invalid SLSA provenance predicate")
    if kind == SLSA_V1:
        definition, details = predicate.get("buildDefinition"), predicate.get("runDetails")
        require(isinstance(definition, dict) and isinstance(details, dict), "invalid SLSA v1 build details")
        build_type, builder = definition.get("buildType"), details.get("builder")
        expected = "https://github.com/moby/buildkit/blob/master/docs/attestations/slsa-definitions.md"
    else:
        build_type, builder = predicate.get("buildType"), predicate.get("builder")
        expected = "https://mobyproject.org/buildkit@v1"
    require(build_type == expected, "expected a BuildKit SLSA build type")
    # BuildKit's default builder ID is the empty string.
    require(isinstance(builder, dict) and isinstance(builder.get("id"), str), "invalid SLSA builder")


def runtime_evidence(config, spdx):
    labels = config.get("config", {}).get("Labels") or {}
    runtime = labels.get(RUNTIME_LABEL, "debian")
    require(runtime in {"debian", "static-musl"}, "unsupported coordinator runtime")
    if runtime == "static-musl":
        packages = spdx.get("packages", [])
        require(isinstance(packages, list), "invalid SPDX package list")
        for package in packages:
            for reference in package.get("externalRefs", []):
                locator = reference.get("referenceLocator", "")
                require(not locator.startswith(("pkg:deb/", "pkg:apk/", "pkg:rpm/")),
                        "static coordinator unexpectedly contains operating system packages")
        return {"runtime": runtime}
    packages = {}
    for pkg in spdx["packages"]:
        name = pkg["name"]
        if name not in ("base-files", "libc6"):
            continue
        prefix = "pkg:deb/debian/" + name + "@"
        for ref_entry in pkg.get("externalRefs", []):
            locator = ref_entry.get("referenceLocator", "")
            if ref_entry.get("referenceType") != "purl" or not locator.startswith(prefix):
                continue
            version = pkg.get("versionInfo")
            require(isinstance(version, str) and version.strip() not in ("", "NOASSERTION", "NONE"),
                    "missing Debian package version")
            encoded = locator[len(prefix):].partition("?")[0].partition("#")[0]
            require(unquote(encoded) == version, "Debian package purl version mismatch")
            packages[name] = version
    require(set(packages) == {"base-files", "libc6"}, "SPDX lacks required Debian package evidence")
    return {"debian_packages": packages}


def verify_data(sizes, documents, platforms, expected_index=None, *, require_provenance=False):

    def check(desc, allowed=None):
        key = desc["digest"]
        require(isinstance(key, str) and key in sizes and type(desc["size"]) is int and sizes[key] == desc["size"],
                "invalid OCI descriptor size or digest")
        require(allowed is None or desc["mediaType"] in allowed, "unexpected descriptor media type")
        return key

    def load(desc, allowed):
        return document(documents[check(desc, allowed)])

    layout_hash = digest(documents["index.json"])
    index_hash = layout_hash
    index = document(documents["index.json"])
    # A BuildKit OCI tar can wrap its release index in an OCI layout index.
    if len(index["manifests"]) == 1 and index["manifests"][0]["mediaType"] in INDEX:
        require(index["schemaVersion"] == 2, "unsupported layout index")
        release = index["manifests"][0]
        index_hash, index = release["digest"], load(release, INDEX)
    require(index["schemaVersion"] == 2 and index.get("mediaType", "application/vnd.oci.image.index.v1+json") in INDEX,
            "unsupported release index")
    require(expected_index is None or expected_index == index_hash, "release index digest differs from expected digest")
    refs = index["manifests"]
    for ref in refs:
        check(ref, MANIFEST)
    results = {}
    for platform in platforms:
        os_name, arch = platform.split("/")
        require(os_name == "linux" and arch in {"amd64", "arm64"}, "expected linux/amd64 or linux/arm64")
        images = [r for r in refs if r.get("platform", {}).get("os") == os_name and r["platform"].get("architecture") == arch]
        require(len(images) == 1 and platform not in results, "expected exactly one release image for " + platform)
        image = images[0]
        manifest = load(image, MANIFEST)
        require(manifest["schemaVersion"] == 2 and manifest.get("mediaType", image["mediaType"]) == image["mediaType"],
                "unsupported image manifest")
        config = load(manifest["config"], CONFIG)
        require((config["os"], config["architecture"]) == (os_name, arch), "image config platform mismatch")
        for layer in manifest["layers"]:
            check(layer)
        statements = []
        provenances = []
        for ref in refs:
            annotations = ref.get("annotations", {})
            if (annotations.get("vnd.docker.reference.type") != "attestation-manifest"
                    and ref.get("artifactType") != ATTESTATION
                    and ref.get("platform", {}).get("os") != "unknown"):
                continue
            attestation = load(ref, MANIFEST)
            tagged = annotations.get("vnd.docker.reference.type") == "attestation-manifest"
            if not tagged and attestation.get("artifactType") != ATTESTATION:
                continue
            linked = annotations.get("vnd.docker.reference.digest")
            if "subject" in attestation:
                subject = check(attestation["subject"], MANIFEST)
                require(linked is None or linked == subject, "attestation manifest subject mismatch")
                linked = subject
            if linked != image["digest"]:
                continue
            require(attestation["schemaVersion"] == 2, "invalid attestation manifest")
            check(attestation["config"])
            for layer in attestation["layers"]:
                key = check(layer, {"application/vnd.in-toto+json"})
                statement = document(documents[key])
                kind = statement["predicateType"]
                require(layer.get("annotations", {}).get("in-toto.io/predicate-type", kind) == kind,
                        "predicate annotation mismatch")
                if kind != PREDICATE and not (require_provenance and kind in (SLSA_V1, SLSA_V02)):
                    continue
                require(statement["_type"] in {"https://in-toto.io/Statement/v0.1", "https://in-toto.io/Statement/v1"},
                        "unsupported in-toto statement")
                subjects = statement["subject"]
                require(subjects and all(s["digest"].get("sha256") == image["digest"][7:] for s in subjects),
                        "attestation statement subject does not match platform image")
                if kind != PREDICATE:
                    check_buildkit_provenance(kind, statement.get("predicate"))
                    provenances.append({"predicate_type": kind, "attestation_manifest_digest": ref["digest"],
                                        "statement_digest": key})
                    continue
                spdx = statement["predicate"]
                require(spdx["SPDXID"] == "SPDXRef-DOCUMENT" and spdx["spdxVersion"].startswith("SPDX-2."),
                        "expected SPDX 2 document")
                statements.append({"manifest_digest": image["digest"], "attestation_manifest_digest": ref["digest"],
                                   "spdx_statement_digest": key, **runtime_evidence(config, spdx)})
        require(len(statements) == 1, "expected exactly one SPDX attestation for " + platform)
        if require_provenance:
            require(len(provenances) == 1, "expected exactly one BuildKit provenance attestation for " + platform)
            statements[0]["provenance"] = provenances[0]
        results[platform] = statements[0]
    return {"layout_index_digest": layout_hash, "release_index_digest": index_hash, "platforms": results}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--platform", action="append", required=True, choices=("linux/amd64", "linux/arm64"))
    parser.add_argument("--expect-index", metavar="sha256:HEX", help="trusted digest of the release image index")
    parser.add_argument("--require-provenance", action="store_true", help="also verify BuildKit SLSA provenance for each platform")
    opts = parser.parse_args()
    try:
        print(json.dumps(verify(opts.archive, opts.platform, opts.expect_index, require_provenance=opts.require_provenance), sort_keys=True))
    except (OSError, EOFError, KeyError, IndexError, AttributeError, TypeError, ValueError, RecursionError, tarfile.TarError) as error:
        sys.exit(f"Unable to verify image SBOM: {error}")
