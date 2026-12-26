"""Exercise browser SBOM provenance using the release bundle and locked npm packages."""
import hashlib
import json
from pathlib import Path
import tempfile
import unittest

from sbom import ROOT, SIGNIN_BUNDLE as BUNDLE, build, frontend_components


class FrontendSbomTests(unittest.TestCase):
    def test_cargo_license_expressions(self):
        values = {
            "MIT/Apache-2.0": "MIT OR Apache-2.0",
            "Apache-2.0 / MIT": "Apache-2.0 OR MIT",
            "Apache-2.0/MIT": "Apache-2.0 OR MIT",
            "Unlicense/MIT": "Unlicense OR MIT",
            "(MIT OR Apache-2.0) AND Unicode-3.0": "(MIT OR Apache-2.0) AND Unicode-3.0",
            "Apache-2.0 WITH LLVM-exception": "Apache-2.0 WITH LLVM-exception",
        }
        def cargo_component(license):
            package = {"id": "fixture", "name": "fixture", "version": "1", "license": license}
            bom = build({"packages": [package], "resolve": {"nodes": [{"id": "fixture", "deps": []}]}})
            return next(c for c in bom["components"] if c["name"] == "fixture")

        for original, expected in values.items():
            with self.subTest(original=original):
                self.assertEqual(cargo_component(original)["licenses"], [{"expression": expected}])
        for unknown in ("licenses/MIT", "https://example.invalid/license", "MIT/"):
            with self.subTest(unknown=unknown), self.assertRaisesRegex(ValueError, "Unrecognized legacy Cargo"):
                cargo_component(unknown)

    def test_release_bundle(self):
        ref, components, edges = frontend_components(BUNDLE, ROOT / "frontend/package-lock.json")
        index = {component["bom-ref"]: component for component in components}
        graph = {edge["ref"]: set(edge["dependsOn"]) for edge in edges}
        self.assertEqual(len(index), len(components))
        self.assertEqual(index.keys(), graph.keys())
        self.assertEqual(index[ref]["hashes"][0]["content"], hashlib.sha256(BUNDLE.read_bytes()).hexdigest())
        roots = {index[child]["name"] for child in graph[ref]}
        self.assertEqual(roots, {"react", "react-dom"})
        npm = [c for c in components if c.get("purl", "").startswith("pkg:npm/")]
        self.assertEqual({c["name"] for c in npm}, {"react", "react-dom", "scheduler"})
        for component in npm:
            self.assertEqual(component["licenses"], [{"expression": "MIT"}])
        for component in components:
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
        name = "compute-server"
        package = {"id": name, "name": name, "version": "1", "license": "Apache-2.0",
                   "manifest_path": str(ROOT / "crates" / name / "Cargo.toml")}
        bom = build({"packages": [package], "resolve": {"nodes": [{"id": name, "deps": []}]}})
        graph = {edge["ref"]: edge["dependsOn"] for edge in bom["dependencies"]}
        self.assertIn(f"compute-pool:{BUNDLE.stem}", graph[f"pkg:cargo/{name}@1"])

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
