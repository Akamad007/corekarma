"""Keep installer instructions in the same Markdown as the source guides."""

from pathlib import Path

from command_guide import reference
from desktop_kit import INSTALL_FILES as DESKTOP_FILES, MAX_INSTALL_FILE
from provider_kit import INSTALL_FILES as PROVIDER_FILES
from release_manifest import read_small


def installer_files(root: Path, *, provider: bool):
    """Yield the exact support files used for both packaging and release checks."""
    guides = kit_guides(root, provider=provider)
    names = [*sorted(PROVIDER_FILES), *guides] if provider else DESKTOP_FILES
    for name in names:
        payload = guides[name] if name in guides else read_small(root / name, MAX_INSTALL_FILE)
        if not 0 < len(payload) <= MAX_INSTALL_FILE:
            raise ValueError(f"Invalid installer file size: {name}")
        yield name, payload


def match_installer_files(extracted: Path, *, provider: bool):
    checkout = Path(__file__).resolve().parents[1]
    changed = [
        name for name, expected in installer_files(checkout, provider=provider)
        if read_small(extracted / name, MAX_INSTALL_FILE) != expected
    ]
    if changed:
        raise ValueError(
            f"Installer content differs from the release checkout: {', '.join(changed)}. "
            "Check the revision and LF line endings before rebuilding."
        )


def kit_guides(root: Path, *, provider: bool) -> dict[str, bytes]:
    desktop, linux = "DOCKER.md", "PROVIDER-DOCKER.md"
    local, remote = (linux, desktop) if provider else (desktop, linux)
    guides = {}
    for name in (local, remote):
        text = (root / name).read_text(encoding="utf-8")
        # Each kit retains the opposite peer's LAN recipe for two-host setup.
        before, lan, after = text.split("<!-- peer settings -->")
        if name == remote:
            kit = "desktop" if provider else "Linux provider"
            body = (
                "# Configure the other peer\n\n"
                f"Run these steps in the separate {kit} kit on the other machine. "
                f"Follow its installation guide first.\n\n"
                f"[Return to this installation]({local})\n\n{lan.strip()}"
            )
        else:
            # Verification, source builds and qualification evidence live in the checkout.
            parts = (before + lan + after).split("<!-- checkout only -->")
            if len(parts) < 3 or len(parts) % 2 == 0:
                raise ValueError(f"Missing or unmatched checkout markers in {name}")
            body = "\n\n".join(part.strip() for part in parts[::2] if part.strip())
            commands = reference(root, provider=provider, consumer=not provider, docker=True)
            nav, details = commands.split("\n\n", 1)
            title, instructions = body.split("\n\n", 1)
            body = f"{title}\n\n{nav}\n\n{instructions}\n\n{details}"
        guides[name] = (body + "\n").encode()
    if provider:
        guides["README.md"] = (root / "deploy/provider-README.md").read_bytes()
    return guides
