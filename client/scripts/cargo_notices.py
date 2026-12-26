"""Find the license and attribution files shipped with a Cargo package."""

import hashlib
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
# See deploy/notices/README.md. Do not extend these exceptions to newer releases.
MIT_NOTICES = {
    "bech32-0.9.1": "a9fb0742c73abf6bd7bfca753580dd5318489aac40ecaac0601b809730d4de3c",
    "cookie-factory-0.3.3": "d09216dc1ea5f273997667935a8d6514d80f00b89fb6954ecc3a43e0a6e360de",
}
APACHE_NOTICES = {
    "age-0.13.0", "age-core-0.13.0", "asn1-rs-impl-0.2.0", "bollard-stubs-1.47.1-rc.27.3.1",
    "enum-assoc-1.4.2", "fluent-langneg-0.13.1", "intl_pluralrules-7.0.2", "io_tee-0.1.1",
    "iroh-base-1.5.0", "iroh-dns-1.5.0", "iroh-metrics-derive-1.0.1",
    "n0-error-macros-1.0.3", "netwatch-0.20.2", "yasna-0.5.2",
}


def supplemental_notice(package):
    key = f'{package["name"]}-{package["version"]}'
    license_id = package.get("license")
    if key in MIT_NOTICES and license_id == "MIT":
        path = ROOT / "deploy/notices" / (key + ".txt")
        if path.is_symlink() or hashlib.sha256(path.read_bytes()).hexdigest() != MIT_NOTICES[key]:
            raise ValueError(f"Check upstream license for {key}")
        return "LICENSE-MIT", path
    if key in APACHE_NOTICES and license_id in {
        "Apache-2.0", "MIT OR Apache-2.0", "Apache-2.0 OR MIT", "MIT/Apache-2.0", "Apache-2.0/MIT",
    }:
        return "LICENSE-APACHE", ROOT / "LICENSE"
    raise ValueError(f"Review missing dependency notices for {key}")


def cargo_notices(package):
    if not (re.fullmatch(r"[a-zA-Z0-9_-]+", package["name"]) and
            re.fullmatch(r"[0-9][a-zA-Z0-9.+-]*", package["version"])):
        raise ValueError("Invalid dependency notice directory")
    base = Path(package["manifest_path"]).resolve().parent
    files = set()
    for entry in base.iterdir():
        name = entry.name.lower()
        if name in {"licenses", "licences"} and entry.is_dir():
            if not entry.resolve().is_relative_to(base):
                raise ValueError(f"notice directory outside package: {entry}")
            files.update(path for path in entry.rglob("*") if path.is_file())
        elif name.startswith(("license", "licence", "copyright", "copying", "notice")) and entry.is_file():
            files.add(entry)

    if package.get("license_file"):
        declared = base / package["license_file"]
        if not declared.is_file():
            raise ValueError(f"missing declared license file: {declared}")
        files.add(declared)

    if not files and package.get("source"):
        yield supplemental_notice(package)
    for path in sorted(files):
        if not path.resolve().is_relative_to(base):
            raise ValueError(f"notice file outside package: {path}")
        relative = path.relative_to(base)
        if ".." in relative.parts:
            raise ValueError(f"unsafe archive path for notice: {path}")
        yield relative.as_posix(), path
