"""Exercise browser SBOM provenance using the release bundle and locked npm packages."""
import hashlib
import json
from pathlib import Path
import tempfile
import unittest

from sbom import ROOT, UNLOCK_BUNDLE as BUNDLE, build, frontend_components


class FrontendSbomTests(unittest.TestCase):
    def test_cargo_legacy_license_alternatives(self):
        name = "crate"
        package = {"id": name, "name": name, "version": "1", "manifest_path": "Cargo.toml"}
        metadata = {"packages": [package], "resolve": {"nodes": [{"id": name, "deps": []}]}}
        current = "(MIT OR Apache-2.0) AND Unicode-3.0"
        for raw, expected in [
            ("Apache-2.0 / MIT", "Apache-2.0 OR MIT"),
            ("Apache-2.0/MIT", "Apache-2.0 OR MIT"),
            ("MIT/Apache-2.0", "MIT OR Apache-2.0"),
            ("Unlicense/MIT", "Unlicense OR MIT"),
            (current, current),
        ]:
            with self.subTest(raw=raw):
                package["license"] = raw
                component = build(metadata, include_frontend=False)["components"][0]
                self.assertEqual(component["licenses"], [{"expression": expected}])
        for invalid in ["licenses/MIT", "../LICENSE", "MIT/", "MIT//Apache-2.0"]:
            with self.subTest(invalid=invalid):
                package["license"] = invalid
                with self.assertRaisesRegex(ValueError, "Unrecognized legacy Cargo license expression"):
                    build(metadata, include_frontend=False)

    def test_release_bundle(self):
        ref, components, edges = frontend_components(BUNDLE, ROOT / "frontend/package-lock.json")
        index = {component["bom-ref"]: component for component in components}
        graph = {edge["ref"]: set(edge["dependsOn"]) for edge in edges}
        self.assertEqual(len(index), len(components))
        self.assertEqual(index.keys(), graph.keys())
        self.assertEqual(index[ref]["hashes"][0]["content"], hashlib.sha256(BUNDLE.read_bytes()).hexdigest())
        roots = {index[child]["name"] for child in graph[ref]}
        self.assertEqual(roots, {"react", "react-dom"})
        runtime = {component["name"]: component["bom-ref"] for component in components if component["bom-ref"] != ref}
        self.assertEqual(set(runtime), {"react", "react-dom", "scheduler"})
        self.assertEqual(graph[runtime["react-dom"]], {runtime["react"], runtime["scheduler"]})
        for component in components:
            if component.get("purl", "").startswith("pkg:npm/"):
                self.assertEqual(component["licenses"], [{"expression": "MIT"}])
            self.assertFalse(component["name"].startswith("@types/"))
        self.assertFalse({"csstype", "typescript", "vite"} & {c["name"] for c in components})
        seen, pending = set(), [ref]
        while pending:
            node = pending.pop()
            if node not in seen:
                seen.add(node)
                pending.extend(graph[node])
        self.assertEqual(seen, index.keys())

    def test_bundled_code_attaches_to_rust_package(self):
        name = "compute-client"
        package = {"id": name, "name": name, "version": "1", "license": "Apache-2.0",
                   "manifest_path": str(ROOT / "crates" / name / "Cargo.toml")}
        metadata = {"packages": [package], "resolve": {"nodes": [{"id": name, "deps": []}]}}
        bom = build(metadata)
        graph = {edge["ref"]: edge["dependsOn"] for edge in bom["dependencies"]}
        self.assertIn(f"compute-pool:{BUNDLE.stem}", graph[f"pkg:cargo/{name}@1"])
        provider = build(metadata, include_frontend=False)
        self.assertEqual([p["name"] for p in provider["components"]], [name])
        self.assertEqual(provider["dependencies"], [{"ref": f"pkg:cargo/{name}@1", "dependsOn": []}])

    def test_nested_version_and_missing_optional_peer(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            bundle = root / "sample.js"
            bundle.write_bytes(b"example")
            modules = [
                {"name": "@demo/view", "version": "1", "license": "MIT"},
                {"name": "helper", "version": "1", "license": "MIT"},
                {"name": "helper", "version": "2", "license": "MIT"},
            ]
            bundle.with_suffix(".modules.json").write_text(json.dumps({
                "sha256": hashlib.sha256(bundle.read_bytes()).hexdigest(),
                "packages": modules,
            }))
            lock = root / "package-lock.json"
            lock.write_text(json.dumps({"packages": {
                "": {"dependencies": {"@demo/view": "1", "helper": "1"}},
                "node_modules/@demo/view": {
                    **modules[0], "dependencies": {"helper": "2"},
                    "peerDependencies": {"types-only": "*"},
                    "peerDependenciesMeta": {"types-only": {"optional": True}},
                },
                "node_modules/helper": modules[1],
                "node_modules/@demo/view/node_modules/helper": modules[2],
            }}))
            _, _, edges = frontend_components(bundle, lock)
            graph = {edge["ref"]: edge["dependsOn"] for edge in edges}
            self.assertEqual(graph["pkg:npm/%40demo/view@1"], ["pkg:npm/helper@2"])
            bundle.write_bytes(b"changed")
            with self.assertRaisesRegex(ValueError, "Rebuild"):
                frontend_components(bundle, lock)


if __name__ == "__main__":
    unittest.main()
