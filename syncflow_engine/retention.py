"""Version/trash retention and pruning (plan §11).

Preserved copies live under ``versions/<stamp>/<relative path>`` and
``trash/<stamp>/<relative path>`` where ``<stamp>`` starts with a UTC
timestamp. Retention policy: keep at most ``max_versions_per_file`` newest
copies of each file and/or delete copies older than ``max_age_days``.
Pruning is explicit (CLI ``prune``) and supports ``dry_run``; SyncFlow never
prunes silently, and a prune report lists exactly what was removed.
"""

from __future__ import annotations

import shutil
from dataclasses import dataclass, field
from datetime import datetime, timedelta, timezone
from pathlib import Path
from typing import Optional

from .endpoints import LocalDirectoryEndpoint

_STAMP_FORMATS = ("%Y%m%dT%H%M%S%fZ", "%Y%m%dT%H%M%SZ")


@dataclass
class PruneReport:
    """What a prune removed (or would remove, for ``dry_run``)."""

    dry_run: bool
    removed: list[str] = field(default_factory=list)
    kept: int = 0
    bytes_reclaimed: int = 0


def _stamp_time(stamp: str) -> Optional[datetime]:
    for fmt in _STAMP_FORMATS:
        length = 22 if "%f" in fmt else 16
        try:
            return datetime.strptime(stamp[:length], fmt).replace(
                tzinfo=timezone.utc
            )
        except ValueError:
            continue
    return None


def _collect(root: Path) -> dict[str, list[tuple[str, Path]]]:
    """Map relative file path -> [(stamp, preserved path), ...] oldest first."""
    by_file: dict[str, list[tuple[str, Path]]] = {}
    if not root.is_dir():
        return by_file
    for stamp_dir in sorted(p for p in root.iterdir() if p.is_dir()):
        for path in sorted(stamp_dir.rglob("*")):
            if path.is_file():
                rel = path.relative_to(stamp_dir).as_posix()
                by_file.setdefault(rel, []).append((stamp_dir.name, path))
    return by_file


def _prune_root(
    root: Path,
    max_versions_per_file: Optional[int],
    cutoff: Optional[datetime],
    report: PruneReport,
) -> None:
    for rel, copies in _collect(root).items():
        # copies are oldest-first (stamp names sort chronologically).
        for index, (stamp, path) in enumerate(copies):
            too_many = (
                max_versions_per_file is not None
                and index < len(copies) - max_versions_per_file
            )
            stamp_time = _stamp_time(stamp)
            too_old = (
                cutoff is not None
                and stamp_time is not None
                and stamp_time < cutoff
            )
            if too_many or too_old:
                report.removed.append(str(path))
                report.bytes_reclaimed += path.stat().st_size
                if not report.dry_run:
                    path.unlink()
            else:
                report.kept += 1
    if not report.dry_run and root.is_dir():
        # Remove stamp directories left empty.
        for stamp_dir in sorted(root.iterdir(), reverse=True):
            if stamp_dir.is_dir() and not any(stamp_dir.rglob("*")):
                shutil.rmtree(stamp_dir, ignore_errors=True)


def prune_preserved(
    directory: Path,
    max_versions_per_file: Optional[int] = None,
    max_age_days: Optional[float] = None,
    include_trash: bool = True,
    dry_run: bool = False,
) -> PruneReport:
    """Prune ``versions/`` (and optionally ``trash/``) for a destination.

    At least one of ``max_versions_per_file`` / ``max_age_days`` is required,
    so an accidental bare ``prune`` cannot delete everything.
    """
    if max_versions_per_file is None and max_age_days is None:
        raise ValueError(
            "specify max_versions_per_file and/or max_age_days; "
            "refusing to prune without a retention policy"
        )
    if max_versions_per_file is not None and max_versions_per_file < 0:
        raise ValueError("max_versions_per_file must be >= 0")
    endpoint = LocalDirectoryEndpoint(Path(directory))
    cutoff = (
        datetime.now(timezone.utc) - timedelta(days=max_age_days)
        if max_age_days is not None
        else None
    )
    report = PruneReport(dry_run=dry_run)
    _prune_root(
        endpoint.metadata_root / "versions",
        max_versions_per_file, cutoff, report,
    )
    if include_trash:
        _prune_root(
            endpoint.metadata_root / "trash",
            max_versions_per_file, cutoff, report,
        )
    return report
