"""SyncFlow engine: core sync semantics, relationships, devices, peer sync.

A standard-library-only Python implementation of SyncFlow's engine —
portable library identity, manifests, backup/mirror/two-way planning,
chunked resumable hash-verified transfers, conflict/duplicate handling,
persistent relationships, a trusted-device registry, a transfer queue with
pause/resume/cancel, version retention, search, storage reporting, and
network peer sync (UDP discovery, code pairing, authenticated TCP transfer
with optional TLS). It is the working reference implementation for the
shared Rust engine in ``crates/`` and the native apps. See
``docs/product-plan.md`` and ``docs/architecture.md``.

Encryption at rest is intentionally not faked: see
:mod:`syncflow_engine.encryption` and ``docs/adr/0001-encryption-at-rest.md``.
"""

from .conflicts import Conflict, list_conflicts, resolve_conflict
from .devices import Device, DeviceRegistry, generate_pairing_code
from .duplicates import (
    DuplicateGroup,
    NameCollision,
    find_exact_duplicates,
    find_name_collisions,
)
from .encryption import (
    EncryptionProvider,
    EncryptionUnavailable,
    NoEncryption,
    encryption_status,
)
from .endpoints import LocalDirectoryEndpoint
from .library import LibraryInfo, init_library, library_status, recognize_library
from .models import (
    FileEntry,
    Manifest,
    PlanAction,
    SyncMode,
    SyncPlan,
    SyncResult,
)
from .network import (
    AuthenticationError,
    DiscoveryResponder,
    PairingError,
    PeerClient,
    PeerError,
    PeerServer,
    discover_peers,
    load_peer_credentials,
    save_peer_credentials,
)
from .planning import build_plan
from .queue import QueueJob, TransferQueue
from .relationships import Relationship, RelationshipStore
from .retention import PruneReport, prune_preserved
from .scanning import scan_directory
from .search import search_directory, search_manifest
from .state import default_state_dir
from .storage import StorageInfo, format_bytes, storage_info
from .sync import (
    SyncControl,
    is_excluded,
    load_history,
    plan_directories,
    sync_directories,
)
from .transfer import IntegrityError

from ._version import __version__  # noqa: E402  (from repo-root VERSION)

__all__ = [
    "AuthenticationError",
    "Conflict",
    "Device",
    "DeviceRegistry",
    "DiscoveryResponder",
    "DuplicateGroup",
    "EncryptionProvider",
    "EncryptionUnavailable",
    "FileEntry",
    "IntegrityError",
    "LibraryInfo",
    "LocalDirectoryEndpoint",
    "Manifest",
    "NameCollision",
    "NoEncryption",
    "PairingError",
    "PeerClient",
    "PeerError",
    "PeerServer",
    "PlanAction",
    "PruneReport",
    "QueueJob",
    "Relationship",
    "RelationshipStore",
    "StorageInfo",
    "SyncControl",
    "SyncMode",
    "SyncPlan",
    "SyncResult",
    "TransferQueue",
    "__version__",
    "build_plan",
    "default_state_dir",
    "discover_peers",
    "encryption_status",
    "find_exact_duplicates",
    "find_name_collisions",
    "format_bytes",
    "generate_pairing_code",
    "init_library",
    "is_excluded",
    "library_status",
    "list_conflicts",
    "load_history",
    "load_peer_credentials",
    "plan_directories",
    "prune_preserved",
    "recognize_library",
    "resolve_conflict",
    "save_peer_credentials",
    "scan_directory",
    "search_directory",
    "search_manifest",
    "storage_info",
    "sync_directories",
]
