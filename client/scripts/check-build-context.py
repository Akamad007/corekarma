#!/usr/bin/env python3
"""Verify the client build context and offline source fingerprint with BuildKit."""

from pathlib import Path
import shutil
import subprocess
import tempfile

from build_inputs import build_inputs_sha256


ROOT = Path(__file__).resolve().parents[1]
REQUIRED = {
    ".dockerignore", "Dockerfile", "Cargo.lock", "frontend/package-lock.json",
    "crates/compute-client/src/ui/index.html",
    "crates/compute-client/src/ui/setup.html",
    "crates/compute-client/src/ui/generated/client-unlock.js",
    "crates/compute-client/src/ui/generated/client-unlock.modules.json",
    "crates/compute-client/src/ui/generated/client-unlock.license.md",
    "crates/compute-client/src/ui/vendor/fflate-LICENSE.txt",
}
EXCLUDED = {
    ".env", ".git/config", ".cargo/credentials.toml", "target/release/compute-cli",
    "frontend/node_modules/react/index.js", "frontend/src/pairing.tsx",
    "crates/compute-client/src/ui/.env", "crates/compute-client/src/peer.key",
    "crates/compute-client/src/ui/generated/client-unlock.js.map",
    "crates/compute-client/src/bin/compute-agent.bak",
    "crates/compute-workloads/src/bin/saved-output.bin",
    "crates/compute-protocol/src/session.log",
    "vendor/iroh-1.5.0/src/socket/transports/relay/capture.pcap",
}
WORKSPACE_INPUTS = {".dockerignore", "Cargo.lock", "rust-toolchain.toml"}


def main():
    # Use real manifests to check Cargo target discovery and synthetic local files to test exclusions.
    expected = REQUIRED.copy()
    for rule in (ROOT / ".dockerignore").read_text().splitlines():
        if rule.startswith("!") and "*" not in rule:
            expected.add(rule[1:])
    for source in ("crates/compute-client/src", "crates/compute-protocol/src",
                   "crates/compute-workloads/src", "vendor/iroh-1.5.0/src"):
        expected.update(p.relative_to(ROOT).as_posix() for p in (ROOT / source).rglob("*.rs"))
    expected.update(p.relative_to(ROOT).as_posix() for p in (ROOT / "crates/compute-protocol/web").glob("*.js"))

    with tempfile.TemporaryDirectory() as tmp:
        context = Path(tmp) / "source"
        export = Path(tmp) / "export"
        for name in expected | EXCLUDED:
            path = context / name
            path.parent.mkdir(parents=True, exist_ok=True)
            if name in WORKSPACE_INPUTS or path.name == "Cargo.toml":
                shutil.copyfile(ROOT / name, path)
            else:
                path.write_text(f"# fixture for {name}\n")
        fingerprint = build_inputs_sha256(context)
        subprocess.run([
            "docker", "buildx", "build", "--builder", "default", "--pull=false",
            "--network=none", "--output", f"type=local,dest={export}",
            "-f", "-", str(context),
        ], input=b"FROM scratch\nCOPY . /\n", check=True)
        actual = {p.relative_to(export).as_posix() for p in export.rglob("*") if p.is_file()}
        if actual != expected:
            raise SystemExit(f"Unexpected build inputs {sorted(actual - expected)}, missing {sorted(expected - actual)}")
        if build_inputs_sha256(export, check_context=True) != fingerprint:
            raise SystemExit("BuildKit export and release source fingerprints differ")
        subprocess.run(
            ["cargo", "metadata", "--offline", "--locked", "--no-deps", "--format-version", "1"],
            cwd=export, stdout=subprocess.DEVNULL, check=True,
        )
        print(f"PASS BuildKit kept {len(expected)} inputs and excluded {len(EXCLUDED)} local files")
        print("PASS Cargo parsed the exported workspace manifests")


if __name__ == "__main__":
    main()
