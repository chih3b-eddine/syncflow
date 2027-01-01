//! Sync rules, syncing, and everything the apps show about them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::{
    PeerConnectionConfig, PeerServerHandle, PeerSyncError, SyncCancelHandle, SyncProgressListener,
};
use crate::drives::{self, DriveRule};
use crate::folder::{Decision, FolderSyncOptions, FolderSyncReport};
use crate::folder_net::{self, Identity};
use crate::home::{self, KeepVersion, OldCopies, Overview, RetiredFolder, RulePlace, TrashedFile};
use crate::listing::ignored_patterns;
use crate::network::{PeerError, PeerServer, PeerServerConfig};
use crate::place::OldSetup;
use crate::rules::{self, RuleChoices};
use crate::sync::Meeting;
use crate::tls::{device_identity, ServerCheck};
use crate::usb;

type FolderResult<T> = Result<T, PeerSyncError>;

/// Choices for one sync run.
#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct FolderOptions {
    /// Answers to earlier pending deletions, by path.
    pub decisions: HashMap<String, Decision>,
    /// The ignored files setting: patterns separated by commas.
    pub ignored: String,
    /// Let a mirror delete files without asking; see [`FolderSyncOptions`].
    pub mirror_deletes: bool,
    /// Only report what would happen.
    pub dry_run: bool,
}

/// The fingerprint to put in this device's pairing QR code.
#[uniffi::export]
pub fn pairing_fingerprint(state_dir: String) -> FolderResult<String> {
    Ok(device_identity(Path::new(&state_dir))?.fingerprint()?)
}

/// Answer paired devices, encrypted with this device's own certificate.
#[uniffi::export]
pub fn start_device_server(
    state_dir: String,
    port: u16,
    name: String,
    pairing_code: Option<String>,
) -> FolderResult<Arc<PeerServerHandle>> {
    let identity = device_identity(Path::new(&state_dir))?;
    let mut config = PeerServerConfig::new(state_dir);
    config.port = port;
    config.name = name;
    config.pairing_code = pairing_code;
    config.tls = Some(identity);
    Ok(PeerServerHandle::wrap(PeerServer::start(config)?))
}

/// Pair with a device showing `code`, and return its id. Either side can then sync.
/// Without a `fingerprint` (code typed by hand) the code itself proves the certificate.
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
    let scanned = fingerprint.is_some();
    config.tls = Some(fingerprint.map_or(ServerCheck::PairingCode, ServerCheck::Fingerprint));
    let state_dir = Path::new(&state_dir);
    // With the code's certificate to check against, a cable can stand in for
    // the network.
    if scanned {
        for port in usb::ports() {
            let mut cable = config.clone();
            cable.host = "127.0.0.1".to_string();
            cable.port = port;
            if let Ok(partner) = folder_net::pair_partner(cable, &code, &identity, state_dir) {
                folder_net::set_address(state_dir, &partner.id, &config.host, config.port)?;
                return Ok(partner.id);
            }
        }
    }
    let partner = folder_net::pair_partner(config, &code, &identity, state_dir)?;
    Ok(partner.id)
}

/// Unpair a device or forget a drive, with its rules. No files are deleted.
#[uniffi::export]
pub fn forget_device(state_dir: String, id: String) -> FolderResult<()> {
    let state_dir = Path::new(&state_dir);
    drives::remove_drive(state_dir, &id)?;
    Ok(folder_net::unpair(state_dir, &id)?)
}

/// Remember an SSD or USB drive mounted at `path`, and return its id.
#[uniffi::export]
pub fn add_sync_drive(state_dir: String, name: String, path: String) -> FolderResult<String> {
    Ok(drives::add_drive(Path::new(&state_dir), &name, Path::new(&path))?.id)
}

/// Where a drive is mounted now; none if it is not plugged in.
#[uniffi::export]
pub fn drive_location(state_dir: String, id: String) -> Option<String> {
    let drive = drives::find_drive(Path::new(&state_dir), &id).ok()??;
    let top = drives::find_mounted(&drive)?;
    Some(top.to_string_lossy().into_owned())
}

/// Folders on a plugged-in drive that other devices sync with it.
#[uniffi::export]
pub fn rules_on_drive(state_dir: String, id: String) -> FolderResult<Vec<DriveRule>> {
    Ok(drives::drive_rules(Path::new(&state_dir), &id)?)
}

/// Add a rule and return its id. A paired device must accept it before anything is copied.
#[uniffi::export]
pub fn add_rule(state_dir: String, choices: RuleChoices) -> FolderResult<String> {
    Ok(rules::add_rule(Path::new(&state_dir), &choices)?)
}

/// Change a rule. A new mirror, or one in the other direction, waits until the other device
/// accepts it.
#[uniffi::export]
pub fn edit_rule(state_dir: String, id: String, choices: RuleChoices) -> FolderResult<()> {
    Ok(rules::edit_rule(Path::new(&state_dir), &id, &choices)?)
}

/// Why a rule cannot be added, changed or accepted like this; empty if it can.
#[uniffi::export]
pub fn rule_problem(
    state_dir: String,
    id: Option<String>,
    choices: RuleChoices,
) -> FolderResult<String> {
    Ok(rules::rule_problem(
        Path::new(&state_dir),
        id.as_deref(),
        &choices,
    )?)
}

/// Accept a rule the other device added, with `folder` here.
#[uniffi::export]
pub fn accept_rule(state_dir: String, id: String, folder: String) -> FolderResult<()> {
    Ok(rules::accept_rule(Path::new(&state_dir), &id, &folder)?)
}

/// Say yes or no to a new mirror, or to one in the other direction.
#[uniffi::export]
pub fn answer_rule_change(state_dir: String, id: String, accept: bool) -> FolderResult<()> {
    Ok(rules::answer_change(Path::new(&state_dir), &id, accept)?)
}

/// Remove or decline a rule, on both devices. No files are touched.
#[uniffi::export]
pub fn remove_rule(state_dir: String, id: String) -> FolderResult<()> {
    Ok(rules::remove_rule(Path::new(&state_dir), &id)?)
}

/// Compare rules with a paired device. Says whether any changed here; none if it does not
/// answer, which takes a few seconds.
#[uniffi::export]
pub fn contact_device(
    state_dir: String,
    device_id: String,
    connection: PeerConnectionConfig,
) -> Option<bool> {
    crate::sync::contact(
        Path::new(&state_dir),
        &device_id,
        &connection.client_config(),
    )
    .ok()
}

/// Reach a paired device: compare rules, tell it what changed here and learn what changed
/// there. None if it does not answer, which takes a few seconds.
#[uniffi::export]
pub fn meet_device(
    state_dir: String,
    device_id: String,
    connection: PeerConnectionConfig,
    ignored: String,
) -> Option<Meeting> {
    crate::sync::meet(
        Path::new(&state_dir),
        &device_id,
        &connection.client_config(),
        &ignored_patterns(&ignored),
    )
    .ok()
}

/// Where the rules with paired devices sync. Quick: no folder is listed.
#[uniffi::export]
pub fn rule_places(state_dir: String) -> Vec<RulePlace> {
    home::rule_places(Path::new(&state_dir)).unwrap_or_default()
}

/// Sync the two folders of a rule.
#[uniffi::export]
pub fn sync_rule(
    state_dir: String,
    rule_id: String,
    connection: PeerConnectionConfig,
    options: FolderOptions,
    listener: Option<Box<dyn SyncProgressListener>>,
    cancel: Option<Arc<SyncCancelHandle>>,
) -> FolderResult<FolderSyncReport> {
    let progress = |progress: &crate::control::SyncProgress| {
        if let Some(listener) = &listener {
            listener.on_progress(progress.clone().into());
        }
    };
    let options = FolderSyncOptions {
        decisions: options.decisions.into_iter().collect(),
        exclusions: ignored_patterns(&options.ignored),
        mirror_deletes: options.mirror_deletes,
        dry_run: options.dry_run,
        cancel: cancel.map(|c| c.token.clone()).unwrap_or_default(),
        progress: Some(&progress),
    };
    Ok(crate::sync::sync_rule(
        Path::new(&state_dir),
        &rule_id,
        &connection.client_config(),
        &options,
    )?)
}

/// Keep SyncFlow's own files in `data_dir`, not in the sync folders. Call it before anything
/// else. Brings over what a version with one sync folder left.
#[uniffi::export]
pub fn prepare_storage(state_dir: String, data_dir: String, old: OldSetup) -> FolderResult<()> {
    Ok(crate::place::prepare_storage(
        Path::new(&state_dir),
        Path::new(&data_dir),
        &old,
    )?)
}

/// Every rule with its files, and every device. Works offline.
/// `ignored` is the setting, see [`FolderOptions`].
#[uniffi::export]
pub fn rules_overview(state_dir: String, ignored: String) -> FolderResult<Overview> {
    Ok(home::overview(
        Path::new(&state_dir),
        &ignored_patterns(&ignored),
    )?)
}

/// [`rules_overview`] for an app that is told whenever a folder changes: only the folders
/// `changed_folders` since the last call are listed again, or all of them with None. What
/// is listed is kept, also for answering other devices.
#[uniffi::export]
pub fn rules_overview_after(
    state_dir: String,
    ignored: String,
    changed_folders: Option<Vec<String>>,
) -> FolderResult<Overview> {
    Ok(home::overview_after(
        Path::new(&state_dir),
        &ignored_patterns(&ignored),
        changed_folders.as_deref(),
    )?)
}

/// Remember an automatic sync; see `RuleSummary.sync_due`.
#[uniffi::export]
pub fn note_auto_sync(
    state_dir: String,
    rule_id: String,
    change_id: String,
    finished: bool,
) -> FolderResult<()> {
    Ok(crate::auto::note_auto_sync(
        Path::new(&state_dir),
        &rule_id,
        &change_id,
        finished,
    )?)
}

/// Folders no rule uses any more, with old copies that can still be restored.
#[uniffi::export]
pub fn retired_folders(state_dir: String) -> FolderResult<Vec<RetiredFolder>> {
    Ok(home::retired_folders(Path::new(&state_dir))?)
}

/// Trash duplicate copies here, and approve deleting them on the other side of the rules
/// `also_on`.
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

/// Earlier versions of files that were replaced.
#[uniffi::export]
pub fn replaced_files(root: String, state_dir: String) -> FolderResult<Vec<TrashedFile>> {
    Ok(home::list_replaced(
        Path::new(&root),
        Path::new(&state_dir),
    )?)
}

/// Bring back an earlier version; the current one is kept in its place.
#[uniffi::export]
pub fn restore_version(root: String, state_dir: String, id: String) -> FolderResult<String> {
    Ok(home::restore_replaced(
        Path::new(&root),
        Path::new(&state_dir),
        &id,
    )?)
}

/// Settle a file with two versions; `copy` is the copy's path.
#[uniffi::export]
pub fn settle_versions(
    root: String,
    state_dir: String,
    copy: String,
    keep: KeepVersion,
) -> FolderResult<String> {
    Ok(home::resolve_two_versions(
        Path::new(&root),
        Path::new(&state_dir),
        &copy,
        keep,
    )?)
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

/// Space taken by deleted and replaced files of all folders, and its limit for each.
#[uniffi::export]
pub fn old_copies(state_dir: String) -> FolderResult<OldCopies> {
    Ok(home::old_copies(Path::new(&state_dir))?)
}

/// Bytes of old copies that a limit would delete, on plugged-in drives too.
#[uniffi::export]
pub fn limit_would_free(state_dir: String, limit: Option<u64>) -> FolderResult<u64> {
    Ok(home::limit_would_free(Path::new(&state_dir), limit)?)
}

/// Limit the space of old copies of each folder, in bytes. If they take more, the oldest are
/// deleted now, and on a drive at its next sync.
#[uniffi::export]
pub fn limit_old_copies(state_dir: String, limit: Option<u64>) -> FolderResult<()> {
    Ok(home::limit_old_copies(Path::new(&state_dir), limit)?)
}

/// Delete deleted files, replaced ones, or both, for good, on this device only.
/// Returns the bytes freed.
#[uniffi::export]
pub fn delete_old_copies(state_dir: String, deleted: bool, replaced: bool) -> FolderResult<u64> {
    Ok(home::delete_old_copies(
        Path::new(&state_dir),
        deleted,
        replaced,
    )?)
}

/// Delete one deleted or replaced file for good.
#[uniffi::export]
pub fn delete_old_copy(
    root: String,
    state_dir: String,
    id: String,
    replaced: bool,
) -> FolderResult<()> {
    Ok(home::delete_old_copy(
        Path::new(&root),
        Path::new(&state_dir),
        &id,
        replaced,
    )?)
}

/// A tunnel over a USB cable to another device.
#[derive(uniffi::Object)]
pub struct UsbLinkHandle(Arc<usb::Link>);

#[uniffi::export]
impl UsbLinkHandle {
    /// The cable is still there.
    pub fn is_open(&self) -> bool {
        self.0.is_open()
    }

    pub fn stop(&self) {
        self.0.close();
    }
}

/// Run a tunnel over an opened Android USB accessory. Takes ownership of the
/// file descriptor `fd`; `server_port` is this device's own server.
#[uniffi::export]
pub fn start_usb_link(fd: i32, server_port: u16) -> FolderResult<Arc<UsbLinkHandle>> {
    #[cfg(unix)]
    {
        use std::os::fd::{FromRawFd, OwnedFd};
        // SAFETY: the caller hands over a descriptor it detached and no longer uses.
        let file = std::fs::File::from(unsafe { OwnedFd::from_raw_fd(fd) });
        let link = usb::Link::start(
            file.try_clone().map_err(PeerError::from)?,
            file,
            server_port,
            2,
        )
        .map_err(PeerError::from)?;
        Ok(Arc::new(UsbLinkHandle(link)))
    }
    #[cfg(not(unix))]
    {
        let _ = (fd, server_port);
        Err(PeerError::from(std::io::Error::from(std::io::ErrorKind::Unsupported)).into())
    }
}

/// What the computer finds at the other end of its USB cables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum UsbPhone {
    None,
    Waiting,
    Connected,
}

/// Computers only: look for a plugged-in phone and keep a tunnel to it.
#[uniffi::export]
pub fn poll_usb_phone(server_port: u16) -> UsbPhone {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use crate::usb_host::{poll, Phone};
        match poll(server_port) {
            Phone::None => UsbPhone::None,
            Phone::Waiting => UsbPhone::Waiting,
            Phone::Connected => UsbPhone::Connected,
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = server_port;
        UsbPhone::None
    }
}

/// Whether the other app is reachable through a cable right now.
#[uniffi::export]
pub fn is_usb_connected() -> bool {
    !usb::ports().is_empty()
}

/// Whether this device was last reached through the cable.
#[uniffi::export]
pub fn is_device_on_usb(device_id: String) -> bool {
    usb::is_on_usb(&device_id)
}
