#!/usr/bin/env python3
"""Exercise the release target-cache guard with Cargo, backdated sources, and an immutable Git dependency."""

import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

GUARD = Path(__file__).with_name("clean-cargo-paths.py").resolve()


class CachedRelease(unittest.TestCase):
    def test_backdated_local_changes_with_native_and_explicit_target(self):
        with tempfile.TemporaryDirectory() as work:
            root = Path(work)
            app, frozen = root / "app", root / "frozen"
            for crate in (app, app / "model", frozen):
                (crate / "src").mkdir(parents=True)
                (crate / "Cargo.toml").write_text(f'[package]\nname="{crate.name}"\nversion="0.1.0"\nedition="2021"\n')
            (frozen / "src/lib.rs").write_text('pub const LABEL: &str = "unchanged";')
            for command in (["init", "-q"], ["add", "."], ["-c", "user.name=fixture", "-c",
                    "user.email=fixture@example.invalid", "commit", "-qm", "fixture"]):
                subprocess.run(["git", *command], cwd=frozen, check=True)
            with (app / "Cargo.toml").open("a") as manifest:
                manifest.write(f'[dependencies]\nmodel={{path="model"}}\nfrozen={{git="{frozen.as_uri()}"}}\n')
            (app / "src/main.rs").write_text('fn main(){println!("{} {}",model::VALUE, frozen::LABEL);}')
            env = {**os.environ, "CARGO_HOME": str(root / "cargo-home")}
            def cargo(*args):
                return subprocess.check_output(["cargo", *args], cwd=app, env=env, text=True)
            target = next(l.split()[1] for l in subprocess.check_output(["rustc", "-vV"], text=True).splitlines() if l.startswith("host:"))
            (app / "model/src/lib.rs").write_text('pub const VALUE: &str = "before";')
            metadata = root / "metadata.json"
            metadata.write_text(cargo("metadata", "--format-version", "1"))
            for target_args in ([], ["--target", target]):
                with self.subTest(target=target_args):
                    source = app / "model/src/lib.rs"
                    source.write_text('pub const VALUE: &str = "before";')
                    env["CARGO_TARGET_DIR"] = str(root / ("explicit" if target_args else "native"))
                    build_args = ["build", "--locked", "--offline", "--release", "--message-format=json", *target_args]
                    def build():
                        return [entry for line in cargo(*build_args).splitlines()
                                if (entry := json.loads(line)).get("reason") == "compiler-artifact"]
                    first = build()
                    binary = Path(next(a["executable"] for a in first if a["target"]["name"] == "app"))
                    old_binary = binary.read_bytes()
                    source.write_text('pub const VALUE: &str = "after";')
                    os.utime(source, (1000000000, 1000000000))
                    build()
                    self.assertEqual(binary.read_bytes(), old_binary)
                    subprocess.run([sys.executable, GUARD, metadata, *target_args], cwd=app, env=env, check=True)
                    fresh = {a["target"]["name"]: a["fresh"] for a in build()}
                    self.assertNotEqual(binary.read_bytes(), old_binary)
                    self.assertEqual(fresh, {"frozen": True, "model": False, "app": False})


if __name__ == "__main__":
    unittest.main()
