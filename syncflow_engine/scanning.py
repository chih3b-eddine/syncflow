"""Directory scanning/indexing into a manifest.

Scanning is the reconciliation source of truth (plan §9): filesystem events
may hint that something changed, but a scan decides what is actually there.
Operating-system noise is ignored, and SyncFlow's own metadata directory is
never indexed as user data when scanning a library root.
"""

from __future__ import annotations

import os
from pathlib import Path

from .hashing import hash_file
from .models import FileEntry, Manifest
from .util import utc_now_iso

#: Names that are OS noise wherever they appear (plan §9).
IGNORED_NAMES = {".DS_Store", ".Spotlight-V100", ".Trashes", ".fseventsd"}

#: Metadata directory names at a scanned root that are never user data:
#: ``SyncFlow`` for a portable library (plan §6.2), ``.syncflow`` for the
#: metadata a plain (non-library) destination accumulates in this prototype.
ROOT_METADATA_DIRS = {"SyncFlow", ".syncflow"}


def is_ignored_name(name: str) -> bool:
    """True if ``name`` is OS noise (including AppleDouble ``._*`` files)."""
    return name in IGNORED_NAMES or name.startswith("._")


def scan_directory(root: Path) -> Manifest:
    """Index every regular file under ``root`` into a :class:`Manifest`.

    Relative paths use POSIX separators. Symlinks are not followed or
    indexed (a prototype limitation; the Rust engine must decide symlink
    semantics explicitly). Empty directories are not tracked.
    """
    root = Path(root)
    if not root.is_dir():
        raise NotADirectoryError(f"cannot scan {root}: not a directory")
    entries: dict[str, FileEntry] = {}
    for dirpath, dirnames, filenames in os.walk(root, followlinks=False):
        current = Path(dirpath)
        is_root = current == root
        # Prune ignored directories in-place so os.walk does not descend.
        dirnames[:] = sorted(
            name
            for name in dirnames
            if not is_ignored_name(name)
            and not (is_root and name in ROOT_METADATA_DIRS)
            and not (current / name).is_symlink()
        )
        for name in sorted(filenames):
            if is_ignored_name(name):
                continue
            file_path = current / name
            if file_path.is_symlink() or not file_path.is_file():
                continue
            stat = file_path.stat()
            rel = file_path.relative_to(root).as_posix()
            entries[rel] = FileEntry(
                path=rel,
                size=stat.st_size,
                mtime=stat.st_mtime,
                hash=hash_file(file_path),
            )
    return Manifest(root=str(root), entries=entries, scanned_at=utc_now_iso())
