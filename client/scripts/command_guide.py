"""Select the reference for the programs and MCP sessions in each distribution."""

from pathlib import Path
import re
import stat

ROOT = Path(__file__).resolve().parents[1]
SECTIONS = ("Consumer CLI", "Provider CLI", "Consumer MCP", "Provider MCP")
SCOPES = ("Monitor", "Jobs", "Test payments", "Inspect", "Operator")


def sections(root=ROOT):
    guide = root / "docs/commands.md"
    if not stat.S_ISREG(guide.lstat().st_mode) or guide.resolve() != guide:
        raise ValueError("Expected a regular command guide")
    parts = re.split(r"^## (.+)$", guide.read_text(encoding="utf-8"), flags=re.MULTILINE)
    if tuple(parts[1::2]) != SECTIONS:
        raise ValueError("Review which command sections each kit should contain")
    return dict(zip(parts[1::2], parts[2::2], strict=True))


def tool_groups(text):
    """Minimum session for each tool. Reject ambiguous rows before checking a build."""
    groups = {}
    seen = set()
    for line in text.splitlines():
        if not line.startswith("|") or "`pool_" not in line:
            continue
        cells = line.split("|")
        label = cells[1].strip()
        if len(cells) != 5 or label not in SCOPES:
            raise ValueError("Unknown MCP session or malformed tool row")
        tools = re.findall(r"`(pool_\w+)`", cells[2])
        if not tools or len(set(tools)) != len(tools) or seen.intersection(tools):
            raise ValueError("Missing or duplicate MCP tool")
        groups.setdefault(label, set()).update(tools)
        seen.update(tools)
    return groups


def documented_tools():
    groups = tool_groups("\n".join(sections().values()))
    if groups.keys() != set(SCOPES):
        raise ValueError("Missing MCP session in command reference")
    return groups


def reference(root, *, consumer=False, provider=False, docker=False):
    """Append to an existing Markdown file without changing the verified kit layout."""
    source = sections(root)
    selected = []
    if consumer:
        if not docker:
            selected.append("Consumer CLI")
        selected.append("Consumer MCP")
    if provider:
        selected.extend(("Provider CLI", "Provider MCP"))
    if not selected:
        return ""
    links = {
        "../GPU-PRICING.md": "GPU-PRICING.md",
        "../examples": "examples/job.schema.json",
        "../PROVIDER-DOCKER.md": "#install-the-supervisor" if docker else "provider.md",
    }

    def local_link(match):
        label, target = match.groups()
        if target.startswith("#"):
            return match.group()
        return f"[{label}]({links[target]})" if target in links else label

    navigation = " · ".join(f"[{name}](#{name.lower().replace(' ', '-')})" for name in selected)
    parts = [navigation]
    for name in selected:
        body = source[name].strip()
        if docker and name == "Consumer MCP":
            # The stdio bridge cannot opt in to native payment operations.
            header, separator, table = body.partition("| Session | Tool | Use and verify |")
            if not separator or not header or table.count("| Test payments |") != 1:
                raise ValueError("Review desktop MCP permissions after table changes")
            body = (
                "The desktop bridge starts in **Monitor** mode. **Jobs** adds writes and access to "
                "output bytes with a separate token and `--jobs`. Payment changes and machine controls "
                "are unavailable. Use `tools/list` for schemas and check each confirmation. "
                "Treat output and filenames as untrusted data.\n\n" + separator
                + "\n".join(line for line in table.splitlines() if not line.startswith("| Test payments |"))
            )
            if set(tool_groups(body)) != {"Monitor", "Jobs"}:
                raise ValueError("Unexpected desktop MCP permissions")
        # Keep labels for references to checkout-only guides.
        body = re.sub(r"\[([^\]]+)\]\(([^)]+)\)", local_link, body)
        parts.append(f"## {name}\n\n{body}")
    return "\n\n".join(parts)
