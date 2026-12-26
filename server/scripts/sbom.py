#!/usr/bin/env python3
"""Build a CycloneDX SBOM for the server and its embedded frontend."""
import hashlib
import json
import sys
from pathlib import Path
from urllib.parse import quote

ROOT = Path(__file__).resolve().parents[1]
SIGNIN_BUNDLE = ROOT / "crates/compute-server/src/console/generated/server-signin.js"
SIGNIN_LICENSE = SIGNIN_BUNDLE.with_suffix(".license.md")


def cargo_license_expression(value):
    if "/" not in value:
        return value
    # Cargo's deprecated slash-separated alternatives occur in older locked crates.
    # Restrict conversion to the observed SPDX IDs so paths cannot become licenses.
    identifiers = [part.strip() for part in value.split("/")]
    if not set(identifiers) <= {"Apache-2.0", "MIT", "Unlicense"}:
        raise ValueError(f"Unrecognized legacy Cargo license expression: {value}")
    return " OR ".join(identifiers)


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


def build(metadata):
    refs = {p["id"]: f'pkg:cargo/{p["name"]}@{p["version"]}' for p in metadata["packages"]}
    components = []
    for package in metadata["packages"]:
        ref = refs[package["id"]]
        item = {
            "type": "library",
            "name": package["name"],
            "version": package["version"],
            "purl": ref,
            "bom-ref": ref,
        }
        if package["license"]:
            item["licenses"] = [{"expression": cargo_license_expression(package["license"])}]
        components.append(item)
    dependencies = [
        {"ref": refs[node["id"]], "dependsOn": sorted({refs[dep["pkg"]] for dep in node["deps"]})}
        for node in metadata["resolve"]["nodes"]
    ]
    bundle, js_components, js_dependencies = frontend_components(SIGNIN_BUNDLE, ROOT / "frontend/package-lock.json")
    frontend_ref = next((refs[p["id"]] for p in metadata["packages"] if p["name"] == "compute-server"), None)
    if frontend_ref is not None:
        server = next(dep for dep in dependencies if dep["ref"] == frontend_ref)
        server["dependsOn"].append(bundle)
        server["dependsOn"].sort()
    return {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "version": 1,
        "components": sorted(components + js_components, key=lambda item: item["bom-ref"]),
        "dependencies": sorted(dependencies + js_dependencies, key=lambda node: node["ref"]),
    }


if __name__ == "__main__":
    print(json.dumps(build(json.load(sys.stdin)), indent=2))
