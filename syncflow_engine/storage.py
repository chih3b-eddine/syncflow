"""Storage capacity / free-space reporting (plan §3.1, §3.4, §11)."""

from __future__ import annotations

import shutil
from dataclasses import dataclass
from pathlib import Path


@dataclass(frozen=True)
class StorageInfo:
    """Capacity of the volume holding a path."""

    path: str
    total_bytes: int
    used_bytes: int
    free_bytes: int

    @property
    def free_percent(self) -> float:
        return 100.0 * self.free_bytes / self.total_bytes if self.total_bytes else 0.0

    @property
    def low_space(self) -> bool:
        """Warning threshold: under 5% or under 1 GiB free."""
        return self.free_percent < 5.0 or self.free_bytes < 1024 ** 3

    def to_dict(self) -> dict:
        return {
            "path": self.path,
            "total_bytes": self.total_bytes,
            "used_bytes": self.used_bytes,
            "free_bytes": self.free_bytes,
            "free_percent": round(self.free_percent, 2),
            "low_space": self.low_space,
        }


def storage_info(path: Path) -> StorageInfo:
    """Report capacity/free space for the volume containing ``path``."""
    target = Path(path).expanduser()
    # disk_usage needs an existing path; walk up to the nearest ancestor.
    while not target.exists() and target != target.parent:
        target = target.parent
    usage = shutil.disk_usage(target)
    return StorageInfo(
        path=str(Path(path).expanduser()),
        total_bytes=usage.total,
        used_bytes=usage.used,
        free_bytes=usage.free,
    )


def format_bytes(count: int) -> str:
    """Human-readable byte count, e.g. ``1.5 GiB``."""
    value = float(count)
    for unit in ("B", "KiB", "MiB", "GiB", "TiB"):
        if abs(value) < 1024 or unit == "TiB":
            return f"{value:.0f} {unit}" if unit == "B" else f"{value:.1f} {unit}"
        value /= 1024
    return f"{value:.1f} TiB"
