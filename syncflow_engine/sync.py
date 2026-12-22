"""Sync execution: apply a plan with journaling and verified checkpoints.

Safety rules enforced here (plan §3.4, §4, §6.5, §9):

- Writes are serialized: one file at a time, one transaction at a time.
- A file is recorded as synced only after its transferred content passes
  hash verification and is atomically renamed into place.
- Overwritten files are preserved in ``versions/``; deletions move to
  ``trash/``; conflicts keep both versions. Nothing is silently discarded.
- Every run writes a journal entry (started as ``in_progress`` so a crash or
  unplug leaves a recovery marker) and a history record, including failed
  runs — failures are visible, never hidden.
- The checkpoint manifest advances only on a fully successful run (no
  failures, no unresolved conflicts). A failed file is therefore never
  marked synced; it is simply re-planned next run, where already-verified
  files show up as unchanged.
"""

from __future__ import annotations

import fnmatch
import hashlib
import os
import shutil
import threading
import uuid
from pathlib import Path, PurePosixPath
from typing import Any, Callable, Optional, Sequence

from .endpoints import LocalDirectoryEndpoint
from .hashing import hash_file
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
    ActionResult,
    FileEntry,
    Manifest,
    PlanAction,
    SyncMode,
    SyncPlan,
    SyncResult,
)
from .planning import build_plan
from .transfer import (
    DEFAULT_CHUNK_SIZE,
    IntegrityError,
    copy_resumable,
    move_into_place,
    preserve_file,
    staging_paths,
)
from .util import read_json, timestamp_slug, utc_now_iso, write_json_atomic

CHECKPOINT_SCHEMA_VERSION = 1


class SyncControl:
    """Cooperative pause/resume/cancel handle for a running sync.

    The transfer queue (plan §3.3) holds one of these per job. Execution
    checks it between files: while paused it blocks, and once cancelled the
    remaining actions are reported as ``cancelled`` and the checkpoint does
    not advance. A file already mid-transfer finishes and is verified, so
    cancellation never leaves a torn destination file.
    """

    def __init__(self) -> None:
        self._paused = threading.Event()
        self._cancelled = threading.Event()

    def pause(self) -> None:
        self._paused.set()

    def resume(self) -> None:
        self._paused.clear()

    def cancel(self) -> None:
        self._cancelled.set()
        self._paused.clear()  # wake a paused sync so it can observe cancel

    @property
    def is_paused(self) -> bool:
        return self._paused.is_set()

    @property
    def is_cancelled(self) -> bool:
        return self._cancelled.is_set()

    def wait_if_paused(self) -> None:
        """Block while paused (unless cancelled). Called between files."""
        while self._paused.is_set() and not self._cancelled.is_set():
            self._cancelled.wait(timeout=0.05)


def is_excluded(relative_path: str, exclusions: Sequence[str]) -> bool:
    """True if a path matches any exclusion glob (path or basename match)."""
    name = PurePosixPath(relative_path).name
    return any(
        fnmatch.fnmatch(relative_path, pattern) or fnmatch.fnmatch(name, pattern)
        for pattern in exclusions
    )


def _apply_exclusions(
    manifest: Manifest, exclusions: Sequence[str]
) -> Manifest:
    if not exclusions:
        return manifest
    return Manifest(
        root=manifest.root,
        entries={
            path: entry
            for path, entry in manifest.entries.items()
            if not is_excluded(path, exclusions)
        },
        scanned_at=manifest.scanned_at,
    )


def _checkpoint_path(
    metadata_root: Path, source_root: Path, dest_root: Path, mode: SyncMode
) -> Path:
    key = hashlib.blake2b(
        f"{source_root}|{dest_root}|{mode.value}".encode("utf-8"), digest_size=16
    ).hexdigest()
    return metadata_root / "manifests" / "checkpoints" / f"{key}.json"


def load_checkpoint(
    metadata_root: Path, source_root: Path, dest_root: Path, mode: SyncMode
) -> Optional[dict[str, FileEntry]]:
    """Load the last verified checkpoint entries for a relationship, if any."""
    path = _checkpoint_path(metadata_root, source_root, dest_root, mode)
    if not path.is_file():
        return None
    data = read_json(path)
    return {
        rel: FileEntry.from_dict(entry)
        for rel, entry in data.get("entries", {}).items()
    }


def _validate_roots(source: LocalDirectoryEndpoint, dest: LocalDirectoryEndpoint) -> None:
    if source.root == dest.root:
        raise ValueError("source and destination are the same directory")
    if dest.root in source.root.parents or source.root in dest.root.parents:
        raise ValueError(
            "source and destination must not be nested inside each other "
            f"({source.root} vs {dest.root})"
        )


def _filtered_checkpoint(
    checkpoint: Optional[dict[str, FileEntry]], exclusions: Sequence[str]
) -> Optional[dict[str, FileEntry]]:
    if checkpoint is None or not exclusions:
        return checkpoint
    return {
        path: entry
        for path, entry in checkpoint.items()
        if not is_excluded(path, exclusions)
    }


def plan_directories(
    source_dir: Path,
    dest_dir: Path,
    mode: SyncMode,
    exclusions: Sequence[str] = (),
) -> SyncPlan:
    """Dry-run: scan both sides and classify, without modifying anything.

    Paths matching ``exclusions`` globs are invisible to planning on both
    sides, so an excluded destination file is never deleted by mirror mode.
    """
    source = LocalDirectoryEndpoint(Path(source_dir))
    dest = LocalDirectoryEndpoint(Path(dest_dir))
    _validate_roots(source, dest)
    checkpoint = _filtered_checkpoint(
        load_checkpoint(dest.metadata_root, source.root, dest.root, mode),
        exclusions,
    )
    # A destination that does not exist yet plans as empty; sync creates it.
    dest_manifest = (
        dest.scan() if dest.root.is_dir() else Manifest(root=str(dest.root))
    )
    return build_plan(
        _apply_exclusions(source.scan(), exclusions),
        _apply_exclusions(dest_manifest, exclusions),
        mode,
        checkpoint,
    )


def sync_directories(
    source_dir: Path,
    dest_dir: Path,
    mode: SyncMode,
    chunk_size: int = DEFAULT_CHUNK_SIZE,
    exclusions: Sequence[str] = (),
    control: Optional[SyncControl] = None,
    progress: Optional[Callable[[ActionResult], None]] = None,
) -> SyncResult:
    """Execute a sync between two local directories and return the result.

    The destination directory is created if it does not exist. Sync state
    (checkpoint, journal, history, versions, trash, staging) lives in the
    destination's metadata root: ``SyncFlow/`` for a library, ``.syncflow/``
    for a plain directory.
    """
    source = LocalDirectoryEndpoint(Path(source_dir))
    dest = LocalDirectoryEndpoint(Path(dest_dir))
    _validate_roots(source, dest)
    if not source.root.is_dir():
        raise NotADirectoryError(f"source is not a directory: {source.root}")
    dest.root.mkdir(parents=True, exist_ok=True)

    metadata = dest.metadata_root
    for subdir in ("manifests/checkpoints", "history", "journal",
                   "versions", "trash", "staging"):
        (metadata / subdir).mkdir(parents=True, exist_ok=True)

    checkpoint = _filtered_checkpoint(
        load_checkpoint(metadata, source.root, dest.root, mode), exclusions
    )
    plan = build_plan(
        _apply_exclusions(source.scan(), exclusions),
        _apply_exclusions(dest.scan(), exclusions),
        mode,
        checkpoint,
    )

    transaction_id = str(uuid.uuid4())
    stamp = f"{timestamp_slug()}-{transaction_id[:8]}"
    started_at = utc_now_iso()
    journal_path = metadata / "journal" / f"{stamp}.json"
    journal: dict[str, Any] = {
        "transaction_id": transaction_id,
        "status": "in_progress",
        "mode": mode.cli_name,
        "source": str(source.root),
        "destination": str(dest.root),
        "started_at": started_at,
        "planned_actions": [a.to_dict() for a in plan.actions if a.kind != UNCHANGED],
    }
    write_json_atomic(journal_path, journal)

    results: list[ActionResult] = []
    for action in plan.actions:
        if control is not None:
            control.wait_if_paused()
            if control.is_cancelled and action.kind != UNCHANGED:
                item = ActionResult(action, "cancelled", "cancelled by user")
                results.append(item)
                if progress is not None:
                    progress(item)
                continue
        item = _execute_action(action, source, dest, metadata, stamp, chunk_size)
        results.append(item)
        if progress is not None:
            progress(item)

    finished_at = utc_now_iso()
    result = SyncResult(
        transaction_id=transaction_id,
        mode=mode,
        source_root=str(source.root),
        dest_root=str(dest.root),
        started_at=started_at,
        finished_at=finished_at,
        results=results,
        journal_path=str(journal_path),
    )

    checkpoint_path: Optional[Path] = None
    if result.success:
        checkpoint_path = _checkpoint_path(metadata, source.root, dest.root, mode)
        write_json_atomic(
            checkpoint_path,
            {
                "schema_version": CHECKPOINT_SCHEMA_VERSION,
                "mode": mode.cli_name,
                "source": str(source.root),
                "destination": str(dest.root),
                "transaction_id": transaction_id,
                "updated_at": finished_at,
                "entries": {
                    rel: entry.to_dict()
                    for rel, entry in sorted(_checkpoint_entries(plan).items())
                },
            },
        )
        result.checkpoint_path = str(checkpoint_path)

    history_path = metadata / "history" / f"{stamp}.json"
    history_record = {
        "transaction_id": transaction_id,
        "mode": mode.cli_name,
        "source": str(source.root),
        "destination": str(dest.root),
        "started_at": started_at,
        "finished_at": finished_at,
        "success": result.success,
        "counts": result.counts(),
        "checkpoint_updated": checkpoint_path is not None,
        "actions": [r.to_dict() for r in results if r.action.kind != UNCHANGED],
    }
    write_json_atomic(history_path, history_record)
    result.history_path = str(history_path)

    journal.update(
        {
            "status": (
                "completed" if result.success
                else "cancelled" if result.cancelled
                else "completed_with_issues"
            ),
            "finished_at": finished_at,
            "counts": result.counts(),
            "checkpoint_updated": checkpoint_path is not None,
            "history_record": str(history_path),
        }
    )
    write_json_atomic(journal_path, journal)
    return result


def _checkpoint_entries(plan: SyncPlan) -> dict[str, FileEntry]:
    """The agreed state after a fully successful run, for the checkpoint.

    Destination-only files kept by backup mode and paths deleted on both
    sides have no direction and are not part of the agreed state.
    """
    entries: dict[str, FileEntry] = {}
    for action in plan.actions:
        if action.kind == DELETE or action.direction is None:
            continue
        winner = (
            action.dest_entry
            if action.direction == DEST_TO_SOURCE
            else action.source_entry
        )
        if winner is not None:
            entries[action.path] = winner
    return entries


def _execute_action(
    action: PlanAction,
    source: LocalDirectoryEndpoint,
    dest: LocalDirectoryEndpoint,
    metadata: Path,
    stamp: str,
    chunk_size: int,
) -> ActionResult:
    try:
        if action.kind == UNCHANGED:
            return ActionResult(action, "unchanged", action.reason)
        if action.kind == CONFLICT:
            return _execute_conflict(action, source, dest, stamp)
        if action.kind == DELETE:
            return _execute_delete(action, source, dest, metadata, stamp)
        if action.kind in (ADD, UPDATE):
            return _execute_transfer(action, source, dest, metadata, stamp, chunk_size)
        return ActionResult(action, "failed", f"unknown action kind {action.kind!r}")
    except Exception as exc:  # per-file failure must not abort the whole run
        return ActionResult(action, "failed", f"{type(exc).__name__}: {exc}")


def _execute_transfer(
    action: PlanAction,
    source: LocalDirectoryEndpoint,
    dest: LocalDirectoryEndpoint,
    metadata: Path,
    stamp: str,
    chunk_size: int,
) -> ActionResult:
    if action.direction == DEST_TO_SOURCE:
        sender, receiver, entry = dest, source, action.dest_entry
    else:
        sender, receiver, entry = source, dest, action.source_entry
    assert entry is not None  # planning guarantees an entry for add/update
    sender_path = sender.resolve(action.path)
    receiver_path = receiver.resolve(action.path)
    part_path, sidecar_path = staging_paths(metadata / "staging", action.path)
    resumed_from = copy_resumable(
        sender_path, part_path, sidecar_path, action.path,
        expected_size=entry.size, expected_hash=entry.hash,
        chunk_size=chunk_size,
    )
    preserved: Optional[Path] = None
    if receiver_path.is_file():
        # Verified replacement is ready; only now move the old copy aside.
        preserved = preserve_file(
            receiver_path, metadata / "versions" / stamp, action.path
        )
    move_into_place(part_path, receiver_path)
    sidecar_path.unlink(missing_ok=True)
    os.utime(receiver_path, (entry.mtime, entry.mtime))
    detail = "transferred and hash-verified"
    if resumed_from:
        detail += f"; resumed from byte {resumed_from}"
    return ActionResult(
        action, "applied", detail,
        resumed_from_bytes=resumed_from,
        preserved_path=str(preserved) if preserved else None,
    )


def _execute_delete(
    action: PlanAction,
    source: LocalDirectoryEndpoint,
    dest: LocalDirectoryEndpoint,
    metadata: Path,
    stamp: str,
) -> ActionResult:
    endpoint = source if action.direction == DELETE_SOURCE else dest
    target = endpoint.resolve(action.path)
    if not target.is_file():
        return ActionResult(action, "applied", "already absent; nothing to delete")
    preserved = preserve_file(target, metadata / "trash" / stamp, action.path)
    return ActionResult(
        action, "applied", "moved to trash (recoverable)",
        preserved_path=str(preserved),
    )


def _execute_conflict(
    action: PlanAction,
    source: LocalDirectoryEndpoint,
    dest: LocalDirectoryEndpoint,
    stamp: str,
) -> ActionResult:
    """Preserve both versions and report the conflict as unresolved."""
    if action.source_entry is not None and action.dest_entry is not None:
        # Keep the destination version in place; save the incoming (source)
        # version next to it under a clearly marked conflict name.
        rel = PurePosixPath(action.path)
        conflict_rel = rel.with_name(
            f"{rel.stem}.syncflow-conflict-{stamp}{rel.suffix}"
        ).as_posix()
        conflict_path = dest.resolve(conflict_rel)
        conflict_path.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source.resolve(action.path), conflict_path)
        if hash_file(conflict_path) != action.source_entry.hash:
            conflict_path.unlink(missing_ok=True)
            raise IntegrityError(
                f"conflict copy for {action.path} failed hash verification"
            )
        return ActionResult(
            action, "conflict",
            f"{action.reason}; destination version kept, source version saved "
            f"as {conflict_rel} — resolve manually",
            conflict_copy=str(conflict_path),
        )
    # Delete-vs-modify: the surviving file is the only copy. Keep it.
    survivor = "source" if action.source_entry is not None else "destination"
    return ActionResult(
        action, "conflict",
        f"{action.reason}; {survivor} version kept untouched — resolve manually",
    )


def load_history(directory: Path) -> list[dict[str, Any]]:
    """Return history run records for a library/destination, newest first."""
    endpoint = LocalDirectoryEndpoint(Path(directory))
    history_dir = endpoint.metadata_root / "history"
    if not history_dir.is_dir():
        return []
    records = []
    for path in sorted(history_dir.glob("*.json")):
        try:
            records.append(read_json(path))
        except (OSError, ValueError):
            continue
    records.sort(key=lambda r: r.get("started_at", ""), reverse=True)
    return records
