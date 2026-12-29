//! SyncFlow's sync engine, shared by the apps and the CLI. See `docs/development.md`.

uniffi::setup_scaffolding!("syncflow");

mod auto;
pub mod conflicts;
pub mod control;
pub mod duplicates;
pub mod error;
pub mod ffi;
pub mod ffi_folder;
pub mod folder;
pub mod folder_net;
pub mod hash;
pub mod home;
pub mod lease;
pub mod library;
pub mod model;
pub mod network;
mod pake;
pub mod plan;
pub mod queue;
pub mod recovery;
pub mod relationships;
pub mod retention;
pub mod scan;
pub mod search;
pub mod storage;
pub mod sync;
mod tls;
pub mod transfer;
pub mod usb;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod usb_host;

pub(crate) mod util;

pub use auto::note_auto_sync;
pub use conflicts::{list_conflicts, parse_conflict_name, resolve_conflict, Conflict};
pub use control::{CancellationToken, SyncProgress};
pub use duplicates::{find_exact_duplicates, find_name_collisions, DuplicateGroup, NameCollision};
pub use error::{Error, Result};
pub use folder::{
    link_status, load_base, node_id, sync_folders, ConflictCopy, Decision, FailedFile, Folder,
    FolderSyncOptions, FolderSyncReport, LinkBase, LinkStatus, LocalFolder, PendingDeletion, Side,
    StoredBase, Transfer,
};
pub use folder_net::{list_partners, pair_partner, unpair, Identity, Partner, RemoteFolder};
pub use hash::{hash_bytes, hash_file, HASH_ALGORITHM};
pub use home::{
    add_drive, list_drives, list_replaced, list_trash, overview, remove_drive, remove_duplicates,
    resolve_two_versions, restore_replaced, restore_trashed, DeviceKind, DeviceSummary, Drive,
    KeepVersion, Overview, OverviewFile, TrashedFile, TwoVersions, VersionFile,
};
pub use lease::{
    acquire_lease, DestinationLease, DEFAULT_LEASE_TTL, LEASE_FILE_NAME, LEASE_HEARTBEAT_FILE_NAME,
};
pub use library::{
    init_library, library_status, recognize_library, LibraryInfo, LibraryStatus, DATA_CATEGORIES,
    LIBRARY_SCHEMA_VERSION, METADATA_DIR_NAME, METADATA_SUBDIRS,
};
pub use model::{
    ActionKind, ActionResult, ActionStatus, Direction, FileEntry, Manifest, PlanAction, SyncMode,
    SyncPlan, SyncResult, MANIFEST_SCHEMA_VERSION,
};
pub use network::{
    default_state_dir, discover_peers, generate_pairing_code, load_peer_credentials,
    save_peer_credentials, Device, DeviceRegistry, DiscoveredPeer, DiscoveryResponder,
    PairingResult, PeerActionResult, PeerClient, PeerClientConfig, PeerCredentials, PeerError,
    PeerEvent, PeerResult, PeerServer, PeerServerConfig, PeerSyncReport, PeerTlsConfig,
    ProgressCallback, DEFAULT_DISCOVERY_PORT, DEFAULT_PEER_PORT, NETWORK_CHUNK_SIZE,
    PROTOCOL_VERSION, TRUST_PENDING, TRUST_REVOKED, TRUST_TRUSTED,
};
pub use plan::build_plan;
pub use plan::detect_renames;
pub use queue::{QueueJob, QueueProgressCallback, TransferQueue};
pub use recovery::{RecoveryReport, StagingRecovery};
pub use relationships::{resolve_state_dir, Relationship, RelationshipStore};
pub use retention::{prune_preserved, PruneReport};
pub use scan::{
    is_ignored_name, scan_directory, scan_directory_with_cache, ScanCache, IGNORED_NAMES,
    ROOT_METADATA_DIRS,
};
pub use search::{search_directory, search_manifest, SearchFilters};
pub use storage::{format_bytes, storage_info, StorageInfo};
pub use sync::{
    load_checkpoint, load_history, metadata_root_for, plan_directories,
    plan_directories_with_exclusions, recover_destination, sync_directories,
    sync_directories_with_chunk_size, sync_directories_with_control, SyncOptions,
    CHECKPOINT_SCHEMA_VERSION, PLAIN_METADATA_DIR_NAME,
};
pub use tls::{device_fingerprint, device_identity};
pub use transfer::{
    copy_resumable, copy_resumable_with_control, move_into_place, preserve_file, staging_paths,
    DEFAULT_CHUNK_SIZE,
};

/// SyncFlow version, from the repo's `VERSION` file (see build.rs).
pub const VERSION: &str = env!("SYNCFLOW_VERSION");

#[cfg(test)]
mod tests {
    #[test]
    fn version_matches_cargo_toml() {
        // If these differ, run scripts/sync-version.py.
        assert_eq!(super::VERSION, env!("CARGO_PKG_VERSION"));
    }
}
