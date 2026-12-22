"""Duplicate and name-collision detection (plan §10).

SyncFlow distinguishes these cases because they need different user actions:

- **Exact duplicate** — content hashes match; safe to review for cleanup.
- **Name collision** — same filename, different content; *not* duplicates,
  and deleting one would lose data.
"""

from __future__ import annotations

from collections import defaultdict
from dataclasses import dataclass
from pathlib import PurePosixPath

from .models import Manifest


@dataclass(frozen=True)
class DuplicateGroup:
    """Files with identical content (same hash and size)."""

    hash: str
    size: int
    paths: tuple[str, ...]


@dataclass(frozen=True)
class NameCollision:
    """Files sharing a filename but holding different content."""

    name: str
    paths: tuple[str, ...]
    hashes: tuple[str, ...]


def find_exact_duplicates(manifest: Manifest) -> list[DuplicateGroup]:
    """Group manifest entries whose content hash matches another entry."""
    by_hash: dict[str, list[str]] = defaultdict(list)
    sizes: dict[str, int] = {}
    for entry in manifest.entries.values():
        by_hash[entry.hash].append(entry.path)
        sizes[entry.hash] = entry.size
    groups = [
        DuplicateGroup(hash=h, size=sizes[h], paths=tuple(sorted(paths)))
        for h, paths in by_hash.items()
        if len(paths) > 1
    ]
    return sorted(groups, key=lambda g: g.paths)


def find_name_collisions(manifest: Manifest) -> list[NameCollision]:
    """Find basenames used by multiple files with *different* content."""
    by_name: dict[str, list[tuple[str, str]]] = defaultdict(list)
    for entry in manifest.entries.values():
        by_name[PurePosixPath(entry.path).name].append((entry.path, entry.hash))
    collisions = []
    for name, items in by_name.items():
        hashes = {h for _, h in items}
        if len(items) > 1 and len(hashes) > 1:
            collisions.append(
                NameCollision(
                    name=name,
                    paths=tuple(sorted(p for p, _ in items)),
                    hashes=tuple(sorted(hashes)),
                )
            )
    return sorted(collisions, key=lambda c: c.name)
