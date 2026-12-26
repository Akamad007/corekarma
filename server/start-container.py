#!/usr/bin/env python3
"""Prepare a CoreKarma server image or start a pool with local PostgreSQL."""
import argparse
import fcntl
import hashlib
import http.client
import ipaddress
import json
import os
import re
import shlex
import socket
import ssl
import stat
import subprocess
import sys
import tempfile
from contextlib import closing, contextmanager
from pathlib import Path

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT / "scripts"))
from lan_bind import private_bind  # noqa: E402 - also works from the standalone release kit

DEFAULT_WAIT_SECONDS = 300
INSTALLATION_LABEL = "org.compute-pool.installation"
STARTUP_ENTRYPOINTS = {"db": "/usr/local/bin/docker-entrypoint.sh", "server": "/sbin/docker-init"}
PROBE_TIMEOUT_SECONDS = 30
IMAGE_ACCESS_HINT = (
    "For the containerd image store, check the Docker and containerd service umasks. "
    "Fresh installs on that image store were verified with umask 0022. "
    "Keep the database, credentials, and CA backups together before changing the engine."
)


# Only share CLI paths and explicit Compose settings with subprocesses.
CLI_ENV = frozenset({
    "PATH", "HOME", "LANG", "LC_ALL", "TMPDIR", "XDG_CONFIG_HOME", "XDG_RUNTIME_DIR",
    "DOCKER_CONFIG", "SSL_CERT_FILE", "SSL_CERT_DIR",
})
COMPOSE_ENV = CLI_ENV | {
    "COMPOSE_PROJECT_NAME", "POOL_TLS_HOST", "POOL_ALLOW_SIGNUP", "POOL_RECOVERY_SECONDS",
    "POOL_ENABLE_CONTRIBUTION_CREDITS", "POOL_ENABLE_GPU_RESULTS", "POOL_OWNER_GPUS",
    "POOL_SERVER_IMAGE", "RUST_LOG",
}


def child_env(env, allowed):
    return {key: env[key] for key in allowed if key in env}


def check_tls_host(host):
    try:
        address = ipaddress.ip_address(host)
    except ValueError:
        name = host.removesuffix(".")
        labels = name.split(".")
        label_pattern = r"[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?"
        if len(name) <= 253 and not labels[-1].isdigit() and all(re.fullmatch(label_pattern, label) for label in labels):
            return
    else:
        if not address.is_unspecified and not getattr(address, "scope_id", None):
            return
    raise ValueError("Set POOL_TLS_HOST to one DNS hostname or an unbracketed IP address, "
                     "such as pool.lan or 192.168.1.20. Set the port separately with POOL_PORT.")


def local_endpoint(env):
    context = env.get("DOCKER_CONTEXT")
    if not context and env.get("DOCKER_HOST"):
        endpoint = env["DOCKER_HOST"]
    else:
        command = ["docker", "context", "inspect", "--format", "{{.Endpoints.docker.Host}}"]
        if context:
            command.extend(["--", context])
        try:
            endpoint = subprocess.check_output(command, text=True, env=child_env(env, CLI_ENV),
                                               stderr=subprocess.DEVNULL,
                                               timeout=10).rstrip("\n")
        except (subprocess.SubprocessError, UnicodeError) as error:
            raise ValueError("Cannot inspect the selected local Docker context. Check docker context ls.") from error
    if not re.fullmatch(r"unix:///(?!/)[^\x00-\x20?#]+", endpoint):
        raise ValueError("Select a local Docker context with a Unix socket before starting the server.")
    return endpoint


@contextmanager
def installation_lock(endpoint, project):
    directory = Path("/tmp") / f"compute-pool-start-{os.geteuid()}"
    directory.mkdir(mode=0o700, exist_ok=True)
    parent = os.open(directory, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        info = os.fstat(parent)
        if info.st_uid != os.geteuid() or stat.S_IMODE(info.st_mode) != 0o700:
            raise ValueError(f"Expected an operator-owned launcher lock directory: {directory}")
        socket = os.path.realpath(endpoint.removeprefix("unix://"))
        name = hashlib.sha256(os.fsencode(socket) + b"\0" + project.encode()).hexdigest()
        fd = os.open(name, os.O_CREAT | os.O_RDONLY | os.O_NOFOLLOW, 0o600, dir_fd=parent)
        try:
            fcntl.flock(fd, fcntl.LOCK_EX)
            yield
        finally:
            os.close(fd)
    finally:
        os.close(parent)


def load_bundle(docker, env):
    release = json.loads((ROOT / "release.json").read_bytes())
    bundle_format = release.get("format")
    if type(bundle_format) is not int or bundle_format not in (1, 2) or set(release["images"]) != {"server", "postgres"}:
        raise ValueError("Unsupported Docker release bundle.")
    target = subprocess.check_output([*docker, "version", "--format", "{{.Server.Os}}/{{.Server.Arch}}"],
                                     text=True, env=env).strip()
    if target not in ("linux/arm64", "linux/amd64") or target != release["platform"]:
        raise ValueError(f"Install a release for the Docker engine platform {target}.")
    tags = {}
    for service, identity in release["images"].items():
        digests = [identity["config"], identity["manifest"], *identity["layers"]]
        if not identity["layers"] or not all(re.fullmatch(r"sha256:[0-9a-f]{64}", digest) for digest in digests):
            raise ValueError("Invalid image identity in release.json.")
        # New tags include the portable manifest, allowing a kit with the
        # same config and rootfs but different blob compression to coexist.
        tag_digest = identity["manifest"] if bundle_format == 2 else identity["config"]
        tags[service] = f"localhost/compute-pool-release/{service}:{tag_digest[7:]}"

    def installed_id(service):
        check = subprocess.run([*docker, "image", "inspect", "--", tags[service]],
                               capture_output=True, text=True, cwd=ROOT, env=env)
        if check.returncode:
            return None
        image, = json.loads(check.stdout)
        identity = release["images"][service]
        if (image["Id"] not in (identity["config"], identity["manifest"])
                or image["Os"] + "/" + image["Architecture"] != target
                or image["RootFS"]["Layers"] != identity["layers"]):
            raise ValueError(f"Local {service} image tag conflicts with the release.")
        return image["Id"]

    images = {service: installed_id(service) for service in tags}
    if not all(images.values()):
        # Keep stdout machine-readable for --external-image-id, including cold installs.
        subprocess.run([*docker, "image", "load", "--input", str(ROOT / "images.tar")],
                       cwd=ROOT, env=env, check=True, stdout=subprocess.DEVNULL)
        images = {service: installed_id(service) for service in tags}
        if not all(images.values()):
            raise ValueError("Docker did not load the expected release images.")
    return images


def probe_bundle(docker, env, images, *, external=False):
    """Exercise non-root entrypoints without giving them credentials or pool storage."""
    command = [*docker, "run", "--rm", "--pull", "never", "--network", "none", "--read-only",
               "--cap-drop", "ALL", "--security-opt", "no-new-privileges", "--pids-limit", "32",
               "--memory", "128m", "--log-driver", "none"]
    # Cover the PostgreSQL image's declared VOLUME so Docker won't allocate a data volume.
    checks = {}
    if not external:
        checks["PostgreSQL"] = [
            "--user", "postgres", "--entrypoint", STARTUP_ENTRYPOINTS["db"],
            "--tmpfs", "/var/lib/postgresql/data:rw,noexec,nosuid,nodev,size=1m",
            images["postgres"], "postgres", "--version",
        ]
    checks["coordinator"] = ["--user", "10001:10001", "--init", images["server"], "--help"]
    for name, arguments in checks.items():
        try:
            # Docker can inject proxy credentials from the operator's CLI config.
            # The socket is explicit and neither probe pulls an image.
            with tempfile.TemporaryDirectory(prefix="pool-probe-") as config:
                result = subprocess.run([*command, *arguments], cwd=ROOT, env={**env, "DOCKER_CONFIG": config},
                                        stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                        stderr=subprocess.PIPE, timeout=PROBE_TIMEOUT_SECONDS)
        except subprocess.TimeoutExpired as error:
            raise ValueError(f"{name} image check timed out. Check the local Docker engine. "
                             "Compose startup was not attempted.") from error
        if result.returncode:
            hint = (IMAGE_ACCESS_HINT if b"permission denied" in result.stderr.lower() else
                    "Check the local Docker engine logs and image store before retrying.")
            raise ValueError(f"{name} image check failed as a non-root user (exit {result.returncode}). "
                             f"Compose startup was not attempted. {hint}")


def external_image_id(env):
    """Import a verified kit without consulting Compose, credentials or pool state."""
    if not all((ROOT / name).is_file() for name in ("release.json", "compose.external.yaml", "images.tar")):
        raise ValueError("Run --external-image-id in a verified release kit with compose.external.yaml.")
    endpoint = local_endpoint(env)
    docker = ["docker", "--host", endpoint]
    clean = child_env(env, CLI_ENV)
    with installation_lock(endpoint, "compute-pool-external"):
        images = load_bundle(docker, clean)
        probe_bundle(docker, clean, images, external=True)
        return images["server"]


def build_server_image(docker, env, tag):
    """Resolve the image emitted by this build on either Docker image store."""
    with tempfile.TemporaryDirectory(prefix="compute-pool-build-") as work:
        metadata = Path(work) / "build.json"
        subprocess.run([*docker, "buildx", "build", "--builder", "default", "--load",
                        "--metadata-file", str(metadata),
                        "--tag", tag, "."], cwd=ROOT, env=env, check=True)
        result = json.loads(metadata.read_bytes())
    if not isinstance(result, dict):
        raise ValueError("Buildx did not return image metadata.")
    # An OCI index with provenance can omit the single-platform config digest.
    identities = [result.get("containerimage.digest")]
    if "containerimage.config.digest" in result:
        identities.append(result["containerimage.config.digest"])
    if not all(isinstance(value, str) and re.fullmatch(r"sha256:[0-9a-f]{64}", value) for value in identities):
        raise ValueError("Buildx returned a missing or invalid image digest.")
    for identity in identities:
        image = subprocess.run([*docker, "image", "inspect", "--format", "{{.Id}}", "--", identity],
                               capture_output=True, text=True, cwd=ROOT, env=env)
        if image.returncode == 0 and image.stdout.strip() == identity:
            return identity
    raise ValueError("The local Docker engine cannot find the coordinator image it just built. Retry startup.")


def verify_dashboard(bind, port, tls_host, ca, expected_ca=None):
    """Probe the published socket directly and verify the name clients will use."""
    if ca.count("-----BEGIN CERTIFICATE-----") != 1:
        raise ValueError("Expected one coordinator CA certificate.")
    der = ssl.PEM_cert_to_DER_cert(ca.strip())
    fingerprint = hashlib.sha256(der).hexdigest()
    if expected_ca is not None and fingerprint != expected_ca:
        raise ValueError("The published coordinator CA differs from this installation's saved CA.")
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.load_verify_locations(cadata=der)
    with closing(http.client.HTTPSConnection(tls_host, int(port), context=context, timeout=5)) as connection:
        with socket.create_connection((str(bind), int(port)), timeout=5) as tcp:
            with context.wrap_socket(tcp, server_hostname=tls_host) as tls:
                connection.sock = tls
                connection.request("GET", "/ready")
                with connection.getresponse() as response:
                    if response.status != 200 or response.read(6) != b"ready":
                        raise ValueError(f"The published HTTPS readiness check returned an unexpected response (HTTP {response.status}).")
    host = f"[{tls_host}]" if ":" in tls_host else tls_host
    return f"https://{host}:{port}", fingerprint, der


def export_verified_ca(destination, der):
    """Publish just the certificate used for TLS, never replace an existing trust root."""
    pem = ssl.DER_cert_to_PEM_cert(der).encode("ascii")
    # Stage alongside the destination so the hard link is atomic on a single filesystem.
    with tempfile.NamedTemporaryFile(dir=destination.parent) as staged:
        staged.write(pem)
        staged.flush()
        os.fsync(staged.fileno())
        try:
            os.link(staged.name, destination)
        except FileExistsError:
            if stat.S_ISREG(destination.lstat().st_mode):
                fd = os.open(destination, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
                with os.fdopen(fd, "rb") as existing:
                    if (stat.S_ISREG(os.fstat(fd).st_mode)
                            and existing.read(65537).replace(b"\r\n", b"\n") == pem):
                        return
            raise ValueError("CA export destination already exists and is not the verified certificate. "
                             "Check the pool identity and choose a new --export-ca path.") from None


def startup_permission_hint(compose, docker, env, services):
    """Read startup errors for this project without printing raw Docker state."""
    def query(*command, merge_stderr=False):
        try:
            return subprocess.run(command, cwd=ROOT, env=env, stdout=subprocess.PIPE,
                                  stderr=subprocess.STDOUT if merge_stderr else subprocess.DEVNULL,
                                  text=True, check=True, timeout=3).stdout
        except (OSError, ValueError, subprocess.SubprocessError):
            return ""

    ids = query(*compose, "ps", "--all", "--quiet", *services).split()
    if not ids or any(not re.fullmatch(r"[a-f0-9]{12,64}", cid) for cid in ids):
        return ""
    lines = query(*docker, "container", "inspect", "--format", "{{json .State.Error}}",
                  "--", *ids).splitlines()
    try:
        errors = [json.loads(line) for line in lines]
    except ValueError:
        errors = []
    # PostgreSQL's entrypoint drops privileges via gosu. Its exec failure is a
    # process log, while Docker's own launch failures appear in State.Error.
    if "db" in services:
        postgres = query(*compose, "logs", "--no-color", "--no-log-prefix", "--tail", "12", "db",
                         merge_stderr=True)
        errors.extend(line for line in postgres.splitlines() if line.startswith("error: exec: "))
    for service, path in STARTUP_ENTRYPOINTS.items():
        if service not in services:
            continue
        marker = f'exec: "{path}":'
        if any(isinstance(error, str) and marker in error and "permission denied" in error.lower()
               for error in errors):
            return (f"Docker could not execute {path} because access was denied. "
                    f"{IMAGE_ACCESS_HINT}")
    return ""


def start(publisher, image, env, bundle=False, wait_seconds=DEFAULT_WAIT_SECONDS, export_ca=None,
          check_images=False):
    if any(env.get(key) for key in ("DATABASE_URL", "POOL_EXTERNAL_POSTGRES", "POOL_DATABASE_USER", "POOL_DATABASE_CA_FILE",
                                   "POOL_DATABASE_PASSWORD_FILE", "POOL_DATABASE_PASSWORD")):
        raise ValueError("This launcher provisions local PostgreSQL. Use compose.external.yaml or the native server for external PostgreSQL.")
    if wait_seconds < 1:
        raise ValueError("--wait-timeout must be a positive number of seconds.")
    port = env.get("POOL_PORT") or "9443"
    try:
        bind = private_bind(env.get("POOL_BIND_ADDRESS") or "127.0.0.1", port)
    except ValueError as error:
        raise ValueError(f"Check POOL_BIND_ADDRESS and POOL_PORT. {error}") from error
    tls_host = env.get("POOL_TLS_HOST") or "localhost"
    check_tls_host(tls_host)
    endpoint = local_endpoint(env)
    env = child_env(env, COMPOSE_ENV)
    # Keep services managed by other Compose files in this project.
    env.update(DOCKER_HOST=endpoint, BUILDX_BUILDER="default", COMPOSE_REMOVE_ORPHANS="0",
               POOL_BIND_ADDRESS=str(bind), POOL_PORT=port,
               POOL_CONTAINER_SECRETS_DIR=str(ROOT / ".local/container"))
    if image:
        env["POOL_SERVER_IMAGE"] = image
    docker = ["docker", "--host", endpoint]
    compose = [*docker, "compose", "--env-file", os.devnull, "-f", str(ROOT / "compose.container.yaml")]

    def run(command, **kwargs):
        subprocess.run(command, check=True, cwd=ROOT, env=env, **kwargs)

    run([*compose, "version"])
    has_release = (ROOT / "release.json").is_file()
    if (bundle or check_images) and not has_release:
        raise ValueError("Run this command in an extracted, verified Docker release kit.")
    bundle = has_release
    if bundle and image:
        raise ValueError("A release bundle already selects the coordinator and PostgreSQL images.")

    def output(command):
        return subprocess.check_output(command, text=True, cwd=ROOT, env=env)

    model = json.loads(output([*compose, "config", "--format", "json"]))
    volumes = {model["volumes"][key]["name"] for key in ("database", "coordinator")}
    with installation_lock(endpoint, model["name"]):
        existing = volumes.intersection(output([*docker, "volume", "ls", "--format", "{{.Name}}"]).splitlines())
        if existing and existing != volumes:
            missing = ", ".join(sorted(volumes - existing))
            raise ValueError(f"Restore the missing project volume before startup: {missing}")
        if bundle:
            images = load_bundle(docker, env)
            image = images["server"]
            env.update(POOL_RELEASE_SERVER_ID=image, POOL_RELEASE_POSTGRES_ID=images["postgres"])
            services = json.loads(output([*compose, "config", "--format", "json"]))["services"]
            if (any(services[name]["image"] != image for name in ("server", "migrate"))
                    or services["db"]["image"] != images["postgres"]):
                raise ValueError("The bundled Compose file does not select the verified release images.")
            probe_bundle(docker, env, images)
            if check_images:
                print("PostgreSQL and coordinator image checks passed. No pool services started.")
                return
        elif image:
            image_id = output([*docker, "image", "inspect", "--format", "{{.Id}}", "--", image]).strip()
            if not re.fullmatch(r"sha256:[0-9a-f]{64}", image_id):
                raise ValueError("Docker returned an invalid ID for the preloaded coordinator image.")
            env["POOL_SERVER_IMAGE"] = image_id
        initialize = [
            sys.executable,
            str(ROOT / "scripts/init-local.py"),
            "--container-publisher",
            str(publisher.resolve()),
        ]
        volume_state = "existing" if existing else "absent"
        stored = json.loads(output([*initialize, "--volumes", volume_state, "--print-installation"]))
        installation = stored["id"]
        if not re.fullmatch(r"[a-f0-9]{64}", installation):
            raise ValueError("Could not validate the Docker volume identity.")
        pinned_ca = stored["ca"]
        if pinned_ca is not None:
            if not re.fullmatch(r"[a-f0-9]{64}", pinned_ca):
                raise ValueError("Could not validate the saved coordinator CA fingerprint.")
            env["POOL_EXPECTED_CA_SHA256"] = pinned_ca
        if existing:
            labels = output([*docker, "volume", "inspect", "--format", "{{json .Labels}}", "--", *sorted(existing)])
            volume_labels = [(json.loads(line) or {}).get(INSTALLATION_LABEL) for line in labels.splitlines()]
            # Compose can store an empty value for a deployment originally started by hand.
            volume_labels = [None if value == "" else value for value in volume_labels]
            identities = set(volume_labels)
            # Earlier installations have no label. Their operator must restore the matching backup.
            if len(volume_labels) != len(existing) or identities not in ({None}, {installation}):
                raise ValueError("This credential backup belongs to a different Docker installation.")
        env["POOL_INSTALLATION_ID"] = installation
        if not image:
            env["POOL_SERVER_IMAGE"] = build_server_image(docker, env, model["services"]["server"]["image"])
            run([*compose, "pull", "--policy", "missing", "db"])
        def start_services(expected_ca, *services):
            compose_up = compose
            override = None
            if expected_ca is not None:
                # Older binaries fail argument parsing instead of ignoring an
                # environment setting and starting against an established DB.
                command = [*model["services"]["server"]["command"], "--expected-ca-sha256", expected_ca]
                override = json.dumps({"services": {
                    "server": {"command": command},
                    "migrate": {"command": [*model["services"]["migrate"]["command"],
                                             "--expected-ca-sha256", expected_ca]},
                }})
                compose_up = [*compose, "-f", "-"]
            try:
                run([*compose_up, "up", "-d", "--no-build", "--pull", "never",
                     "--wait", "--wait-timeout", str(wait_seconds), *services], input=override, text=True)
            except subprocess.CalledProcessError as error:
                project_compose = [*compose, "--project-name", model["name"]]
                logs = shlex.join([*project_compose, "logs", "--tail", "50", "db", "server", "migrate"])
                hint = startup_permission_hint(project_compose, docker, env, services or ("db", "server"))
                raise ValueError(f"Compose exited with status {error.returncode} before confirming readiness. "
                                 f"Inspect the service logs and retry startup:\n{logs}"
                                 + (f"\n{hint}" if hint else "")) from error

        start_services(pinned_ca)
        run([*initialize, "--volumes", "established"])
        with tempfile.TemporaryDirectory(prefix="compute-pool-ca-") as directory:
            ca_path = Path(directory) / "ca.pem"
            run([*compose, "cp", "server:/state/pki/ca.pem", str(ca_path)])
            if not stat.S_ISREG(ca_path.lstat().st_mode):
                raise ValueError("Expected the dashboard CA to be a regular file.")
            with ca_path.open("rb") as ca_file:
                ca_bytes = ca_file.read(65537)
            if len(ca_bytes) > 65536:
                raise ValueError("Dashboard CA exceeds 64 KiB.")
            ca = ca_bytes.decode("ascii")
        try:
            url, fingerprint, der = verify_dashboard(bind, port, tls_host, ca, pinned_ca)
        except ssl.SSLCertVerificationError as error:
            raise ValueError("Dashboard TLS verification failed. Check POOL_TLS_HOST, the server certificate "
                             f"and its expiry. TLS reported: {error.verify_message}") from error
        except (OSError, http.client.HTTPException, ValueError) as error:
            raise ValueError(f"Dashboard readiness failed on the published address {bind} port {port}: {error}") from error
        run([*initialize, "--volumes", "established", "--verified-ca-sha256", fingerprint])
        if pinned_ca is None:
            # Persist the verified pin in Docker's restart configuration before returning.
            env["POOL_EXPECTED_CA_SHA256"] = fingerprint
            start_services(fingerprint, "--no-deps", "server")
            verify_dashboard(bind, port, tls_host, ca, fingerprint)
        if export_ca is not None:
            try:
                export_verified_ca(export_ca, der)
            except (ValueError, OSError) as error:
                raise ValueError(f"The coordinator is running, but its CA export failed: {error}") from error
            print(f"Public pool CA: {export_ca} (SHA-256: {fingerprint})")
        print(f"Dashboard ready at {url}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("publisher", type=Path, nargs="?", help="trusted workload publisher public key for startup")
    parser.add_argument("--export-ca", type=Path, metavar="FILE",
                        help="save the verified public pool CA after startup without replacing a different file")
    parser.add_argument("--wait-timeout", type=int, metavar="SECONDS",
                        help=f"Compose readiness wait in seconds (default: {DEFAULT_WAIT_SECONDS})")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--image", help="use a preloaded coordinator image; requires PostgreSQL image preloaded as well")
    mode.add_argument("--bundle", action="store_true", help="load both images from a verified offline release")
    mode.add_argument("--check-images", action="store_true",
                      help="load both release images and test their entrypoints without starting the pool")
    mode.add_argument("--local-endpoint", action="store_true",
                      help="print the selected local Docker socket and exit without opening the engine")
    mode.add_argument("--external-image-id", action="store_true",
                      help="load a verified kit and print the tested coordinator ID for external PostgreSQL")
    args = parser.parse_args()
    try:
        if args.external_image_id:
            if args.publisher or args.export_ca or args.wait_timeout is not None:
                parser.error("--external-image-id must be used alone")
            print(external_image_id(os.environ))
        elif args.local_endpoint:
            if args.publisher or args.export_ca or args.wait_timeout is not None:
                parser.error("--local-endpoint must be used alone")
            print(local_endpoint(os.environ))
        elif args.check_images:
            if args.publisher or args.export_ca or args.wait_timeout is not None:
                parser.error("--check-images must be used alone")
            start(None, None, os.environ, check_images=True)
        else:
            if not args.publisher:
                parser.error("supply the trusted publisher public key path for startup")
            wait_seconds = DEFAULT_WAIT_SECONDS if args.wait_timeout is None else args.wait_timeout
            start(args.publisher, args.image, os.environ, args.bundle, wait_seconds, args.export_ca)
    except (OSError, KeyError, TypeError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
