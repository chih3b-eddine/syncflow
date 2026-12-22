"""Persistent sync relationships (plan §4: mode is per folder relationship).

A relationship binds a source folder to a destination folder with a mode,
exclusion globs and an optional schedule string. Relationships are stored
as JSON in the device state directory; running one delegates to
:func:`syncflow_engine.sync.sync_directories` with its exclusions applied.
The schedule field is stored and displayed (e.g. ``"daily 23:00"``); the
headless prototype has no daemon, so scheduled execution is the job of the
native apps' background schedulers (WorkManager / launchd) or cron invoking
``syncflow_engine relationship run <id>``.
"""

from __future__ import annotations

import uuid
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Callable, Optional, Sequence

from .models import ActionResult, SyncMode, SyncResult
from .state import default_state_dir
from .sync import SyncControl, sync_directories
from .util import read_json, utc_now_iso, write_json_atomic


@dataclass
class Relationship:
    """One persistent source -> destination sync relationship."""

    id: str
    name: str
    source: str
    destination: str
    mode: SyncMode
    exclusions: list[str] = field(default_factory=list)
    schedule: Optional[str] = None
    enabled: bool = True
    created_at: str = ""
    last_run_at: Optional[str] = None
    last_status: Optional[str] = None

    def to_dict(self) -> dict[str, Any]:
        return {
            "id": self.id,
            "name": self.name,
            "source": self.source,
            "destination": self.destination,
            "mode": self.mode.cli_name,
            "exclusions": list(self.exclusions),
            "schedule": self.schedule,
            "enabled": self.enabled,
            "created_at": self.created_at,
            "last_run_at": self.last_run_at,
            "last_status": self.last_status,
        }

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> "Relationship":
        return cls(
            id=str(data["id"]),
            name=str(data["name"]),
            source=str(data["source"]),
            destination=str(data["destination"]),
            mode=SyncMode.from_cli(str(data["mode"])),
            exclusions=[str(p) for p in data.get("exclusions", [])],
            schedule=data.get("schedule"),
            enabled=bool(data.get("enabled", True)),
            created_at=str(data.get("created_at", "")),
            last_run_at=data.get("last_run_at"),
            last_status=data.get("last_status"),
        )


class RelationshipStore:
    """JSON-backed CRUD store for relationships in the state directory."""

    def __init__(self, state_dir: Optional[Path] = None) -> None:
        self.state_dir = default_state_dir(state_dir)
        self.path = self.state_dir / "relationships.json"

    def _load(self) -> list[Relationship]:
        if not self.path.is_file():
            return []
        return [Relationship.from_dict(d) for d in read_json(self.path)]

    def _save(self, relationships: list[Relationship]) -> None:
        write_json_atomic(self.path, [r.to_dict() for r in relationships])

    def create(
        self,
        name: str,
        source: Path,
        destination: Path,
        mode: SyncMode,
        exclusions: Sequence[str] = (),
        schedule: Optional[str] = None,
    ) -> Relationship:
        """Create and persist a relationship. Names must be unique."""
        relationships = self._load()
        if any(r.name == name for r in relationships):
            raise ValueError(f"a relationship named {name!r} already exists")
        relationship = Relationship(
            id=str(uuid.uuid4()),
            name=name,
            source=str(Path(source).expanduser().resolve()),
            destination=str(Path(destination).expanduser().resolve()),
            mode=mode,
            exclusions=list(exclusions),
            schedule=schedule,
            created_at=utc_now_iso(),
        )
        relationships.append(relationship)
        self._save(relationships)
        return relationship

    def list(self) -> list[Relationship]:
        return self._load()

    def get(self, id_or_name: str) -> Relationship:
        """Look up by exact id, id prefix, or name."""
        relationships = self._load()
        for rel in relationships:
            if rel.id == id_or_name or rel.name == id_or_name:
                return rel
        matches = [r for r in relationships if r.id.startswith(id_or_name)]
        if len(matches) == 1:
            return matches[0]
        raise KeyError(f"no relationship matching {id_or_name!r}")

    def delete(self, id_or_name: str) -> Relationship:
        """Delete a relationship definition (never touches synced files)."""
        target = self.get(id_or_name)
        self._save([r for r in self._load() if r.id != target.id])
        return target

    def update(self, relationship: Relationship) -> None:
        relationships = self._load()
        self._save(
            [relationship if r.id == relationship.id else r for r in relationships]
        )

    def run(
        self,
        id_or_name: str,
        control: Optional[SyncControl] = None,
        progress: Optional[Callable[[ActionResult], None]] = None,
    ) -> SyncResult:
        """Run a relationship now, recording last-run status on it."""
        relationship = self.get(id_or_name)
        if not relationship.enabled:
            raise ValueError(f"relationship {relationship.name!r} is disabled")
        result = sync_directories(
            Path(relationship.source),
            Path(relationship.destination),
            relationship.mode,
            exclusions=relationship.exclusions,
            control=control,
            progress=progress,
        )
        relationship.last_run_at = result.finished_at
        relationship.last_status = (
            "success" if result.success
            else "cancelled" if result.cancelled
            else "completed_with_issues"
        )
        self.update(relationship)
        return result
