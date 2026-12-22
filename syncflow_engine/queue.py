"""Transfer queue with pause/resume/cancel (plan §3.3, §3.4).

Jobs run one at a time on a worker thread (serialized writes, plan §6.5).
Each job carries a :class:`~.sync.SyncControl`, so pause blocks between
files, resume continues, and cancel marks remaining files cancelled without
tearing the file in flight. Queue state is persisted to the state directory
so the UI/CLI can inspect it; a job found ``running`` after a restart is
reset to ``queued`` (its sync is safely re-plannable — verified files show
as unchanged).
"""

from __future__ import annotations

import threading
import uuid
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Callable, Optional, Sequence

from .models import ActionResult, SyncMode, SyncResult
from .relationships import RelationshipStore
from .state import default_state_dir
from .sync import SyncControl, sync_directories
from .util import read_json, utc_now_iso, write_json_atomic

QUEUED = "queued"
RUNNING = "running"
PAUSED = "paused"
CANCELLED = "cancelled"
COMPLETED = "completed"
FAILED = "failed"


@dataclass
class QueueJob:
    """One queued sync: either a relationship or an ad-hoc folder pair."""

    id: str
    label: str
    state: str = QUEUED
    relationship_id: Optional[str] = None
    source: Optional[str] = None
    destination: Optional[str] = None
    mode: str = "backup"
    exclusions: list[str] = None  # type: ignore[assignment]
    created_at: str = ""
    started_at: Optional[str] = None
    finished_at: Optional[str] = None
    detail: str = ""
    counts: Optional[dict[str, int]] = None

    def __post_init__(self) -> None:
        if self.exclusions is None:
            self.exclusions = []

    def to_dict(self) -> dict[str, Any]:
        return {
            "id": self.id, "label": self.label, "state": self.state,
            "relationship_id": self.relationship_id,
            "source": self.source, "destination": self.destination,
            "mode": self.mode, "exclusions": list(self.exclusions),
            "created_at": self.created_at, "started_at": self.started_at,
            "finished_at": self.finished_at, "detail": self.detail,
            "counts": self.counts,
        }

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> "QueueJob":
        return cls(
            id=str(data["id"]), label=str(data["label"]),
            state=str(data.get("state", QUEUED)),
            relationship_id=data.get("relationship_id"),
            source=data.get("source"), destination=data.get("destination"),
            mode=str(data.get("mode", "backup")),
            exclusions=[str(p) for p in data.get("exclusions", [])],
            created_at=str(data.get("created_at", "")),
            started_at=data.get("started_at"),
            finished_at=data.get("finished_at"),
            detail=str(data.get("detail", "")),
            counts=data.get("counts"),
        )


class TransferQueue:
    """Serialized job queue executing syncs with pause/resume/cancel."""

    def __init__(self, state_dir: Optional[Path] = None) -> None:
        self.state_dir = default_state_dir(state_dir)
        self.path = self.state_dir / "queue.json"
        self._lock = threading.Lock()
        self._jobs: list[QueueJob] = self._load()
        self._controls: dict[str, SyncControl] = {}
        self._thread: Optional[threading.Thread] = None
        self._results: dict[str, SyncResult] = {}
        # A job left "running"/"paused" by a dead process is re-queued.
        changed = False
        for job in self._jobs:
            if job.state in (RUNNING, PAUSED):
                job.state = QUEUED
                changed = True
        if changed:
            self._save()

    # -- persistence -----------------------------------------------------
    def _load(self) -> list[QueueJob]:
        if not self.path.is_file():
            return []
        return [QueueJob.from_dict(d) for d in read_json(self.path)]

    def _save(self) -> None:
        write_json_atomic(self.path, [j.to_dict() for j in self._jobs])

    # -- enqueue ---------------------------------------------------------
    def enqueue_relationship(self, relationship_id: str, label: str = "") -> QueueJob:
        job = QueueJob(
            id=str(uuid.uuid4()),
            label=label or f"relationship {relationship_id[:8]}",
            relationship_id=relationship_id,
            created_at=utc_now_iso(),
        )
        with self._lock:
            self._jobs.append(job)
            self._save()
        return job

    def enqueue_sync(
        self,
        source: Path,
        destination: Path,
        mode: SyncMode,
        exclusions: Sequence[str] = (),
        label: str = "",
    ) -> QueueJob:
        job = QueueJob(
            id=str(uuid.uuid4()),
            label=label or f"{source} -> {destination} ({mode.cli_name})",
            source=str(Path(source).expanduser().resolve()),
            destination=str(Path(destination).expanduser().resolve()),
            mode=mode.cli_name,
            exclusions=list(exclusions),
            created_at=utc_now_iso(),
        )
        with self._lock:
            self._jobs.append(job)
            self._save()
        return job

    def jobs(self) -> list[QueueJob]:
        with self._lock:
            return list(self._jobs)

    def get(self, job_id: str) -> QueueJob:
        with self._lock:
            for job in self._jobs:
                if job.id == job_id or job.id.startswith(job_id):
                    return job
        raise KeyError(f"no queue job matching {job_id!r}")

    def result(self, job_id: str) -> Optional[SyncResult]:
        return self._results.get(self.get(job_id).id)

    # -- control ---------------------------------------------------------
    def pause(self, job_id: str) -> QueueJob:
        job = self.get(job_id)
        control = self._controls.get(job.id)
        if control is not None and job.state == RUNNING:
            control.pause()
            job.state = PAUSED
            with self._lock:
                self._save()
        return job

    def resume(self, job_id: str) -> QueueJob:
        job = self.get(job_id)
        control = self._controls.get(job.id)
        if control is not None and job.state == PAUSED:
            control.resume()
            job.state = RUNNING
            with self._lock:
                self._save()
        return job

    def cancel(self, job_id: str) -> QueueJob:
        job = self.get(job_id)
        control = self._controls.get(job.id)
        if control is not None and job.state in (RUNNING, PAUSED):
            control.cancel()  # worker thread finalizes state
        elif job.state == QUEUED:
            job.state = CANCELLED
            job.finished_at = utc_now_iso()
            with self._lock:
                self._save()
        return job

    # -- execution -------------------------------------------------------
    def run_all(
        self,
        progress: Optional[Callable[[QueueJob, ActionResult], None]] = None,
    ) -> list[QueueJob]:
        """Run every queued job sequentially on the calling thread."""
        while True:
            with self._lock:
                pending = [j for j in self._jobs if j.state == QUEUED]
            if not pending:
                return self.jobs()
            self._run_job(pending[0], progress)

    def start(
        self,
        progress: Optional[Callable[[QueueJob, ActionResult], None]] = None,
    ) -> threading.Thread:
        """Run the queue on a background thread; returns the thread."""
        if self._thread is not None and self._thread.is_alive():
            return self._thread
        self._thread = threading.Thread(
            target=self.run_all, args=(progress,), daemon=True,
            name="syncflow-queue",
        )
        self._thread.start()
        return self._thread

    def wait(self, timeout: Optional[float] = None) -> bool:
        """Wait for the background worker; True if it finished."""
        if self._thread is None:
            return True
        self._thread.join(timeout)
        return not self._thread.is_alive()

    def _run_job(
        self,
        job: QueueJob,
        progress: Optional[Callable[[QueueJob, ActionResult], None]],
    ) -> None:
        control = SyncControl()
        self._controls[job.id] = control
        job.state = RUNNING
        job.started_at = utc_now_iso()
        with self._lock:
            self._save()
        callback = (
            (lambda item: progress(job, item)) if progress is not None else None
        )
        try:
            if job.relationship_id is not None:
                store = RelationshipStore(self.state_dir)
                result = store.run(
                    job.relationship_id, control=control, progress=callback
                )
            else:
                assert job.source and job.destination
                result = sync_directories(
                    Path(job.source), Path(job.destination),
                    SyncMode.from_cli(job.mode),
                    exclusions=job.exclusions,
                    control=control, progress=callback,
                )
            self._results[job.id] = result
            job.counts = result.counts()
            if result.cancelled:
                job.state = CANCELLED
                job.detail = "cancelled by user"
            elif result.success:
                job.state = COMPLETED
                job.detail = "success"
            else:
                job.state = FAILED
                job.detail = (
                    f"conflicts={len(result.conflicts)} "
                    f"failures={len(result.failures)}"
                )
        except Exception as exc:  # job failure must not kill the queue
            job.state = FAILED
            job.detail = f"{type(exc).__name__}: {exc}"
        finally:
            job.finished_at = utc_now_iso()
            self._controls.pop(job.id, None)
            with self._lock:
                self._save()
