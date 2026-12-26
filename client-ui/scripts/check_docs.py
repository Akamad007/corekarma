"""Offline checks for the Markdown subset used by CoreKarma guides.

Keep this file identical across the four independent repositories. The Rust
package tests use the same link resolver with an archive-only file map.
"""

from html import unescape
from pathlib import Path
import posixpath
import re
import subprocess
from urllib.parse import unquote, urlsplit


def _prose(markdown):
    fence = None
    for line in markdown.splitlines():
        stripped = line.lstrip()
        if fence:
            if stripped.startswith(fence) and not stripped.rstrip().strip(fence[0]):
                fence = None
        elif marker := re.match(r"`{3,}|~{3,}", stripped):
            fence = marker[0]
        else:
            yield line


def _anchors(lines):
    names = set()
    for line in lines:
        if match := re.match(r"^ {0,3}#{1,6}\s+(.+)", line):
            label = re.sub(r"[^\w -]", "", match[1].lower()).strip().replace(" ", "-")
            name, index = label, 0
            while name in names:
                index += 1
                name = f"{label}-{index}"
            names.add(name)
    return names


def _links(lines):
    for line in lines:
        prose = re.sub(r"`[^`]*`", "", line)
        yield from re.findall(
            r"(?:\]\(\s*|^ {0,3}\[[^\]]+\]:\s*)(<[^>]+>|[^)\s]+)", prose
        )


def check_links(files, docs, context):
    """Resolve local links against the supplied file names, without filesystem fallback."""
    anchors = {name: _anchors(lines) for name, lines in docs.items()}
    errors = []
    for source, lines in docs.items():
        for href in _links(lines):
            link = urlsplit(href.strip("<>"))
            if link.scheme in {"https", "http", "mailto"}:
                continue
            path = unquote(link.path)
            target = (
                posixpath.normpath(posixpath.join(posixpath.dirname(source), path))
                if path
                else source
            )
            if (
                link.scheme
                or link.netloc
                or target not in files
                or link.fragment
                and unquote(link.fragment) not in anchors.get(target, ())
            ):
                errors.append(f"{source} -> {href}")
    if errors:
        raise ValueError(f"Broken {context} documentation links:\n" + "\n".join(errors))


# Read only public entry points. The source layouts here follow rustfmt and
# the two UI navigation templates. Reject an empty match after a refactor.
ENTRY_POINTS = {
    "crates/compute-client/src/bin/compute-cli.rs": "Consumer CLI",
    "crates/compute-client/src/bin/compute-agent.rs": "Provider CLI",
    "crates/compute-server/src/control.rs": "Operator CLI",
}
MCP = "crates/compute-client/src/mcp.rs"
NAV = ("web/index.html", "web/machine.html", "web/workspace.js")


def _compare(label, expected, actual):
    if not expected:
        raise ValueError(f"Could not read {label} declarations")
    if expected != actual:
        raise ValueError(
            f"Update docs/commands.md for {label}. "
            f"Missing {sorted(expected - actual)}, stale {sorted(actual - expected)}"
        )


def check_inventory(files, docs):
    """Match published names to the guide, including commands in optional builds."""
    sections = {}
    section = "Operator CLI"
    commands = False
    for line in docs.get("docs/commands.md", []):
        if line.startswith("## ") and line[3:] in (
            "Consumer CLI",
            "Provider CLI",
            "Consumer MCP",
            "Provider MCP",
        ):
            section = line[3:]
        if not line.startswith("|"):
            commands = False
            continue
        if line.startswith(("| Command |", "| Session | Tool |")):
            commands = True
        if not commands:
            continue
        cells = line.split("|")
        if (
            len(cells) != 5
            or cells[0].strip()
            or not all(c.strip() for c in cells[1:4])
        ):
            continue
        names = cells[2] if section.endswith("MCP") else cells[1]
        sections.setdefault(section, set()).update(
            re.findall(r"`([a-z0-9_-]+)`", names)
        )

    for path, label in ENTRY_POINTS.items():
        if path not in files:
            continue
        body = files[path].partition("enum Cmd {")[2].partition("\n}")[0]
        names = re.findall(r"^    ([A-Z]\w*)\s*[,{]", body, re.M)
        commands = {re.sub(r"(?<!^)(?=[A-Z])", "-", n).lower() for n in names}
        _compare(label, commands, sections.get(label, set()))

    if MCP in files:
        body = files[MCP].partition("fn tools(")[2].partition("entries.retain")[0]
        tools = re.findall(r'tool::<[^()]+>\(\s*"(pool_\w+)"', body)
        if len(tools) != body.count("tool::<"):
            raise ValueError("Check MCP registration syntax")
        provider = {t for t in tools if t.startswith("pool_machine_")}
        _compare("Provider MCP", provider, sections.get("Provider MCP", set()))
        _compare(
            "Consumer MCP", set(tools) - provider, sections.get("Consumer MCP", set())
        )

    features = " ".join(docs["FEATURES.md"])
    for path in NAV:
        if path not in files:
            continue
        if path.endswith(".js"):
            pages = files[path].partition("const pages = {")[2].partition("};")[0]
            labels = re.findall(r':\s*"([^"]+)"', pages)
        else:
            labels = re.findall(
                r'<button\b[^>]*\bdata-(?:admin-page|view|machine)="[^"]+"[^>]*>([^<]+)</button>',
                files[path],
            )
        if not labels:
            raise ValueError(f"Check navigation declarations in {path}")
        for label in labels:
            if unescape(label).strip() not in features:
                raise ValueError(f"Document {label} from {path} in FEATURES.md")

    cases = re.findall(
        r"^- \*\*([A-Z]+-[\w-]+) ", "\n".join(docs.get("docs/use-cases.md", [])), re.M
    )
    if len(cases) != len(set(cases)):
        raise ValueError("Duplicate workflow ID in docs/use-cases.md")


def check_source(files):
    docs = {
        name: list(_prose(text))
        for name, text in files.items()
        if text is not None and name.endswith(".md")
    }
    for name in ("README.md", "AGENTS.md", "FEATURES.md"):
        if not any(line.strip() for line in docs.get(name, ())):
            raise ValueError(f"Missing or empty {name}")
    for name, target in (
        ("README.md", "FEATURES.md"),
        ("README.md", "AGENTS.md"),
        ("AGENTS.md", "FEATURES.md"),
        ("AGENTS.md", "README.md"),
    ):
        if not any(urlsplit(href).path == target for href in _links(docs[name])):
            raise ValueError(f"{name} needs a link to {target}")
    readme = docs["README.md"]
    if not any(
        line in readme
        for line in ("## Start here", "## Open the console", "## Open the desktop")
    ):
        raise ValueError("README.md needs installation steps")
    if "## Features" not in readme:
        raise ValueError("README.md needs a Features section")
    features = readme[readme.index("## Features") + 1 :]
    end = next(
        (i for i, line in enumerate(features) if line.startswith("## ")), len(features)
    )
    if not any(line.startswith(("- ", "| ")) for line in features[:end]):
        raise ValueError("README.md needs a feature list")
    check_inventory(files, docs)
    paths = set(files)
    for name in files:
        paths.update(parent.as_posix() for parent in Path(name).parents)
    check_links(paths, docs, "checkout")
    return len(docs)


def checkout(root):
    paths = (
        subprocess.check_output(
            ["git", "ls-files", "--cached", "--others", "--exclude-standard", "-z"],
            cwd=root,
        )
        .decode()
        .split("\0")
    )
    files = {}
    for name in paths:
        path = root / name
        if not name or not path.is_file() or path.resolve() != path:
            continue
        # Packaging templates contain links relative to the assembled archive.
        guide = name.endswith(".md") and not name.startswith(
            ("vendor/", "deploy/native/", "evidence/")
        )
        read = guide or name in ENTRY_POINTS or name == MCP or name in NAV
        files[name] = path.read_text(encoding="utf-8") if read else None
    return files


if __name__ == "__main__":
    try:
        count = check_source(checkout(Path(__file__).resolve().parents[1]))
    except ValueError as error:
        raise SystemExit(str(error)) from error
    print(
        f"Checked {count} Markdown files, installation entry points and feature links"
    )
