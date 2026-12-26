"""Exercise the real Docker launcher and credential initializer with a recording Docker CLI."""
import json
import http.server
import hashlib
import os
import shutil
import ssl
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ENGINE = "unix:///tmp/fixture-docker.sock"


class ContainerStartup(unittest.TestCase):
    @staticmethod
    def tls_fixture(directory, add_cleanup):
        ca = directory / "certificate.pem"
        key = ca.with_suffix(".key")
        subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
                        "-nodes", "-days", "1", "-subj", "/CN=localhost",
                        "-addext", "subjectAltName=DNS:localhost,DNS:pool.test,IP:127.0.0.1,IP:fd12::3",
                        "-keyout", str(key), "-out", str(ca)], check=True, capture_output=True)

        class Readiness(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_response(self.server.status if self.path == "/ready" else 404)
                self.end_headers()
                self.wfile.write(self.server.body)

            def log_message(self, *args):
                pass

        listener = http.server.HTTPServer(("127.0.0.1", 0), Readiness)
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain(ca, key)
        listener.socket = ctx.wrap_socket(listener.socket, server_side=True)
        listener.status, listener.body = 200, b"ready"
        thread = threading.Thread(target=listener.serve_forever, daemon=True)
        thread.start()
        add_cleanup(listener.server_close)
        add_cleanup(thread.join)
        add_cleanup(listener.shutdown)
        return ca, listener

    @classmethod
    def setUpClass(cls):
        work = tempfile.TemporaryDirectory()
        cls.addClassCleanup(work.cleanup)
        cls.ca, cls.listener = cls.tls_fixture(Path(work.name), cls.addClassCleanup)

    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name)
        shutil.copy(ROOT / "start-container.py", self.home)
        (self.home / "scripts").mkdir()
        shutil.copy(ROOT / "scripts/init-local.py", self.home / "scripts")
        shutil.copy(ROOT / "scripts/lan_bind.py", self.home / "scripts")
        (self.home / "publisher.pub").write_text("a" * 64)
        cli = self.home / "docker"
        cli.write_text(f"#!{sys.executable}\n" + """
import json, os, sys
with open("fixture.json") as source:
    fixture = json.load(source)
if any(key in os.environ for key in (
    "AWS_SECRET_ACCESS_KEY", "AWS_SESSION_TOKEN", "UNRELATED_TOKEN", "PGPASSWORD",
    "POOL_DATABASE_PASSWORD", "DATABASE_URL", "DOCKER_AUTH_CONFIG", "COMPOSE_ENV_FILES",
)):
    sys.exit("Unexpected ambient environment in CLI")
if "up" in sys.argv and "-" in sys.argv:
    override = json.load(sys.stdin)
    assert override["services"]["migrate"]["command"] == ["container-migrate", "--pki", "/state/pki", *override["services"]["server"]["command"][-2:]]
    with open("startup-command.jsonl", "a") as log:
        print(json.dumps(override["services"]["server"]["command"]), file=log)
with open("docker-calls.jsonl", "a") as log:
    selected = {k:os.environ.get(k) for k in ("DOCKER_CONTEXT","DOCKER_HOST","BUILDX_BUILDER","BUILDKIT_HOST",
                                             "POOL_BIND_ADDRESS","POOL_SERVER_IMAGE","POOL_EXPECTED_CA_SHA256",
                                             "COMPOSE_REMOVE_ORPHANS")}
    print(json.dumps([sys.argv[1:], selected]), file=log)
if sys.argv[1:3] == ["context", "inspect"]:
    if fixture.get("FIXTURE_BAD_CONTEXT"):
        print("sensitive context detail", file=sys.stderr)
        sys.exit(1)
    print(fixture["FIXTURE_ENGINE"])
elif sys.argv[3:5] == ["version", "--format"]:
    print("linux/arm64")
elif sys.argv[3:5] == ["image", "load"]:
    open("loaded", "w").close()
    print("Loaded image: fixture")
elif sys.argv[3:5] == ["image", "inspect"] and sys.argv[-1].startswith("localhost/compute-pool-release/"):
    if fixture.get("FIXTURE_COLD") and not os.path.exists("loaded"):
        sys.exit(1)
    with open("release.json") as release:
        image = json.load(release)["images"][sys.argv[-1].split("/")[-1].split(":")[0]]
    print(json.dumps([{"Id": image["config"], "Os": "linux", "Architecture": "arm64",
                       "RootFS": {"Layers": image["layers"]}}]))
elif sys.argv[3:4] == ["run"]:
    assert os.listdir(os.environ["DOCKER_CONFIG"]) == []
    if fixture.get("FIXTURE_FAIL_USER") == sys.argv[sys.argv.index("--user") + 1]:
        print("sensitive diagnostic")
        sys.exit(fixture["FIXTURE_REASON"])
elif "config" in sys.argv:
    project = os.environ.get("COMPOSE_PROJECT_NAME", "compute-pool-container")
    server = os.environ.get("POOL_RELEASE_SERVER_ID", "compute-pool-server:local")
    print(json.dumps({"name": project, "services": {"server": {
        "image": server, "command": ["serve", "--pki", "/state/pki"]
    }, "db": {"image": os.environ.get("POOL_RELEASE_POSTGRES_ID")},
       "migrate": {"image": server, "command": ["container-migrate", "--pki", "/state/pki"]}}, "volumes": {
        role: {"name": project + "_" + role} for role in ("database", "coordinator")
    }}))
elif "buildx" in sys.argv:
    with open(sys.argv[sys.argv.index("--metadata-file") + 1], "w") as metadata:
        result = {"containerimage.digest": fixture.get("FIXTURE_MANIFEST", "sha256:" + "b" * 64)}
        if not fixture.get("FIXTURE_INDEX_ONLY"):
            result["containerimage.config.digest"] = fixture.get("FIXTURE_CONFIG", "sha256:" + "c" * 64)
        print(json.dumps(result), file=metadata)
elif "volume" in sys.argv:
    if fixture.get("FIXTURE_VOLUME_ERROR"):
        sys.exit(1)
    if "inspect" in sys.argv:
        setup = fixture.get("FIXTURE_INSTALLATION")
        labels = {"org.compute-pool.installation": setup} if setup is not None else {}
        print(json.dumps(labels))
        print(json.dumps(labels))
    else:
        print(fixture.get("FIXTURE_VOLUMES", "").replace(",", "\\n"))
elif "inspect" in sys.argv and fixture.get("FIXTURE_MISSING"):
    sys.exit(1)
elif "inspect" in sys.argv and sys.argv[-1].startswith("sha256:"):
    if sys.argv[-1] != "sha256:" + fixture.get("FIXTURE_STORE_ID", "b") * 64:
        sys.exit(1)
    print(sys.argv[-1])
elif "container" in sys.argv and "inspect" in sys.argv:
    print(json.dumps(fixture.get("FIXTURE_START_ERROR", "")))
elif "inspect" in sys.argv:
    print("sha256:" + "a" * 64)
elif "cp" in sys.argv and sys.argv[-2] == "server:/state/pki/ca.pem":
    with open(fixture["FIXTURE_CA"], "rb") as source, open(sys.argv[-1], "wb") as target:
        target.write(source.read())
elif "up" in sys.argv and fixture.get("FIXTURE_UP_FAILURE"):
    sys.exit(1)
elif "ps" in sys.argv:
    print(fixture.get("FIXTURE_CONTAINER_ID", ""))
elif "logs" in sys.argv:
    print(fixture.get("FIXTURE_CONTAINER_LOG", ""), file=sys.stderr)
""")
        cli.chmod(0o700)
        self.password = self.home / ".local/container/postgres-password"
        self.env = {k: v for k, v in os.environ.items()
                    if k != "DATABASE_URL" and not k.startswith(("DOCKER_", "COMPOSE_", "BUILDKIT_", "BUILDX_", "POOL_"))}
        self.env.update(PATH=str(self.home) + os.pathsep + self.env["PATH"], FIXTURE_ENGINE=ENGINE,
                        FIXTURE_CA=str(self.ca), POOL_PORT=str(self.listener.server_port))

    def launcher_env(self, settings):
        env = {**self.env, **settings}
        fixture = {key: env.pop(key) for key in list(env) if key.startswith("FIXTURE_")}
        (self.home / "fixture.json").write_text(json.dumps(fixture))
        return env

    def launch(self, *args, **environment):
        return subprocess.run([sys.executable, "start-container.py", "publisher.pub", *args], cwd=self.home,
                              env=self.launcher_env(environment), capture_output=True, text=True, timeout=8)

    def calls(self):
        path = self.home / "docker-calls.jsonl"
        return [json.loads(line) for line in path.read_text().splitlines()] if path.exists() else []

    def test_cli_environment_excludes_ambient_credentials(self):
        result = self.launch(AWS_SECRET_ACCESS_KEY="sentinel", AWS_SESSION_TOKEN="sentinel",
                             UNRELATED_TOKEN="sentinel", PGPASSWORD="sentinel",
                             DOCKER_AUTH_CONFIG="sentinel", COMPOSE_ENV_FILES="sentinel")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("sentinel", result.stdout + result.stderr)
        for stage in ("context", "buildx", "compose"):
            self.assertTrue(any(stage in args for args, _ in self.calls()), stage)

    def test_local_endpoint_is_read_only_and_rejects_remote_or_ambiguous_selection(self):
        def endpoint(*args, **settings):
            return subprocess.run([sys.executable, "start-container.py", "--local-endpoint", *args],
                                  cwd=self.home, env=self.launcher_env(settings), timeout=5, capture_output=True, text=True)

        for args in (["publisher.pub"], ["--bundle"], ["--image", "fixture"], ["--export-ca", "ca.pem"],
                     ["--wait-timeout", "10"]):
            self.assertNotEqual(endpoint(*args).returncode, 0)
        self.assertEqual(endpoint(DOCKER_HOST=ENGINE).stdout, ENGINE + "\n")
        self.assertEqual(self.calls(), [])
        selected = endpoint(DOCKER_CONTEXT="local", DOCKER_HOST="ssh://other.invalid",
                            POOL_DATABASE_PASSWORD="sentinel", DATABASE_URL="sentinel")
        self.assertEqual(selected.returncode, 0, selected.stderr)
        self.assertEqual(selected.stdout, ENGINE + "\n")
        self.assertEqual(self.calls()[-1][0][-2:], ["--", "local"])
        for settings in ({"DOCKER_HOST": "tcp://127.0.0.1:2375"}, {"FIXTURE_ENGINE": "ssh://other.invalid"},
                         {"FIXTURE_ENGINE": ENGINE + "\n" + ENGINE}, {"FIXTURE_BAD_CONTEXT": "1"}):
            failed = endpoint(**settings)
            self.assertNotEqual(failed.returncode, 0)
            self.assertEqual(failed.stdout, "")
            self.assertNotIn("sensitive context detail", failed.stderr)
        self.assertTrue(all(args[:2] == ["context", "inspect"] for args, _ in self.calls()))
        self.assertFalse((self.home / ".local").exists())

    def test_external_database_cannot_silently_start_a_local_pool(self):
        for name in ("DATABASE_URL", "POOL_EXTERNAL_POSTGRES", "POOL_DATABASE_PASSWORD", "POOL_DATABASE_CA_FILE"):
            result = self.launch(**{name: "do-not-print-this"})
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("external PostgreSQL", result.stderr)
            self.assertNotIn("do-not-print-this", result.stderr)
            self.assertEqual(self.calls(), [])

    def test_remote_engine_or_explicit_remote_context_stops_before_secrets(self):
        for options in ({"DOCKER_HOST": "tcp://192.0.2.1:2375"},
                        {"DOCKER_CONTEXT": "test-remote", "DOCKER_HOST": ENGINE,
                         "FIXTURE_ENGINE": "ssh://test.invalid"}):
            result = self.launch(**options)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("local Docker", result.stderr)
            self.assertFalse(self.password.exists())
        calls = self.calls()
        self.assertEqual(len(calls), 1)
        self.assertEqual(calls[0][0][-1], "test-remote")

    def test_rejects_public_or_wildcard_bind_before_docker(self):
        for address in ("0.0.0.0", "::", "8.8.8.8", "2001:4860:4860::8888", "169.254.169.254"):
            with self.subTest(address=address):
                self.assertNotEqual(self.launch(POOL_BIND_ADDRESS=address).returncode, 0)
        self.assertEqual(self.calls(), [])
        self.assertFalse(self.password.exists())

    def test_accepts_private_ipv6_bind_for_engine_operations(self):
        result = self.launch("--image", "missing", POOL_BIND_ADDRESS="fd12::3", FIXTURE_MISSING="1")
        self.assertNotEqual(result.returncode, 0)
        self.assertTrue(any("inspect" in args and args[-1] == "missing" and env["POOL_BIND_ADDRESS"] == "fd12::3"
                            for args, env in self.calls()))

    def test_invalid_certificate_host_stops_before_docker_or_credentials(self):
        for host in ("https://pool.lan:9443", "pool.lan:9443", "*.lan", "host/path", "-host.lan", "pool..lan",
                     "a" * 64 + ".lan", "300.1.2.3", "0.0.0.0", "::", "[fd12::3]", "fd12::3%eth0"):
            with self.subTest(host=host):
                result = self.launch(POOL_TLS_HOST=host)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("Set POOL_TLS_HOST to one DNS hostname or an unbracketed IP address", result.stderr)
        self.assertEqual(self.calls(), [])
        self.assertFalse(self.password.exists())

    def test_certificate_ip_addresses_pass_the_published_https_check(self):
        env = {}
        for host, url_host in (("127.0.0.1", "127.0.0.1"), ("fd12::3", "[fd12::3]")):
            with self.subTest(host=host):
                result = self.launch("--image", "server:fixture", POOL_TLS_HOST=host, **env)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn(f"https://{url_host}:{self.listener.server_port}", result.stdout)
                env["FIXTURE_VOLUMES"] = "compute-pool-container_database,compute-pool-container_coordinator"

    def release(self):
        images = {name: {"config": "sha256:" + config * 64, "manifest": "sha256:" + manifest * 64,
                         "layers": ["sha256:" + "c" * 64]}
                  for name, config, manifest in (("server", "a", "d"), ("postgres", "b", "e"))}
        (self.home / "release.json").write_text(json.dumps({"format": 2, "platform": "linux/arm64", "images": images}))
        return images

    def test_external_id_imports_once_and_only_runs_the_coordinator_probe(self):
        images = self.release()
        args = [sys.executable, "start-container.py", "--external-image-id"]
        env = self.launcher_env({"DATABASE_URL": "sentinel", "POOL_DATABASE_PASSWORD": "sentinel",
                                 "FIXTURE_COLD": "1", "DOCKER_HOST": ENGINE})
        (self.home / "compose.external.yaml").touch()
        (self.home / "images.tar").touch()
        for _ in range(2):
            result = subprocess.run(args, cwd=self.home, env=env, capture_output=True, text=True, timeout=8)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout, images["server"]["config"] + "\n")
        calls = [args[2:] for args, _ in self.calls()]
        self.assertEqual(sum(call[:2] == ["image", "load"] for call in calls), 1)
        self.assertTrue(all(call[0] in ("version", "image", "run") for call in calls))
        probes = [call for call in calls if call[0] == "run"]
        self.assertEqual(len(probes), 2)
        for call in probes:
            self.assertEqual(call[-3:], ["--init", images["server"]["config"], "--help"])
            self.assertEqual(call[call.index("--network") + 1], "none")
        self.assertFalse((self.home / ".local").exists())

    def test_external_id_refuses_partial_kit_remote_engine_and_failed_probe(self):
        args = [sys.executable, "start-container.py", "--external-image-id"]

        def rejected(*options, **settings):
            result = subprocess.run([*args, *options], cwd=self.home, env=self.launcher_env(settings),
                                    capture_output=True, text=True, timeout=8)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(result.stdout, "")
            self.assertNotIn("sentinel", result.stderr)

        self.release()
        rejected()
        (self.home / "compose.external.yaml").touch()
        (self.home / "images.tar").touch()
        rejected("publisher.pub")
        rejected("--check-images")
        rejected("--wait-timeout", "10")
        rejected("--export-ca", "ca.pem")
        rejected(DOCKER_HOST="ssh://remote.invalid")
        self.assertEqual(self.calls(), [])
        rejected(FIXTURE_FAIL_USER="10001:10001", FIXTURE_REASON="sentinel")
        self.assertIn("run", self.calls()[-1][0])
        self.assertFalse((self.home / ".local").exists())

    def test_check_images_uses_release_ids_and_no_pool_state(self):
        images = self.release()
        args = [sys.executable, "start-container.py", "--check-images"]
        result = subprocess.run(args, cwd=self.home, env=self.launcher_env({"DOCKER_CONFIG": str(self.home)}),
                                capture_output=True, text=True, timeout=8)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("image checks passed", result.stdout)
        self.assertFalse((self.home / ".local").exists())
        self.assertFalse(any("up" in call for call, _ in self.calls()))
        db, server = [call for call, _ in self.calls() if "run" in call]
        for call in (db, server):
            self.assertEqual(call[:3], ["--host", ENGINE, "run"])
            self.assertIn("--rm", call)
            self.assertIn("--read-only", call)
            self.assertFalse(set(call) & {"-v", "--volume", "--mount", "--env", "--privileged"})
            for flag, value in (("--network", "none"), ("--pull", "never"), ("--cap-drop", "ALL"),
                                ("--security-opt", "no-new-privileges")):
                self.assertEqual(call[call.index(flag) + 1], value)
        self.assertEqual(db[db.index("--user") + 1], "postgres")
        self.assertTrue(db[db.index("--tmpfs") + 1].startswith("/var/lib/postgresql/data:"))
        self.assertEqual(db[-3:], [images["postgres"]["config"], "postgres", "--version"])
        self.assertEqual(server[server.index("--user") + 1], "10001:10001")
        self.assertEqual(server[-3:], ["--init", images["server"]["config"], "--help"])

    def test_image_failure_stops_normal_startup_before_credentials_or_service_changes(self):
        self.release()
        for user, name, hint in (("postgres", "PostgreSQL", "permission denied"),
                                 ("10001:10001", "coordinator", "other error")):
            with self.subTest(user=user):
                result = self.launch(FIXTURE_FAIL_USER=user, FIXTURE_REASON="private detail " + hint)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(name + " image check failed", result.stderr)
                self.assertEqual("umasks" in result.stderr, user == "postgres")
                self.assertNotIn("private detail", result.stderr)
                self.assertNotIn("sensitive diagnostic", result.stdout)
                self.assertFalse((self.home / ".local").exists())
                self.assertFalse(any("up" in call for call, _ in self.calls()))

    def test_source_build_pins_engine_and_builder(self):
        result = self.launch(DOCKER_CONTEXT="fixture-local", BUILDX_BUILDER="remote", COMPOSE_REMOVE_ORPHANS="1",
                             BUILDKIT_HOST="tcp://192.0.2.1:1234", POOL_TLS_HOST="pool.test")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"Dashboard ready at https://pool.test:{self.listener.server_port}", result.stdout)
        self.assertTrue(self.password.is_file())
        for args, env in self.calls()[1:]:
            self.assertEqual(args[:2], ["--host", ENGINE])
            if args[2] == "compose":
                self.assertEqual(args[3:5], ["--env-file", os.devnull])
                self.assertEqual(env["COMPOSE_REMOVE_ORPHANS"], "0")
            self.assertEqual(env["DOCKER_HOST"], ENGINE)
            self.assertIsNone(env["DOCKER_CONTEXT"])
            self.assertIsNone(env["BUILDKIT_HOST"])
            self.assertEqual(env["BUILDX_BUILDER"], "default")
            self.assertEqual(env["POOL_BIND_ADDRESS"], "127.0.0.1")
        build, = [args for args, _ in self.calls() if "buildx" in args]
        self.assertEqual(build[2:8], ["buildx", "build", "--builder", "default", "--load", "--metadata-file"])
        self.assertEqual(build[-3:], ["--tag", "compute-pool-server:local", "."])
        self.assertEqual(self.calls()[-1][1]["POOL_SERVER_IMAGE"], "sha256:" + "b" * 64)
        initial = ["up", "-d", "--no-build", "--pull", "never", "--wait", "--wait-timeout", "300"]
        self.assertEqual(self.calls()[-4][0][-4:], ["pull", "--policy", "missing", "db"])
        self.assertEqual(self.calls()[-3][0][-8:], initial)
        self.assertEqual(self.calls()[-1][0][-10:], [*initial, "--no-deps", "server"])

    def test_export_matches_tls_pin_and_can_be_repeated(self):
        destination = self.home / ".local" / "container-ca.pem"
        options = {}
        for _ in range(2):
            result = self.launch("--export-ca", ".local/container-ca.pem", **options)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(destination.read_bytes(), self.ca.read_bytes())
            self.assertEqual(destination.stat().st_mode & 0o777, 0o600)
            fingerprint = hashlib.sha256(ssl.PEM_cert_to_DER_cert(destination.read_text())).hexdigest()
            self.assertEqual(fingerprint, (self.password.parent / "ca.sha256").read_text().strip())
            self.assertIn(fingerprint, result.stdout)
            options["FIXTURE_VOLUMES"] = "compute-pool-container_database,compute-pool-container_coordinator"

    def test_export_never_overwrites_another_file_or_follows_a_symlink(self):
        existing = self.home / "existing.pem"
        existing.write_bytes(b"unrelated file")
        link = self.home / "link.pem"
        link.symlink_to(self.ca)
        options = {}
        for destination in (existing, link):
            result = self.launch("--export-ca", str(destination), **options)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("coordinator is running, but its CA export failed", result.stderr)
            self.assertIn("choose a new --export-ca path", result.stderr)
            self.assertEqual(existing.read_bytes(), b"unrelated file")
            self.assertTrue(link.is_symlink())
            options["FIXTURE_VOLUMES"] = "compute-pool-container_database,compute-pool-container_coordinator"

    def test_classic_store_selects_config_id_when_manifest_is_unavailable(self):
        result = self.launch(FIXTURE_STORE_ID="c")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.calls()[-1][1]["POOL_SERVER_IMAGE"], "sha256:" + "c" * 64)

    def test_provenance_index_without_config_id(self):
        result = self.launch(FIXTURE_INDEX_ONLY="1")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(self.calls()[-1][1]["POOL_SERVER_IMAGE"], "sha256:" + "b" * 64)

    def test_invalid_or_unavailable_build_result_never_uses_retagged_image(self):
        for fixture in ({"FIXTURE_STORE_ID": "a"}, {"FIXTURE_MANIFEST": "invalid"}, {"FIXTURE_CONFIG": "invalid"}):
            with self.subTest(fixture=fixture):
                result = self.launch(**fixture)
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse(any("up" in args for args, _ in self.calls()))
                self.assertFalse(any("inspect" in args and args[-1] == "compute-pool-server:local"
                                     for args, _ in self.calls()))

    def test_preloaded_mode_disables_build_and_pull_and_reuses_secrets(self):
        tag = "compute-pool-server:fixture"
        missing = self.launch("--image", tag, DOCKER_HOST=ENGINE, FIXTURE_MISSING="1")
        self.assertNotEqual(missing.returncode, 0)
        self.assertFalse(self.password.exists())
        readings = []
        volumes = "compute-pool-container_database,compute-pool-container_coordinator"
        for fixture in ({}, {"FIXTURE_VOLUMES": volumes}, {"FIXTURE_VOLUMES": volumes, "FIXTURE_INSTALLATION": ""}):
            result = self.launch("--image", tag, DOCKER_HOST=ENGINE, **fixture)
            self.assertEqual(result.returncode, 0, result.stderr)
            readings.append(self.password.read_bytes())
            self.assertEqual((self.home / ".local/container/publisher.pub").read_bytes(), b"a" * 64 + b"\n")
            args, env = [call for call in self.calls() if "up" in call[0] and "--no-deps" not in call[0]][-1]
            self.assertEqual(args[-8:], ["up", "-d", "--no-build", "--pull", "never", "--wait", "--wait-timeout", "300"])
            self.assertEqual(env["POOL_SERVER_IMAGE"], "sha256:" + "a" * 64)
        self.assertEqual(len(set(readings)), 1)
        self.assertFalse(any("build" in args for args, _ in self.calls()))


    def test_existing_project_cannot_rebootstrap_missing_credentials(self):
        project = "test-restore"
        volumes = f"{project}_database,{project}_coordinator"
        image = "compute-pool-server:fixture"
        result = self.launch(
            "--image", image, COMPOSE_PROJECT_NAME=project, FIXTURE_VOLUMES=volumes,
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Restore the existing .local/container credentials", result.stderr)
        self.assertFalse((self.home / ".local").exists())
        self.assertFalse(any("up" in args for args, _ in self.calls()))

        self.assertEqual(self.launch("--image", image).returncode, 0)
        self.password.unlink()
        result = self.launch("--image", image, COMPOSE_PROJECT_NAME=project, FIXTURE_VOLUMES=volumes)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Restore the existing .local/container credentials", result.stderr)
        self.assertFalse(self.password.exists())

    def test_partial_project_or_unavailable_volume_inventory_fails_closed(self):
        image = "compute-pool-server:fixture"
        result = self.launch("--image", image, FIXTURE_VOLUMES="compute-pool-container_database")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Restore the missing project volume", result.stderr)
        result = self.launch("--image", image, FIXTURE_VOLUME_ERROR="1")
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.home / ".local").exists())
        self.assertFalse(any("up" in args for args, _ in self.calls()))

    def test_matching_volume_pair_required_before_recreation(self):
        image = "compute-pool-server:fixture"
        self.assertEqual(self.launch("--image", image).returncode, 0)
        password = self.password.read_bytes()
        options = {"FIXTURE_VOLUMES": "compute-pool-container_database,compute-pool-container_coordinator"}
        existing = self.launch("--image", image, FIXTURE_INSTALLATION="0" * 64, **options)
        self.assertIn("credential backup belongs to a different Docker installation", existing.stderr)
        self.assertNotEqual(existing.returncode, 0)
        self.assertEqual(sum("up" in args for args, _ in self.calls()), 2)
        self.assertEqual(self.password.read_bytes(), password)

    def test_established_install_cannot_start_empty_even_under_another_project(self):
        image = "compute-pool-server:fixture"
        self.assertEqual(self.launch("--image", image).returncode, 0)
        password = self.password.read_bytes()
        for project in ("compute-pool-container", "wrong-project"):
            with self.subTest(project=project):
                result = self.launch("--image", image, COMPOSE_PROJECT_NAME=project)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("Both Docker volumes are missing", result.stderr)
        self.assertEqual(sum("up" in args for args, _ in self.calls()), 2)
        self.assertEqual(self.password.read_bytes(), password)

    def test_first_start_failure_with_no_volumes_can_retry(self):
        image = "compute-pool-server:fixture"
        failed = self.launch("--image", image, "--wait-timeout", "600", COMPOSE_PROJECT_NAME="pool-recovery",
                             FIXTURE_UP_FAILURE="1")
        self.assertNotEqual(failed.returncode, 0)
        up, = [args for args, _ in self.calls() if "up" in args]
        self.assertEqual(up[-2:], ["--wait-timeout", "600"])
        self.assertIn("--project-name pool-recovery logs --tail 50 db server", failed.stderr)
        self.assertIn("docker --host " + ENGINE, failed.stderr)
        self.assertNotIn("umask", failed.stderr)
        self.assertFalse((self.password.parent / "established").exists())
        password = self.password.read_bytes()
        self.assertNotIn(password.decode().strip(), failed.stderr)
        retry = self.launch("--image", image, COMPOSE_PROJECT_NAME="pool-recovery")
        self.assertEqual(retry.returncode, 0, retry.stderr)
        self.assertEqual(self.password.read_bytes(), password)

    def test_known_docker_permission_errors_point_to_engine_configuration(self):
        for path in ("/usr/local/bin/docker-entrypoint.sh", "/sbin/docker-init", "/unrelated"):
            with self.subTest(path=path):
                record = self.home / "docker-calls.jsonl"
                record.unlink(missing_ok=True)
                result = self.launch(
                    "--image", "compute-pool-server:fixture", COMPOSE_PROJECT_NAME="pool-diagnosis",
                    FIXTURE_UP_FAILURE="1", FIXTURE_CONTAINER_ID="a" * 64,
                    FIXTURE_START_ERROR=f'exec: "{path}": stat {path}: permission denied; private daemon text',
                )
                self.assertNotEqual(result.returncode, 0)
                self.assertNotIn("private daemon text", result.stderr)
                self.assertIn("--project-name pool-diagnosis logs", result.stderr)
                if path == "/unrelated":
                    self.assertNotIn("umask", result.stderr)
                else:
                    self.assertIn(f"Docker could not execute {path}", result.stderr)
                    self.assertIn("umask 0022", result.stderr)
                ps, inspect = [args for args, _ in self.calls() if "ps" in args or "container" in args]
                self.assertEqual(ps[-7:], ["--project-name", "pool-diagnosis", "ps", "--all", "--quiet", "db", "server"])
                self.assertEqual(inspect[-4:], ["--format", "{{json .State.Error}}", "--", "a" * 64])

    def test_postgres_entrypoint_permission_denial_can_be_a_process_log(self):
        postgres = '/usr/local/bin/docker-entrypoint.sh'
        result = self.launch(
            "--image", "compute-pool-server:fixture", FIXTURE_UP_FAILURE="1",
            FIXTURE_CONTAINER_ID="b" * 12,
            FIXTURE_CONTAINER_LOG=f'error: exec: "{postgres}": stat {postgres}: permission denied\nprivate fixture',
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(f"Docker could not execute {postgres}", result.stderr)
        self.assertNotIn("private fixture", result.stderr)
        self.assertTrue(any(args[-6:] == ["logs", "--no-color", "--no-log-prefix", "--tail", "12", "db"]
                            for args, _ in self.calls()))

    def test_invalid_readiness_timeout_leaves_installation_untouched(self):
        for duration in ("0", "-3", "later"):
            with self.subTest(duration=duration):
                self.assertNotEqual(self.launch("--wait-timeout", duration).returncode, 0)
                self.assertFalse(self.password.exists())
                self.assertEqual(self.calls(), [])

    def test_published_readiness_verifies_tls_name_and_exact_response(self):
        image = "compute-pool-server:fixture"
        options = {}
        self.addCleanup(setattr, self.listener, "status", 200)
        self.addCleanup(setattr, self.listener, "body", b"ready")
        for host, status, body, reason in (("wrong.test", 200, b"ready", "Dashboard TLS verification failed"),
                                           ("localhost", 302, b"ready", "HTTP 302"),
                                           ("localhost", 503, b"ready", "HTTP 503"),
                                           ("localhost", 200, b"ready?", "unexpected response")):
            with self.subTest(host=host, status=status, body=body):
                self.listener.status, self.listener.body = status, body
                result = self.launch("--image", image, "--export-ca", "unverified.pem", POOL_TLS_HOST=host, **options)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(reason, result.stderr)
                self.assertNotIn("Dashboard ready", result.stdout)
                self.assertFalse((self.home / "unverified.pem").exists())
                self.assertTrue((self.password.parent / "established").is_file())
                self.assertFalse((self.password.parent / "ca.sha256").exists())
                options["FIXTURE_VOLUMES"] = "compute-pool-container_database,compute-pool-container_coordinator"

    def test_published_readiness_rejects_a_different_pool_ca(self):
        other_ca = self.home / "unrelated.pem"
        subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
                        "-nodes", "-days", "1", "-subj", "/CN=other-pool",
                        "-keyout", os.devnull, "-out", str(other_ca)], check=True, capture_output=True)
        result = self.launch("--image", "server:fixture", FIXTURE_CA=str(other_ca))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Dashboard TLS verification failed", result.stderr)
        self.assertNotIn("Dashboard ready", result.stdout)

    def test_legacy_install_gains_a_bound_record_on_healthy_restart(self):
        subprocess.run([sys.executable, "scripts/init-local.py", "--container-publisher", "publisher.pub"],
                       check=True, cwd=self.home)
        marker = self.password.parent / "established"
        self.assertFalse(marker.exists())
        volumes = "compute-pool-container_database,compute-pool-container_coordinator"
        recovered = self.launch("--image", "server:fixture", FIXTURE_VOLUMES=volumes)
        self.assertEqual(recovered.returncode, 0, recovered.stderr)
        self.assertRegex(marker.read_bytes(), rb"^[0-9a-f]{64}\n$")
        self.assertEqual(marker.stat().st_mode & 0o777, 0o600)
        marker.write_bytes(b"mismatched backup\n")
        refused = self.launch("--image", "server:fixture", FIXTURE_VOLUMES=volumes)
        self.assertNotEqual(refused.returncode, 0)
        self.assertIn("matching .local/container installation record", refused.stderr)
        self.assertEqual(sum("up" in args for args, _ in self.calls()), 2)

    def test_restored_pki_must_keep_the_verified_ca(self):
        image = "server:fixture"
        result = self.launch("--image", image, POOL_EXPECTED_CA_SHA256="0" * 64)
        self.assertEqual(result.returncode, 0, result.stderr)
        pin = self.password.parent / "ca.sha256"
        expected = hashlib.sha256(ssl.PEM_cert_to_DER_cert(self.ca.read_text())).hexdigest() + "\n"
        self.assertEqual(pin.read_text(), expected)
        self.assertEqual(pin.stat().st_mode & 0o777, 0o600)
        starts = [(args, env["POOL_EXPECTED_CA_SHA256"]) for args, env in self.calls() if "up" in args]
        self.assertEqual([value for _, value in starts], [None, expected.strip()])
        self.assertEqual(starts[-1][0][-2:], ["--no-deps", "server"])
        volumes = {"FIXTURE_VOLUMES": "compute-pool-container_database,compute-pool-container_coordinator"}
        # Both servers have a valid certificate for localhost and serve an HTTP 200.
        # Only the first CA belongs to the established pool.
        other_ca, other = self.tls_fixture(self.home, self.addCleanup)
        result = self.launch("--image", image, FIXTURE_CA=str(other_ca), POOL_PORT=str(other.server_port), **volumes)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("differs from this installation's saved CA", result.stderr)
        self.assertNotIn("Dashboard ready", result.stdout)
        self.assertEqual(pin.read_text(), expected)
        crlf = self.home / "restored.pem"
        crlf.write_bytes(self.ca.read_text().replace("\n", "\r\n").encode("ascii"))
        recovered = self.launch("--image", image, FIXTURE_CA=str(crlf), **volumes)
        self.assertEqual(recovered.returncode, 0, recovered.stderr)
        starts = [(args, env["POOL_EXPECTED_CA_SHA256"]) for args, env in self.calls() if "up" in args]
        self.assertEqual([value for _, value in starts], [None, expected.strip(), expected.strip(), expected.strip()])
        commands = [json.loads(line) for line in (self.home / "startup-command.jsonl").read_text().splitlines()]
        self.assertEqual(commands, [["serve", "--pki", "/state/pki", "--expected-ca-sha256", expected.strip()]] * 3)
        pin.write_bytes(b"malformed\n")
        rejected = self.launch("--image", image, **volumes)
        self.assertNotEqual(rejected.returncode, 0)
        self.assertIn("Restore the saved coordinator CA fingerprint", rejected.stderr)
        self.assertEqual(sum("up" in args for args, _ in self.calls()), 4)


if __name__ == "__main__":
    unittest.main()
