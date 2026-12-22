"""The portable SyncFlow library (plan §6).

A library is a directory — in the full product, the external SSD — carrying
its own metadata under ``SyncFlow/`` so any device can recognize the same
library by its stable ID rather than by volume name:

.. code-block:: text

    <root>/SyncFlow/
      library.json        stable library_id, schema_version, name, created_at
      data/{Photos,Videos,Documents,Music,Other}/
      manifests/  history/  versions/  trash/  staging/  journal/

Initializing an existing library recognizes it and preserves its identity;
it never overwrites ``library.json``.
"""

from __future__ import annotations

from dataclasses import dataclass
from pathlib import Path
from typing import Any, Optional
import uuid

from .scanning import scan_directory
from .util import read_json, utc_now_iso, write_json_atomic

LIBRARY_SCHEMA_VERSION = 1
METADATA_DIR_NAME = "SyncFlow"
DATA_CATEGORIES = ("Photos", "Videos", "Documents", "Music", "Other")
METADATA_SUBDIRS = ("manifests", "history", "versions", "trash", "staging", "journal")


@dataclass(frozen=True)
class LibraryInfo:
    """Identity of a portable library, as stored in ``library.json``."""

    library_id: str
    name: str
    schema_version: int
    created_at: str
    root: Path
    created: bool = False  # True only when this call created the library

    @property
    def metadata_root(self) -> Path:
        return self.root / METADATA_DIR_NAME

    @property
    def data_root(self) -> Path:
        return self.metadata_root / "data"

    def to_dict(self) -> dict[str, Any]:
        return {
            "format": "syncflow-library",
            "library_id": self.library_id,
            "name": self.name,
            "schema_version": self.schema_version,
            "created_at": self.created_at,
        }


def _ensure_layout(metadata_root: Path) -> None:
    for category in DATA_CATEGORIES:
        (metadata_root / "data" / category).mkdir(parents=True, exist_ok=True)
    for subdir in METADATA_SUBDIRS:
        (metadata_root / subdir).mkdir(parents=True, exist_ok=True)


def recognize_library(root: Path) -> Optional[LibraryInfo]:
    """Return the library at ``root`` if one exists there, else ``None``."""
    root = Path(root)
    library_json = root / METADATA_DIR_NAME / "library.json"
    if not library_json.is_file():
        return None
    data = read_json(library_json)
    return LibraryInfo(
        library_id=str(data["library_id"]),
        name=str(data.get("name", "SyncFlow Library")),
        schema_version=int(data.get("schema_version", LIBRARY_SCHEMA_VERSION)),
        created_at=str(data.get("created_at", "")),
        root=root,
        created=False,
    )


def init_library(root: Path, name: Optional[str] = None) -> LibraryInfo:
    """Initialize a library at ``root``, or recognize the existing one.

    Idempotent: re-initializing preserves the original ``library_id``,
    ``name`` and ``created_at`` (a different ``name`` argument is ignored),
    and only repairs any missing layout directories.
    """
    root = Path(root)
    root.mkdir(parents=True, exist_ok=True)
    existing = recognize_library(root)
    if existing is not None:
        _ensure_layout(existing.metadata_root)
        return existing
    metadata_root = root / METADATA_DIR_NAME
    _ensure_layout(metadata_root)
    info = LibraryInfo(
        library_id=str(uuid.uuid4()),
        name=name or root.resolve().name or "SyncFlow Library",
        schema_version=LIBRARY_SCHEMA_VERSION,
        created_at=utc_now_iso(),
        root=root,
        created=True,
    )
    write_json_atomic(metadata_root / "library.json", info.to_dict())
    return info


def library_status(root: Path) -> dict[str, Any]:
    """Summarize a library: identity plus file counts per data category."""
    info = recognize_library(root)
    if info is None:
        raise ValueError(f"{root} is not a SyncFlow library (no SyncFlow/library.json)")
    categories: dict[str, int] = {}
    total_files = 0
    total_bytes = 0
    for category in DATA_CATEGORIES:
        category_dir = info.data_root / category
        count = 0
        if category_dir.is_dir():
            for path in category_dir.rglob("*"):
                if path.is_file() and not path.is_symlink():
                    count += 1
                    total_bytes += path.stat().st_size
        categories[category] = count
        total_files += count
    history_dir = info.metadata_root / "history"
    history_runs = (
        len(list(history_dir.glob("*.json"))) if history_dir.is_dir() else 0
    )
    # User files synced to the library root live beside SyncFlow/ in a
    # user-friendly structure (plan §6.2); scanning ignores the metadata dir.
    user_manifest = scan_directory(info.root)
    return {
        "library_id": info.library_id,
        "name": info.name,
        "schema_version": info.schema_version,
        "created_at": info.created_at,
        "root": str(info.root),
        "data_categories": categories,
        "data_files": total_files,
        "data_bytes": total_bytes,
        "user_files": len(user_manifest.entries),
        "user_bytes": user_manifest.total_bytes,
        "history_runs": history_runs,
    }
