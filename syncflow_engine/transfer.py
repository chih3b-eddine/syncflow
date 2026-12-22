"""Chunked, resumable, hash-verified file transfer (plan §9).

A transfer never writes directly to the destination path. Bytes land in a
staging ``.part`` file with a JSON checkpoint sidecar recording which source
content (size + hash) the partial bytes belong to and how many bytes are
durable. If the process dies or the SSD is unplugged, the next run finds the
``.part`` + sidecar and resumes from the offset instead of restarting.

Only after the completed ``.part`` file's hash matches the expected source
hash is it atomically renamed into place. A hash mismatch discards the
partial file and raises :class:`IntegrityError` — the destination keeps its
previous content and the file is never marked synced.
"""

from __future__ import annotations

import errno
import hashlib
import os
import shutil
import uuid
from pathlib import Path, PurePosixPath

from .hashing import hash_file
from .util import read_json, utc_now_iso, write_json_atomic

DEFAULT_CHUNK_SIZE = 1024 * 1024  # 1 MiB; benchmark before finalizing (plan §16)


class IntegrityError(Exception):
    """Transferred content did not match the expected hash."""


def staging_paths(staging_dir: Path, relative_path: str) -> tuple[Path, Path]:
    """Return the ``(.part, sidecar)`` paths for a transfer of ``relative_path``."""
    key = hashlib.blake2b(relative_path.encode("utf-8"), digest_size=8).hexdigest()
    name = PurePosixPath(relative_path).name or "file"
    part = staging_dir / f"{key}-{name}.part"
    return part, part.with_name(part.name + ".json")


def _write_sidecar(
    sidecar: Path, relative_path: str, expected_size: int,
    expected_hash: str, bytes_written: int,
) -> None:
    write_json_atomic(
        sidecar,
        {
            "relative_path": relative_path,
            "source_size": expected_size,
            "source_hash": expected_hash,
            "bytes_written": bytes_written,
            "updated_at": utc_now_iso(),
        },
    )


def _resume_offset(
    part: Path, sidecar: Path, relative_path: str,
    expected_size: int, expected_hash: str,
) -> int:
    """Offset to resume from, or 0 if the partial file cannot be trusted."""
    if not part.is_file() or not sidecar.is_file():
        return 0
    try:
        data = read_json(sidecar)
    except (OSError, ValueError):
        return 0
    if (
        data.get("relative_path") != relative_path
        or data.get("source_size") != expected_size
        or data.get("source_hash") != expected_hash
    ):
        return 0
    offset = part.stat().st_size
    if offset > expected_size:
        return 0
    return offset


def copy_resumable(
    source_path: Path,
    part_path: Path,
    sidecar_path: Path,
    relative_path: str,
    expected_size: int,
    expected_hash: str,
    chunk_size: int = DEFAULT_CHUNK_SIZE,
) -> int:
    """Copy ``source_path`` into the staging ``.part`` file, resuming if possible.

    Returns the offset resumed from (0 for a fresh transfer). On success the
    ``.part`` file is complete and hash-verified, ready for
    :func:`move_into_place`. Raises :class:`IntegrityError` if the completed
    content does not match ``expected_hash``.
    """
    part_path.parent.mkdir(parents=True, exist_ok=True)
    offset = _resume_offset(
        part_path, sidecar_path, relative_path, expected_size, expected_hash
    )
    resumed_from = offset
    _write_sidecar(sidecar_path, relative_path, expected_size, expected_hash, offset)
    with open(source_path, "rb") as src:
        src.seek(offset)
        with open(part_path, "ab" if offset else "wb") as dst:
            while offset < expected_size:
                chunk = src.read(min(chunk_size, expected_size - offset))
                if not chunk:
                    break  # source shrank mid-copy; hash check will fail
                dst.write(chunk)
                dst.flush()
                os.fsync(dst.fileno())
                offset += len(chunk)
                _write_sidecar(
                    sidecar_path, relative_path, expected_size, expected_hash, offset
                )
    actual_hash = hash_file(part_path)
    if offset != expected_size or actual_hash != expected_hash:
        part_path.unlink(missing_ok=True)
        sidecar_path.unlink(missing_ok=True)
        raise IntegrityError(
            f"hash verification failed for {relative_path}: expected "
            f"{expected_hash}, got {actual_hash} "
            f"({offset}/{expected_size} bytes); partial file discarded, "
            "destination left untouched"
        )
    return resumed_from


def move_into_place(part_path: Path, target_path: Path) -> None:
    """Atomically rename a verified ``.part`` file onto its destination.

    Falls back to copy-into-target-directory + rename when staging and
    destination are on different filesystems (e.g. two-way sync writing back
    to the source device).
    """
    target_path.parent.mkdir(parents=True, exist_ok=True)
    try:
        os.replace(part_path, target_path)
        return
    except OSError as exc:
        if exc.errno != errno.EXDEV:
            raise
    tmp = target_path.with_name(
        f".{target_path.name}.syncflow-tmp-{uuid.uuid4().hex[:8]}"
    )
    try:
        shutil.copyfile(part_path, tmp)
        with open(tmp, "rb") as fh:
            os.fsync(fh.fileno())
        os.replace(tmp, target_path)
    except BaseException:
        tmp.unlink(missing_ok=True)
        raise
    part_path.unlink(missing_ok=True)


def preserve_file(existing_path: Path, preserve_root: Path, relative_path: str) -> Path:
    """Move ``existing_path`` under ``preserve_root`` keeping its relative path.

    Used for overwritten files (``versions/``) and deletions (``trash/``):
    SyncFlow never silently discards user data (plan §4, §10, §11).
    """
    destination = preserve_root / relative_path
    destination.parent.mkdir(parents=True, exist_ok=True)
    if destination.exists():
        destination = destination.with_name(
            f"{destination.stem}-{uuid.uuid4().hex[:6]}{destination.suffix}"
        )
    shutil.move(str(existing_path), str(destination))
    return destination
