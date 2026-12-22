"""Sync planning: classify every path before touching anything.

Planning is a pure function of (source manifest, destination manifest, mode,
last checkpoint). The checkpoint is the manifest of the last *verified*
successful sync for the relationship; it is what lets two-way mode tell
"changed on one side" apart from "changed on both sides" (a conflict).

Mode semantics (plan §4):

- **Backup** (send-only): source wins; a destination-only file is kept,
  never deleted, even if it disappeared from the source.
- **Mirror**: destination reflects source; destination-only files are
  deleted (execution moves them to trash, never hard-deletes).
- **Two-way**: changes flow both directions; deletions propagate; a path
  changed on both sides since the checkpoint — or deleted on one side and
  modified on the other — is a conflict, never silently resolved.
"""

from __future__ import annotations

from typing import Optional

from .models import (
    ADD,
    CONFLICT,
    DELETE,
    DELETE_DEST,
    DELETE_SOURCE,
    DEST_TO_SOURCE,
    SOURCE_TO_DEST,
    UNCHANGED,
    UPDATE,
    FileEntry,
    Manifest,
    PlanAction,
    SyncMode,
    SyncPlan,
)


def build_plan(
    source: Manifest,
    destination: Manifest,
    mode: SyncMode,
    checkpoint: Optional[dict[str, FileEntry]] = None,
) -> SyncPlan:
    """Classify every path in source/destination/checkpoint for ``mode``."""
    checkpoint = checkpoint or {}
    actions: list[PlanAction] = []
    paths = sorted(set(source.entries) | set(destination.entries) | set(checkpoint))
    for path in paths:
        src = source.entries.get(path)
        dst = destination.entries.get(path)
        base = checkpoint.get(path)
        if mode is SyncMode.BACKUP:
            action = _plan_backup(path, src, dst)
        elif mode is SyncMode.MIRROR:
            action = _plan_mirror(path, src, dst)
        else:
            action = _plan_two_way(path, src, dst, base)
        if action is not None:
            actions.append(action)
    return SyncPlan(
        mode=mode,
        source_root=source.root,
        dest_root=destination.root,
        actions=actions,
    )


def _plan_backup(
    path: str, src: Optional[FileEntry], dst: Optional[FileEntry]
) -> Optional[PlanAction]:
    if src is not None and dst is None:
        return PlanAction(ADD, path, SOURCE_TO_DEST, "new in source", src, dst)
    if src is not None and dst is not None:
        if src.hash == dst.hash:
            return PlanAction(UNCHANGED, path, SOURCE_TO_DEST, "identical", src, dst)
        return PlanAction(
            UPDATE, path, SOURCE_TO_DEST,
            "source differs; overwritten destination copy is preserved in versions",
            src, dst,
        )
    if dst is not None:
        # The defining backup rule: deletions never propagate.
        return PlanAction(
            UNCHANGED, path, None,
            "destination-only; backup mode never deletes destination copies",
            src, dst,
        )
    return None


def _plan_mirror(
    path: str, src: Optional[FileEntry], dst: Optional[FileEntry]
) -> Optional[PlanAction]:
    if src is not None and dst is None:
        return PlanAction(ADD, path, SOURCE_TO_DEST, "new in source", src, dst)
    if src is not None and dst is not None:
        if src.hash == dst.hash:
            return PlanAction(UNCHANGED, path, SOURCE_TO_DEST, "identical", src, dst)
        return PlanAction(
            UPDATE, path, SOURCE_TO_DEST,
            "source differs; overwritten destination copy is preserved in versions",
            src, dst,
        )
    if dst is not None:
        return PlanAction(
            DELETE, path, DELETE_DEST,
            "not in source; mirror removes it from destination (moved to trash)",
            src, dst,
        )
    return None


def _plan_two_way(
    path: str,
    src: Optional[FileEntry],
    dst: Optional[FileEntry],
    base: Optional[FileEntry],
) -> Optional[PlanAction]:
    if src is not None and dst is not None:
        if src.hash == dst.hash:
            return PlanAction(UNCHANGED, path, SOURCE_TO_DEST, "identical", src, dst)
        if base is not None and src.hash == base.hash:
            return PlanAction(
                UPDATE, path, DEST_TO_SOURCE,
                "changed on destination only since checkpoint", src, dst,
            )
        if base is not None and dst.hash == base.hash:
            return PlanAction(
                UPDATE, path, SOURCE_TO_DEST,
                "changed on source only since checkpoint", src, dst,
            )
        reason = (
            "changed on both sides since checkpoint"
            if base is not None
            else "added independently on both sides with different content"
        )
        return PlanAction(CONFLICT, path, None, reason, src, dst)
    if src is not None and dst is None:
        if base is None:
            return PlanAction(ADD, path, SOURCE_TO_DEST, "new in source", src, dst)
        if src.hash == base.hash:
            return PlanAction(
                DELETE, path, DELETE_SOURCE,
                "deleted on destination since checkpoint; propagating deletion "
                "(moved to trash)",
                src, dst,
            )
        return PlanAction(
            CONFLICT, path, None,
            "deleted on destination but modified on source since checkpoint",
            src, dst,
        )
    if dst is not None and src is None:
        if base is None:
            return PlanAction(ADD, path, DEST_TO_SOURCE, "new in destination", src, dst)
        if dst.hash == base.hash:
            return PlanAction(
                DELETE, path, DELETE_DEST,
                "deleted on source since checkpoint; propagating deletion "
                "(moved to trash)",
                src, dst,
            )
        return PlanAction(
            CONFLICT, path, None,
            "deleted on source but modified on destination since checkpoint",
            src, dst,
        )
    # In checkpoint only: deleted on both sides. Nothing to do; the path
    # simply drops out of the next checkpoint.
    return PlanAction(UNCHANGED, path, None, "deleted on both sides", src, dst)
