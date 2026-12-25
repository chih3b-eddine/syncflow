#!/usr/bin/env python3
"""Print release notes for a version (used by .github/workflows/release.yml).

Prefers the matching ``## [x.y.z]`` section of CHANGELOG.md; falls back
to commit subjects since the previous ``v*`` tag (or all history).
Usage: python3 scripts/release-notes.py [version]   # default: VERSION
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def changelog_section(version: str) -> str | None:
    changelog = ROOT / "CHANGELOG.md"
    if not changelog.is_file():
        return None
    text = changelog.read_text(encoding="utf-8")
    match = re.search(
        rf"^## \[{re.escape(version)}\][^\n]*\n(.*?)(?=^## \[|\Z)",
        text, flags=re.MULTILINE | re.DOTALL,
    )
    if match and match.group(1).strip():
        return match.group(1).strip()
    return None


def commit_log(version: str) -> str:
    def git(*args: str) -> str:
        result = subprocess.run(
            ["git", *args], cwd=ROOT, capture_output=True, text=True)
        return result.stdout.strip() if result.returncode == 0 else ""

    tags = [t for t in git("tag", "--list", "v*", "--sort=-v:refname")
            .splitlines() if t != f"v{version}"]
    rev_range = f"{tags[0]}..HEAD" if tags else "HEAD"
    log = git("log", rev_range, "--pretty=format:- %s")
    return log or "- (no changes recorded)"


def main(argv: list[str]) -> int:
    version = (argv[1] if len(argv) > 1 else
               (ROOT / "VERSION").read_text(encoding="utf-8").strip())
    version = version.lstrip("v")
    print(f"## SyncFlow {version}\n")
    print(changelog_section(version) or commit_log(version))
    print("\n---\n")
    print("Artifacts: Python CLI tarball for macOS arm64 "
          "(`-python-macos-arm64.tar.gz`; thin wrapper bundling the "
          "Rust engine's native library — extract and run "
          "`./syncflow`), and an **unsigned** macOS arm64 app build "
          "(see `docs/releasing.md`), and an Android arm64 APK (a `-debug` "
          "suffix means it is not signed with a release key). Verify "
          "downloads against `SHA256SUMS`.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
