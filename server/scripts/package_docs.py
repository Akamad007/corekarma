"""Prepare coordinator guides and the private EC2 deployment kit."""
import os
from pathlib import Path
import re
import stat


AWS_FILES = (
    "README.md",
    "access.example.json",
    "check_cli.py",
    "cloudwatch.conf",
    "cloudwatch.example.json",
    "cloudwatch.logrotate",
    "corekarma@.service",
    "ec2.example.json",
    "instance-policy.example.json",
    "launch.py",
    "plan.py",
    "serve.conf",
    "test_launch.py",
    "test_plan.py",
)


def _read_regular(path: Path, *, directory=None) -> bytes:
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW, dir_fd=directory)
    with os.fdopen(fd, "rb") as source:
        if not stat.S_ISREG(os.fstat(source.fileno()).st_mode):
            raise ValueError(f"Expected a regular release file: {path.name}")
        return source.read()


def aws_kit(root: Path) -> dict[str, bytes]:
    """Include reviewed files only. Never walk an operator's staging directory."""
    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
    deploy = os.open(root / "deploy", flags)
    try:
        aws = os.open("aws", flags, dir_fd=deploy)
    finally:
        os.close(deploy)
    try:
        return {
            f"deploy/aws/{name}": _read_regular(Path(name), directory=aws)
            for name in AWS_FILES
        }
    finally:
        os.close(aws)


def native_guides(root: Path) -> dict[str, bytes]:
    """Rebase links from deploy/native to the root of the binary archive."""
    return {
        name: _read_regular(root / "deploy/native" / name).replace(b"](../../", b"](")
        for name in ("README.md", "FEATURES.md", "AGENTS.md")
    }


def operations(root: Path) -> bytes:
    """Leave checkout and Docker-specific runbooks in the source distribution."""
    text = _read_regular(root / "docs/operations.md")
    start = b"\n## Network and storage\n"
    end = b"\n## PostgreSQL index maintenance\n"
    if text.count(start) != 1 or text.count(end) != 1 or text.index(start) >= text.index(end):
        raise ValueError("Review the native operations guide after heading changes")
    return with_commands(root, text[:text.index(start)] + text[text.index(end):], docker=False)


def external_postgres(root: Path) -> bytes:
    """Keep the database grants in sync without shipping native service commands."""
    guide = _read_regular(root / "docs/external-postgres.md").decode("utf-8")
    operations_text = _read_regular(root / "docs/operations.md").decode("utf-8")
    section = "### Separate runtime login\n"
    _, start, tail = operations_text.partition(section)
    roles, end, _ = tail.partition("### Grant access with the native server\n")
    if not start or not end or "REVOKE TEMPORARY" not in roles or "GRANT USAGE" not in roles:
        raise ValueError("Review the external PostgreSQL role requirements after heading changes")
    guide = guide.replace("(container-bundle.md)", "(INSTALL.md)").replace(
        "(operations.md#separate-runtime-login)", "(#separate-runtime-login)")
    guide = re.sub(r"\[([^\]]+)\]\((?:operations\.md|logging\.md|\.\./deploy/aws/README\.md)[^)]*\)", r"\1", guide)
    return f"{guide.rstrip()}\n\n## Separate runtime login\n{roles.rstrip()}\n".encode("utf-8")


def with_commands(root: Path, guide: bytes, *, docker: bool) -> bytes:
    """Put the operator tables in the installed runbook, with only in-kit links."""
    source = _read_regular(root / "docs/commands.md").decode("utf-8")
    _, start, tail = source.partition("## Start and maintain the pool\n")
    tables, end, _ = tail.partition("## Follow a change through the system\n")
    if not start or not end or "### Token scopes" not in tables or "## Provider trust" not in tables:
        raise ValueError("Review the packaged operator reference after heading changes")
    if docker:
        available = {"docker-rollback.md", "external-postgres.md"}
        usage = (
            "For bundled PostgreSQL, run `compose exec -T server compute-server COMMAND --help` with the "
            "[local Compose function](#select-the-local-engine). The launcher manages setup and migrations. "
            "For [external PostgreSQL](external-postgres.md), use `pool exec -T server compute-server COMMAND --help` "
            "and follow the owner migration steps in that guide. Both services use the restricted login at runtime. "
            "Never grant it the maintenance role."
        )
    else:
        available = {"operations.md", "billing.md", "console.md"}
        usage = (
            "Use `./bin/compute-server COMMAND --help` in the extracted directory. "
            "Use this installation's private database connection and the role required for the operation. "
            "The separate Docker kit manages `container-migrate`."
        )

    def link(match):
        return match.group() if match[2].partition("#")[0] in available else match[1]

    body = re.sub(r"\[([^\]]+)\]\(([^)]+)\)", link, start + tables)
    title, sep, instructions = guide.decode("utf-8").partition("\n\n")
    if not sep or not title.startswith("# "):
        raise ValueError("Expected a runbook title")
    return (
        f"{title}\n\n[Operator commands and token scopes](#operator-commands)\n\n{instructions.rstrip()}\n\n"
        f"## Operator commands\n\n{usage} Keep secrets out of arguments, logs and tickets.\n\n{body.rstrip()}\n"
    ).encode("utf-8")
