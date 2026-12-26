"""Exercise the packaged offline commands with synthetic deployment inputs."""

from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import launch
import plan

HERE = Path(__file__).resolve().parent


class PlanTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.output = self.root / "plan"
        self.cfg = plan.load(HERE / "ec2.example.json")
        self.access = plan.load(HERE / "access.example.json")
        self.cfg.update(
            pool_ca_sha256="a" * 64,
            contribution_credits=True,
            bucket="testing-trust",
            database_url="postgresql://writer.abcdefghijkl.us-west-2.rds.amazonaws.com:5432/pool",
        )
        for name, version in [(launch.CA, "-2.A+B="), (launch.PUBLISHER, "release2")]:
            self.cfg[name] = {"version": version, "sha256": "e" * 64}

    def command(self, mode, success=True):
        for name, data in (("ec2", self.cfg), ("access", self.access)):
            (self.root / name).write_bytes(plan.render(data))
        result = subprocess.run(
            [
                sys.executable,
                "-I",
                "-B",
                str(HERE / "plan.py"),
                mode,
                "ec2",
                "access",
                "plan",
            ],
            cwd=self.root,
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(result.returncode, 0 if success else 1, result.stderr)
        self.assertNotIn("Traceback", result.stderr)
        self.assertNotIn(self.cfg["secret_arn"], result.stderr + result.stdout)
        return result

    def test_build_and_verify_both_roles(self):
        self.command("build")
        self.command("check")
        self.assertEqual(self.output.stat().st_mode & 0o777, 0o700)
        for role in ("serve", "maintenance"):
            serving = role == "serve"
            cfg = plan.load(self.output / (role + ".json"))
            launch.validate(cfg, serving)
            self.assertEqual(cfg["database_url"], self.cfg["database_url"])
            self.assertEqual(cfg.get(launch.CREDIT_SETTING, False), serving)
            arn = self.cfg["secret_arn"] if serving else self.access["owner_secret_arn"]
            self.assertEqual(cfg["secret_arn"], arn)
            policy = plan.load(self.output / (role + "-policy.json"))
            grants = policy["Statement"]
            self.assertEqual(len(grants), 4 if serving else 3)
            secret = grants[0]
            self.assertEqual(secret["Action"], "secretsmanager:GetSecretValue")
            self.assertEqual(secret["Resource"], arn)
            self.assertEqual(
                secret["Condition"]["StringEquals"]["secretsmanager:VersionStage"],
                "AWSCURRENT",
            )
            self.assertEqual(grants[1]["Action"], "s3:GetBucketLocation")
            for item in grants:
                self.assertEqual(item["Effect"], "Allow")
                self.assertNotIn("*", item["Resource"])
                conditions = item["Condition"]["StringEquals"]
                self.assertEqual(conditions["aws:RequestedRegion"], self.cfg["region"])
                key = "secrets_endpoint" if item == secret else "s3_endpoint"
                self.assertEqual(conditions["aws:SourceVpce"], self.access[key])
            for grant, name in zip(grants[2:], [launch.CA, launch.PUBLISHER]):
                self.assertEqual(grant["Action"], "s3:GetObjectVersion")
                self.assertEqual(
                    grant["Resource"], "arn:aws:s3:::" + cfg["bucket"] + "/" + name
                )
                self.assertEqual(
                    grant["Condition"]["StringEquals"]["s3:VersionId"],
                    cfg[name]["version"],
                )

    def test_runtime_policy_example_matches_generator(self):
        example = plan.load(HERE / "ec2.example.json")
        self.assertEqual(
            plan.policy(example, self.access, True),
            plan.load(HERE / "instance-policy.example.json"),
        )

    def test_mixed_roles_invalid_endpoints_and_unapproved_fields(self):
        for change in (
            {"owner_secret_arn": self.cfg["secret_arn"]},
            {
                "owner_secret_arn": self.access["owner_secret_arn"].replace(
                    "us-west-2", "us-east-1"
                )
            },
            {"owner_user": launch.RUNTIME_USER},
            {"s3_endpoint": self.access["secrets_endpoint"]},
            {"s3_endpoint": "vpce-*"},
            {"password": "never-include-this"},
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                plan.documents(self.cfg, dict(self.access, **change))
        self.access["password"] = "never-include-this"
        failure = self.command("build", False)
        self.assertNotIn("never-include-this", failure.stdout + failure.stderr)
        self.assertFalse(self.output.exists())

    def test_refuse_overwrite_stale_version_and_broadened_access(self):
        self.command("build")
        self.command("build", False)
        self.cfg[launch.CA]["version"] = "changed"
        self.command("check", False)
        self.cfg[launch.CA]["version"] = "-2.A+B="
        path = self.output / "maintenance-policy.json"
        policy = plan.load(path)
        policy["Statement"][0]["Resource"] = "*"
        path.write_bytes(plan.render(policy))
        self.assertIn(path.name, self.command("check", False).stderr)
        self.command("build", False)
        self.assertEqual(plan.load(path), policy)

    def test_refuse_symlink_public_files_and_duplicate_keys(self):
        self.command("build")
        path = self.output / "serve.json"
        path.chmod(0o644)
        self.command("check", False)
        path.chmod(0o600)
        path.write_bytes(b'{"region":"us-west-2",' + path.read_bytes()[1:])
        self.command("check", False)
        path.unlink()
        path.symlink_to(self.root / "ec2")
        self.command("check", False)


if __name__ == "__main__":
    unittest.main()
