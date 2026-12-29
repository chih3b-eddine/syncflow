#!/usr/bin/env python3
"""Print release notes: the commits since the previous tag."""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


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
    print(commit_log(version))
    print("\n---\n")
    print("- `-python-macos-arm64.tar.gz`: command line; extract and run "
          "`./syncflow` (needs Python 3.11+)\n"
          "- `-macos-arm64-unsigned.tar.gz`: macOS app, unsigned\n"
          "- `-android-arm64.apk`: Android app; `-debug` means it is not "
          "signed with a release key\n"
          "- `SHA256SUMS`: checksums of the files above")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
