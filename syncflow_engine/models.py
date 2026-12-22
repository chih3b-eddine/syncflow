"""Core data model: file entries, manifests, plans and sync results.

These types are the prototype's equivalent of the shared schemas the plan
puts in ``shared/schemas/`` (§18). Manifests are plain versioned JSON so any
future client (Rust engine, Android, macOS) can read them.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from enum import Enum
from pathlib import Path
from typing import Any, Optional

from .hashing import HASH_ALGORITHM
from .util import read_json, write_json_atomic

MANIFEST_SCHEMA_VERSION = 1


class SyncMode(Enum):
    """Synchronization modes from plan §4, configured per relationship."""

    BACKUP = "backup"      # send-only; source deletions never delete destination
    MIRROR = "mirror"      # destination reflects source; deletions go to trash
    TWO_WAY = "two_way"    # both directions; both-changed = conflict

    @classmethod
    def from_cli(cls, value: str) -> "SyncMode":
        """Parse a CLI mode string (``backup`` | ``mirror`` | ``two-way``)."""
        normalized = value.strip().lower().replace("-", "_")
        for mode in cls:
            if mode.value == normalized:
                return mode
        raise ValueError(
            f"unknown sync mode {value!r}; expected backup, mirror or two-way"
        )

    @property
    def cli_name(self) -> str:
        """The mode name as shown on the command line."""
        return self.value.replace("_", "-")


@dataclass(frozen=True)
class FileEntry:
    """One file in a manifest. ``path`` is relative and POSIX-separated."""

    path: str
    size: int
    mtime: float
    hash: str

    def to_dict(self) -> dict[str, Any]:
        return {
            "path": self.path,
            "size": self.size,
            "mtime": self.mtime,
            "hash": self.hash,
        }

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> "FileEntry":
        return cls(
            path=str(data["path"]),
            size=int(data["size"]),
            mtime=float(data["mtime"]),
            hash=str(data["hash"]),
        )


@dataclass
class Manifest:
    """A snapshot of a directory tree: relative path -> :class:`FileEntry`."""

    root: str
    entries: dict[str, FileEntry] = field(default_factory=dict)
    scanned_at: str = ""
    schema_version: int = MANIFEST_SCHEMA_VERSION
    hash_algorithm: str = HASH_ALGORITHM

    def to_dict(self) -> dict[str, Any]:
        return {
            "schema_version": self.schema_version,
            "hash_algorithm": self.hash_algorithm,
            "root": self.root,
            "scanned_at": self.scanned_at,
            "entries": {
                path: entry.to_dict() for path, entry in sorted(self.entries.items())
            },
        }

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> "Manifest":
        return cls(
            root=str(data.get("root", "")),
            entries={
                path: FileEntry.from_dict(entry)
                for path, entry in data.get("entries", {}).items()
            },
            scanned_at=str(data.get("scanned_at", "")),
            schema_version=int(data.get("schema_version", MANIFEST_SCHEMA_VERSION)),
            hash_algorithm=str(data.get("hash_algorithm", HASH_ALGORITHM)),
        )

    def save(self, path: Path) -> None:
        """Write this manifest to ``path`` atomically."""
        write_json_atomic(path, self.to_dict())

    @classmethod
    def load(cls, path: Path) -> "Manifest":
        """Load a manifest previously written with :meth:`save`."""
        return cls.from_dict(read_json(path))

    @property
    def total_bytes(self) -> int:
        return sum(entry.size for entry in self.entries.values())


# Action kinds produced by planning.
ADD = "add"
UPDATE = "update"
DELETE = "delete"
UNCHANGED = "unchanged"
CONFLICT = "conflict"

# Directions an action can flow.
SOURCE_TO_DEST = "source_to_destination"
DEST_TO_SOURCE = "destination_to_source"
DELETE_DEST = "destination"
DELETE_SOURCE = "source"


@dataclass(frozen=True)
class PlanAction:
    """One classified path in a sync plan (see :mod:`.planning`)."""

    kind: str
    path: str
    direction: Optional[str] = None
    reason: str = ""
    source_entry: Optional[FileEntry] = None
    dest_entry: Optional[FileEntry] = None

    def to_dict(self) -> dict[str, Any]:
        return {
            "kind": self.kind,
            "path": self.path,
            "direction": self.direction,
            "reason": self.reason,
        }


@dataclass
class SyncPlan:
    """The dry-run result of comparing source, destination and checkpoint."""

    mode: SyncMode
    source_root: str
    dest_root: str
    actions: list[PlanAction] = field(default_factory=list)

    def by_kind(self, kind: str) -> list[PlanAction]:
        return [a for a in self.actions if a.kind == kind]

    @property
    def conflicts(self) -> list[PlanAction]:
        return self.by_kind(CONFLICT)

    @property
    def deletions(self) -> list[PlanAction]:
        return self.by_kind(DELETE)

    @property
    def changes(self) -> list[PlanAction]:
        """Actions that would modify something (everything but unchanged)."""
        return [a for a in self.actions if a.kind != UNCHANGED]

    def counts(self) -> dict[str, int]:
        result = {ADD: 0, UPDATE: 0, DELETE: 0, UNCHANGED: 0, CONFLICT: 0}
        for action in self.actions:
            result[action.kind] = result.get(action.kind, 0) + 1
        return result


@dataclass
class ActionResult:
    """Outcome of executing one :class:`PlanAction`."""

    action: PlanAction
    status: str  # "applied" | "unchanged" | "conflict" | "failed"
    detail: str = ""
    resumed_from_bytes: int = 0
    preserved_path: Optional[str] = None
    conflict_copy: Optional[str] = None

    def to_dict(self) -> dict[str, Any]:
        data = self.action.to_dict()
        data.update(
            {
                "status": self.status,
                "detail": self.detail,
                "resumed_from_bytes": self.resumed_from_bytes,
                "preserved_path": self.preserved_path,
                "conflict_copy": self.conflict_copy,
            }
        )
        return data


@dataclass
class SyncResult:
    """Outcome of a whole sync run, including where records were written."""

    transaction_id: str
    mode: SyncMode
    source_root: str
    dest_root: str
    started_at: str
    finished_at: str
    results: list[ActionResult] = field(default_factory=list)
    checkpoint_path: Optional[str] = None
    journal_path: Optional[str] = None
    history_path: Optional[str] = None

    @property
    def failures(self) -> list[ActionResult]:
        return [r for r in self.results if r.status == "failed"]

    @property
    def conflicts(self) -> list[ActionResult]:
        return [r for r in self.results if r.status == "conflict"]

    @property
    def applied(self) -> list[ActionResult]:
        return [r for r in self.results if r.status == "applied"]

    @property
    def cancelled(self) -> list[ActionResult]:
        return [r for r in self.results if r.status == "cancelled"]

    @property
    def success(self) -> bool:
        """True only if nothing failed/cancelled and no conflict is open."""
        return not self.failures and not self.conflicts and not self.cancelled

    def counts(self) -> dict[str, int]:
        result = {
            "applied": 0, "unchanged": 0, "conflict": 0,
            "failed": 0, "cancelled": 0,
        }
        for item in self.results:
            result[item.status] = result.get(item.status, 0) + 1
        return result
