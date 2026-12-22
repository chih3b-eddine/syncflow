"""Conflict listing and resolution actions (plan §10).

A sync conflict keeps the destination version at the original path and saves
the incoming (source) version beside it as
``<stem>.syncflow-conflict-<stamp><suffix>``. Resolution is an explicit user
action, recorded in history:

- ``keep-both``: rename the conflict copy to ``<stem> (kept copy)<suffix>``.
- ``keep-source``: the conflict copy becomes the file; the previous
  destination version is preserved in ``versions/``.
- ``keep-destination``: the conflict copy moves to ``trash/`` (recoverable).

Nothing is hard-deleted by any resolution.
"""

from __future__ import annotations

import re
import shutil
import uuid
from dataclasses import dataclass
from pathlib import Path, PurePosixPath
from typing import Any

from .endpoints import LocalDirectoryEndpoint
from .scanning import scan_directory
from .transfer import preserve_file
from .util import timestamp_slug, utc_now_iso, write_json_atomic

KEEP_BOTH = "keep-both"
KEEP_SOURCE = "keep-source"
KEEP_DESTINATION = "keep-destination"
RESOLUTIONS = (KEEP_BOTH, KEEP_SOURCE, KEEP_DESTINATION)

_CONFLICT_RE = re.compile(
    r"^(?P<stem>.+)\.syncflow-conflict-(?P<stamp>[^./]+)(?P<suffix>\.[^./]+)?$"
)


@dataclass(frozen=True)
class Conflict:
    """An unresolved conflict copy found in a destination tree."""

    original_path: str   # relative path of the destination version
    conflict_copy: str   # relative path of the preserved source version
    stamp: str


def parse_conflict_name(relative_path: str) -> Conflict | None:
    """Parse a conflict-copy relative path, or return None."""
    rel = PurePosixPath(relative_path)
    match = _CONFLICT_RE.match(rel.name)
    if not match:
        return None
    original_name = match.group("stem") + (match.group("suffix") or "")
    original = (rel.parent / original_name).as_posix()
    return Conflict(
        original_path=original,
        conflict_copy=relative_path,
        stamp=match.group("stamp"),
    )


def list_conflicts(directory: Path) -> list[Conflict]:
    """Find unresolved conflict copies under a destination/library root."""
    manifest = scan_directory(Path(directory))
    conflicts = []
    for path in sorted(manifest.entries):
        parsed = parse_conflict_name(path)
        if parsed is not None:
            conflicts.append(parsed)
    return conflicts


def resolve_conflict(
    directory: Path, conflict_copy: str, resolution: str
) -> dict[str, Any]:
    """Apply a resolution to one conflict copy and record it in history."""
    if resolution not in RESOLUTIONS:
        raise ValueError(
            f"unknown resolution {resolution!r}; expected one of {RESOLUTIONS}"
        )
    parsed = parse_conflict_name(conflict_copy)
    if parsed is None:
        raise ValueError(f"not a SyncFlow conflict copy: {conflict_copy!r}")
    endpoint = LocalDirectoryEndpoint(Path(directory))
    metadata = endpoint.metadata_root
    stamp = f"{timestamp_slug()}-{uuid.uuid4().hex[:8]}"
    copy_path = endpoint.resolve(parsed.conflict_copy)
    original_path = endpoint.resolve(parsed.original_path)
    if not copy_path.is_file():
        raise FileNotFoundError(f"conflict copy not found: {copy_path}")

    preserved: str | None = None
    resulting_path: str
    if resolution == KEEP_BOTH:
        rel = PurePosixPath(parsed.original_path)
        kept_rel = rel.with_name(f"{rel.stem} (kept copy){rel.suffix}")
        kept_path = endpoint.resolve(kept_rel.as_posix())
        counter = 2
        while kept_path.exists():
            kept_rel = rel.with_name(
                f"{rel.stem} (kept copy {counter}){rel.suffix}"
            )
            kept_path = endpoint.resolve(kept_rel.as_posix())
            counter += 1
        shutil.move(str(copy_path), str(kept_path))
        resulting_path = kept_rel.as_posix()
    elif resolution == KEEP_SOURCE:
        if original_path.is_file():
            preserved = str(
                preserve_file(
                    original_path,
                    metadata / "versions" / stamp,
                    parsed.original_path,
                )
            )
        original_path.parent.mkdir(parents=True, exist_ok=True)
        shutil.move(str(copy_path), str(original_path))
        resulting_path = parsed.original_path
    else:  # KEEP_DESTINATION
        preserved = str(
            preserve_file(
                copy_path, metadata / "trash" / stamp, parsed.conflict_copy
            )
        )
        resulting_path = parsed.original_path

    record = {
        "transaction_id": str(uuid.uuid4()),
        "mode": "conflict-resolution",
        "source": str(endpoint.root),
        "destination": str(endpoint.root),
        "started_at": utc_now_iso(),
        "finished_at": utc_now_iso(),
        "success": True,
        "counts": {"applied": 1, "unchanged": 0, "conflict": 0,
                   "failed": 0, "cancelled": 0},
        "checkpoint_updated": False,
        "resolution": resolution,
        "original_path": parsed.original_path,
        "conflict_copy": parsed.conflict_copy,
        "resulting_path": resulting_path,
        "preserved_path": preserved,
        "actions": [],
    }
    history_path = metadata / "history" / f"{stamp}.json"
    write_json_atomic(history_path, record)
    record["history_path"] = str(history_path)
    return record
