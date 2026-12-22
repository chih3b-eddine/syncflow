"""Search/filter over a manifest (plan §3.2: filter and search indexed content)."""

from __future__ import annotations

from pathlib import Path, PurePosixPath
from typing import Optional

from .models import FileEntry, Manifest
from .scanning import scan_directory


def search_manifest(
    manifest: Manifest,
    query: Optional[str] = None,
    extension: Optional[str] = None,
    min_size: Optional[int] = None,
    max_size: Optional[int] = None,
    modified_after: Optional[float] = None,
    modified_before: Optional[float] = None,
) -> list[FileEntry]:
    """Filter manifest entries. ``query`` is a case-insensitive substring
    match on the relative path; ``extension`` matches with or without dot."""
    results = []
    ext = extension.lower().lstrip(".") if extension else None
    needle = query.lower() if query else None
    for entry in manifest.entries.values():
        if needle and needle not in entry.path.lower():
            continue
        if ext and PurePosixPath(entry.path).suffix.lower().lstrip(".") != ext:
            continue
        if min_size is not None and entry.size < min_size:
            continue
        if max_size is not None and entry.size > max_size:
            continue
        if modified_after is not None and entry.mtime < modified_after:
            continue
        if modified_before is not None and entry.mtime > modified_before:
            continue
        results.append(entry)
    return sorted(results, key=lambda e: e.path)


def search_directory(directory: Path, **filters) -> list[FileEntry]:
    """Scan ``directory`` and search its manifest in one call."""
    return search_manifest(scan_directory(Path(directory)), **filters)
