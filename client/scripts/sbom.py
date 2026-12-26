#!/usr/bin/env python3
"""Build a CycloneDX SBOM from the exact locked Cargo metadata used for packaging."""
import hashlib
import json
import sys
from pathlib import Path
from urllib.parse import quote

ROOT = Path(__file__).resolve().parents[1]
FFLATE = ROOT / "crates/compute-client/src/ui/vendor/fflate-0.8.2.js"
FFLATE_LICENSE = FFLATE.with_name("fflate-LICENSE.txt")
UNLOCK_BUNDLE = ROOT / "crates/compute-client/src/ui/generated/client-unlock.js"
UNLOCK_LICENSE = UNLOCK_BUNDLE.with_suffix(".license.md")
IROH = ROOT / "vendor/iroh-1.5.0"
UPSTREAM_SHA256 = "40ac5d8330439176254581b6db4bc6f1d947d7cc741fda4e04b96d758addf1db"


def cargo_license_expression(value):
    if "/" not in value:
        return value
    # Cargo historically accepted slash-separated alternative licenses. Only
    # translate IDs observed in the lock's metadata; a path is not a license.
    alternatives = [part.strip() for part in value.split("/")]
    if not all(part in {"Apache-2.0", "MIT", "Unlicense"} for part in alternatives):
        raise ValueError(f"Unrecognized legacy Cargo license expression: {value}")
    return " OR ".join(alternatives)


def frontend_components(bundle_path, lock_path):
    packages = json.loads(lock_path.read_text())["packages"]
    inventory = json.loads(bundle_path.with_suffix(".modules.json").read_text())
    digest = hashlib.sha256(bundle_path.read_bytes()).hexdigest()
    if digest != inventory["sha256"]:
        raise ValueError(f"Rebuild the frontend inventory for {bundle_path.name}")

    # Only Vite's emitted modules ship. npm also installs optional peers and
    # declarations used by the TypeScript compiler.
    included = {(p["name"], p["version"]): p for p in inventory["packages"]}
    bundled_paths = {}
    components = {}
    graph = {}
    for path, package in packages.items():
        if not path:
            continue
        name = package.get("name", path.rsplit("node_modules/", 1)[-1])
        key = (name, package["version"])
        if key not in included:
            continue
        license_id = included[key].get("license")
        if license_id != package.get("license"):
            raise ValueError(f"Bundled license differs from package lock for {name}")
        ref = f"pkg:npm/{quote(name, safe='/')}@{quote(package['version'], safe='')}"
        bundled_paths[path] = ref
        component = {"type": "library", "name": name, "version": package["version"],
                     "bom-ref": ref, "purl": ref}
        if license_id:
            component["licenses"] = [{"expression": license_id}]
        components[key] = component
        graph.setdefault(ref, set())

    if included.keys() != components.keys():
        raise ValueError(f"Bundled packages missing from {lock_path.name}: {included.keys() - components.keys()}")

    bundle = f"compute-pool:{bundle_path.stem}"
    graph[bundle] = set()
    for path, ref in {"": bundle, **bundled_paths}.items():
        package = packages[path]
        names = set(package.get("dependencies", {})) | set(package.get("peerDependencies", {}))
        names.update(package.get("optionalDependencies", {}))
        for name in names:
            # Resolve the nearest installed version, including nested node_modules.
            parent = path
            while True:
                candidate = f"{parent}/node_modules/{name}" if parent else f"node_modules/{name}"
                if candidate in packages:
                    if candidate in bundled_paths:
                        graph[ref].add(bundled_paths[candidate])
                    break
                if not parent:
                    break
                parent = parent.rpartition("/node_modules/")[0]

    files = [{"type": "file", "name": bundle_path.name, "bom-ref": bundle,
              "hashes": [{"alg": "SHA-256", "content": digest}]}]
    dependencies = [{"ref": ref, "dependsOn": sorted(deps)} for ref, deps in graph.items()]
    return bundle, files + list(components.values()), dependencies


def add_workspace_assets(components, dependencies, client_refs):
    fflate = "pkg:npm/fflate@0.8.2"
    unlock, js_components, js_dependencies = frontend_components(UNLOCK_BUNDLE, ROOT / "frontend/package-lock.json")
    components.extend(js_components)
    dependencies.extend(js_dependencies)
    for dependency in dependencies:
        if dependency["ref"] in client_refs:
            dependency["dependsOn"] = sorted([*dependency["dependsOn"], fflate, unlock])
    dependencies.append({"ref": fflate, "dependsOn": []})
    components.append({
        "type": "library", "name": "fflate", "version": "0.8.2", "bom-ref": fflate,
        "purl": fflate, "licenses": [{"license": {"id": "MIT"}}],
        "hashes": [{"alg": "SHA-256", "content": hashlib.sha256(FFLATE.read_bytes()).hexdigest()}],
    })


def build(metadata, *, include_frontend=True):
    refs = {p["id"]: f'pkg:cargo/{p["name"]}@{p["version"]}' for p in metadata["packages"]}
    components = []
    for package in metadata["packages"]:
        ref = refs[package["id"]]
        item = {"type": "library", "name": package["name"], "version": package["version"],
                "purl": ref, "bom-ref": ref}
        if package["license"]:
            item["licenses"] = [{"expression": cargo_license_expression(package["license"])}]
        if Path(package["manifest_path"]).parent.resolve() == IROH and package["source"] is None:
            patch = ROOT / "vendor/iroh-peer-egress.patch"
            item["pedigree"] = {"notes": "Compute Pool peer egress patch on the registry release"}
            item["properties"] = [
                {"name": "compute-pool:registry-crate-sha256", "value": UPSTREAM_SHA256},
                {"name": "compute-pool:patch-sha256", "value": hashlib.sha256(patch.read_bytes()).hexdigest()},
            ]
        components.append(item)
    dependencies = [{"ref": refs[node["id"]],
                     "dependsOn": sorted({refs[dep["pkg"]] for dep in node["deps"]})}
                    for node in metadata["resolve"]["nodes"]]
    if include_frontend:
        client_refs = {refs[p["id"]] for p in metadata["packages"] if p["name"] == "compute-client"}
        add_workspace_assets(components, dependencies, client_refs)
    return {"bomFormat": "CycloneDX", "specVersion": "1.5", "version": 1,
            "components": sorted(components, key=lambda p: p["bom-ref"]),
            "dependencies": sorted(dependencies, key=lambda n: n["ref"])}


if __name__ == "__main__":
    print(json.dumps(build(json.load(sys.stdin)), indent=2))
