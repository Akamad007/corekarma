#!/usr/bin/env python3
import gzip
import hashlib
import importlib.util
import io
import json
import tarfile
import tempfile
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location("check_oci_sbom", Path(__file__).with_name("check-oci-sbom.py"))
checker = importlib.util.module_from_spec(spec)
spec.loader.exec_module(checker)
IMAGE = "application/vnd.oci.image.manifest.v1+json"
INDEX = "application/vnd.oci.image.index.v1+json"
CONFIG = "application/vnd.oci.image.config.v1+json"


class Fixture:
    def __init__(self):
        self.files = {"oci-layout": b'{"imageLayoutVersion":"1.0.0"}'}
        self.refs = []

    def blob(self, media_type, data):
        raw = data if isinstance(data, bytes) else json.dumps(data).encode()
        hex_digest = hashlib.sha256(raw).hexdigest()
        self.files["blobs/sha256/" + hex_digest] = raw
        return {"mediaType": media_type, "size": len(raw), "digest": "sha256:" + hex_digest}

    def image(self, arch="amd64", modern=True, **overrides):
        config = self.blob(CONFIG, {"os": "linux", "architecture": arch, **overrides.get("config", {})})
        layer = self.blob("application/vnd.oci.image.layer.v1.tar+gzip",
                          gzip.compress(overrides.get("layer", b"synthetic layer"), mtime=0))
        image = self.blob(IMAGE, {"schemaVersion": 2, "config": config,
                                  "layers": [layer] * overrides.get("layer_count", 1)})
        self.refs.append({**image, "platform": {"os": "linux", "architecture": arch}})
        packages = [{"name": name, "versionInfo": "1", "externalRefs": [
            {"referenceType": "purl", "referenceLocator": "pkg:deb/debian/" + name + "@1?arch=" + arch}]}
                    for name in ("base-files", "libc6")]
        subject = overrides.get("statement_subject", image["digest"])
        statement = {"_type": "https://in-toto.io/Statement/v1", "predicateType": checker.PREDICATE,
                     "subject": [{"name": "_", "digest": {"sha256": subject[7:]}}],
                     "predicate": {"SPDXID": "SPDXRef-DOCUMENT", "spdxVersion": "SPDX-2.3",
                                   "packages": overrides.get("packages", packages)}}
        attested = self.blob("application/vnd.in-toto+json", statement)
        attested["annotations"] = {"in-toto.io/predicate-type": overrides.get("annotation", checker.PREDICATE)}
        groups = [[attested]]
        for kind in overrides.get("provenance", []):
            predicate = {"buildDefinition": {"buildType": "https://github.com/moby/buildkit/blob/master/docs/attestations/slsa-definitions.md"},
                         "runDetails": {"builder": {"id": ""}}} if kind == checker.SLSA_V1 else {
                             "buildType": "https://mobyproject.org/buildkit@v1", "builder": {"id": ""}}
            prov = self.blob("application/vnd.in-toto+json", {
                "_type": "https://in-toto.io/Statement/v1", "predicateType": kind,
                "subject": [{"name": "_", "digest": {"sha256": overrides.get("provenance_subject", image["digest"])[7:]}}],
                "predicate": overrides.get("provenance_predicate", predicate)})
            if overrides.get("separate_provenance"):
                groups.append([prov])
            else:
                groups[0].append(prov)
        for group in groups:
            evidence = {"schemaVersion": 2, "config": self.blob(CONFIG, {}), "layers": group}
            if modern:
                evidence.update(subject=image, artifactType=checker.ATTESTATION)
            ref = self.blob(IMAGE, evidence)
            ref["platform"] = {"os": "unknown", "architecture": "unknown"}
            if not overrides.get("only_subject"):
                ref["annotations"] = {"vnd.docker.reference.type": "attestation-manifest",
                                      "vnd.docker.reference.digest": overrides.get("linked", image["digest"])}
            self.refs.append(ref)
        return image, attested

    def write(self, directory, nested=True, compressed=False, corrupt=None):
        release = {"schemaVersion": 2, "mediaType": INDEX, "manifests": self.refs}
        inner = self.blob(INDEX, release)
        index = {"schemaVersion": 2, "manifests": [inner]} if nested else release
        self.files["index.json"] = json.dumps(index).encode()
        if corrupt is not None:
            self.files["blobs/sha256/" + corrupt[7:]] += b" "
        path = Path(directory) / "image.tar"
        with tarfile.open(path, "w:gz" if compressed else "w") as tar:
            for name, raw in self.files.items():
                entry = tarfile.TarInfo(name)
                entry.size = len(raw)
                tar.addfile(entry, io.BytesIO(raw))
        return path, inner["digest"]


class OciSbomTest(unittest.TestCase):
    def test_static_runtime_requires_bound_spdx_without_installed_system_packages(self):
        config = {"config": {"Labels": {checker.RUNTIME_LABEL: "static-musl"}}}
        debian = {"name": "libc6", "externalRefs": [{"referenceLocator": "pkg:deb/debian/libc6@2.41"}]}
        for packages in ([], [debian]):
            with self.subTest(packages=packages), tempfile.TemporaryDirectory() as temp:
                layout = Fixture()
                layout.image(config=config, packages=packages)
                path, index = layout.write(temp)
                if packages:
                    with self.assertRaisesRegex(ValueError, "unexpectedly contains operating system packages"):
                        checker.verify(path, ["linux/amd64"], index)
                else:
                    receipt = checker.verify(path, ["linux/amd64"], index)
                    self.assertEqual(receipt["platforms"]["linux/amd64"]["runtime"], "static-musl")

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.directory = temp.name
        self.layout = Fixture()

    def test_native_multiarch_records_exact_platforms(self):
        amd, _ = self.layout.image("amd64", modern=False)
        arm, attested = self.layout.image("arm64", only_subject=True)
        path, index = self.layout.write(self.directory, compressed=True)
        receipt = checker.verify(path, ["linux/amd64", "linux/arm64"], index)
        self.assertNotEqual(receipt["layout_index_digest"], receipt["release_index_digest"])
        self.assertNotEqual(index, amd["digest"])
        arm_record = receipt["platforms"]["linux/arm64"]
        self.assertEqual(arm_record["manifest_digest"], arm["digest"])
        self.assertEqual(arm_record["spdx_statement_digest"], attested["digest"])
        self.assertEqual(arm_record["debian_packages"], {"base-files": "1", "libc6": "1"})

    def test_debian_purl_version_must_identify_the_reported_package(self):
        version = "1:2.41-12+deb13u3"
        for encoded, accepted in [("1%3A2.41-12%2Bdeb13u3", True),
                                  ("1:2.41-12+deb13u3", True), ("2.40", False), ("", False)]:
            with self.subTest(encoded=encoded):
                layout = Fixture()
                packages = [{"name": name, "versionInfo": version, "externalRefs": [
                    {"referenceType": "purl", "referenceLocator": f"pkg:deb/debian/{name}@{encoded}?arch=amd64"}
                ]} for name in ("base-files", "libc6")]
                layout.image(packages=packages)
                path, index = layout.write(self.directory)
                if accepted:
                    report = checker.verify(path, ["linux/amd64"], index)
                    self.assertEqual(report["platforms"]["linux/amd64"]["debian_packages"]["libc6"], version)
                else:
                    with self.assertRaisesRegex(ValueError, "purl version mismatch"):
                        checker.verify(path, ["linux/amd64"], index)

    def test_flat_index_and_trusted_digest(self):
        self.layout.image()
        path, index = self.layout.write(self.directory, nested=False)
        self.assertEqual(checker.verify(path, ["linux/amd64"], index)["layout_index_digest"], index)
        with self.assertRaisesRegex(ValueError, "release index digest differs"):
            checker.verify(path, ["linux/amd64"], "sha256:" + "0" * 64)

    def test_provenance_for_each_platform_and_supported_buildkit_schema(self):
        for arch, kind in (("amd64", checker.SLSA_V1), ("arm64", checker.SLSA_V02)):
            self.layout.image(arch, provenance=[kind], separate_provenance=arch == "arm64")
        path, index = self.layout.write(self.directory)
        records = checker.verify(path, ["linux/amd64", "linux/arm64"], index, require_provenance=True)["platforms"]
        for arch, kind in (("amd64", checker.SLSA_V1), ("arm64", checker.SLSA_V02)):
            record = records["linux/" + arch]
            provenance = record["provenance"]
            self.assertEqual(provenance["predicate_type"], kind)
            self.assertEqual(provenance["attestation_manifest_digest"] == record["attestation_manifest_digest"], arch == "amd64")
            statement = json.loads(self.layout.files["blobs/sha256/" + provenance["statement_digest"][7:]])
            self.assertEqual(statement["subject"][0]["digest"]["sha256"], record["manifest_digest"][7:])

    def test_provenance_required_only_on_request_and_must_match_image(self):
        cases = [({}, "exactly one BuildKit provenance"),
                 ({"provenance": [checker.SLSA_V1] * 2}, "exactly one BuildKit provenance"),
                 ({"provenance": [checker.SLSA_V1], "provenance_subject": "sha256:" + "f" * 64}, "subject does not match"),
                 ({"provenance": [checker.SLSA_V1], "provenance_predicate": {}}, "invalid SLSA v1"),
                 ({"provenance": [checker.SLSA_V02], "provenance_predicate": {"buildType": "other"}}, "BuildKit SLSA build type")]
        for options, reason in cases:
            with self.subTest(options=options):
                layout = Fixture()
                layout.image(**options)
                path, index = layout.write(self.directory)
                self.assertNotIn("provenance", checker.verify(path, ["linux/amd64"], index)["platforms"]["linux/amd64"])
                with self.assertRaisesRegex(ValueError, reason):
                    checker.verify(path, ["linux/amd64"], index, require_provenance=True)

    def test_rejects_modified_image_or_statement_blob(self):
        image, statement = self.layout.image()
        for bad in (image, statement):
            path, _ = self.layout.write(self.directory, corrupt=bad["digest"])
            with self.assertRaisesRegex(ValueError, "blob digest mismatch"):
                checker.verify(path, ["linux/amd64"])
            self.layout.files["blobs/sha256/" + bad["digest"][7:]] = self.layout.files["blobs/sha256/" + bad["digest"][7:]][:-1]

    def test_rejects_wrong_bindings_and_unidentified_os_packages(self):
        wrong = "sha256:" + "0" * 64
        cases = [({"linked": wrong}, "manifest subject mismatch"),
                 ({"statement_subject": wrong}, "subject does not match"),
                 ({"annotation": "https://example.invalid"}, "predicate annotation mismatch"),
                 ({"packages": [{"name": "libc6", "versionInfo": "1"}]}, "Debian package evidence")]
        for options, reason in cases:
            with self.subTest(options=options):
                layout = Fixture()
                layout.image(**options)
                path, _ = layout.write(self.directory)
                with self.assertRaisesRegex(ValueError, reason):
                    checker.verify(path, ["linux/amd64"])

    def test_rejects_wrong_size_missing_platform_and_duplicate_attestation(self):
        self.layout.image()
        path, _ = self.layout.write(self.directory)
        with self.assertRaisesRegex(ValueError, "one release image"):
            checker.verify(path, ["linux/arm64"])
        self.layout.refs.append(self.layout.refs[-1])
        path, _ = self.layout.write(self.directory)
        with self.assertRaisesRegex(ValueError, "one SPDX attestation"):
            checker.verify(path, ["linux/amd64"])
        self.layout.refs[0]["size"] += 1
        path, _ = self.layout.write(self.directory)
        with self.assertRaisesRegex(ValueError, "descriptor size"):
            checker.verify(path, ["linux/amd64"])


if __name__ == "__main__":
    unittest.main()
