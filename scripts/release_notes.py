#!/usr/bin/env python3
"""Check a release tag against the workspace version and print its changelog section.

Usage: scripts/release_notes.py TAG

Exits non-zero unless TAG is "v" followed by the version in the root Cargo.toml
and CHANGELOG.md has a non-empty "## <version>" section. On success, prints that
section's body, which the release workflow uses as the release notes.
"""

import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def changelog_section(changelog: str, version: str) -> str:
    section = re.search(
        rf"^## {re.escape(version)}(?:[ \t][^\n]*)?$(.*?)(?=^## |\Z)", changelog, re.M | re.S
    )
    return section.group(1).strip() if section else ""


def release_notes(tag: str) -> str:
    with open(ROOT / "Cargo.toml", "rb") as f:
        version = tomllib.load(f)["workspace"]["package"]["version"]
    if tag != f"v{version}":
        raise SystemExit(
            f"error: tag {tag!r} does not match the workspace version; expected 'v{version}'"
        )
    notes = changelog_section((ROOT / "CHANGELOG.md").read_text(), version)
    if not notes:
        raise SystemExit(f"error: CHANGELOG.md has no '## {version}' section with notes")
    return notes


def main() -> None:
    if len(sys.argv) != 2:
        raise SystemExit("usage: scripts/release_notes.py TAG")
    print(release_notes(sys.argv[1]))


if __name__ == "__main__":
    main()
