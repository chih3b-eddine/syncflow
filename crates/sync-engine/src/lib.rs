//! SyncFlow's sync engine, shared by the Mac and Android apps. See `docs/development.md`.
//! The apps use [`ffi`]; the rest is public only for the tests.

uniffi::setup_scaffolding!("syncflow");

mod auto;
mod conflicts;
mod control;
mod error;
pub mod ffi;
mod folder;
mod folder_net;
mod hash;
mod home;
mod lease;
mod listing;
mod local;
mod model;
mod network;
mod pake;
mod place;
mod plan;
mod retention;
mod rules;
mod scan;
mod storage;
mod tls;
mod transfer;
pub mod usb;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod usb_host;
mod util;
mod version;

pub use auto::note_auto_sync;
pub use control::{CancellationToken, SyncProgress};
pub use error::{Error, Result};
pub use folder::{
    link_status, load_base, sync_folders, ConflictCopy, Decision, FailedFile, Folder,
    FolderSyncOptions, FolderSyncReport, LinkBase, LinkStatus, LocalFolder, Opened,
    PendingDeletion, Side, StoredBase, Transfer,
};
pub use folder_net::{list_partners, pair_partner, unpair, Identity, Partner, RemoteFolder};
pub use home::{
    add_drive, delete_old_copies, delete_old_copy, limit_old_copies, limit_would_free, list_drives,
    list_replaced, list_trash, old_copies, overview, remove_drive, remove_duplicates,
    resolve_two_versions, restore_replaced, restore_trashed, DeviceKind, DeviceSummary, Drive,
    KeepVersion, Overview, TrashedFile, TwoVersions, VersionFile,
};
pub use model::{FileEntry, Manifest};
pub use network::{PeerClientConfig, PeerError, PeerResult, PeerServer, PeerServerConfig};
pub use place::prepare_storage;
pub use rules::{set_sync_mode, Rule, SyncMode};
pub use tls::{device_identity, DeviceIdentity, ServerCheck};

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
