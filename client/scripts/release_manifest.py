#!/usr/bin/env python3
"""Sign or verify the exact flat set of artifacts in an offline release."""

import argparse
import hashlib
import os
import re
import stat
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path


MANIFEST = "SHA256SUMS"
SIGNATURE = "SHA256SUMS.sig"
MAX_MANIFEST_BYTES = 64 * 1024
ED25519_SIGNATURE_BYTES = 64
# SubjectPublicKeyInfo with the Ed25519 OID (RFC 8410) and a 32-byte public key.
ED25519_SPKI_PREFIX = bytes.fromhex("302a300506032b6570032100")
ARTIFACT_NAME = re.compile(r"[a-zA-Z0-9][a-zA-Z0-9._-]{0,126}[a-zA-Z0-9]")
CHECKSUM_LINE = re.compile(rb"([0-9a-f]{64})  ([a-zA-Z0-9._-]+)")


def validate_names(names):
    seen = {MANIFEST.casefold(), SIGNATURE.casefold()}
    for name in names:
        if not ARTIFACT_NAME.fullmatch(name) or name.casefold() in seen:
            raise ValueError(f"Invalid or repeated release filename {name!r}")
        seen.add(name.casefold())


def identity(info):
    # Windows reports different ctime semantics for paths and open handles.
    timestamp = (
        getattr(info, "st_birthtime_ns", info.st_ctime_ns) if os.name == "nt" else info.st_ctime_ns
    )
    return info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, timestamp


def open_release_file(path, flags):
    if os.name != "nt":
        return os.open(path, flags | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0))

    from ctypes import WinDLL, WinError, c_void_p, get_last_error, wintypes
    from msvcrt import open_osfhandle

    # Allow concurrent readers, but deny writes and deletion while verifying.
    generic_read = 0x80000000
    file_share_read = 0x00000001
    open_existing = 3
    open_reparse_point = 0x00200000
    kernel32 = WinDLL("kernel32.dll", use_last_error=True)
    create_file = kernel32.CreateFileW
    create_file.argtypes = (
        wintypes.LPCWSTR, wintypes.DWORD, wintypes.DWORD, wintypes.LPVOID,
        wintypes.DWORD, wintypes.DWORD, wintypes.HANDLE,
    )
    create_file.restype = wintypes.HANDLE
    handle = create_file(
        path, generic_read, file_share_read, None, open_existing, open_reparse_point, None
    )
    if handle == c_void_p(-1).value:
        raise WinError(get_last_error())
    try:
        return open_osfhandle(handle, os.O_RDONLY | os.O_BINARY)
    except OSError:
        close_handle = kernel32.CloseHandle
        close_handle.argtypes = (wintypes.HANDLE,)
        close_handle(handle)
        raise


def read_file(path, reader):
    expected = path.lstat()
    if not stat.S_ISREG(expected.st_mode):
        raise ValueError(f"{path.name} must be a regular file")
    with open(path, "rb", opener=open_release_file) as stream:
        opened = os.fstat(stream.fileno())
        if not stat.S_ISREG(opened.st_mode) or identity(opened) != identity(expected):
            raise ValueError(f"{path.name} changed while opening")
        if hasattr(os, "O_NONBLOCK"):
            os.set_blocking(stream.fileno(), True)
        result = reader(stream)
        if identity(os.fstat(stream.fileno())) != identity(expected) or identity(path.lstat()) != identity(expected):
            raise ValueError(f"{path.name} changed while reading")
    return result


def checksum(path):
    return read_file(path, lambda stream: hashlib.file_digest(stream, "sha256").hexdigest())


def read_small(path, limit):
    data = read_file(path, lambda stream: stream.read(limit + 1))
    if len(data) > limit:
        raise ValueError(f"{path.name} exceeds {limit} bytes")
    return data


def path_executable(name, env):
    # Windows can otherwise search the download directory before PATH.
    filename = name + ".exe" if os.name == "nt" else name
    for directory in env.get("PATH", "").split(os.pathsep):
        if os.name == "nt" and not re.match(r"^[a-zA-Z]:[\\/]", directory):
            continue
        candidate = Path(directory) / filename
        if (candidate.is_absolute() and ".." not in candidate.parts
                and candidate.is_file() and os.access(candidate, os.X_OK)):
            return str(candidate)
    raise FileNotFoundError(f"Add the absolute directory containing {filename} to PATH.")


def checked_openssl(*args):
    try:
        tool = path_executable("openssl", os.environ)
    except FileNotFoundError:
        raise ValueError("Install OpenSSL 3 and add its absolute bin directory to PATH.") from None
    return subprocess.run([tool, *args], check=True, capture_output=True, timeout=30).stdout


def check_key(key, *, public):
    options = ["-pubin"] if public else []
    der = checked_openssl("pkey", *options, "-in", key, "-pubout", "-outform", "DER")
    if len(der) != len(ED25519_SPKI_PREFIX) + 32 or not der.startswith(ED25519_SPKI_PREFIX):
        raise ValueError("Use an Ed25519 release key in PEM format")


def sign(key, directory, names, qualification):
    validate_names(names)
    expected = {}
    for name, digest in qualification:
        if name not in names or name in expected:
            raise ValueError("Each qualification checksum must name one signed artifact exactly once")
        if not re.fullmatch(r"[0-9a-f]{64}", digest):
            raise ValueError(f"Invalid qualification checksum for {name}")
        expected[name] = digest
    missing = set(names) - expected.keys()
    if missing:
        raise ValueError(f"Missing qualification checksum for {', '.join(sorted(missing))}")
    if key.is_relative_to(directory):
        raise ValueError("Keep the private key outside the release directory")
    if {path.name for path in directory.iterdir()} != set(names):
        raise ValueError("Use a fresh release directory containing only the named artifacts")
    key_digest = checksum(key)
    lines = []
    for name in sorted(names):
        digest = checksum(directory / name)
        if digest == key_digest:
            raise ValueError("The private key appears among the release artifacts")
        if digest != expected[name]:
            raise ValueError(f"Archive differs from the qualification checksum for {name}")
        lines.append(f"{digest}  {name}\n")
    data = "".join(lines).encode("ascii")
    if len(data) > MAX_MANIFEST_BYTES:
        raise ValueError("Release checksum manifest is too large")
    check_key(key, public=False)
    with tempfile.TemporaryDirectory(prefix=".seal-", dir=directory) as temporary:
        manifest = Path(temporary) / MANIFEST
        signature = Path(temporary) / SIGNATURE
        manifest.write_bytes(data)
        signature.write_bytes(checked_openssl("pkeyutl", "-sign", "-rawin", "-inkey", key, "-in", manifest))
        os.link(signature, directory / SIGNATURE)
        try:
            os.link(manifest, directory / MANIFEST)
        except OSError:
            (directory / SIGNATURE).unlink()
            raise
    print(f"Signed {len(names)} release artifact(s) in {directory}")


def parse_manifest(data):
    if not data.endswith(b"\n"):
        raise ValueError("Release manifest must end with a newline")
    entries = []
    for line in data[:-1].split(b"\n"):
        match = CHECKSUM_LINE.fullmatch(line)
        if not match:
            raise ValueError("Malformed release checksum line")
        digest, name = match.groups()
        entries.append((digest.decode("ascii"), name.decode("ascii")))
    validate_names([name for _, name in entries])
    return entries


def copy_and_hash(stream, target, limit=None):
    digest = hashlib.sha256()
    remaining = os.fstat(stream.fileno()).st_size
    if limit is not None and remaining > limit:
        raise ValueError("Artifact exceeds the supported size.")
    while remaining:
        block = stream.read(min(1024 * 1024, remaining))
        if not block:
            raise ValueError("Artifact changed while reading")
        target.write(block)
        digest.update(block)
        remaining -= len(block)
    return digest.hexdigest()


def extract_verified_desktop(source, expected, destination, *, arch, legacy=False):
    from desktop_kit import MAX_KIT_SIZE, extract_native

    if source.suffix != ".zip":
        raise ValueError("Supply the signed desktop ZIP filename.")
    if os.name == "nt" and sys.version_info < (3, 13):
        raise ValueError("Private Windows extraction requires Python 3.13 or newer")
    if not arch:
        raise ValueError("The desktop kit requires an AMD64 or ARM64 host.")
    if os.path.lexists(destination):
        raise FileExistsError(f"Install directory already exists: {destination}")
    with tempfile.TemporaryDirectory(prefix=".desktop-verify-", dir=destination.parent) as temporary:
        with tempfile.TemporaryFile(dir=temporary) as snapshot:
            if read_file(source, lambda stream: copy_and_hash(stream, snapshot, MAX_KIT_SIZE)) != expected:
                raise ValueError(f"Checksum mismatch for {source.name}")
            snapshot.seek(0)
            return extract_native(snapshot, destination, arch, legacy=legacy)


def stage_verified(source, expected, destination, *, limit=None):
    # On Windows use mkdir's restricted ACL. POSIX can also verify an existing
    # owner-private directory, such as one supplied by mktemp -d.
    if os.name == "nt" and sys.version_info < (3, 13):
        raise ValueError("Private Windows staging requires Python 3.13 or newer")
    created = False
    try:
        destination.mkdir(mode=0o700)
        created = True
    except FileExistsError:
        if os.name == "nt":
            raise ValueError("Use a fresh directory for private Windows staging") from None
        info = destination.lstat()
        if (not stat.S_ISDIR(info.st_mode) or info.st_uid != os.geteuid()
                or stat.S_IMODE(info.st_mode) != 0o700):
            raise ValueError("Use an owner-only staging directory (0700)")

    try:
        target = destination / source.name
        if os.path.lexists(target):
            raise FileExistsError(f"Staged artifact already exists: {target}")
        with tempfile.TemporaryDirectory(dir=destination) as temporary:
            copy = Path(temporary) / source.name
            with os.fdopen(os.open(copy, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "wb") as out:
                if read_file(source, lambda stream: copy_and_hash(stream, out, limit)) != expected:
                    raise ValueError(f"Checksum mismatch for {source.name}")
                out.flush()
                os.fsync(out.fileno())
            # Publish the same bytes we hashed. Both operations refuse to clobber.
            if os.name == "nt":
                os.rename(copy, target)
            else:
                os.link(copy, target)
    except BaseException:
        if created:
            try:
                destination.rmdir()
            except OSError:
                pass  # Preserve another verifier's files if it shared this directory.
        raise


def check_installer_runtime(parser):
    if not sys.flags.isolated:
        parser.error("Run Python with -I to ignore local modules and Python environment variables.")
    if sys.version_info < ((3, 13) if os.name == "nt" else (3, 11)):
        parser.error("Use Python 3.13+ on Windows or 3.11+ on macOS and Linux.")


def signed_metadata(archive, public_key):
    """Return only authenticated public metadata for a single offline handoff."""
    validate_names([archive.name])
    # Re-encode only the public key. Never bundle the operator's input PEM verbatim.
    public = checked_openssl("pkey", "-pubin", "-in", public_key, "-pubout")
    inventory = read_small(archive.parent / MANIFEST, MAX_MANIFEST_BYTES)
    signature = read_small(archive.parent / SIGNATURE, ED25519_SIGNATURE_BYTES)
    with tempfile.TemporaryDirectory() as private:
        pinned = Path(private) / "release.pub.pem"
        pinned.write_bytes(public)
        [(expected, _)] = verify_inventory(pinned, inventory, signature, [archive.name])
    return expected, {
        "artifact.name": archive.name.encode("ascii"),
        "release.pub.pem": public,
        MANIFEST: inventory,
        SIGNATURE: signature,
    }


def bundled_entry(bundle):
    """Authenticate the inventory in an independently trusted offline installer."""
    if not checked_openssl("version").startswith(b"OpenSSL 3."):
        raise ValueError("Install OpenSSL 3 before verifying the release.")
    with zipfile.ZipFile(bundle) as app, tempfile.TemporaryDirectory() as private:
        name = app.read("artifact.name").decode("ascii")
        validate_names([name])
        key = Path(private) / "release.pub.pem"
        key.write_bytes(app.read("release.pub.pem"))
        [(digest, _)] = verify_inventory(key, app.read(MANIFEST), app.read(SIGNATURE), [name])
    archive = bundle.with_name(name)
    if not archive.is_file():
        raise ValueError(f"Put {name} next to the installer and try again.")
    return archive, digest


def authenticated_entries(key, directory, required):
    """Authenticate the inventory only. Callers must still verify each file's bytes."""
    data = read_small(directory / MANIFEST, MAX_MANIFEST_BYTES)
    signed = read_small(directory / SIGNATURE, ED25519_SIGNATURE_BYTES)
    return verify_inventory(key, data, signed, required)


def verify_inventory(key, data, signed, required):
    if len(data) > MAX_MANIFEST_BYTES:
        raise ValueError("Release checksum manifest is too large")
    if len(signed) != ED25519_SIGNATURE_BYTES:
        raise ValueError("Invalid Ed25519 signature size")
    check_key(key, public=True)
    with tempfile.TemporaryDirectory(prefix="pool-verify-") as temporary:
        manifest = Path(temporary) / MANIFEST
        signature = Path(temporary) / SIGNATURE
        manifest.write_bytes(data)
        signature.write_bytes(signed)
        checked_openssl("pkeyutl", "-verify", "-rawin", "-pubin", "-inkey", key, "-in", manifest, "-sigfile", signature)
    entries = parse_manifest(data)
    validate_names(required)
    selected_names = set(required)
    missing = selected_names.difference(name for _, name in entries)
    if missing:
        raise ValueError(f"Required artifact is absent from the signed release: {', '.join(sorted(missing))}")
    return [(digest, name) for digest, name in entries if not selected_names or name in selected_names]


def verify(key, directory, required, stage=None, extract_desktop=None):
    if (stage is not None or extract_desktop is not None) and len(required) != 1:
        raise ValueError("Provide exactly one artifact filename for staging or extraction")
    selected = authenticated_entries(key, directory, required)
    for expected, name in selected:
        if stage is not None:
            stage_verified(directory / name, expected, stage)
        elif extract_desktop is not None:
            from desktop_kit import native_architecture

            arch = native_architecture()
            extract_verified_desktop(directory / name, expected, extract_desktop, arch=arch)
            print(f"Desktop files for {arch}: {extract_desktop}")
        elif checksum(directory / name) != expected:
            raise ValueError(f"Checksum mismatch for {name}")
    if not required:
        signed_names = {name for _, name in selected} | {MANIFEST, SIGNATURE}
        if any(path.name not in signed_names for path in directory.iterdir()):
            raise ValueError("The release directory contains unsigned entries")
    for _, name in selected:
        print(f"{name}: verified")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=("sign", "verify"))
    parser.add_argument("key", type=Path, help="Ed25519 private PEM to sign or independently trusted public PEM to verify")
    parser.add_argument("directory", type=Path)
    parser.add_argument("artifacts", nargs="*", help="filenames to sign or verify (default: verify the entire release directory)")
    destination = parser.add_mutually_exclusive_group()
    destination.add_argument("--stage", type=Path, metavar="DIRECTORY",
                        help="copy one verified artifact into a private installation directory")
    destination.add_argument("--extract-desktop", type=Path, metavar="DIRECTORY",
                             help="extract native desktop files into a new private directory")
    parser.add_argument(
        "--expect", nargs=2, action="append", default=[], metavar=("NAME", "SHA256"),
        help="qualification checksum for a named artifact (required for each signed file)",
    )
    # Python 3.11 and 3.12 otherwise reject --stage before the filename.
    args = parser.parse_intermixed_args()
    if args.operation == "sign" and not args.artifacts:
        parser.error("sign requires at least one artifact filename")
    if args.operation == "verify" and args.expect:
        parser.error("--expect applies only to signing")
    if args.operation == "sign" and (args.stage is not None or args.extract_desktop is not None):
        parser.error("Staging and extraction apply only to verification")
    try:
        key, directory = args.key.resolve(strict=True), args.directory.resolve(strict=True)
        if args.operation == "sign":
            sign(key, directory, args.artifacts, args.expect)
        else:
            verify(key, directory, args.artifacts, args.stage, args.extract_desktop)
    except subprocess.CalledProcessError:
        parser.exit(1, "OpenSSL failed to validate the key or process the release signature\n")
    except (OSError, ValueError, zipfile.BadZipFile, subprocess.TimeoutExpired) as error:
        parser.exit(1, f"Release {args.operation} failed: {error}\n")


if __name__ == "__main__":
    main()
