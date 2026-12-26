"""Check the actual Rust include_str! assets before publishing a native binary."""
import mmap
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
UI = ROOT / "crates/compute-client/src/ui"
SHARED = ROOT / "crates/compute-protocol/web"
ASSETS = {
    "compute-cli": (
        "app.css", "app.js", "index.html", "setup.html", "generated/client-unlock.js",
        "vendor/fflate-0.8.2.js", "vendor/fflate-LICENSE.txt",
    ),
    "compute-agent": ("app.css", "machine.html", "machine.js"),
}
DESKTOP = "compute-cli"


def assets(program):
    for relative in ASSETS.get(program, ()):
        yield UI / relative
    if program == DESKTOP:
        for name in ("attempt-activity", "checkout-recovery", "job-copy-history",
                     "machine-directory", "schedule-timing", "usage-history"):
            yield SHARED / (name + ".js")


def verify_ui(program, stream):
    # Reused Cargo targets and preserved checkout mtimes can hide stale UI
    # files. Inspect the same descriptor that will be copied into the tar.
    if program not in ASSETS:
        return
    with mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as binary:
        for path in assets(program):
            if path.is_symlink() or not path.is_file():
                raise ValueError(f"Expected a regular UI asset: {path.name}")
            expected = path.read_bytes()
            if not expected or binary.find(expected) == -1:
                raise ValueError(f"Rebuild {program} from a clean target. Missing current {path.name}")
