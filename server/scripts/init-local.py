#!/usr/bin/env python3
"""Initialize or validate the starter's local PostgreSQL credentials."""
import argparse
from contextlib import contextmanager
import fcntl
import hmac
import json
import os
import re
import secrets
import stat
import sys


RESTORE_CONTAINER_SECRETS = "Restore the existing .local/container credentials before starting these Docker volumes."


def read_private(directory, name, shared=False):
    try:
        fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=directory)
    except FileNotFoundError:
        return None
    with os.fdopen(fd, "rb") as stream:
        info = os.fstat(fd)
        permissions = stat.S_IMODE(info.st_mode)
        unsafe_mode = permissions != 0o444 if shared else permissions & 0o077
        if (not stat.S_ISREG(info.st_mode) or info.st_uid != os.geteuid()
                or unsafe_mode or info.st_size > 256):
            raise ValueError(f"Expected a private owner-only credential file: .local/{name}")
        return stream.read(257)


def publish(directory, name, value, mode=0o600):
    # A final name is visible only after the entire secret is durable.
    staged = ".init-" + secrets.token_hex(16)
    fd = os.open(staged, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600, dir_fd=directory)
    try:
        with os.fdopen(fd, "wb") as stream:
            os.fchmod(stream.fileno(), mode)
            stream.write(value)
            stream.flush()
            os.fsync(fd)
        os.link(staged, name, src_dir_fd=directory, dst_dir_fd=directory)
        os.fsync(directory)
    finally:
        os.unlink(staged, dir_fd=directory)


@contextmanager
def mount_directory(parent, name, require_existing=False):
    if not require_existing:
        try:
            os.mkdir(name, mode=0o700, dir_fd=parent)
        except FileExistsError:
            pass
    try:
        directory = os.open(name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=parent)
    except FileNotFoundError:
        raise ValueError(RESTORE_CONTAINER_SECRETS) from None
    try:
        info = os.fstat(directory)
        if info.st_uid != os.geteuid() or stat.S_IMODE(info.st_mode) != 0o700:
            raise ValueError(f"Use an operator-owned .local/{name} directory with mode 0700.")
        yield directory
    finally:
        os.close(directory)


def ensure_runtime_password(directory, password):
    # Domain separation keeps the old installation ID stable. Rebuild this
    # mount on upgrades and restores without rotating either login.
    runtime = hmac.digest(password, b"compute-pool-postgres-runtime-v1", "sha256").hex().encode() + b"\n"
    saved_runtime = read_private(directory, "runtime-password", shared=True)
    if saved_runtime is None:
        publish(directory, "runtime-password", runtime, mode=0o444)
    elif not hmac.compare_digest(runtime, saved_runtime):
        raise ValueError("Restore the matching runtime password from backup.")


def initialize_container(parent, publisher, volume_state=None, verified_ca=None):
    if verified_ca is not None and (volume_state != "established" or not re.fullmatch(r"[0-9a-f]{64}", verified_ca)):
        raise ValueError("Expected a verified SHA-256 CA fingerprint for the established installation.")
    with open(publisher, "rb") as stream:
        public_key = stream.read(257)
    key = public_key.strip()
    if len(public_key) > 256 or not re.fullmatch(rb"[0-9a-f]{64}", key):
        raise ValueError("Supply the trusted Ed25519 workload publisher public key.")
    require_existing = volume_state in ("existing", "established")
    with mount_directory(parent, "container", require_existing) as directory:
        marker = read_private(directory, "established")
        if marker is not None and volume_state == "absent":
            raise ValueError(
                "Both Docker volumes are missing for this established installation. "
                "Check the Docker context and Compose project name, then restore both volumes from backup."
            )
        saved = read_private(directory, "ca.sha256")
        if saved is not None and not re.fullmatch(rb"[0-9a-f]{64}\n", saved):
            raise ValueError("Restore the saved coordinator CA fingerprint from the installation backup.")
        current_key = read_private(directory, "publisher.pub", shared=True)
        if current_key is not None and current_key != key + b"\n":
            raise ValueError("The existing container publisher key differs from the supplied key.")
        password = read_private(directory, "postgres-password", shared=True)
        if (require_existing or marker is not None) and (password is None or current_key is None):
            raise ValueError(RESTORE_CONTAINER_SECRETS)
        if password is None:
            if current_key is not None:
                raise ValueError("Restore the missing container PostgreSQL password from backup.")
            # The 0700 host directory protects the secret. Compose mounts
            # only the file, so both non-root service UIDs can read it.
            password = secrets.token_hex(32).encode("ascii") + b"\n"
            publish(directory, "postgres-password", password, mode=0o444)
        elif not re.fullmatch(rb"[0-9a-f]{64}\n", password):
            raise ValueError("Invalid container PostgreSQL password file.")
        if current_key is None:
            publish(directory, "publisher.pub", key + b"\n", mode=0o444)
        identity = hmac.digest(password, b"compute-pool-installation-v1\0" + key, "sha256").hex()
        expected = identity.encode("ascii") + b"\n"
        if marker is not None and marker != expected:
            raise ValueError("Restore the matching .local/container installation record and credentials.")
        ensure_runtime_password(directory, password)
        if verified_ca is not None:
            fingerprint = verified_ca.encode("ascii") + b"\n"
            if saved is None:
                publish(directory, "ca.sha256", fingerprint)
                saved = fingerprint
            elif saved != fingerprint:
                raise ValueError("The coordinator CA differs from this installation's saved CA. "
                                 "Check the project and restore its matching PKI before resuming providers.")
        if volume_state == "established" and marker is None:
            publish(directory, "established", expected)
        return identity, saved.rstrip(b"\n").decode("ascii") if saved is not None else None



def initialize(container_publisher=None, volume_state=None, verified_ca=None):
    if volume_state not in ("existing", "established"):
        os.makedirs(".local", mode=0o700, exist_ok=True)
    try:
        directory = os.open(".local", os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    except FileNotFoundError:
        raise ValueError(RESTORE_CONTAINER_SECRETS) from None
    try:
        info = os.fstat(directory)
        if info.st_uid != os.geteuid() or info.st_mode & 0o022:
            raise ValueError("The operator must own .local and control writes to it.")
        fcntl.flock(directory, fcntl.LOCK_EX)
        if container_publisher is not None:
            return initialize_container(directory, container_publisher, volume_state, verified_ca)
        password = read_private(directory, "postgres-password")
        settings = read_private(directory, "database.env")
        if password is None:
            if settings is not None or "starter" in os.listdir(directory):
                raise ValueError("Missing PostgreSQL password. Restore it from backup.")
            password = secrets.token_hex(32).encode("ascii")
            publish(directory, "postgres-password", password)
        # PostgreSQL's file-based secret loader strips trailing line feeds.
        password = password.rstrip(b"\n")
        if not re.fullmatch(rb"[0-9a-f]{64}", password):
            raise ValueError("Invalid PostgreSQL password file. Restore it from backup.")
        dsn = b"postgresql://pool:" + password + b"@127.0.0.1:55438/pool"
        expected = b"export DATABASE_URL=" + dsn + b"\n"
        if settings is None:
            publish(directory, "database.env", expected)
        elif settings != expected:
            raise ValueError("PostgreSQL credential files disagree. Restore the matching pair.")
        # Use the same canonical key bytes as the Docker kit, even for older
        # native installations whose owner credential has no trailing newline.
        with mount_directory(directory, "starter") as starter:
            ensure_runtime_password(starter, password + b"\n")
        return dsn.decode("ascii")
    finally:
        os.close(directory)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--database-url", action="store_true", help="write the private DSN to stdout")
    mode.add_argument("--container-publisher", metavar="PUBLIC_KEY", help="prepare secrets for the container stack")
    volumes = parser.add_mutually_exclusive_group()
    volumes.add_argument("--require-existing", dest="volumes", action="store_const", const="existing",
                         help="validate existing Docker secrets without creating any")
    volumes.add_argument("--volumes", choices=("absent", "existing", "established"),
                         help="validate the Compose volume state or record a healthy installation")
    output = parser.add_mutually_exclusive_group()
    output.add_argument("--print-installation-id", action="store_true", help="print the Docker volume identity")
    output.add_argument("--print-installation", action="store_true", help="export the installation ID and saved CA pin")
    parser.add_argument("--verified-ca-sha256", help="check or record the verified Docker coordinator CA")
    args = parser.parse_args()
    if (args.volumes or args.print_installation_id or args.print_installation or args.verified_ca_sha256) and not args.container_publisher:
        parser.error("Docker credential options require --container-publisher")
    try:
        url = initialize(args.container_publisher, args.volumes, args.verified_ca_sha256)
    except (OSError, ValueError) as error:
        sys.exit(str(error))
    if args.print_installation:
        installation, ca = url
        print(json.dumps({"id": installation, "ca": ca}))
    elif args.print_installation_id:
        print(url[0])
    elif args.database_url:
        print(url)
