"""Connect an MCP host to the installed desktop client over local Docker stdio."""
import argparse
import getpass
import json
import os
from pathlib import Path
import re
import signal
import stat
import subprocess
import sys
import threading
import warnings

KIT = Path(__file__).resolve().parent
MAX_TOKEN_BLOB = 16 * 1024
TOKEN = re.compile(rb"[0-9a-f]{64}(?:\r?\n)?")

DOCKER_ENV = frozenset({
    "PATH", "HOME", "LANG", "LC_ALL", "TMPDIR", "XDG_CONFIG_HOME", "XDG_RUNTIME_DIR",
    "SYSTEMROOT", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP", "PATHEXT",
    "DOCKER_HOST", "DOCKER_CONTEXT", "DOCKER_CONFIG",
    "COMPOSE_PROJECT_NAME", "COMPOSE_ENV_FILES", "POOL_CLIENT_IMAGE",
    "POOL_PEER_LAN_IP", "POOL_PEER_LAN_PORT", "POOL_ALLOWED_PRIVATE_PEERS", "POOL_DENIED_PEER_NETWORKS",
})


def local_path(path, setting):
    if not path.is_absolute():
        raise ValueError(f"Set {setting} to an absolute file path.")
    if os.name == "nt":
        import ctypes

        drive_type = ctypes.WinDLL("kernel32.dll", winmode=0x800).GetDriveTypeW
        drive_type.argtypes = [ctypes.c_wchar_p]
        drive_type.restype = ctypes.c_uint
        if (sys.version_info < (3, 13) or not re.fullmatch(r"[a-zA-Z]:", path.drive)
                or os.path.isreserved(path) or ".." in path.parts or drive_type(path.anchor) != 3):
            raise ValueError("Use Python 3.13+ and an absolute path on a fixed local Windows drive.")
        for item in (*reversed(path.parents), path):
            try:
                attributes = item.lstat().st_file_attributes
            except FileNotFoundError:
                if item == path:
                    break
                raise
            if attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT:
                raise ValueError(f"Keep {setting} outside Windows links and cloud folders.")
    return path


def windows_token(value, *, protect):
    """Current-user Windows DPAPI. No machine-wide flag or interactive prompts."""
    import ctypes as ct

    class Blob(ct.Structure):
        _fields_ = [("size", ct.c_uint32), ("data", ct.c_void_p)]

    # Load OS components from System32 only. Keep the two input buffers alive.
    crypto = ct.WinDLL("crypt32.dll", winmode=0x800)
    release = ct.WinDLL("kernel32.dll", winmode=0x800).LocalFree
    release.argtypes = [ct.c_void_p]
    release.restype = ct.c_void_p
    operation = crypto.CryptProtectData if protect else crypto.CryptUnprotectData
    pointer = ct.POINTER(Blob)
    operation.argtypes = [pointer, ct.c_void_p, pointer, ct.c_void_p, ct.c_void_p, ct.c_uint32, pointer]
    operation.restype = ct.c_int
    source = ct.create_string_buffer(value)
    purpose = ct.create_string_buffer(b"CoreKarma desktop MCP token v1")
    data = Blob(len(value), ct.addressof(source))
    context = Blob(len(purpose) - 1, ct.addressof(purpose))
    result = Blob()
    ui_forbidden = 1
    try:
        if not operation(ct.byref(data), None, ct.byref(context), None, None, ui_forbidden, ct.byref(result)):
            raise ValueError("Cannot use this Windows token. Run --save-token under the account running MCP.")
        if not result.data or not 0 < result.size <= MAX_TOKEN_BLOB:
            raise ValueError("Invalid Windows credential size.")
        return ct.string_at(result.data, result.size)
    finally:
        ct.memset(ct.addressof(source), 0, len(source))
        if result.data:
            ct.memset(result.data, 0, result.size)
            release(result.data)


def prompt_token():
    try:
        with warnings.catch_warnings():
            warnings.simplefilter("error", getpass.GetPassWarning)
            value = getpass.getpass("Scoped client token (hidden): ").encode("ascii")
    except (getpass.GetPassWarning, EOFError, UnicodeError):
        raise ValueError("Cannot read a hidden token. Use a private interactive terminal.") from None
    if not TOKEN.fullmatch(value):
        raise ValueError("Expected a scoped CoreKarma credential.")
    return value


def save_token(destination, *, replace=False):
    option = "--replace-token" if replace else "--save-token"
    path = local_path(destination, option)
    if not sys.stdin.isatty():
        raise ValueError(f"Run {option} from an interactive terminal.")
    if replace:
        parent = path.parent.lstat()
        if path.suffix != ".token" or not stat.S_ISDIR(parent.st_mode) or (
            os.name != "nt" and (parent.st_uid != os.geteuid() or parent.st_mode & 0o022)
        ):
            raise ValueError("Replace only a .token file in your own non-shared directory.")
        previous = read_token(path).strip()
    value = prompt_token()
    if replace and previous == value:
        raise ValueError("Generate a fresh token first. The saved token is unchanged.")
    data = windows_token(value, protect=True) if os.name == "nt" else value
    # A fixed, exclusively created sibling serializes competing replacements.
    # Never remove an existing sibling or truncate a token being read by MCP.
    target = path.with_name(f".{path.name}.pending") if replace else path
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_BINARY", 0)
    try:
        fd = os.open(target, flags, 0o600)
    except FileExistsError:
        if replace:
            raise ValueError("Replacement already pending. Check for another writer or save to a new path.") from None
        raise ValueError("Choose a new token filename. The existing file was left unchanged.") from None
    try:
        with os.fdopen(fd, "wb") as stream:
            stream.write(data)
            stream.flush()
            os.fsync(stream.fileno())
        if replace:
            if read_token(path).strip() != previous:
                raise ValueError("The saved token changed during entry. Check your configuration before retrying.")
            os.replace(target, path)
    except BaseException:
        target.unlink(missing_ok=True)
        raise
    if replace:
        print("Replaced locally. Reconnect MCP to verify access. Revoke the earlier token in Settings.")
    else:
        print("Saved. Set POOL_TOKEN_FILE to that absolute path in your MCP configuration.")


def credential(setting, limit, private=False, path=None):
    path = local_path(path if path is not None else Path(os.environ.get(setting, "")), setting)
    flags = os.O_RDONLY | getattr(os, "O_NONBLOCK", 0) | getattr(os, "O_BINARY", 0)
    if private:
        flags |= getattr(os, "O_NOFOLLOW", 0)
    try:
        with os.fdopen(os.open(path, flags), "rb") as stream:
            info = os.fstat(stream.fileno())
            if not stat.S_ISREG(info.st_mode) or info.st_size > limit or (private and info.st_nlink != 1):
                raise ValueError(f"Invalid file for {setting}.")
            if private and os.name != "nt" and (info.st_mode & 0o077 or info.st_uid != os.geteuid()):
                raise ValueError("Use an owner-only scoped token file (chmod 600).")
            data = stream.read(limit + 1)
    except OSError:
        raise ValueError(f"Cannot read {setting}. Check the file and its permissions.") from None
    if not 0 < len(data) <= limit:
        raise ValueError(f"Invalid file size for {setting}.")
    return data


def read_token(path=None):
    token = credential("POOL_TOKEN_FILE", MAX_TOKEN_BLOB if os.name == "nt" else 128, private=True, path=path)
    if os.name == "nt":
        token = windows_token(token, protect=False)
    if not TOKEN.fullmatch(token):
        raise ValueError("Expected a scoped CoreKarma credential.")
    return token


def docker_executable(env):
    """Never let the host's working directory or Windows PATHEXT pick a credential recipient."""
    name = "docker.exe" if os.name == "nt" else "docker"
    for directory in env.get("PATH", "").split(os.pathsep):
        candidate = Path(directory) / name
        if not candidate.is_absolute() or ".." in candidate.parts:
            continue
        try:
            local_path(candidate, "Docker CLI")
            if candidate.is_file() and os.access(candidate, os.X_OK):
                return str(candidate)
        except (OSError, ValueError):
            continue
    raise ValueError("Add Docker CLI's trusted local installation directory to PATH using an absolute path.")


def output(command, env):
    return subprocess.check_output(command, stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                                   cwd=KIT, env=env, text=True, timeout=15).strip()


def local_docker(env):
    executable = docker_executable(env)
    endpoint = output([executable, "context", "inspect", "--format", "{{.Endpoints.docker.Host}}"], env)
    if not (re.fullmatch(r"unix:///(?!/)[^\r\n]+", endpoint) if os.name != "nt" else
            re.fullmatch(r"npipe:////\./pipe/[A-Za-z0-9_-][A-Za-z0-9_.-]*", endpoint)):
        raise ValueError("Select a local Docker Engine before connecting an MCP host.")
    # Pin this endpoint even if another application changes the active context.
    env.pop("DOCKER_CONTEXT", None)
    env["DOCKER_HOST"] = endpoint
    return [executable, "--host", endpoint]


def run(jobs):
    root = KIT
    url = os.environ.get("POOL_URL", "")
    if not url or len(url) > 2048:
        raise ValueError("Set POOL_URL to the same private HTTPS origin used for desktop pairing.")
    # MCP hosts may have unrelated API keys. Keep pairing settings and all
    # credentials out of the Docker CLI environment, including context lookup.
    env = {key: os.environ[key] for key in DOCKER_ENV if key in os.environ}
    docker = local_docker(env)
    compose_files = ["-f", str(root / "compose.yaml")]
    if os.environ.get("POOL_PEER_LAN_IP"):
        compose_files += ["-f", str(root / "compose.lan.yaml")]
    compose = [*docker, "compose", *compose_files]
    # Match the desktop launchers without treating Windows NUL as a dotenv file.
    explicit = env.copy()
    explicit.pop("COMPOSE_ENV_FILES", None)
    explicit["COMPOSE_DISABLE_ENV_FILE"] = "1"
    if os.path.lexists(root / ".env") or os.environ.get("COMPOSE_ENV_FILES"):
        def model(settings):
            return subprocess.run([*compose, "config", "--format", "json"], cwd=root, env=settings, stdin=subprocess.DEVNULL,
                                  capture_output=True, timeout=30)
        previous, intended = model(env), model(explicit)
        if previous.returncode or intended.returncode or not intended.stdout or previous.stdout != intended.stdout:
            raise ValueError("Stored Compose settings differ from the explicit environment. Set the original COMPOSE_PROJECT_NAME and required POOL_* settings to keep your existing volumes and network policy, then retry.")
    env = explicit
    service = output([*compose, "ps", "--status", "running", "-q", "client"], env)
    if not re.fullmatch(r"[0-9a-f]{12,64}", service):
        raise ValueError("Start one desktop client in this Compose project, then reconnect.")
    identity = output([*docker, "inspect", "--type", "container", "--format", "{{.Id}} {{.Image}}", service], env)
    full_id, _, image = identity.partition(" ")
    if not re.fullmatch(r"[0-9a-f]{64}", full_id) or not full_id.startswith(service):
        raise ValueError("Desktop container changed. Restart the desktop and reconnect.")
    service = full_id
    if not re.fullmatch(r"sha256:[0-9a-f]{64}", image):
        raise ValueError("Cannot resolve the running client's immutable image identity.")
    source_checkout = (root / "Dockerfile").is_file() and (root / "Cargo.toml").is_file()
    if not source_checkout:
        arch = output([*docker, "image", "inspect", "--format", "{{.Architecture}}", image], env)
        if arch not in ("amd64", "arm64") or image not in (
                root / "dist/docker" / f"client-linux-{arch}.ids").read_text().splitlines():
            raise ValueError("The running image differs from the verified desktop kit.")
    ca = credential("POOL_CA", 32 * 1024)
    token = read_token()

    settings = json.dumps({"url": url, "ca": ca.decode("ascii"), "token": token.decode("ascii").strip()})
    # Credentials are the private first frame. Neither Docker's process list,
    # container configuration nor a new file receives them.
    command = [*docker, "exec", "-i", "--user", "10001:10001",
               "--env", "POOL_NETWORK_SCOPE=private-lan", "--env", "POOL_PUBLIC_PEERS=deny",
               service, "/usr/local/bin/compute-cli", "desktop-mcp"]
    if jobs:
        command.append("--jobs")
    with subprocess.Popen(command, cwd=root, env=env, stdin=subprocess.PIPE) as child:
        def forward():
            try:
                child.stdin.write(settings.encode("ascii") + b"\n")
                child.stdin.flush()
                while chunk := os.read(sys.stdin.fileno(), 65536):
                    child.stdin.write(chunk)
                    child.stdin.flush()
            except (BrokenPipeError, OSError):
                pass
            finally:
                try:
                    child.stdin.close()
                except BrokenPipeError:
                    pass
        threading.Thread(target=forward, daemon=True).start()
        try:
            return child.wait()
        finally:
            if child.poll() is None:
                child.terminate()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--jobs", action="store_true", help="enable submissions and output collection")
    mode.add_argument("--save-token", type=Path, metavar="NEW_PATH",
                      help="prompt privately for a scoped token and save it without contacting Docker")
    mode.add_argument("--replace-token", type=Path, metavar="EXISTING_PATH",
                      help="replace a local .token file, then reconnect MCP to verify the new credential")
    args = parser.parse_args()
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    try:
        if args.save_token or args.replace_token:
            save_token(args.save_token or args.replace_token, replace=args.replace_token is not None)
            sys.exit(0)
        sys.exit(run(args.jobs))
    except (OSError, UnicodeError, subprocess.SubprocessError):
        if args.save_token or args.replace_token:
            sys.exit("Cannot save the token. Check the local directory and its permissions.")
        sys.exit("Cannot check the desktop. Verify the local Docker engine and installed client kit.")
    except ValueError as error:
        sys.exit(str(error))
