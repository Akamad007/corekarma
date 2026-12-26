#!/usr/bin/env python3
"""Exercise the coordinator Docker context allowlist with a tiny synthetic BuildKit export."""
from pathlib import Path
import shutil
import subprocess
import tempfile
from build_inputs import build_inputs_sha256

ROOT = Path(__file__).resolve().parents[1]
ALLOWED = {
    "Dockerfile", ".dockerignore", "scripts/build_inputs.py", "scripts/install-static-toolchain.sh",
    "deploy/notices/bech32-0.9.1.txt", "deploy/musl-packages.sha256",
    "Cargo.toml", "Cargo.lock", "LICENSE", "rust-toolchain.toml", ".cargo/config.toml",
    "frontend/package-lock.json", "scripts/sbom.py", "scripts/cargo_notices.py", "scripts/cargo_inventory.py", "scripts/image-evidence.py",
    "crates/compute-server/Cargo.toml", "crates/compute-server/build.rs",
    "crates/compute-server/src/main.rs", "crates/compute-server/src/job_status.sql",
    "crates/compute-server/src/console/index.html", "crates/compute-server/src/console/app.css",
    "crates/compute-server/src/console/app.js", "crates/compute-server/src/console/workspace.js",
    "crates/compute-server/src/console/generated/server-signin.js",
    "crates/compute-server/src/console/generated/server-signin.license.md",
    "crates/compute-server/src/console/generated/server-signin.modules.json",
    "crates/compute-server/migrations/0001_pool.sql", "vendor/compute-protocol/Cargo.toml",
    "vendor/compute-protocol/src/lib.rs", "vendor/compute-protocol/web/usage-history.js",
}
EXCLUDED = {
    ".cargo/credentials.toml", ".cargo/registry/cache.bin", ".local/container/postgres-password",
    ".git/config", ".env", "frontend/node_modules/module.js", "scripts/package-release.py",
    "crates/compute-server/tests/smoke.rs", "crates/other/src/lib.rs",
    "crates/compute-server/migrations/dump.sql.gz", "crates/compute-server/src/console/.env",
    "crates/compute-server/src/debug.log", "crates/compute-server/src/console/generated/debug.js.map",
    "vendor/compute-protocol/tests/policy.rs", "vendor/other/file.rs", "target/release/compute-server",
}

if __name__ == "__main__":
    # Use the names of actual Rust, SQL and reviewed UI build inputs, with
    # synthetic contents so the regression check can safely test the old rules.
    expected = set(ALLOWED)
    for pattern in ("crates/compute-server/src/**/*.rs", "crates/compute-server/src/*.sql",
                    "crates/compute-server/migrations/*.sql", "vendor/compute-protocol/src/**/*.rs",
                    "vendor/compute-protocol/web/*.js"):
        expected.update(path.relative_to(ROOT).as_posix() for path in ROOT.glob(pattern) if path.is_file())
    with tempfile.TemporaryDirectory() as directory:
        tmp = Path(directory)
        context = tmp / "context"
        for name in sorted(expected | EXCLUDED):
            source = context / name
            source.parent.mkdir(parents=True, exist_ok=True)
            source.write_text("synthetic fixture\n")
        shutil.copyfile(ROOT / ".dockerignore", context / ".dockerignore")
        output = tmp / "result"
        subprocess.run(["docker", "buildx", "build", "--builder", "default", "--pull=false", "--network=none",
                        "--output", "type=local,dest=" + str(output), "-f", "-", str(context)],
                       input=b"FROM scratch\nCOPY . /\n", check=True)
        files = {p.relative_to(output).as_posix() for p in output.rglob("*") if p.is_file()}
        if files != expected:
            raise SystemExit(f"Unexpected context entries: {sorted(files-expected)}; missing: {sorted(expected-files)}")
        if build_inputs_sha256(output, check_context=True) != build_inputs_sha256(context):
            raise SystemExit("BuildKit export and release checkout fingerprints differ")
        print(f"PASS BuildKit exported all {len(expected)} required files and excluded {len(EXCLUDED)} decoys.")
