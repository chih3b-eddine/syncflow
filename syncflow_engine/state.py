"""Per-device local state directory.

Relationships, the device registry, the transfer queue and peer credentials
are *device-local* state (plan §6.4: each device keeps its own database;
the SSD holds portable manifests/journal, not live config or secrets). They
live in a state directory: ``$SYNCFLOW_HOME`` or ``~/.syncflow`` by default,
overridable with the CLI ``--state-dir`` flag. Secrets (pairing tokens) are
never written into library metadata on the SSD.
"""

from __future__ import annotations

import os
from pathlib import Path
from typing import Optional


def default_state_dir(override: Optional[Path] = None) -> Path:
    """Resolve the state directory, creating it if needed."""
    if override is not None:
        path = Path(override).expanduser()
    elif os.environ.get("SYNCFLOW_HOME"):
        path = Path(os.environ["SYNCFLOW_HOME"]).expanduser()
    else:
        path = Path.home() / ".syncflow"
    path.mkdir(parents=True, exist_ok=True)
    return path
