"""Check installer decisions with a recording Docker stub. No workloads are launched."""
import hashlib
import json
import os
from pathlib import Path
import shlex
import shutil
import socket
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
import unittest

from release_manifest import path_executable

ROOT = Path(__file__).resolve().parents[1]


class OfflineKit(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.kit = Path(temp.name)
        self.log = self.kit / "calls"
        self.log.touch()
        docker = self.kit / "docker"
        docker.write_text("""#!/bin/sh
echo "$*" >> "${CALLS:-$0.calls}"
if [ "$1" = context ]; then
  [ "$MOCK_CONTEXT_FAILURE" != 1 ] || exit 1
  echo "${MOCK_ENDPOINT-unix:///var/run/docker.sock}"
  exit
fi
[ "$1" = --host ] && [ "$2" = "$DOCKER_HOST" ] && [ -z "$DOCKER_CONTEXT" ] || exit 23
shift 2
case "$*" in
  *'compose '*version) [ "${MOCK_COMPOSE_MISSING:-0}" -ne 1 ];;
  'image load '*)
    if [ -n "${MOCK_LOAD_MARKER:-}" ]; then touch "$MOCK_LOAD_MARKER"; fi
    if [ -n "${MOCK_TAG_DIR:-}" ]; then
      # A loads first; finish both loads before either installer resolves its image.
      if [ "$MOCK_RELEASE" = b ]; then
        while [ ! -f "$MOCK_TAG_DIR/a-loaded" ]; do sleep 0.05; done
      fi
      echo "$MOCK_RESOLVABLE_ID" > "$MOCK_TAG_DIR/shared-tag"
      touch "$MOCK_TAG_DIR/$MOCK_RELEASE-loaded"
      while [ ! -f "$MOCK_TAG_DIR/b-loaded" ]; do sleep 0.05; done
    fi;;
  'image inspect --format {{.Id}} sha256:'*)
    if [ -n "${MOCK_TAG_DIR:-}" ] && [ ! -f "$MOCK_TAG_DIR/$MOCK_RELEASE-loaded" ]; then exit 1; fi
    if [ -n "${MOCK_LOAD_MARKER:-}" ] && [ ! -f "$MOCK_LOAD_MARKER" ]; then exit 1; fi
    if [ -f "${MOCK_BUILD_MARKER:-}" ]; then
        [ "$5" = "${MOCK_BUILT_ID:-$MOCK_PRELOADED_ID}" ] && echo "$5"
    else
        [ "${MOCK_IMAGE_MISSING:-0}" -ne 1 ] && [ "$5" = "${MOCK_RESOLVABLE_ID:-$5}" ] && echo "$5"
    fi;;
 'image inspect --format {{.Id}} -- '*)
    { [ "${MOCK_IMAGE_MISSING:-0}" -ne 1 ] || [ -f "${MOCK_BUILD_MARKER:-}" ]; } && echo "$MOCK_PRELOADED_ID";;
  'info --format {{.CgroupDriver}} {{.CgroupVersion}}') echo "${MOCK_CGROUP-cgroupfs 2}";;
  'image inspect '*Config.Volumes*)
    [ "${MOCK_IMAGE_MISSING:-0}" -ne 1 ] || exit 1
    printf '%s ["/work/%s"]\\n' "${MOCK_VOLUMES-no}" "${MOCK_PROBE-cpu-meter-probe}";;
  'image inspect '*) [ "${MOCK_IMAGE_MISSING:-0}" -ne 1 ];;
 'buildx build --builder default --load --target '*)
    [ "${BUILDX_BUILDER:-}" = default ] && [ -z "${BUILDKIT_HOST+x}" ] || exit 25
    test "$6" = --target && test "$8" = --tag && test "${10}" = --metadata-file && test "${12}" = . || exit 26
    printf '{"containerimage.digest":"%s"' "${MOCK_BUILT_MANIFEST-}" > "${11}"
    if [ -n "${MOCK_BUILT_CONFIG+x}" ]; then
        printf ',"containerimage.config.digest":"%s"' "$MOCK_BUILT_CONFIG" >> "${11}"
    fi
    printf '}\n' >> "${11}"
    [ -n "${MOCK_BUILD_MARKER:-}" ] && touch "$MOCK_BUILD_MARKER";;
 *' build --builder default provider')
    if [ -n "${MOCK_BUILD_MARKER:-}" ]; then touch "$MOCK_BUILD_MARKER"; fi;;
 *' run --pull never --rm --no-deps -T provider worker-health '*)
    if [ -n "${MOCK_PROVIDER_PROBE:-}" ]; then echo "$POOL_PROVIDER_IMAGE" > "$MOCK_PROVIDER_PROBE"; fi
    exit "${MOCK_HEALTH_EXIT:-0}";;
 *' ps --status running -q provider') printf '%s' "${MOCK_RUNNING_PROVIDER:-}";;
 *' config --hash provider') printf 'provider %s\n' "${MOCK_PROVIDER_CONFIG_HASH:-current}";;
 'inspect --type container '*) printf '%s provider %s\n' "$POOL_PROVIDER_IMAGE" "${MOCK_DEPLOYED_PROVIDER_HASH:-current}";;
 *' exec -T provider /usr/local/bin/compute-agent worker-health '*) exit "${MOCK_HEALTH_EXIT:-0}";;
  *' desktop-health') exit "${MOCK_HEALTH_EXIT:-0}";;
  *' desktop-url') echo 'fixture-session';;
  *' stop client') exit "${MOCK_LIFECYCLE_EXIT:-0}";;
  *' down') [ "$COMPOSE_REMOVE_ORPHANS" = 0 ] || exit 26; exit "${MOCK_LIFECYCLE_EXIT:-0}";;
  *' up -d '*)
    [ "$COMPOSE_REMOVE_ORPHANS" = 0 ] || exit 26
    if [ -n "${MOCK_IMAGE_SELECTIONS:-}" ]; then echo "${POOL_CLIENT_IMAGE:-${POOL_PROVIDER_IMAGE:-}}" >> "$MOCK_IMAGE_SELECTIONS"; fi;;
  *OSType*Architecture*) [ "${MOCK_ENGINE_DOWN:-0}" -ne 1 ] && echo "${MOCK_ENGINE_PLATFORM:-linux/amd64}";;
  *OSType*) echo linux;;
  *Architecture*) echo amd64;;
esac
""")
        docker.chmod(0o700)
        service = self.kit / "systemctl"
        service.write_text("#!/bin/sh\nexit 3\n")
        service.chmod(0o700)
        self.env = dict(os.environ, MOCK_PRELOADED_ID="sha256:" + "7" * 64, CALLS=str(self.log), POOL_AGENT_UID="10001",
                        POOL_AGENT_GID="10001", COMPOSE_REMOVE_ORPHANS="1",
                        PATH=str(self.kit) + ":" + os.environ["PATH"])

    def launch(self, script, interpreter="sh", *, kit=None, env=None, arguments=()):
        kit = kit or self.kit
        shutil.copy2(ROOT / "docker-local.sh", kit / "docker-local.sh")
        if script in ("start-provider.sh", "stage-provider-agent.sh"):
            shutil.copy2(ROOT / "provider-image.sh", kit / "provider-image.sh")
        shutil.copy2(ROOT / script, kit / script)
        command = [interpreter, script] if interpreter == "sh" else [interpreter, "-NoProfile", "-File", script]
        return subprocess.run([*command, *arguments], cwd=kit, env=env or self.env, capture_output=True, timeout=8)

    def test_qualification_checks_local_engine_and_loaded_probe_before_setup(self):
        guard = ROOT / "scripts/qualification-engine.sh"
        image = "127.0.0.1:5000/compute-pool/probe@sha256:" + "a" * 64

        def check(probe=image, **settings):
            self.log.write_text("")
            env = dict(self.env, DOCKER_CONTEXT="old", DOCKER_HOST="tcp://old.invalid", **settings)
            result = subprocess.run(
                ["sh", "-ec", '. "$0"; require_probe_image "$1" cpu-meter-probe; printf %s "$pool_engine"', guard, probe],
                cwd=self.kit, env=env, capture_output=True, timeout=5,
            )
            calls = self.log.read_text().splitlines()
            self.assertEqual(calls[0], "context inspect --format {{.Endpoints.docker.Host}}")
            self.assertTrue(all(line.startswith("--host unix:///var/run/docker.sock ") for line in calls[1:]))
            return result, len(calls)

        for endpoint in ("ssh://remote.invalid", "tcp://localhost:2375", "unix:///tmp/other-engine.sock"):
            result, count = check(MOCK_ENDPOINT=endpoint)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(count, 1)
        for bad in ("latest", "-v" + image, image[:-1], image + "\n", "repo@" + image):
            result, count = check(bad)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(count, 2)
        for setting, expected in [({"MOCK_CGROUP": "systemd 2"}, 2), ({"MOCK_CGROUP": ""}, 2),
                                  ({"MOCK_IMAGE_MISSING": "1"}, 3), ({"MOCK_VOLUMES": "yes"}, 3),
                                  ({"MOCK_VOLUMES": ""}, 3), ({"MOCK_PROBE": "cpu-profile-probe"}, 3),
                                  ({"MOCK_PROBE": ""}, 3)]:
            result, count = check(**setting)
            self.assertNotEqual(result.returncode, 0)
            self.assertEqual(count, expected)
        result, count = check()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, b"unix:///var/run/docker.sock")
        self.assertEqual(count, 3)

    def test_desktop_lifecycle_uses_local_project_without_opening_archive(self):
        common = dict(self.env, POOL_PEER_LAN_IP="192.168.7.8", POOL_PEER_LAN_PORT="49152",
                      COMPOSE_PROJECT_NAME="original-peer", COMPOSE_FILE="/unrelated/project.yaml",
                      COMPOSE_REMOVE_ORPHANS="1", MOCK_ENGINE_DOWN="1")
        for operation, command in (("stop", "stop client"), ("remove", "down")):
            with self.subTest(operation=operation):
                self.log.write_text("")
                result = self.launch("start.sh", arguments=(operation,), env=common)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(self.log.read_text().splitlines(), [
                    "context inspect --format {{.Endpoints.docker.Host}}",
                    "--host unix:///var/run/docker.sock compose -f compose.yaml -f compose.lan.yaml version",
                    f"--host unix:///var/run/docker.sock compose -f compose.yaml -f compose.lan.yaml {command}",
                ])
                remote = self.launch("start.sh", arguments=(operation,),
                                     env=dict(common, MOCK_ENDPOINT="ssh://example.invalid"))
                self.assertNotEqual(remote.returncode, 0)
                self.assertIn(b"local Docker context", remote.stderr)
                failed = self.launch("start.sh", arguments=(operation,), env=dict(common, MOCK_LIFECYCLE_EXIT="1"))
                self.assertNotEqual(failed.returncode, 0)
        result = self.launch("start.sh", arguments=("remove", "--volumes"), env=common)
        self.assertEqual(result.returncode, 2)

    def test_desktop_readiness_precedes_unlock_and_rejects_incompatible_image(self):
        for source in ("Dockerfile", "Cargo.toml"):
            (self.kit / source).touch()
        for code in (0, 2):
            with self.subTest(code=code):
                self.log.write_text("")
                result = self.launch("start.sh", env=dict(self.env, MOCK_HEALTH_EXIT=str(code)))
                calls = self.log.read_text()
                self.assertIn(" desktop-health", calls)
                if code == 0:
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertLess(calls.index(" desktop-health"), calls.index(" desktop-url"))
                else:
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(b"same release", result.stderr)
                    self.assertNotIn(" desktop-url", calls)

    def test_mcp_uses_only_docker_settings_and_pins_the_container_before_sending_the_token(self):
        launcher = self.kit / "desktop-mcp.py"
        shutil.copy2(ROOT / launcher.name, launcher)
        token = self.kit / "private-token"
        token.write_text("b" * 64)
        token.chmod(0o600)
        ca = self.kit / "private-ca"
        ca.write_text("fixture")
        ids = self.kit / "dist/docker/client-linux-arm64.ids"
        ids.parent.mkdir(parents=True)
        ids.write_text("sha256:" + "c" * 64)
        docker = self.kit / "docker"
        docker.write_text(f"#!{sys.executable}\n" + """
import json, os, sys
from pathlib import Path
assert not {"POOL_TOKEN_FILE", "POOL_CA", "POOL_URL", "OPENAI_API_KEY",
            "AWS_SECRET_ACCESS_KEY", "DOCKER_AUTH_CONFIG", "DATABASE_URL"} & os.environ.keys()
root = Path(__file__).parent
args = sys.argv[1:]
if args[0] == "context":
    print("unix:///tmp/fixture.sock")
    sys.exit()
assert args[:2] == ["--host", "unix:///tmp/fixture.sock"]
assert os.environ["COMPOSE_PROJECT_NAME"] == "private"
assert "DOCKER_CONTEXT" not in os.environ
if args[2] == "compose":
    assert os.environ["COMPOSE_DISABLE_ENV_FILE"] == "1" and "--env-file" not in args
    assert Path.cwd() == root.resolve()
    print("a" * 12)
elif args[2] == "inspect":
    assert "--format" in args and "--type" in args
    print((root / "identity").read_text(), "sha256:" + "c" * 64)
elif args[2] == "image":
    print("arm64")
else:
    assert args[2] == "exec" and "a" * 64 in args
    assert not any("b" * 64 in arg for arg in args)
    (root / "executed").touch()
    assert json.loads(sys.stdin.readline())["token"] == "b" * 64
    print(sys.stdin.readline().strip())
""")
        env = dict(self.env, POOL_CA=str(ca), POOL_URL="https://coordinator.invalid",
                   POOL_TOKEN_FILE=str(token), AWS_SECRET_ACCESS_KEY="sentinel", DOCKER_AUTH_CONFIG="sentinel",
                   OPENAI_API_KEY="sentinel", DATABASE_URL="sentinel", COMPOSE_PROJECT_NAME="private")

        def launch():
            result = subprocess.run([sys.executable, launcher], env=env, input=b"frame\n",
                                    capture_output=True, timeout=8)
            for value in (b"sentinel", b"b" * 64, os.fsencode(token)):
                self.assertNotIn(value, result.stdout + result.stderr)
            return result

        identity = self.kit / "identity"
        identity.write_text("d" * 64)
        self.assertIn(b"container changed", launch().stderr)
        self.assertFalse((self.kit / "executed").exists())
        identity.write_text("a" * 64)
        result = launch()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.strip(), b"frame")
        token.unlink()
        self.assertIn(b"Cannot read POOL_TOKEN_FILE", launch().stderr)

    def test_launchers_stop_before_loading_prior_environment_file(self):
        shutil.copy2(ROOT / "desktop-mcp.py", self.kit / "desktop-mcp.py")
        for kind in ("adjacent-file", "configured-file"):
            env = dict(self.env, POOL_URL="https://coordinator.invalid")
            if kind == "adjacent-file":
                (self.kit / ".env").write_text("COMPOSE_PROJECT_NAME=existing-peer\n")
            else:
                (self.kit / ".env").unlink()
                env["COMPOSE_ENV_FILES"] = "previous.env"
            for script, interpreter in (("start.sh", "sh"), ("desktop-mcp.py", sys.executable),
                                        ("start.ps1", "pwsh")):
                if interpreter == "pwsh" and not shutil.which("pwsh"):
                    continue
                with self.subTest(kind=kind, script=script):
                    self.log.write_text("")
                    if script == "desktop-mcp.py":
                        result = subprocess.run([interpreter, self.kit / script], env=env,
                                                capture_output=True, timeout=8)
                    else:
                        result = self.launch(script, interpreter, env=env)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(b"original COMPOSE_PROJECT_NAME", result.stderr)
                    self.assertNotIn(" up ", self.log.read_text())
                    self.assertNotIn("image load", self.log.read_text())

    @unittest.skipUnless(shutil.which("docker-compose"), "requires the standalone Compose CLI")
    def test_kit_and_mcp_resolve_same_existing_named_project_with_real_compose(self):
        # Only render the Compose model. The Docker shim supplies an empty ps result.
        for file in ("compose.yaml", "docker-local.sh", "desktop-mcp.py"):
            shutil.copy2(ROOT / file, self.kit / file)
        docker = self.kit / "docker"
        docker.write_text(f"""#!/bin/sh
TEST_COMPOSE={shlex.quote(shutil.which("docker-compose"))}
OBSERVED_MODEL={shlex.quote(str(self.kit / "mcp-model"))}
if [ "$1" = context ]; then echo unix:///tmp/unused.sock; exit; fi
[ "$1" = --host ] && [ "$3" = compose ] || exit 94
shift 3
case "$*" in
    *' ps '*) "$TEST_COMPOSE" "$1" "$2" config --format json > "$OBSERVED_MODEL" ;;
    *' config --format json') exec "$TEST_COMPOSE" "$@" ;;
    *) exit 95 ;;
esac
""")
        env = dict(self.env, COMPOSE_PROJECT_NAME="my-established-peer", POOL_URL="https://coordinator.invalid")
        dotenv = self.kit / ".env"
        dotenv.write_text("COMPOSE_PROJECT_NAME=my-established-peer\nUNUSED_LOCAL_SETTING=one\n")
        # Withholding the old active project must stop both paths before a fresh default volume is selected.
        missing_project = env.copy()
        del missing_project["COMPOSE_PROJECT_NAME"]
        shell_model = ["sh", "-ec", ". ./docker-local.sh; local_compose compose.yaml config --format json"]
        for command in [shell_model, [sys.executable, self.kit / "desktop-mcp.py"]]:
            refused = subprocess.run(command, cwd=self.kit, env=missing_project, capture_output=True, timeout=8)
            self.assertNotEqual(refused.returncode, 0)
            self.assertIn(b"original COMPOSE_PROJECT_NAME", refused.stderr)
        # A matching project alone cannot silently drop a previous peer network restriction.
        with dotenv.open("a") as legacy:
            legacy.write("POOL_DENIED_PEER_NETWORKS=192.168.45.0/24\n")
        for command in [shell_model, [sys.executable, self.kit / "desktop-mcp.py"]]:
            refused = subprocess.run(command, cwd=self.kit, env=env, capture_output=True, timeout=8)
            self.assertNotEqual(refused.returncode, 0)
            self.assertIn(b"network policy", refused.stderr)
        env["POOL_DENIED_PEER_NETWORKS"] = "192.168.45.0/24"
        # Explicitly selecting the same prior project preserves its volume; unrelated file settings can remain.
        result = subprocess.run(shell_model, cwd=self.kit, env=env, check=True, capture_output=True, timeout=8)
        launcher = json.loads(result.stdout)
        mcp = subprocess.run([sys.executable, self.kit / "desktop-mcp.py"], env=env, capture_output=True, timeout=8)
        self.assertIn(b"Start one desktop client", mcp.stderr)
        model = json.loads((self.kit / "mcp-model").read_bytes())
        self.assertEqual(model["name"], launcher["name"])
        self.assertEqual(model["name"], "my-established-peer")
        self.assertEqual(model["volumes"]["peer"]["name"], "my-established-peer_peer")
        self.assertEqual(model["volumes"], launcher["volumes"])

    def test_first_linux_source_build_uses_local_builder_then_exact_image(self):
        for source in ("Dockerfile", "Cargo.toml"):
            (self.kit / source).touch()
        # Simulate the Linux launcher decision when running this CLI-only test on macOS.
        uname = self.kit / "uname"
        uname.write_text("#!/bin/sh\necho Linux\n")
        uname.chmod(0o700)
        marker, selections = self.kit / "built", self.kit / "selected"
        self.env.update(MOCK_IMAGE_MISSING="1", MOCK_BUILD_MARKER=str(marker),
                        MOCK_BUILT_ID="sha256:" + "1" * 64, MOCK_IMAGE_SELECTIONS=str(selections), BUILDX_BUILDER="external-builder",
                        BUILDKIT_HOST="tcp://remote.invalid:1234", POOL_CLIENT_IMAGE="compute-pool-client:local")
        manifest, config = "sha256:" + "1" * 64, "sha256:" + "2" * 64
        self.env["MOCK_BUILT_MANIFEST"] = manifest
        for resolved, config_field in [(manifest, None), (manifest, config), (config, config)]:
            with self.subTest(resolved=resolved, config=config_field):
                if config_field is None:
                    self.env.pop("MOCK_BUILT_CONFIG", None)
                else:
                    self.env["MOCK_BUILT_CONFIG"] = config_field
                self.env["MOCK_BUILT_ID"] = resolved
                self.log.write_text("")
                self.launch("start.sh").check_returncode()
                log = self.log.read_text()
                self.assertIn("buildx build --builder default --load --target desktop", log)
                self.assertNotIn("up -d --build", log)
                self.assertEqual(log.count("image inspect --format {{.Id}} -- compute-pool-client:local"), 1)
                self.assertNotEqual(resolved, self.env["MOCK_PRELOADED_ID"])
                self.assertEqual(selections.read_text().strip(), resolved)
                marker.unlink()
                selections.unlink()
        # A competing retag can remove both candidates from the local store.
        self.env["MOCK_BUILT_ID"] = self.env["MOCK_PRELOADED_ID"]
        unavailable = self.launch("start.sh")
        self.assertNotEqual(unavailable.returncode, 0)
        self.assertIn(b"verified image ID", unavailable.stderr)
        self.assertFalse(selections.exists())
        marker.unlink()
        # A resolvable ID cannot compensate for another malformed metadata field.
        for manifest_field, config_field, resolvable in [
            (manifest, "unexpected-image", manifest),
            (manifest, "", manifest),
            ("", config, config),
        ]:
            with self.subTest(manifest=manifest_field, config=config_field):
                self.env.update(MOCK_BUILT_MANIFEST=manifest_field, MOCK_BUILT_CONFIG=config_field,
                                MOCK_BUILT_ID=resolvable)
                result = self.launch("start.sh")
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(b"invalid image ID", result.stderr)
                self.assertFalse(selections.exists())
                marker.unlink()

    def test_concurrent_offline_versions_start_their_own_images(self):
        launchers = [("start.sh", "sh")]
        if shutil.which("pwsh"):
            launchers.append(("start.ps1", "pwsh"))
        for script, interpreter in launchers:
            with self.subTest(script=script), ThreadPoolExecutor(max_workers=2) as threads:
                engine = self.kit / interpreter
                engine.mkdir()
                installs = []
                for release in ("a", "b"):
                    kit = engine / release
                    images = kit / "dist/docker"
                    images.mkdir(parents=True)
                    name = "client-linux-amd64.tar.gz"
                    data = release.encode()
                    digest = hashlib.sha256(data).hexdigest()
                    (images / name).write_bytes(data)
                    (images / "SHA256SUMS").write_text(f"{digest}  {name}\n")
                    image_id = "sha256:" + digest
                    (images / "client-linux-amd64.ids").write_text(f"sha256:{'0' * 64}\n{image_id}\n")
                    selected = kit / "selected"
                    env = dict(self.env, MOCK_TAG_DIR=str(engine), MOCK_RELEASE=release,
                               MOCK_RESOLVABLE_ID=image_id, MOCK_IMAGE_SELECTIONS=str(selected))
                    installs.append((threads.submit(self.launch, script, interpreter, kit=kit, env=env), selected, image_id))
                for result, selected, image_id in installs:
                    result.result().check_returncode()
                    self.assertEqual(selected.read_text().strip(), image_id)
                self.assertEqual((engine / "shared-tag").read_text().strip(), installs[-1][2])

    def test_reopen_verifies_archive_and_reuses_exact_installed_desktop_image(self):
        images = self.kit / "dist/docker"
        images.mkdir(parents=True)
        archive = images / "client-linux-amd64.tar.gz"
        archive.write_bytes(b"first install")
        digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        (images / "SHA256SUMS").write_text(f"{digest}  {archive.name}\n")
        image_id = "sha256:" + "b" * 64
        (images / "client-linux-amd64.ids").write_text("sha256:" + "a"*64 + "\n" + image_id + "\n")
        marker = self.kit / "loaded"
        selected = self.kit / "selected"
        self.env.update(MOCK_LOAD_MARKER=str(marker), MOCK_RESOLVABLE_ID=image_id,
                        MOCK_IMAGE_SELECTIONS=str(selected))
        launchers = [("start.sh", "sh")]
        if shutil.which("pwsh"):
            launchers.append(("start.ps1", "pwsh"))
        for script, interpreter in launchers:
            with self.subTest(script=script):
                marker.unlink(missing_ok=True)
                archive.write_bytes(b"first install")
                self.log.write_text("")
                self.launch(script, interpreter).check_returncode()
                self.assertEqual(self.log.read_text().count("image load --input"), 1)
                self.log.write_text("")
                self.launch(script, interpreter).check_returncode()
                self.assertNotIn("image load", self.log.read_text())
                self.assertEqual(selected.read_text().splitlines()[-2:], [image_id, image_id])
                self.log.write_text("")
                archive.write_bytes(b"corrupt bundle")
                rejected = self.launch(script, interpreter)
                self.assertNotEqual(rejected.returncode, 0)
                self.assertIn(b"checksum mismatch", rejected.stderr.lower())
                self.assertNotIn("image load", self.log.read_text())
                self.assertNotIn("up -d", self.log.read_text())

    def assert_incomplete(self, result):
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"Incomplete offline kit", result.stderr)
        for op in ("image load", " up ", " build ", " run ", " exec "):
            self.assertNotIn(op, self.log.read_text())

    def test_refuses_nonlocal_or_unresolved_context_before_engine_access(self):
        scripts = [("start.sh", "sh")]
        if sys.platform.startswith("linux"):
            scripts.append(("start-provider.sh", "sh"))
        if shutil.which("pwsh"):
            scripts.append(("start.ps1", "pwsh"))
        for script, interpreter in scripts:
            for endpoint in ["ssh://worker.example.invalid", "tcp://127.0.0.1:2375",
                             "npipe:////host/pipe/docker_engine", "unix:////host/share", "", None]:
                with self.subTest(script=script, endpoint=endpoint):
                    self.log.write_text("")
                    self.env.update(MOCK_ENDPOINT=endpoint or "", MOCK_CONTEXT_FAILURE=str(int(endpoint is None)))
                    result = self.launch(script, interpreter)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertIn(b"context", result.stderr.lower())
                    self.assertEqual(len(self.log.read_text().splitlines()), 1)
                    self.assertTrue(self.log.read_text().startswith("context inspect "))

    def test_pins_local_endpoint_and_compose_file_for_entire_launch(self):
        self.env.update(MOCK_ENDPOINT="unix:///tmp/local pool/docker.sock",
                        DOCKER_CONTEXT="previous-context", COMPOSE_FILE="other.yaml")
        self.env["DOCKER_HOST"] = "tcp://previous.example.invalid:2376"
        scripts = [("start.sh", "sh")]
        if shutil.which("pwsh"):
            scripts.append(("start.ps1", "pwsh"))
        # Supply the same inert offline fixture to the two desktop launchers.
        images = self.kit / "dist/docker"
        images.mkdir(parents=True)
        data = b"offline test archive"
        (images / "client-linux-amd64.tar.gz").write_bytes(data)
        (images / "SHA256SUMS").write_text(hashlib.sha256(data).hexdigest() + "  client-linux-amd64.tar.gz\n")
        config, manifest = ("sha256:" + c * 64 for c in "ab")
        (images / "client-linux-amd64.ids").write_text(f"{config}\n{manifest}\n")
        selections = self.kit / "selections"
        self.env.update(MOCK_IMAGE_SELECTIONS=str(selections), MOCK_RESOLVABLE_ID=manifest)
        for script, interpreter in scripts:
            with self.subTest(script=script):
                self.log.write_text("")
                launched = self.launch(script, interpreter)
                launched.check_returncode()
                self.assertEqual(launched.stdout.strip(), b"fixture-session")
                calls = self.log.read_text().splitlines()
                self.assertEqual(sum(line.startswith("context inspect ") for line in calls), 1)
                self.assertTrue(all(line.startswith("--host " + self.env["MOCK_ENDPOINT"] + " ") for line in calls[1:]))
                self.assertTrue(any("compose -f compose.yaml up -d --no-build --pull never" in line for line in calls))
                self.assertTrue(any("compose -f compose.yaml exec " in line for line in calls))
                self.assertEqual(selections.read_text().splitlines()[-1], manifest)
                self.assertFalse(any("image inspect --format {{.Id}} compute-pool-client:" in line for line in calls))
                self.env["MOCK_RESOLVABLE_ID"] = "sha256:" + "c" * 64
                self.log.write_text("")
                self.assertNotEqual(self.launch(script, interpreter).returncode, 0)
                self.assertNotIn("up -d", self.log.read_text())
                self.env["MOCK_RESOLVABLE_ID"] = manifest

    def test_desktop_requires_selected_image(self):
        self.assert_incomplete(self.launch("start.sh"))

    def test_explains_missing_engine_or_compose_before_loading_images(self):
        (self.kit / "Dockerfile").touch()
        for setting, message in [("MOCK_COMPOSE_MISSING", b"Compose v2 plugin"),
                                 ("MOCK_ENGINE_DOWN", b"selected local Docker engine")]:
            with self.subTest(setting=setting):
                self.env[setting] = "1"
                self.log.write_text("")
                result = self.launch("start.sh")
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(message, result.stderr)
                self.assertNotIn("image ", self.log.read_text())
                self.env.pop(setting)

    def test_missing_checksums_stop_an_offline_launch(self):
        images = self.kit / "dist/docker"
        images.mkdir(parents=True)
        (images / "client-linux-amd64.tar.gz").write_bytes(b"fixture")
        self.assert_incomplete(self.launch("start.sh"))
        if shutil.which("pwsh"):
            self.assert_incomplete(self.launch("start.ps1", "pwsh"))
        if sys.platform.startswith("linux"):
            (self.kit / "provider-image.tar.gz").write_bytes(b"fixture")
            self.assert_incomplete(self.launch("start-provider.sh"))

    @unittest.skipUnless(shutil.which("pwsh"), "requires PowerShell")
    def test_powershell_desktop_requires_selected_image(self):
        self.assert_incomplete(self.launch("start.ps1", "pwsh"))

    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux provider")
    def test_provider_requires_image_in_offline_kit(self):
        self.assert_incomplete(self.launch("start-provider.sh"))

    @unittest.skipUnless(os.name == "posix", "requires POSIX shell")
    def test_provider_rejects_an_unrelated_unix_socket_before_access(self):
        self.mock_linux_provider_host()
        self.env["MOCK_ENDPOINT"] = "unix:///run/user/999999/docker.sock"
        for script in ("start-provider.sh", "stage-provider-agent.sh"):
            with self.subTest(script=script):
                self.log.write_text("")
                result = self.launch(script)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(b"/var/run/docker.sock", result.stderr)
                self.assertEqual(len(self.log.read_text().splitlines()), 1)
                self.assertTrue(self.log.read_text().startswith("context inspect "))

    def mock_linux_provider_host(self):
        uname = self.kit / "uname"
        uname.write_text('#!/bin/sh\ncase "$1" in -s) echo Linux;; -m) echo "${MOCK_HOST_ARCH:-x86_64}";; *) exit 1;; esac\n')
        uname.chmod(0o700)

    @unittest.skipIf(os.name != "posix", "requires POSIX shell")
    def test_unreachable_helper_does_not_replace_running_poller(self):
        self.mock_linux_provider_host()
        (self.kit / "Cargo.toml").touch()
        (self.kit / "Dockerfile").touch()
        self.env.update(MOCK_RUNNING_PROVIDER="c" * 64, MOCK_HEALTH_EXIT="1")
        result = self.launch("start-provider.sh")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"PROVIDER-DOCKER.md", result.stderr)
        calls = self.log.read_text()
        self.assertIn("exec -T provider /usr/local/bin/compute-agent worker-health", calls)
        for command in ("run --pull never", "up -d", " down", " stop", " restart"):
            self.assertNotIn(command, calls)

    @unittest.skipIf(os.name != "posix" or not shutil.which("sha256sum"), "requires POSIX shell and sha256sum")
    def test_provider_kit_architecture_is_checked_before_import(self):
        self.mock_linux_provider_host()
        config_id = "sha256:" + "1" * 64
        (self.kit / "provider-image.ids").write_text(f"{config_id}\n")
        (self.kit / "provider-image.arch").write_text("arm64\n")
        image = b"test provider image"
        (self.kit / "provider-image.tar.gz").write_bytes(image)
        digest = hashlib.sha256(image).hexdigest()
        (self.kit / "provider-image.sha256").write_text(f"{digest}  provider-image.tar.gz\n")
        self.env["MOCK_RESOLVABLE_ID"] = config_id
        self.env["MOCK_LOAD_MARKER"] = str(self.kit / "loaded")
        rejected = self.launch("start-provider.sh")
        self.assertNotEqual(rejected.returncode, 0)
        self.assertIn(b"for Linux arm64", rejected.stderr)
        self.assertNotIn("image load", self.log.read_text())
        self.env["MOCK_ENGINE_PLATFORM"] = "linux/aarch64"
        # A local Docker VM can match the archive without matching the host
        # where the helper binary must execute. Reject before loading either.
        for host in ("x86_64", "riscv64"):
            with self.subTest(host=host):
                self.env["MOCK_HOST_ARCH"] = host
                rejected = self.launch("start-provider.sh")
                self.assertNotEqual(rejected.returncode, 0)
                self.assertIn(b"host", rejected.stderr)
                self.assertNotIn("image load", self.log.read_text())
                self.assertNotIn("provider worker-health", self.log.read_text())

        self.env["MOCK_HOST_ARCH"] = "aarch64"
        self.launch("start-provider.sh").check_returncode()
        self.assertIn("image load --input provider-image.tar.gz", self.log.read_text())

        self.env["MOCK_RUNNING_PROVIDER"] = "c" * 64
        self.log.write_text("")
        self.launch("start-provider.sh").check_returncode()
        self.assertIn("exec -T provider /usr/local/bin/compute-agent worker-health", self.log.read_text())
        self.assertNotIn("run --pull never", self.log.read_text())
        self.assertNotIn("image load", self.log.read_text())

        self.env["MOCK_PROVIDER_CONFIG_HASH"] = "edited"
        self.log.write_text("")
        self.launch("start-provider.sh").check_returncode()
        self.assertIn("run --pull never", self.log.read_text())
        self.assertNotIn("exec -T provider", self.log.read_text())

    @unittest.skipIf(os.name != "posix" or not shutil.which("sha256sum"), "requires POSIX shell and sha256sum")
    def test_provider_checksum_names_exact_archive(self):
        self.mock_linux_provider_host()
        config_id, manifest_id = ("sha256:" + digit * 64 for digit in "12")
        (self.kit / "provider-image.ids").write_text(f"{config_id}\n{manifest_id}\n")
        self.env["MOCK_RESOLVABLE_ID"] = manifest_id
        selected = self.kit / "selected"
        self.env["MOCK_IMAGE_SELECTIONS"] = str(selected)
        (self.kit / "provider-image.tar.gz").write_bytes(b"test image fixture")
        digest = hashlib.sha256(b"test image fixture").hexdigest()
        checksum = self.kit / "provider-image.sha256"
        checksum.write_text(f"{digest}  other-file\n")
        result = self.launch("start-provider.sh")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"checksum mismatch", result.stderr)
        self.assertNotIn("image load", self.log.read_text())
        checksum.write_text(f"{digest}  provider-image.tar.gz\n")
        loaded = self.kit / "loaded"
        self.env["MOCK_LOAD_MARKER"] = str(loaded)
        self.launch("start-provider.sh").check_returncode()
        self.assertIn("image load --input provider-image.tar.gz", self.log.read_text())
        self.assertIn(manifest_id, selected.read_text().splitlines())
        self.log.write_text("")
        self.launch("start-provider.sh").check_returncode()
        self.assertNotIn("image load", self.log.read_text())
        self.assertEqual(selected.read_text().splitlines(), [manifest_id, manifest_id])
        (self.kit / "provider-image.tar.gz").write_bytes(b"changed fixture")
        self.log.write_text("")
        rejected = self.launch("start-provider.sh")
        self.assertIn(b"checksum mismatch", rejected.stderr)
        self.assertNotIn("provider worker-health", self.log.read_text())
        self.assertNotIn("up -d", self.log.read_text())
        (self.kit / "provider-image.tar.gz").write_bytes(b"test image fixture")
        self.env["MOCK_RESOLVABLE_ID"] = "sha256:" + "3" * 64
        self.log.write_text("")
        rejected = self.launch("start-provider.sh")
        self.assertNotEqual(rejected.returncode, 0)
        self.assertNotIn("compose.provider.yaml up", self.log.read_text())
        self.assertNotIn(" build ", self.log.read_text())

    @unittest.skipIf(os.name != "posix", "requires POSIX shell")
    def test_provider_checksum_failure_rejects_even_matching_stdout(self):
        self.mock_linux_provider_host()
        (self.kit / "provider-image.ids").write_text(self.env["MOCK_PRELOADED_ID"] + "\n")
        (self.kit / "provider-image.tar.gz").write_bytes(b"fixture")
        (self.kit / "provider-image.sha256").write_text("")
        checksum = self.kit / "sha256sum"
        checksum.write_text("#!/bin/sh\nexit 1\n")
        checksum.chmod(0o700)
        result = self.launch("start-provider.sh")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"checksum", result.stderr)
        self.assertNotIn("image inspect", self.log.read_text())
        self.assertNotIn("image load", self.log.read_text())
        self.assertNotIn("provider worker-health", self.log.read_text())

    @unittest.skipIf(os.name == "nt", "POSIX Linux launcher fixture")
    def test_source_provider_probes_and_starts_the_same_immutable_image(self):
        self.mock_linux_provider_host()
        (self.kit / "provider-image.tar.gz").write_bytes(b"stale kit")
        (self.kit / "provider-image.sha256").write_text("old checksum\n")
        (self.kit / "Dockerfile").touch()
        self.assert_incomplete(self.launch("start-provider.sh"))
        (self.kit / "Cargo.toml").touch()
        probe = self.kit / "probed"
        selected = self.kit / "selected"
        built = self.kit / "built"
        self.env.update(MOCK_PROVIDER_PROBE=str(probe), MOCK_IMAGE_SELECTIONS=str(selected),
                        MOCK_BUILD_MARKER=str(built), MOCK_BUILT_ID="sha256:" + "8" * 64,
                        MOCK_BUILT_MANIFEST="sha256:" + "8" * 64, MOCK_BUILT_CONFIG="sha256:" + "9" * 64)
        for missing, tag in [(False, "local/provider:reviewed"), (True, "compute-pool-provider:local")]:
            with self.subTest(tag=tag):
                self.env.update(POOL_PROVIDER_IMAGE=tag, MOCK_IMAGE_MISSING=str(int(missing)))
                self.log.write_text("")
                self.launch("start-provider.sh").check_returncode()
                expected = self.env["MOCK_BUILT_ID" if missing else "MOCK_PRELOADED_ID"]
                self.assertEqual(probe.read_text().strip(), expected)
                self.assertNotIn("image load", self.log.read_text())
                self.assertEqual(selected.read_text().splitlines()[-1], probe.read_text().strip())
                self.assertEqual("buildx build --builder default" in self.log.read_text(), missing)
                if missing:
                    self.assertIn(f"--target provider --tag {tag}", self.log.read_text())
                self.assertEqual(self.log.read_text().count(f"image inspect --format {{{{.Id}}}} -- {tag}"), 1)
        self.env.update(MOCK_IMAGE_MISSING="0", MOCK_PRELOADED_ID="malformed")
        self.log.write_text("")
        result = self.launch("start-provider.sh")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"invalid provider image ID", result.stderr)
        self.assertNotIn("provider worker-health", self.log.read_text())
        self.assertNotIn("up -d", self.log.read_text())
        self.env.update(POOL_PROVIDER_IMAGE="local/provider:reviewed",
                        MOCK_PRELOADED_ID="sha256:" + "7" * 64, MOCK_HEALTH_EXIT="1")
        self.log.write_text("")
        result = self.launch("start-provider.sh")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"compute-pool-helper service", result.stderr)
        self.assertIn("provider worker-health", self.log.read_text())
        self.assertNotIn("up -d", self.log.read_text())

    def test_checkout_ignores_stale_offline_archives_and_uses_selected_image(self):
        images = self.kit / "dist/docker"
        images.mkdir(parents=True)
        name = "client-linux-amd64.tar.gz"
        old_archive = b"previous release"
        (images / name).write_bytes(old_archive)
        (images / "SHA256SUMS").write_text(f"{hashlib.sha256(old_archive).hexdigest()}  {name}\n")
        self.env["POOL_CLIENT_IMAGE"] = "compute-pool-client:preloaded"
        selected = self.kit / "selected"
        self.env["MOCK_IMAGE_SELECTIONS"] = str(selected)
        launchers = [("start.sh", "sh")]
        if shutil.which("pwsh"):
            launchers.append(("start.ps1", "pwsh"))
        for script, interpreter in launchers:
            with self.subTest(script=script):
                self.env["MOCK_IMAGE_MISSING"] = "0"
                self.log.write_text("")
                (self.kit / "Dockerfile").touch()
                # A damaged kit with a lone Dockerfile must still reject the missing IDs.
                self.assert_incomplete(self.launch(script, interpreter))
                (self.kit / "Cargo.toml").touch()
                self.log.write_text("")
                selected.write_text("")
                self.env["MOCK_PRELOADED_ID"] = "sha256:" + "7" * 64
                self.launch(script, interpreter).check_returncode()
                self.assertEqual(selected.read_text().strip(), self.env["MOCK_PRELOADED_ID"])
                calls = self.log.read_text()
                self.assertIn("image inspect --format {{.Id}} -- compute-pool-client:preloaded", calls)
                self.assertIn("compose -f compose.yaml up -d --no-build --pull never", calls)
                self.assertNotIn("image load", calls)

                self.env["MOCK_PRELOADED_ID"] = "sha256:short"
                self.log.write_text("")
                malformed = self.launch(script, interpreter)
                self.assertNotEqual(malformed.returncode, 0)
                self.assertIn(b"invalid client image ID", malformed.stderr)
                self.assertNotIn(" up ", self.log.read_text())

                self.env["MOCK_IMAGE_MISSING"] = "1"
                self.log.write_text("")
                result = self.launch(script, interpreter)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(b"Client image is missing", result.stderr)
                self.assertNotIn(" up ", self.log.read_text())
                self.assertNotIn("image load", self.log.read_text())
                (self.kit / "Cargo.toml").unlink()

    def test_lan_overlay_requires_a_private_address_and_valid_port(self):
        (self.kit / "Dockerfile").touch()
        (self.kit / "Cargo.toml").touch()
        self.env["POOL_CLIENT_IMAGE"] = "compute-pool-client:preloaded"
        for ip, port in [("0.0.0.0", "49152"), ("8.8.8.8", "49152"), ("192.168.1.1", "0"),
                         ("10.23.01.1", "49152"), ("172.31.0.1", "65536"), ("::ffff:10.0.0.1", "49152")]:
            with self.subTest(ip=ip, port=port):
                self.env.update(POOL_PEER_LAN_IP=ip, POOL_PEER_LAN_PORT=port)
                self.log.write_text("")
                result = self.launch("start.sh")
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(b"private IPv4", result.stderr)
                self.assertEqual(self.log.read_text(), "")

        self.env.update(POOL_PEER_LAN_IP="172.31.0.1", POOL_PEER_LAN_PORT="", MOCK_IMAGE_MISSING="0")
        self.launch("start.sh").check_returncode()
        self.assertIn("compose -f compose.yaml -f compose.lan.yaml up -d --no-build --pull never", self.log.read_text())


@unittest.skipUnless(shutil.which("docker"), "requires Docker CLI")
class NativeDockerCli(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.kit = Path(temp.name)
        config = self.kit / "docker-cli"
        config.mkdir()
        self.env = {key: value for key, value in os.environ.items()
                    if not key.startswith(("DOCKER_", "COMPOSE_", "POOL_"))}
        self.env.update(DOCKER_CONFIG=str(config), POOL_AGENT_UID="10001", POOL_AGENT_GID="10001")
        self.docker = path_executable("docker", self.env)
        # Homebrew ships compose separately. Keep the user's Docker config untouched.
        try:
            compose = path_executable("docker-compose", self.env)
        except FileNotFoundError:
            pass
        else:
            (config / "config.json").write_text(json.dumps({"cliPluginsExtraDirs": [str(Path(compose).parent)]}))

    def test_remote_engine_receives_no_connection(self):
        # Only context metadata is real. The selected remote transport points to
        # an inert loopback listener so it cannot reach another machine.
        env = self.env.copy()
        extracted = self.kit / "Compute Pool"
        extracted.mkdir()
        for name in ("desktop-mcp.py", "start.sh", "start.ps1", "docker-local.sh", "start-provider.sh",
                     "Start Compute Pool.cmd", "Start Compute Pool.command"):
            shutil.copy2(ROOT / name, extracted / name)
        if os.name == "posix":
            # ZIP readers can drop execute bits. Match the desktop installer
            # on the private fixture copy that the Mac .command invokes.
            (extracted / "start.sh").chmod(0o700)
        if os.name == "nt":
            system = Path(os.environ["SystemRoot"]) / "System32"
            scripts = [(system / "WindowsPowerShell/v1.0/powershell.exe", extracted / "start.ps1"),
                       (system / "cmd.exe", extracted / "Start Compute Pool.cmd")]
        else:
            scripts = [("sh", extracted / "start.sh")]
            if sys.platform == "darwin":
                scripts.append(("sh", extracted / "Start Compute Pool.command"))
            if shutil.which("pwsh"):
                scripts.append(("pwsh", extracted / "start.ps1"))
        if sys.platform.startswith("linux"):
            bin_dir = self.kit / "bin"
            bin_dir.mkdir()
            systemctl = bin_dir / "systemctl"
            systemctl.write_text("#!/bin/sh\nexit 3\n")
            systemctl.chmod(0o700)
            env["PATH"] = str(bin_dir) + os.pathsep + env["PATH"]
            scripts.append(("sh", extracted / "start-provider.sh"))
        scripts.append((sys.executable, extracted / "desktop-mcp.py"))
        env["POOL_URL"] = "https://127.0.0.1:9443"
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen()
            listener.setblocking(False)
            host = f"tcp://127.0.0.1:{listener.getsockname()[1]}"
            for args in (["context", "create", "fixture", "--docker", "host=" + host],
                         ["context", "use", "fixture"]):
                subprocess.run([self.docker, *args], env=env, capture_output=True, check=True, timeout=8)
            # Native Windows PowerShell and Docker can start slowly on a cold VM.
            launcher_timeout = 45 if os.name == "nt" else 15
            for settings in [{}, {"DOCKER_CONTEXT": "fixture"}, {"DOCKER_HOST": host}]:
                for interpreter, script in scripts:
                    with self.subTest(interpreter=interpreter, script=script.name, settings=settings):
                        if Path(interpreter).name == "cmd.exe":
                            argv = [interpreter, "/d", "/c", "call", str(script)]
                        elif interpreter in ("sh", sys.executable):
                            argv = [interpreter, str(script)]
                        else:
                            argv = [interpreter, "-NoProfile", "-NonInteractive", "-File", str(script)]
                        result = subprocess.run(argv, env=dict(env, **settings), input=b"\r\n",
                                                capture_output=True, timeout=launcher_timeout)
                        self.assertNotEqual(result.returncode, 0)
                        message = b"local docker desktop context" if os.name == "nt" else b"local docker context"
                        if interpreter == sys.executable:
                            message = b"local docker engine"
                        self.assertIn(message, result.stderr.lower())
                        with self.assertRaises(BlockingIOError):
                            connection, _ = listener.accept()
                            connection.close()

    def test_real_compose_renders_private_ports_with_daemon_offline(self):
        for name in ("compose.yaml", "compose.lan.yaml"):
            shutil.copy2(ROOT / name, self.kit / name)
        # Only compose config runs. Even if it tried to connect, this local engine is absent.
        if os.name == "nt":
            self.env["DOCKER_HOST"] = "npipe:////./pipe/compute-pool-absent-" + self.kit.name
        else:
            self.env["DOCKER_HOST"] = "unix://" + str(self.kit / "absent.sock")
        local = ("127.0.0.1", "8787", 8787, "tcp")
        lan = ("192.168.7.8", "49152", 49152, "udp")
        self.env.update(POOL_PEER_LAN_IP=lan[0], POOL_ALLOWED_PRIVATE_PEERS="192.168.7.8,192.168.7.9")
        for files, expected in [([], [local]), (["-f", "compose.lan.yaml"], [local, lan])]:
            with self.subTest(files=files):
                result = subprocess.run([self.docker, "compose", "-f", "compose.yaml", *files,
                                         "config", "--format", "json"], cwd=self.kit, env=self.env,
                                        capture_output=True, text=True, check=True, timeout=15)
                svc = json.loads(result.stdout)["services"]["client"]
                ports = [(p["host_ip"], p["published"], p["target"], p["protocol"]) for p in svc["ports"]]
                self.assertCountEqual(ports, expected)
                self.assertEqual(svc["environment"].get("POOL_PEER_ADVERTISE"),
                                 "192.168.7.8:49152" if files else None)


if __name__ == "__main__":
    unittest.main()
