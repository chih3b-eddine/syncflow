"""Endpoint abstraction (plan §5.2 connection adapters).

The engine talks to endpoints, not to transports. This prototype implements
exactly one endpoint — a local directory, which stands in for a directly
attached SSD or a local folder. USB device-to-device, Wi-Fi and remote
adapters are future work and must implement the same surface (scan, resolve a
relative path, expose a metadata root) without inventing separate sync
semantics. Nothing here fakes a network or USB connection.
"""

from __future__ import annotations

from pathlib import Path
from typing import Any

from .library import METADATA_DIR_NAME, recognize_library
from .models import Manifest
from .scanning import scan_directory

#: Metadata directory for a plain (non-library) destination directory.
PLAIN_METADATA_DIR_NAME = ".syncflow"


class LocalDirectoryEndpoint:
    """A sync endpoint backed by a local directory."""

    kind = "local-directory"

    def __init__(self, root: Path) -> None:
        self.root = Path(root).expanduser().resolve()

    @property
    def name(self) -> str:
        library = recognize_library(self.root)
        return library.name if library else self.root.name

    @property
    def is_library(self) -> bool:
        """True if this directory is a portable SyncFlow library."""
        return recognize_library(self.root) is not None

    @property
    def metadata_root(self) -> Path:
        """Where manifests/journal/history/versions/trash/staging live.

        For a library this is the portable ``SyncFlow/`` directory from the
        plan (§6.2). For a plain directory it is a ``.syncflow/`` directory
        inside it, so sync state travels with the data in both cases.
        """
        if self.is_library:
            return self.root / METADATA_DIR_NAME
        return self.root / PLAIN_METADATA_DIR_NAME

    def scan(self) -> Manifest:
        """Index this endpoint's files into a manifest."""
        return scan_directory(self.root)

    def resolve(self, relative_path: str) -> Path:
        """Resolve a manifest-relative path, refusing to escape the root."""
        candidate = (self.root / relative_path).resolve()
        if candidate != self.root and self.root not in candidate.parents:
            raise ValueError(f"path escapes endpoint root: {relative_path!r}")
        return candidate

    def describe(self) -> dict[str, Any]:
        """Human/JSON description of this endpoint for status output."""
        return {
            "kind": self.kind,
            "name": self.name,
            "root": str(self.root),
            "is_library": self.is_library,
            "metadata_root": str(self.metadata_root),
        }
