"""Local tests only. Never run aws or the server binary."""

import contextlib
import hashlib
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

import launch

HERE = Path(__file__).resolve().parent
SENTINEL = "synthetic password :$#/%= "
BODIES = {
    launch.CA: "-----BEGIN CERTIFICATE-----\nfixture",
    launch.PUBLISHER: "ab" * 32,
}

# Execute a local fake transport. It records invocation context, never the response.
FAKE = r"""
import json, os, sys
from pathlib import Path
home = Path(__file__).parent
cfg = json.loads((home / "responses").read_text())
args = sys.argv[1:]
with (home / "calls").open("a") as stream:
    print(json.dumps([args, dict(os.environ)]), file=stream)
if args == ["--version"]:
    print(cfg["version"])
    sys.exit()
if "get-bucket-location" in args:
    print(json.dumps({"LocationConstraint":cfg["location"]}))
elif "get-object" in args:
    name = args[args.index("--key")+1]
    path = Path(args[-1])
    path.write_text(cfg["objects"][name])
    if cfg.get("exposed"):
        path.chmod(0o644)
    print(json.dumps(cfg["meta"][name]))
elif "get-secret-value" in args:
    print(json.dumps(cfg["secret"]))
    print(cfg["secret"]["SecretString"],file=sys.stderr)
    if cfg.get("fail"):
        sys.exit(1)
else:
    sys.exit(2)
"""


class LaunchTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.stage = self.root / "inputs"
        self.stage.mkdir()
        self.cfg = json.loads((HERE / "ec2.example.json").read_text())
        self.cfg["pool_ca_sha256"] = "a" * 64
        meta = {}
        for key, data in BODIES.items():
            self.cfg[key] = {
                "version": "-2.A+B=",
                "sha256": hashlib.sha256(data.encode()).hexdigest(),
            }
            meta[key] = {
                "ContentLength": len(data),
                "VersionId": self.cfg[key]["version"],
                "ContentRange": f"bytes 0-{len(data) - 1}/{len(data)}",
            }
        self.response = {
            "version": "aws-cli/2.30",
            "location": self.cfg["region"],
            "objects": dict(BODIES),
            "meta": meta,
            "secret": {
                "ARN": self.cfg["secret_arn"],
                "VersionStages": ["AWSCURRENT"],
                "SecretString": json.dumps(
                    {"password": SENTINEL, "username": "pool_runtime"}
                ),
            },
        }
        fake = self.root / "aws"
        fake.write_text(f"#!{sys.executable}\n" + FAKE)
        fake.chmod(0o700)
        cli = patch.object(launch, "AWS", str(fake))
        cli.start()
        self.addCleanup(cli.stop)
        self.addCleanup(os.umask, os.umask(0o077))

    def run_stage(self, serving=True):
        (self.root / "responses").write_text(json.dumps(self.response))
        launch.validate(self.cfg, serving)
        return launch.stage(self.cfg, self.stage, serving)

    def calls(self):
        return [
            json.loads(line) for line in (self.root / "calls").read_text().splitlines()
        ]

    def rejected(self):
        with self.assertRaises(ValueError):
            self.run_stage()
        self.assertFalse((self.stage / launch.PASSWORD).exists())

    def test_debug_timings_contain_only_fixed_fields(self):
        self.cfg["log_level"] = "debug"
        out = io.StringIO()
        with contextlib.redirect_stderr(out):
            self.run_stage()
        phases = [
            "cli",
            "bucket",
            "database_ca",
            "publisher",
            "database_login",
            "config_pin",
        ]
        self.assertEqual(len(out.getvalue().splitlines()), len(phases))
        for line, phase in zip(out.getvalue().splitlines(), phases):
            self.assertRegex(
                line, rf"^aws\.staging phase={phase} outcome=passed duration_ms=[0-9]+$"
            )

    def test_default_logging_omits_staging_timings(self):
        out = io.StringIO()
        with contextlib.redirect_stderr(out):
            self.run_stage()
        self.assertEqual(out.getvalue(), "")

    def test_debug_level_is_bounded_and_never_applies_to_the_aws_cli(self):
        self.cfg["log_level"] = "debug"
        launch.validate(self.cfg, serving=True)
        with contextlib.redirect_stderr(io.StringIO()):
            env = self.run_stage()
        self.assertEqual(env["RUST_LOG"], "compute_server=debug")
        for _, context in self.calls():
            self.assertNotIn("RUST_LOG", context)
        for invalid in ("trace", "info,sqlx=trace", "off", ""):
            with self.assertRaises(ValueError):
                launch.validate(dict(self.cfg, log_level=invalid), serving=True)

    def test_service_pins_and_isolates_cli(self):
        with patch.dict(
            os.environ,
            {
                "AWS_ENDPOINT_URL": "https://untrusted.invalid",
                "AWS_ACCESS_KEY_ID": SENTINEL,
                "HTTPS_PROXY": SENTINEL,
                "POOL_DATABASE_PASSWORD": SENTINEL,
            },
        ):
            env = self.run_stage()
        self.assertEqual(Path(env["POOL_DATABASE_PASSWORD_FILE"]).read_text(), SENTINEL)
        self.assertEqual(env["POOL_EXTERNAL_POSTGRES"], "true")
        self.assertEqual(env["RUST_LOG"], "compute_server=info")
        self.assertNotIn(SENTINEL, repr(env))
        self.assertNotIn(SENTINEL, repr(self.calls()))
        self.assertEqual(len(self.calls()), 5)
        for args, context in self.calls()[1:]:
            self.assertEqual(context["AWS_CONFIG_FILE"], "/dev/null")
            self.assertEqual(context["AWS_EC2_METADATA_V1_DISABLED"], "true")
            self.assertNotIn("AWS_ENDPOINT_URL", context)
            service = "s3" if "s3api" in args else "secretsmanager"
            self.assertEqual(
                args[args.index("--endpoint-url") + 1],
                f"https://{service}.us-west-2.amazonaws.com",
            )
            if service == "s3":
                self.assertEqual(
                    args[args.index("--expected-bucket-owner") + 1], self.cfg["account"]
                )
            else:
                self.assertEqual(args[args.index("--version-stage") + 1], "AWSCURRENT")
            if "get-object" in args:
                self.assertIn("--version-id=-2.A+B=", args)
                self.assertIn("--range", args)

    def test_migration_login_does_not_request_publisher(self):
        with self.assertRaises(ValueError):
            launch.validate(self.cfg, False)
        self.cfg["database_user"] = "schema_owner"
        self.response["secret"]["SecretString"] = json.dumps({"password": SENTINEL})
        with self.assertRaises(ValueError):
            launch.validate(self.cfg, True)
        self.run_stage(False)
        self.assertNotIn(launch.PUBLISHER, repr(self.calls()))

    def test_wrong_region_owner_endpoint_or_login(self):
        for key, value in {
            "region": "eu-west-1",
            "account": "123456789013",
            "endpoint": "invalid",
            "database_url": self.cfg["database_url"] + "?sslmode=disable",
            "bind": "0.0.0.0:9443",
            "bucket": "arn:aws:s3:::wrong",
            "database_user": "pool_owner",
            "secret_arn": "partial",
            "publisher.pub": {"version": "null", "sha256": "a" * 64},
        }.items():
            with self.subTest(key=key), self.assertRaises(ValueError):
                launch.validate(dict(self.cfg, **{key: value}), True)

    def test_bucket_region_blocks_object_and_password(self):
        self.response["location"] = "eu-west-1"
        self.rejected()
        self.assertEqual(len(self.calls()), 2)

    def test_version_mismatch(self):
        self.response["meta"][launch.CA]["VersionId"] = "other"
        self.rejected()

    def test_digest_mismatch(self):
        self.cfg[launch.PUBLISHER]["sha256"] = "0" * 64
        self.rejected()

    def test_truncated_range(self):
        self.response["meta"][launch.CA]["ContentRange"] = "bytes 0-34/10000000"
        self.rejected()

    def test_unsafe_download_permissions(self):
        self.response["exposed"] = True
        self.rejected()

    def test_secret_identity_and_stage(self):
        for field, value in [
            ("ARN", "other"),
            ("VersionStages", ["AWSPREVIOUS"]),
            ("SecretBinary", "q"),
        ]:
            with (
                patch.dict(self.response["secret"], {field: value}),
                self.assertRaises(ValueError),
            ):
                (self.root / "responses").write_text(json.dumps(self.response))
                launch.fetch_password(self.cfg, self.stage)

    def test_matches_rds_secret_to_writer_before_staging(self):
        fields = {
            "engine": "postgres",
            "username": "pool_runtime",
            "host": "example.abcdefghijkl.us-west-2.rds.amazonaws.com",
            "port": 5432,
            "dbname": "pool",
            "password": SENTINEL,
        }
        for key, value in [
            ("engine", "mysql"),
            ("port", 5433),
            ("port", 5432.0),
            ("port", None),
            ("dbname", "other"),
            ("dbname", ""),
        ]:
            with self.subTest(field=key, value=value):
                response = dict(
                    self.response["secret"],
                    SecretString=json.dumps(fields | {key: value}),
                )
                with (
                    patch.object(launch, "request", return_value=response),
                    self.assertRaises(ValueError),
                ):
                    launch.fetch_password(self.cfg, self.stage)
                self.assertFalse((self.stage / launch.PASSWORD).exists())
        self.response["secret"]["SecretString"] = json.dumps(fields)
        env = self.run_stage()
        self.assertEqual(Path(env["POOL_DATABASE_PASSWORD_FILE"]).read_text(), SENTINEL)

    def test_reject_ambiguous_secrets(self):
        for secret in [
            '{"password":"a","password":"b"}',
            "{}",
            "not json",
            '{"username":"other","password":"a"}',
            '{"host":"other","password":"a"}',
            *(
                json.dumps({"password": p})
                for p in [None, [], 3, "", "a\nb", "a\0", "a" * 1025]
            ),
        ]:
            self.response["secret"]["SecretString"] = secret
            (self.root / "responses").write_text(json.dumps(self.response))
            with self.assertRaises(ValueError):
                launch.fetch_password(self.cfg, self.stage)
        self.assertFalse((self.stage / launch.PASSWORD).exists())

    def test_reject_wrong_owner_and_symlink(self):
        path = self.root / "file"
        path.touch(mode=0o600)
        link = self.root / "link"
        link.symlink_to(path)
        for candidate, owner in [(link, os.geteuid()), (path, os.geteuid() + 1)]:
            with self.assertRaises(ValueError):
                launch.checked(candidate, owner, {0o600})

    def test_no_secret_output_or_launch_on_transport_error(self):
        self.stage.rmdir()
        self.cfg["log_level"] = "debug"
        self.response["fail"] = True
        (self.root / "responses").write_text(json.dumps(self.response))
        out = io.StringIO()
        with (
            patch.object(launch, "prepare", return_value=(self.cfg, self.root, [])),
            patch.object(launch.os, "execve") as execute,
            contextlib.redirect_stdout(out),
            contextlib.redirect_stderr(out),
            self.assertRaises(SystemExit) as error,
        ):
            launch.main("serve")
        execute.assert_not_called()
        self.assertIn("Secrets Manager", str(error.exception))
        self.assertRegex(
            out.getvalue(), r"phase=database_login outcome=failed duration_ms=[0-9]+\n$"
        )
        self.assertNotIn(self.cfg["secret_arn"], out.getvalue())
        self.assertNotIn(SENTINEL, out.getvalue() + str(error.exception))
        self.assertFalse((self.stage / launch.PASSWORD).exists())

    def test_operator_reuses_files_and_denies_owner_actions(self):
        self.stage.chmod(0o700)
        self.run_stage()
        with (
            patch.object(launch, "prepare", return_value=(self.cfg, self.root, [])),
            patch.object(launch, "cli") as transport,
            patch.object(launch.os, "execve") as execute,
        ):
            for denied in (
                ["migrate"],
                ["migrate", "--grant-runtime"],
                ["serve"],
                ["container-migrate"],
            ):
                with self.assertRaises(ValueError):
                    launch.operator(denied)
            execute.assert_not_called()
            launch.operator(["migrate", "--check"])
            execute.assert_called_once_with(
                launch.SERVER,
                [launch.SERVER, "migrate", "--check"],
                launch.database_env(self.cfg, Path(".")),
            )
            transport.assert_not_called()

    def test_operator_refuses_stale_credentials_before_exec(self):
        self.stage.chmod(0o700)
        self.run_stage()
        for change in (
            {"database_url": self.cfg["database_url"] + "2"},
            {"secret_arn": self.cfg["secret_arn"].replace("runtime", "other")},
            {"contribution_credits": True},
        ):
            cfg = dict(self.cfg, **change)
            launch.validate(cfg, serving=True)
            with (
                patch.object(launch, "prepare", return_value=(cfg, self.root, [])),
                patch.object(launch.os, "execve") as execute,
                self.assertRaises(ValueError),
            ):
                launch.operator(["reconcile-credits"])
            execute.assert_not_called()

    def test_operator_accepts_only_verified_key_input_shape(self):
        identifier = "12345678-aaaa-4bbb-8ccc-0123456789ab"
        trust = ["trust-supervisor", identifier, "--public-key-stdin"]
        account = ["console-password", "--account", identifier]
        for allowed in (
            trust,
            ["revoke-node", identifier],
            ["account", "--name", "pool-admin"],
            [*account, "--password-stdin", "--admin"],
            ["reconcile-credits"],
        ):
            launch.validate_operator(allowed)
        for denied in (
            [],
            trust[:-1],
            [*trust[:-1], "key.pub"],
            [*trust, "--help"],
            ["revoke-node", "invalid"],
            ["revoke-node", identifier, "--help"],
            ["trust-supervisor", "--help", "--public-key-stdin"],
            [*account, "--password-file", "/run/password"],
            ["account", "--help"],
            ["reconcile-credits", "--help"],
        ):
            with self.subTest(denied=denied), self.assertRaises(ValueError):
                launch.validate_operator(denied)

    def test_account_access_forwards_only_supported_commands(self):
        self.stage.chmod(0o700)
        self.run_stage()
        account = "12345678-aaaa-4bbb-8ccc-0123456789ab"
        with (
            patch.object(launch, "prepare", return_value=(self.cfg, self.root, [])),
            patch.object(launch, "cli") as transport,
        ):
            for action in (
                ["enabled"],
                ["disabled"],
                ["disabled", "--allow-adminless"],
            ):
                args = ["account-access", account, *action]
                with (
                    self.subTest(action=action),
                    patch.object(launch.os, "execve") as execute,
                ):
                    launch.operator(args)
                    execute.assert_called_once_with(
                        launch.SERVER,
                        [launch.SERVER, *args],
                        launch.database_env(self.cfg, Path(".")),
                    )
            transport.assert_not_called()

    def test_account_access_refuses_invalid_requests_before_reading_inputs(self):
        account = "12345678-aaaa-4bbb-8ccc-0123456789ab"
        override = "--allow-adminless"
        with patch.object(launch, "prepare") as prepare:
            for args in (
                [],
                [account],
                ["invalid", "disabled"],
                [account.upper(), "enabled"],
                [account, "enable"],
                [account, "enabled", override],
                [account, override, "disabled"],
                [account, "disabled", override, override],
                [account, "disabled", "--help"],
                [account, "disabled", "--allow-adminless=true"],
            ):
                with self.subTest(args=args), self.assertRaises(ValueError):
                    launch.operator(["account-access", *args])
            prepare.assert_not_called()

    def test_credit_opt_in_is_boolean_and_serve_only(self):
        for invalid in ("true", "false", 0, 1, None):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                launch.validate(dict(self.cfg, contribution_credits=invalid), True)
        with self.assertRaises(ValueError):
            launch.validate(
                dict(self.cfg, database_user="owner", contribution_credits=True), False
            )

    def test_startup_arguments_and_storage(self):
        cfg = self.root / "config"
        with (
            patch.object(launch, "CONFIG", cfg),
            patch.object(launch, "checked", return_value=600),
            patch.object(launch.os, "geteuid", return_value=1001),
            patch.object(
                launch.subprocess, "check_output", return_value=b"tmpfs\n"
            ) as fs,
        ):
            cfg.write_text(json.dumps(self.cfg))
            _, path, args = launch.prepare("serve")
            self.assertEqual(path, Path("/run/corekarma-serve"))
            self.assertEqual(args[:2], [launch.SERVER, "serve"])
            self.assertEqual(
                args[args.index("--expected-ca-sha256") + 1], self.cfg["pool_ca_sha256"]
            )
            self.assertEqual(args[args.index("--bind") + 1], self.cfg["bind"])
            self.assertNotIn("--init-host", args)
            self.assertNotIn("--contribution-credits=true", args)
            cfg.write_text(json.dumps(dict(self.cfg, contribution_credits=True)))
            _, _, args = launch.prepare("serve")
            self.assertIn("--contribution-credits=true", args)
            cfg.write_text(json.dumps(dict(self.cfg, database_user="schema_owner")))
            for mode, flag in (("apply", "--grant-runtime"), ("check", "--check")):
                _, path, args = launch.prepare(mode)
                self.assertEqual(path, Path(f"/run/corekarma-{mode}"))
                self.assertEqual(args, [launch.SERVER, "migrate", flag])
            fs.return_value = b"ext4\n"
            with self.assertRaises(ValueError):
                launch.prepare("apply")

    def test_service_and_migration_profiles(self):
        unit = (HERE / "corekarma@.service").read_text()
        self.assertIn("RuntimeDirectory=corekarma-%i", unit)
        self.assertIn("UMask=0077", unit)
        self.assertIn(
            "AssertPathIsMountPoint=/var/lib/corekarma",
            (HERE / "serve.conf").read_text(),
        )
        policy = json.loads((HERE / "instance-policy.example.json").read_text())
        self.assertEqual(
            {s["Action"] for s in policy["Statement"]},
            {
                "s3:GetObjectVersion",
                "s3:GetBucketLocation",
                "secretsmanager:GetSecretValue",
            },
        )
        for item in policy["Statement"]:
            self.assertNotIn("*", item["Resource"])
            self.assertIn("aws:SourceVpce", item["Condition"]["StringEquals"])


if __name__ == "__main__":
    unittest.main()
