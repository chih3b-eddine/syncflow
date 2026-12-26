//! FFI surface of one-folder sync: what the Android and macOS apps call.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::ffi::{
    PeerConnectionConfig, PeerServerHandle, PeerSyncError, SyncCancelHandle, SyncProgressListener,
};
use crate::folder::{self, Decision, Folder, FolderSyncOptions, FolderSyncReport, LocalFolder};
use crate::folder_net::{self, Identity, RemoteFolder};
use crate::home::{self, Drive, Overview, TrashedFile};
use crate::network::{PeerError, PeerServer, PeerServerConfig, PeerTlsConfig};
use crate::tls::{device_fingerprint, device_identity};

type FolderResult<T> = Result<T, PeerSyncError>;

/// Choices for one sync run.
#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct FolderOptions {
    /// Answers to earlier pending deletions, by path.
    pub decisions: HashMap<String, Decision>,
    pub exclusions: Vec<String>,
    /// Only report what would happen.
    pub dry_run: bool,
}

/// This device's id, shown to nobody but needed to tell devices apart.
#[uniffi::export]
pub fn device_node_id(state_dir: String) -> FolderResult<String> {
    Ok(folder::node_id(Path::new(&state_dir))?)
}

/// The fingerprint to put in this device's pairing QR code.
#[uniffi::export]
pub fn pairing_fingerprint(state_dir: String) -> FolderResult<String> {
    Ok(device_fingerprint(Path::new(&state_dir))?)
}

/// Answer paired devices, encrypted with this device's own certificate.
#[uniffi::export]
pub fn start_device_server(
    root: String,
    state_dir: String,
    port: u16,
    name: String,
    pairing_code: Option<String>,
) -> FolderResult<Arc<PeerServerHandle>> {
    let identity = device_identity(Path::new(&state_dir))?;
    let mut config = PeerServerConfig::new(root, state_dir);
    config.port = port;
    config.name = name;
    config.pairing_code = pairing_code;
    config.tls = Some(identity);
    Ok(PeerServerHandle::wrap(PeerServer::start(config)?))
}

/// Pair with a device showing `code`; afterwards either side can sync.
/// `fingerprint` comes from its QR code; without one (typed by hand) the
/// certificate seen now is trusted.
/// `listen_port` is where this device's own server answers. Returns the
/// new device's id.
#[uniffi::export]
pub fn pair_device(
    connection: PeerConnectionConfig,
    code: String,
    listen_port: u16,
    state_dir: String,
    fingerprint: Option<String>,
) -> FolderResult<String> {
    let identity = Identity {
        name: connection.device_name.clone(),
        platform: connection.platform.clone(),
        port: listen_port,
    };
    let mut config = connection.client_config();
    config.tls = Some(PeerTlsConfig {
        insecure: fingerprint.is_none(),
        fingerprint,
        ..PeerTlsConfig::default()
    });
    let partner = folder_net::pair_partner(config, &code, &identity, Path::new(&state_dir))?;
    Ok(partner.id)
}

/// Unpair a device or forget a drive. No files are deleted.
#[uniffi::export]
pub fn forget_device(state_dir: String, id: String) -> FolderResult<()> {
    let state_dir = Path::new(&state_dir);
    home::remove_drive(state_dir, &id)?;
    Ok(folder_net::unpair(state_dir, &id)?)
}

/// Add the sync folder chosen on an SSD or USB drive.
#[uniffi::export]
pub fn add_sync_drive(state_dir: String, name: String, path: String) -> FolderResult<Drive> {
    Ok(home::add_drive(
        Path::new(&state_dir),
        &name,
        Path::new(&path),
    )?)
}

/// Whether a paired device answers right now. Blocks for a few seconds
/// when it does not.
#[uniffi::export]
pub fn is_device_reachable(
    state_dir: String,
    device_id: String,
    connection: PeerConnectionConfig,
) -> bool {
    RemoteFolder::connect(
        Path::new(&state_dir),
        &device_id,
        &connection.client_config(),
    )
    .is_ok()
}

fn run(
    root: &str,
    state_dir: &str,
    other: &mut dyn Folder,
    options: FolderOptions,
    listener: Option<Box<dyn SyncProgressListener>>,
    cancel: Option<Arc<SyncCancelHandle>>,
) -> FolderResult<FolderSyncReport> {
    let mut mine = LocalFolder::device(Path::new(root), Path::new(state_dir))?;
    let progress = |progress: &crate::control::SyncProgress| {
        if let Some(listener) = &listener {
            listener.on_progress(progress.clone().into());
        }
    };
    let options = FolderSyncOptions {
        decisions: options.decisions.into_iter().collect(),
        exclusions: options.exclusions,
        dry_run: options.dry_run,
        cancel: cancel.map(|c| c.token.clone()).unwrap_or_default(),
        progress: Some(&progress),
    };
    Ok(folder::sync_folders(&mut mine, other, &options)?)
}

/// Sync this device's folder with a paired device's.
#[uniffi::export]
pub fn sync_folder_with_device(
    root: String,
    state_dir: String,
    device_id: String,
    connection: PeerConnectionConfig,
    options: FolderOptions,
    listener: Option<Box<dyn SyncProgressListener>>,
    cancel: Option<Arc<SyncCancelHandle>>,
) -> FolderResult<FolderSyncReport> {
    let mut remote = RemoteFolder::connect(
        Path::new(&state_dir),
        &device_id,
        &connection.client_config(),
    )?;
    run(&root, &state_dir, &mut remote, options, listener, cancel)
}

/// Sync this device's folder with the folder on a plugged-in drive.
#[uniffi::export]
pub fn sync_folder_with_drive(
    root: String,
    state_dir: String,
    drive_id: String,
    options: FolderOptions,
    listener: Option<Box<dyn SyncProgressListener>>,
    cancel: Option<Arc<SyncCancelHandle>>,
) -> FolderResult<FolderSyncReport> {
    let drive = home::list_drives(Path::new(&state_dir))?
        .into_iter()
        .find(|drive| drive.id == drive_id)
        .ok_or_else(|| PeerError::InvalidInput("that drive was removed".to_string()))?;
    let mut other = LocalFolder::drive(Path::new(&drive.path))?;
    if other.id() != drive.id {
        return Err(PeerError::InvalidInput(format!(
            "a different drive is mounted at {}",
            drive.path
        ))
        .into());
    }
    run(&root, &state_dir, &mut other, options, listener, cancel)
}

/// Files, their sync state and every device. Works offline.
#[uniffi::export]
pub fn folder_overview(root: String, state_dir: String) -> FolderResult<Overview> {
    Ok(home::overview(Path::new(&root), Path::new(&state_dir))?)
}

/// Trash duplicate copies here, and approve deleting them on `also_on`.
#[uniffi::export]
pub fn remove_duplicate_files(
    root: String,
    state_dir: String,
    paths: Vec<String>,
    also_on: Vec<String>,
) -> FolderResult<u64> {
    Ok(home::remove_duplicates(
        &PathBuf::from(root),
        Path::new(&state_dir),
        &paths,
        &also_on,
    )?)
}

#[uniffi::export]
pub fn recently_deleted(root: String, state_dir: String) -> FolderResult<Vec<TrashedFile>> {
    Ok(home::list_trash(Path::new(&root), Path::new(&state_dir))?)
}

/// Restore a recently deleted file; returns where it went.
#[uniffi::export]
pub fn restore_deleted(root: String, state_dir: String, id: String) -> FolderResult<String> {
    Ok(home::restore_trashed(
        Path::new(&root),
        Path::new(&state_dir),
        &id,
    )?)
}
