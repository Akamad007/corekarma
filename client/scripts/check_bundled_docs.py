"""Check relative links against a release's own files, never the checkout."""

from pathlib import PurePosixPath
import tarfile

from check_docs import _prose, check_links


def _project_doc(name):
    return name.lower().endswith(".md") and not name.startswith(
        ("notices/", "evidence/")
    )


def check_file_links(files: dict[str, str]) -> None:
    """Use archive-relative names and Markdown text (other file values may be empty)."""
    docs = {
        name: list(_prose(text)) for name, text in files.items() if _project_doc(name)
    }
    if not docs:
        raise ValueError("Bundle contains no Markdown documentation")
    check_links(files, docs, "bundled")


def check_bundled_docs(archive: tarfile.TarFile, prefix: str = "") -> None:
    """Only inspect regular files underneath the expected package root."""
    files = {}
    for entry in archive:
        if not entry.isfile() or not entry.name.startswith(prefix):
            continue
        name = entry.name.removeprefix(prefix)
        if name in files or ".." in PurePosixPath(name).parts or name.startswith("/"):
            raise ValueError(f"Unexpected archive member: {name}")
        files[name] = ""
        if _project_doc(name):
            files[name] = archive.extractfile(entry).read().decode("utf-8")
    check_file_links(files)
