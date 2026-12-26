#!/usr/bin/env python3
"""Check desktop prerequisites or test a packaged launcher on a disposable Docker engine."""
import argparse
import hashlib
import http.client
import json
import os
import platform
from pathlib import Path
import re
import secrets
import shutil
import socket
import subprocess
import sys
import tarfile
import tempfile
import time
import zipfile

from desktop_kit import ARCHITECTURES, IMAGES, native_architecture
from offline_image import check_runtime, inspect_image
from release_manifest import authenticated_entries, extract_verified_desktop, parse_manifest, path_executable

HOST = "127.0.0.1"
PORT = 8787
ORIGIN = f"http://{HOST}:{PORT}"


def require(value, message):
    if not value:
        raise ValueError(message)


def extract_kit(source, directory, expected, *, arch, legacy=False):
    return extract_verified_desktop(source, expected, directory / "Compute Pool", arch=arch, legacy=legacy)


def signed_digest(source, key, pin=None):
    try:
        [(digest, _)] = authenticated_entries(key, source.parent, [source.name])
    except subprocess.CalledProcessError:
        raise ValueError("Release signature check failed. Check the trusted public key and release files.") from None
    require(pin is None or pin == digest, "Release signature is valid but the ZIP differs from the requested SHA-256.")
    return digest


def match_installer_files(root):
    checkout = Path(__file__).resolve().parents[1]
    require((checkout / ".dockerignore").is_file() and (checkout / "scripts/kit_guides.py").is_file(),
            "--match-checkout needs a full trusted client checkout. Use the checker from that revision.")
    from kit_guides import match_installer_files as compare

    compare(root, provider=False)


def verify_native_image(root, native, *, match_checkout=False):
    """Check the desktop payload without running any kit code or consulting Docker."""
    if match_checkout:
        match_installer_files(root)
    images = root / IMAGES
    archive = images / f"client-linux-{native}.tar.gz"
    sums = parse_manifest((images / "SHA256SUMS").read_bytes())
    allowed = {f"client-linux-{arch}.tar.gz" for arch in ARCHITECTURES}
    require(all(name in allowed for _, name in sums), "Unexpected desktop image checksum entry.")
    with archive.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    require((digest, archive.name) in sums, "Desktop image checksum mismatch.")
    try:
        release = ("consumer", native) if match_checkout else None
        details = inspect_image(archive, f"compute-pool-client:offline-{native}", release=release)
        if not match_checkout:
            check_runtime(details.config, "consumer", native)
    except (AttributeError, EOFError, KeyError, IndexError, TypeError, tarfile.TarError) as error:
        raise ValueError("Malformed desktop image. Obtain a new verified kit.") from error
    require(tuple(packaged_ids(root, native, False)) == details.ids,
            "Packaged image IDs differ from the Docker config or OCI manifest.")
    return {"image_sha256": digest, "config_id": details.ids[0], "manifest_id": details.ids[1],
            "checkout_match": "native image and installer files" if match_checkout else "not checked"}


def run(command, env, cwd, label, timeout=120):
    # Launcher output may contain both an unlock code and local engine details.
    try:
        result = subprocess.run(command, cwd=cwd, env=env, capture_output=True, text=True,
                                input="\n", timeout=timeout, errors="replace")
    except subprocess.TimeoutExpired:
        raise ValueError(f"{label} timed out. Check the local service and retry.") from None
    if result.returncode and "PSSecurityException" in result.stderr:
        raise ValueError("Windows execution policy blocked the packaged launcher. Have the verified kit approved on this runner.")
    require(result.returncode == 0, f"{label} exited with status {result.returncode}.")
    return result.stdout.strip()


def local_engine(env):
    docker = path_executable("docker", env)
    endpoint = run([docker, "context", "inspect", "--format", "{{.Endpoints.docker.Host}}"],
                   env, None, "Reading the selected Docker context")
    pattern = r"npipe:////\./pipe/[A-Za-z0-9_-][A-Za-z0-9_.-]*" if os.name == "nt" else r"unix:///(?!/).+"
    require(re.fullmatch(pattern, endpoint), "Select a local Docker engine for this check.")
    env.pop("DOCKER_CONTEXT", None)
    env["DOCKER_HOST"] = endpoint
    return [docker, "--host", endpoint]


def legacy_unlock_code(output):
    match = re.fullmatch(re.escape(ORIGIN) + r"/#([0-9a-f]{64})", output)
    return match[1] if match else None


def unlock_code(output):
    codes = re.findall(r"^Client unlock code: ([0-9a-f]{64})$", output, flags=re.MULTILINE)
    require(f"Client dashboard: {ORIGIN}/" in output.splitlines() and len(codes) == 1,
            "Launcher did not report its loopback address and exactly one unlock code.")
    return codes[0]


def request(path, expected, *, port=PORT, code=None, cookie=None):
    headers = {"Host": f"{HOST}:{PORT}", "Sec-Fetch-Site": "same-origin", "X-Pool-Session": "1"}
    body = None
    if cookie:
        headers["Cookie"] = cookie
    if code is not None:
        headers.update({"Origin": ORIGIN, "Content-Type": "application/json"})
        body = json.dumps({"code": code})
    deadline = time.monotonic() + 10
    while True:
        connection = http.client.HTTPConnection(HOST, port, timeout=3)
        try:
            connection.request("GET" if body is None else "POST", path, body, headers)
            response = connection.getresponse()
            require(response.status == expected, f"{path} returned {response.status}, expected {expected}.")
            return response.getheader("Set-Cookie"), response.read(65536)
        except (ConnectionError, TimeoutError):
            if time.monotonic() >= deadline:
                raise
            time.sleep(0.2)
        finally:
            connection.close()


def check_session(code, port=PORT):
    header, _ = request("/unlock-client", 204, code=code, port=port)
    require(header and {"HttpOnly", "SameSite=Strict", "Path=/"} <= set(header.split("; ")),
            "Unlock did not issue a restricted local session cookie.")
    cookie = header.split(";", 1)[0]
    _, body = request("/session-ready", 200, cookie=cookie, port=port)
    require(json.loads(body).get("phase") == "details", "Expected a fresh client awaiting pool details.")
    return cookie


def peer_volume(docker, env, root, container, project):
    mounts = json.loads(run(docker + ["inspect", "-f", "{{json .Mounts}}", container], env, root,
                            "Reading desktop mounts"))
    state = [mount for mount in mounts if mount.get("Destination") == "/state"]
    require(len(state) == 1 and state[0].get("Type") == "volume" and state[0].get("RW"),
            "The desktop must mount one writable named volume at /state.")
    name = state[0]["Name"]
    require(re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9_.-]*", name), "Invalid peer volume name.")
    labels = json.loads(run(docker + ["volume", "inspect", "-f", "{{json .Labels}}", name],
                            env, root, "Checking peer volume ownership"))
    require(labels and labels.get("com.docker.compose.project") == project
            and labels.get("com.docker.compose.volume") == "peer",
            "The peer volume must belong to the disposable test project.")
    return name


def peer_fingerprints(compose, env, kit):
    """Read only the two public identity files from the active Compose service."""
    fingerprints = {}
    with tempfile.TemporaryDirectory() as directory:
        for name, pattern in (("peer.pub", rb"[0-9a-f]{64}"),
                              ("recipient.pub", rb"age1[023456789acdefghjklmnpqrstuvwxyz]{58}")):
            public = Path(directory) / name
            run(compose + ["cp", f"client:/state/peer/{name}", str(public)],
                env, kit, f"Reading public {name}")
            require(not public.is_symlink() and public.is_file() and public.stat().st_size <= 128,
                    f"Expected a bounded regular {name} file.")
            value = public.read_bytes().rstrip(b"\r\n")
            require(re.fullmatch(pattern, value), f"Invalid public identity file {name}.")
            fingerprints[name] = hashlib.sha256(value).digest()
    return fingerprints


def packaged_ids(root, native, previous):
    images = root / "dist/docker"
    ids = images / f"client-linux-{native}.ids"
    if ids.is_file() or not previous:
        identities = ids.read_text("ascii").splitlines()
        require(identities and all(re.fullmatch(r"sha256:[0-9a-f]{64}", value) for value in identities),
                "Invalid image IDs in the verified kit.")
        return identities
    # Older kits predate .ids files. Both ZIPs have already been hash-verified.
    archive = images / f"client-linux-{native}.tar.gz"
    return inspect_image(archive, f"compute-pool-client:offline-{native}").ids


def require_cold_image(docker, env, root, identities):
    for identity in identities:
        probe = subprocess.run(docker + ["image", "inspect", "-f", "{{.Id}}", identity],
                               env=env, cwd=root, capture_output=True, text=True, timeout=15)
        require(probe.returncode != 0,
                "The current kit image is already cached. Select a fresh disposable Docker engine.")
        if (probe.returncode != 1 or probe.stdout.strip()
                or probe.stderr.strip() != f"Error response from daemon: No such image: {identity}"):
            raise ValueError("Docker could not confirm the absence of the kit image. Check the local engine.")


def require_native_engine(env, root, native):
    docker = local_engine(env)
    actual = run(docker + ["version", "--format", "{{.Server.Os}}/{{.Server.Arch}}"],
                 env, root, "Reading the local Docker engine platform")
    require(actual == f"linux/{native}",
            f"Select native Linux containers. Expected linux/{native}.")
    return docker


def require_free_port():
    with socket.socket() as probe:
        try:
            probe.bind((HOST, PORT))
        except OSError as error:
            raise ValueError(f"Cannot bind {HOST}:{PORT}. Check for an existing desktop or a local port restriction.") from error


def preflight(env, native):
    """No archive access, container operations or connection to a coordinator."""
    try:
        docker = require_native_engine(env, None, native)
    except FileNotFoundError:
        raise ValueError("Install the Docker CLI and start a local Linux container engine.") from None
    print(f"Local Docker engine matches the host CPU (linux/{native}).")
    compose = run(docker + ["compose", "version", "--short"], env, None, "Checking Docker Compose")
    version = re.fullmatch(r"v?(\d+)\.(\d+)\.(\d+)(?:[-+][a-zA-Z0-9._+-]+)?", compose)
    require(version and int(version[1]) >= 2, "Install the Docker Compose plugin, version 2 or later.")
    print(f"Compose plugin {version[1]}.{version[2]}.{version[3]} available.")
    try:
        openssl = run([path_executable("openssl", env), "version"], env, None, "Checking OpenSSL")
    except FileNotFoundError:
        openssl = ""
    require(re.match(r"OpenSSL 3\.", openssl), "Install OpenSSL 3 for signed kit verification.")
    print("OpenSSL 3 available for release verification.")
    require_free_port()
    print(f"{HOST}:{PORT} available. Next, verify the signed desktop ZIP. No services started.")


def launcher_commands(env, powershell):
    if powershell:
        require(os.name != "nt", "On Windows omit --powershell to check the native .cmd launcher.")
        shell = shutil.which("pwsh", path=env.get("PATH"))
        require(shell and os.path.isabs(shell), "Install PowerShell 7 and put its absolute directory on PATH.")
        launch = [shell, "-NoLogo", "-NoProfile", "-NonInteractive", "-File", "./start.ps1"]
        return launch, launch + ["-Action"]
    if os.name == "nt":
        system = Path(env["SYSTEMROOT"]) / "System32"
        return ([system / "cmd.exe", "/d", "/c", "call", "Start Compute Pool.cmd"],
                [system / "WindowsPowerShell/v1.0/powershell.exe", "-NoProfile", "-File", ".\\start.ps1", "-Action"])
    launch = "./Start Compute Pool.command" if sys.platform == "darwin" else "./start.sh"
    return [launch], ["./start.sh"]


def qualify(env, root, arch, previous=None, *, require_cold=False, powershell=False):
    native = native_architecture()
    require(native and (not arch or native == arch), "Test runner differs from the expected native architecture.")
    current_ids = packaged_ids(root, native, False)
    previous_ids = packaged_ids(previous, native, True) if previous is not None else ()
    require(set(current_ids).isdisjoint(previous_ids), "Previous and current kits select the same image on this host.")
    docker = require_native_engine(env, root, native)
    if require_cold:
        require_cold_image(docker, env, root, current_ids)
    project = "pool-desktop-check-" + secrets.token_hex(8)
    env["COMPOSE_PROJECT_NAME"] = project
    compose = docker + ["compose", "-f", "compose.yaml"]

    launcher, manage = launcher_commands(env, powershell)
    label = f"{sys.platform} PowerShell script (Windows untested)" if powershell else f"{sys.platform} native installer"
    require_free_port()

    def launch(kit, previous_kit=False, *, launcher_env=None):
        output = run(launcher, launcher_env or env, kit, "PowerShell kit launcher" if powershell else "Native kit launcher",
                     timeout=240)
        legacy = legacy_unlock_code(output) if previous_kit else None
        code = legacy or unlock_code(output)
        container = run(compose + ["ps", "-q", "client"], env, kit, "Locating the launched client")
        require(re.fullmatch(r"[0-9a-f]{12,64}", container), "Expected exactly one running client.")
        image = run(docker + ["inspect", "-f", "{{.Image}}", container], env, kit, "Reading image ID")
        actual = run(docker + ["image", "inspect", "-f", "{{.Os}}/{{.Architecture}}", image],
                     env, kit, "Reading packaged image platform")
        require(actual == f"linux/{native}", f"Running image uses {actual}. Expected linux/{native}.")
        require(image in (previous_ids if previous_kit else current_ids),
                "Launched container differs from the packaged offline image.")
        return code, container, image, actual, legacy is not None

    try:
        if previous is not None:
            old_code, old_container, _, _, legacy = launch(previous, previous_kit=True)
            # Fragment-based kits predate the local session cookie endpoint.
            old_cookie = None if legacy else check_session(old_code)
            volume = peer_volume(docker, env, previous, old_container, project)
            earlier_identity = peer_fingerprints(compose, env, previous)
            marker = root.parent / ("qualification-" + secrets.token_hex(16))
            marker.write_bytes(secrets.token_bytes(32))
            remote_path = "/state/" + marker.name
            run(docker + ["cp", str(marker), old_container + ":" + remote_path], env, previous,
                "Writing synthetic peer-volume marker")
            if require_cold:
                require_cold_image(docker, env, root, current_ids)

        first, container, original_image, actual, _ = launch(root)
        identity = peer_fingerprints(compose, env, root)
        if previous is not None:
            require(container != old_container, "The upgrade did not replace the previous container.")
            require(identity == earlier_identity, "Upgrade changed the peer or recipient public key.")
            require(peer_volume(docker, env, root, container, project) == volume,
                    "Upgrade changed the peer volume.")
            recovered = root.parent / "recovered-marker"
            run(docker + ["cp", container + ":" + remote_path, str(recovered)], env, root,
                "Reading peer-volume marker after upgrade")
            require(recovered.is_file() and not recovered.is_symlink() and recovered.stat().st_size == 32
                    and recovered.read_bytes() == marker.read_bytes(), "Upgrade lost the saved peer-volume marker.")
            require(first != old_code, "Client upgrade reused the previous unlock code.")
            if old_cookie:
                request("/session-ready", 401, cookie=old_cookie)
            request("/unlock-client", 401, code=old_code)

        help_text = run(docker + ["exec", container, "/usr/local/bin/compute-cli", "desktop-mcp", "--help"],
                        env, root, "Checking installed paired MCP entry point")
        require("--jobs" in help_text, "Installed desktop lacks paired job automation.")
        binding = run(compose + ["port", "client", str(PORT)], env, root, "Checking the published port")
        require(binding == f"{HOST}:{PORT}", "Client UI port must be published on IPv4 loopback only.")
        _, page = request("/", 200)
        require(b'id="setup-title"' in page, "Expected the packaged client setup page.")
        request("/session-ready", 401)
        cookie = check_session(first)

        volume = peer_volume(docker, env, root, container, project)
        archive = root / "dist/docker" / f"client-linux-{actual.split('/')[1]}.tar.gz"
        outside = root.parent / "temporarily-unavailable-image.tar.gz"
        archive.rename(outside)
        try:
            run(manage + ["stop"], env, root, "Stopping the client via the kit launcher")
            require(not run(compose + ["ps", "-q", "client"], env, root, "Checking the stopped client"),
                    "The client is still running after Stop.")
            require(run(docker + ["inspect", "-f", "{{.State.Status}}", container], env, root,
                        "Inspecting the stopped client") == "exited", "Stop did not retain the container.")
            run(manage + ["remove"], env, root, "Removing the client via the kit launcher")
            require(not run(compose + ["ps", "-a", "-q", "client"], env, root, "Checking the removed client"),
                    "The client container still exists after Remove.")
            run(docker + ["volume", "inspect", volume], env, root, "Checking the retained peer volume")
        finally:
            outside.rename(archive)
        # Model a stopped service left by a different Compose file. It must
        # survive startup even if the caller normally prunes other services.
        sibling = run(docker + ["create", "--network", "none", "--pull", "never",
                                "--label", f"com.docker.compose.project={project}",
                                "--label", "com.docker.compose.service=other",
                                "--label", "com.docker.compose.config-hash=fixture",
                                original_image], env, root, "Creating the other service")
        require(re.fullmatch(r"[0-9a-f]{64}", sibling), "Expected one fixture container ID.")
        try:
            second, restored, _, _, _ = launch(root, launcher_env=dict(env, COMPOSE_REMOVE_ORPHANS="1"))
        finally:
            remaining = run(docker + ["ps", "-aq", "--no-trunc", "--filter", f"id={sibling}"],
                            env, root, "Checking the other service")
            if remaining == sibling:
                run(docker + ["rm", sibling], env, root, "Removing the fixture container")
        require(remaining == sibling, "Client startup removed another service in the same Compose project.")
        require(peer_volume(docker, env, root, restored, project) == volume,
                "Reinstall changed the peer volume after Remove.")
        require(second != first, "Client restart reused its previous unlock code.")
        request("/session-ready", 401, cookie=cookie)
        request("/unlock-client", 401, code=first)
        check_session(second)
        require(peer_fingerprints(compose, env, root) == identity,
                "Restart changed the peer or recipient public key.")
    finally:
        if previous is None:
            run(compose + ["down", "--volumes"], env, root, "Cleaning the isolated test project")
        else:
            run(compose + ["down"], env, root, "Stopping the isolated upgrade project")
            volumes = run(docker + ["volume", "ls", "-q", "--filter", f"label=com.docker.compose.project={project}"],
                          env, root, "Finding volumes created by the upgrade test").splitlines()
            if volumes:
                run(docker + ["volume", "rm", *volumes], env, root, "Removing the isolated upgrade volumes")
    if previous is not None:
        print(f"PASS: {label} upgrade replaced the image and container, preserved the peer volume, marker and both public keys, and rotated local credentials.")
    if require_cold:
        print("PASS: the verified kit imported its current image from the archive.")
    print(f"PASS: {label}, {actual}, loopback unlock, stop and remove without the archive, "
          "then reinstall with rotated credentials, preserved peer identity and another service retained.")


def main():
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--preflight", action="store_true", help="check local prerequisites only, without a kit")
    parser.add_argument("--verify-only", action="store_true",
                        help="verify a signed native desktop ZIP and its image without Docker or launcher execution")
    parser.add_argument("--match-checkout", action="store_true",
                        help="require current native image evidence and installer files to match this source checkout")
    parser.add_argument("--powershell", action="store_true",
                        help="exercise start.ps1 on macOS or Linux with pwsh (does not qualify Windows)")
    parser.add_argument("kit", nargs="?", type=Path)
    parser.add_argument("expected_sha256", nargs="?", help="trusted SHA-256 for the desktop ZIP")
    parser.add_argument("--release-key", type=Path, metavar="PUBLIC_PEM",
                        help="verify signed SHA256SUMS beside each ZIP and also match any supplied digest pins")
    parser.add_argument("--previous-kit", type=Path, help="trusted earlier kit for a native upgrade check")
    parser.add_argument("--previous-release-key", type=Path, metavar="PUBLIC_PEM",
                        help="use a different trusted public key for the previous kit after key rotation")
    parser.add_argument("--previous-sha256", help="trusted SHA-256 of the previous kit")
    parser.add_argument("--require-cold-image", action="store_true",
                        help="require the current image to be absent before the installer runs")
    args = parser.parse_args()
    env = {key: value for key, value in os.environ.items() if not key.startswith(("POOL_", "COMPOSE_"))}
    native = native_architecture()
    require(native, "The desktop kit requires an AMD64 or ARM64 host.")
    require(sys.version_info >= ((3, 13) if os.name == "nt" else (3, 11)),
            "Use Python 3.13 or later on Windows and 3.11 or later on macOS or Linux.")
    if args.preflight:
        if len(sys.argv) != 2:
            parser.error("Use --preflight alone. Installation tests are separate.")
        preflight(env, native)
        return
    if args.kit is None or (args.expected_sha256 is None and not args.release_key):
        parser.error("Supply kit and either --release-key or expected_sha256, or use --preflight alone.")
    if args.verify_only and (not args.release_key or args.previous_kit or args.powershell or args.require_cold_image):
        parser.error("--verify-only requires --release-key and one ZIP without launch or upgrade options.")
    if args.previous_sha256 is not None and not args.previous_kit and args.release_key:
        parser.error("--previous-sha256 requires --previous-kit.")
    if args.release_key and args.previous_kit and (args.expected_sha256 is None) != (args.previous_sha256 is None):
        parser.error("Pin both signed ZIPs together or omit both digest pins.")
    if args.previous_release_key and not (args.release_key and args.previous_kit):
        parser.error("--previous-release-key requires --release-key and --previous-kit.")
    if not args.verify_only:
        require(os.environ.get("COMPUTE_POOL_DISPOSABLE") == "yes", "Set COMPUTE_POOL_DISPOSABLE=yes on a disposable engine.")
    if args.release_key:
        args.expected_sha256 = signed_digest(args.kit, args.release_key, args.expected_sha256)
        if args.previous_kit:
            args.previous_sha256 = signed_digest(args.previous_kit, args.previous_release_key or args.release_key,
                                                 args.previous_sha256)
    else:
        require(re.fullmatch(r"[0-9a-f]{64}", args.expected_sha256), "Supply the trusted lowercase SHA-256 for the desktop ZIP.")
        if args.previous_kit is not None or args.previous_sha256 is not None:
            require(args.previous_kit and re.fullmatch(r"[0-9a-f]{64}", args.previous_sha256 or ""),
                    "Upgrade qualification requires both kit paths and both trusted SHA-256 digests.")
    with tempfile.TemporaryDirectory(prefix="pool-kit-") as directory:
        root = extract_kit(args.kit, Path(directory), args.expected_sha256, arch=native)
        image = verify_native_image(root, native, match_checkout=args.match_checkout)
        if args.verify_only:
            print(json.dumps({
                "suite": "signed-desktop-offline", "system": platform.system(), "arch": native,
                "zip_sha256": args.expected_sha256, **image,
                "docker_engine": "not tested", "launcher": "not run", "job_execution": "not tested",
            }))
            return
        previous = None
        if args.previous_kit:
            earlier = Path(directory) / "previous release"
            earlier.mkdir()
            previous = extract_kit(args.previous_kit, earlier, args.previous_sha256, arch=native, legacy=True)
        qualify(env, root, os.environ.get("POOL_EXPECTED_BUILD_ARCH"), previous,
                require_cold=args.require_cold_image, powershell=args.powershell)
    print(f"Verified desktop ZIP SHA-256: {args.expected_sha256}")
    print(f"Current desktop checkout comparison: {image['checkout_match']}")
    if args.previous_sha256:
        print(f"Verified previous ZIP SHA-256: {args.previous_sha256}")


if __name__ == "__main__":
    try:
        main()
    except (KeyError, OSError, ValueError, zipfile.BadZipFile, subprocess.TimeoutExpired) as error:
        sys.exit(str(error))
