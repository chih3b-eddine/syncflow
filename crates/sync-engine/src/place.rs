//! Where SyncFlow keeps its own files: in one hidden `.syncflow` folder at the root of each
//! device or drive, so sync folders hold only the user's files.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::folder::{LocalFolder, LINKS_DIR, NODE_FILE};
use crate::hash::hash_bytes;
use crate::lease::{acquire_lease, DEFAULT_LEASE_TTL};
use crate::local::LocalEndpoint;
use crate::network::{PeerError, PeerResult};
use crate::rules::{self, RULES_FILE};
use crate::transfer::preserve_file;
use crate::util;

/// The folder's name at the root of a drive; the apps choose the place on a device.
pub(crate) const DATA_DIR: &str = ".syncflow";
/// In the state folder: where this device's data folder is.
const SETTING_FILE: &str = "data-folder.json";
/// What older versions kept inside a sync folder. The identity comes last, so that a move
/// that was cut short is seen and finished.
const MOVED: [&str; 7] = [
    LINKS_DIR,
    RULES_FILE,
    "manifests",
    "staging",
    "versions",
    "trash",
    NODE_FILE,
];

#[derive(Serialize, Deserialize)]
struct Setting {
    path: PathBuf,
}

/// In the data of a sync folder: which folder it is.
const ORIGIN_FILE: &str = "folder.json";
/// Where macOS and Android mount external drives.
pub(crate) const MOUNTS: [&str; 2] = ["/Volumes", "/storage"];

/// What a version with one sync folder leaves behind.
#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct OldSetup {
    /// Where its records were, if elsewhere.
    pub state_dir: Option<String>,
    /// Its sync folder.
    pub folder: String,
    /// Whether it synced by itself, and whether it synced drives once a day.
    pub automatic: bool,
    pub automatic_drives: bool,
}

/// Keep this device's data in `data_dir` from now on, and bring over what older versions kept
/// elsewhere: the whole state folder, and `.syncflow` from the sync folder. That folder becomes
/// a rule with each device.
pub fn prepare_storage(state_dir: &Path, data_dir: &Path, old: &OldSetup) -> PeerResult<()> {
    if let Some(old) = old.state_dir.as_deref().map(Path::new) {
        if old.join(NODE_FILE).is_file() && !state_dir.exists() {
            if let Some(parent) = state_dir.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::rename(old, state_dir)?;
        }
    }
    fs::create_dir_all(state_dir)?;
    let setting = Setting {
        path: data_dir.to_path_buf(),
    };
    util::write_json_atomic(&state_dir.join(SETTING_FILE), &setting)?;
    // Even if no device was paired, it may hold deleted files.
    let folder = Path::new(&old.folder);
    if folder.is_dir() {
        LocalFolder::device(folder, state_dir)?;
    }
    rules::adopt_old_folder(state_dir, &old.folder, old.automatic, old.automatic_drives)
}

fn data_setting(state_dir: &Path) -> PeerResult<Option<PathBuf>> {
    let path = state_dir.join(SETTING_FILE);
    if !path.is_file() {
        return Ok(None);
    }
    let setting: Setting = serde_json::from_str(&fs::read_to_string(path)?)?;
    Ok(Some(setting.path))
}

/// Refuse a folder that holds SyncFlow's own data, or is part of it.
pub(crate) fn ensure_syncable(folder: &Path, state_dir: &Path) -> PeerResult<()> {
    if let Some(volume) = volume_of(folder) {
        ensure_apart(folder, &volume.join(DATA_DIR))?;
    }
    let Some(data) = data_setting(state_dir)? else {
        return Ok(());
    };
    // The home folder, or all of a phone's storage.
    if data.parent().map(resolved) == Some(resolved(folder)) {
        return Err(PeerError::InvalidInput(format!(
            "choose a folder inside {}, not all of it",
            folder.display()
        )));
    }
    ensure_apart(folder, &data)
}

/// The top of the drive holding `path`, and the rest of the path; all of it is the drive if it
/// is mounted in no usual place.
pub(crate) fn split_volume(path: &Path) -> (PathBuf, String) {
    let Some(top) = volume_of(path) else {
        return (path.to_path_buf(), String::new());
    };
    let rest = resolved(path);
    let rest = rest.strip_prefix(&top).map(util::path_string);
    (top, rest.unwrap_or_default())
}

#[derive(Serialize, Deserialize)]
struct Origin {
    path: String,
}

/// Note which folder `metadata` belongs to, for when no rule uses it any more.
pub(crate) fn note_origin(root: &Path, metadata: &Path) {
    if metadata.starts_with(root) {
        return;
    }
    let origin = Origin {
        path: util::path_string(root),
    };
    let file = metadata.join(ORIGIN_FILE);
    if !file.is_file() {
        let _ = util::write_json_atomic(&file, &origin);
    }
}

/// The data kept for sync folders on this device, used or not: each with its folder.
pub(crate) fn kept_data(state_dir: &Path) -> PeerResult<Vec<(String, PathBuf)>> {
    let mut kept: Vec<(String, PathBuf)> = Vec::new();
    for rule in rules::list_rules(state_dir)? {
        if rule.folder.is_empty() {
            continue;
        }
        let endpoint = LocalEndpoint::new(Path::new(&rule.folder));
        let metadata = device_metadata(&endpoint, state_dir)?;
        if metadata.is_dir() && !kept.iter().any(|(_, other)| *other == metadata) {
            kept.push((util::path_string(&endpoint.root), metadata));
        }
    }
    let folders = data_setting(state_dir)?.map(|data| data.join("folders"));
    let folders = folders.and_then(|folders| fs::read_dir(folders).ok());
    for child in folders.into_iter().flatten().flatten() {
        let metadata = child.path();
        if kept.iter().any(|(_, other)| *other == metadata) {
            continue;
        }
        let origin = fs::read_to_string(metadata.join(ORIGIN_FILE)).unwrap_or_default();
        if let Ok(origin) = serde_json::from_str::<Origin>(&origin) {
            kept.push((origin.path, metadata));
        }
    }
    Ok(kept)
}

/// Where the data of this device's sync folder is kept.
pub(crate) fn device_metadata(folder: &LocalEndpoint, state_dir: &Path) -> PeerResult<PathBuf> {
    let Some(data) = data_setting(state_dir)? else {
        return Ok(folder.metadata_root());
    };
    // On another disk, moving a file to the trash would mean copying it.
    if volume_of(&folder.root).is_some() {
        return drive_metadata(folder);
    }
    ensure_apart(&folder.root, &data)?;
    Ok(folder_data(&data, &folder.root))
}

/// Where the data of a sync folder on a drive is kept: on that drive.
pub(crate) fn drive_metadata(folder: &LocalEndpoint) -> PeerResult<PathBuf> {
    match volume_of(&folder.root) {
        Some(volume) => metadata_on(folder, &volume),
        None => Ok(folder.metadata_root()),
    }
}

fn metadata_on(folder: &LocalEndpoint, volume: &Path) -> PeerResult<PathBuf> {
    let data = volume.join(DATA_DIR);
    ensure_apart(&folder.root, &data)?;
    Ok(folder_data(&data, &folder.root))
}

/// Create the folder for `metadata`, and move there what an older version left in the sync folder.
pub(crate) fn settle(folder: &LocalEndpoint, metadata: &Path) -> PeerResult<()> {
    let old = folder.metadata_root();
    if old == metadata {
        return Ok(());
    }
    fs::create_dir_all(metadata)?;
    // The server and the screens open the same folder at the same time.
    static MOVING: Mutex<()> = Mutex::new(());
    let _one_at_a_time = MOVING.lock().unwrap_or_else(PoisonError::into_inner);
    let left = |name: &&str| old.join(name).exists() && !is_settled(metadata, name);
    if !MOVED.iter().any(left) {
        return Ok(());
    }
    // Not under a sync that is still running.
    let lease = acquire_lease(&old, DEFAULT_LEASE_TTL)?;
    for name in MOVED.iter().filter(|name| left(name)) {
        merge(&old.join(name), metadata, name)?;
    }
    drop(lease);
    // Only if nothing else is in there.
    let _ = fs::remove_dir(&old);
    Ok(())
}

/// Records are never replaced by older ones. Old copies are always brought over.
fn is_settled(metadata: &Path, name: &str) -> bool {
    [RULES_FILE, NODE_FILE].contains(&name) && metadata.join(name).exists()
}

/// Move `from` to `name` under `root`, into the folders already there, replacing nothing.
fn merge(from: &Path, root: &Path, name: &str) -> PeerResult<()> {
    let to = root.join(name);
    if !from.symlink_metadata()?.is_dir() {
        preserve_file(from, root, name)?;
        return Ok(());
    }
    if !to.exists() && fs::rename(from, &to).is_ok() {
        return Ok(());
    }
    fs::create_dir_all(&to)?;
    for child in fs::read_dir(from)? {
        let child = child?;
        merge(
            &child.path(),
            root,
            &format!("{name}/{}", child.file_name().to_string_lossy()),
        )?;
    }
    fs::remove_dir(from)?;
    Ok(())
}

/// `folders/<name>-<hash>`. The path counts from where the data folder is, so a drive that is
/// mounted elsewhere, or on another device, still finds it.
fn folder_data(data: &Path, root: &Path) -> PathBuf {
    let base = data.parent().map(resolved);
    let path = base
        .and_then(|base| root.strip_prefix(base).ok())
        .unwrap_or(root);
    let name: String = path
        .file_name()
        .map(|name| name.to_string_lossy().nfc().take(40).collect())
        .unwrap_or_default();
    // Systems differ in how they spell an accent.
    let hash = hash_bytes(util::path_string(path).nfc().collect::<String>().as_bytes());
    data.join("folders").join(format!("{name}-{}", &hash[..8]))
}

/// The top of the external drive holding `path`, as macOS and Android mount them.
fn volume_of(path: &Path) -> Option<PathBuf> {
    let path = resolved(path);
    MOUNTS.iter().find_map(|mounts| {
        let name = path.strip_prefix(mounts).ok()?.components().next()?;
        let internal = ["emulated", "self"]
            .iter()
            .any(|own| name.as_os_str() == *own);
        (!internal).then(|| Path::new(mounts).join(name))
    })
}

/// Refuse a sync folder that would sync `data`, with the keys in it, or be part of it. `.syncflow`
/// directly inside a sync folder is never synced, so that is fine.
fn ensure_apart(root: &Path, data: &Path) -> PeerResult<()> {
    // These disks ignore case.
    let lower = |path: &Path| PathBuf::from(resolved(path).to_string_lossy().to_lowercase());
    let (folder, own) = (lower(root), lower(data));
    if folder.starts_with(&own) || (own.starts_with(&folder) && own.parent() != Some(&folder)) {
        return Err(PeerError::InvalidInput(format!(
            "{} cannot be synced: SyncFlow keeps its own data in {}",
            root.display(),
            data.display()
        )));
    }
    Ok(())
}

/// Without symlinks, also when the last part does not exist yet.
pub(crate) fn resolved(path: &Path) -> PathBuf {
    if let Ok(path) = fs::canonicalize(path) {
        return path;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => resolved(parent).join(name),
        _ => path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drives_are_told_from_the_internal_disk() {
        let volume = |path: &str| volume_of(Path::new(path));
        assert_eq!(
            volume("/Volumes/T7/Photos/2026"),
            Some("/Volumes/T7".into())
        );
        assert_eq!(
            volume("/storage/1A2B-3C4D/Music"),
            Some("/storage/1A2B-3C4D".into())
        );
        assert_eq!(volume("/storage/emulated/0/Music"), None);
        assert_eq!(volume("/Users/me/Photos"), None);
    }

    #[test]
    fn a_sync_folder_and_the_data_folder_stay_apart() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("home/.syncflow");
        let clash = |path: &str| ensure_apart(&temp.path().join(path), &data).is_err();
        assert!(clash("home/.syncflow"));
        assert!(clash("home/.SyncFlow/folders"));
        assert!(clash(""));
        assert!(!clash("home/SyncFlow"));
        assert!(!clash("home/Photos"));
    }

    #[test]
    fn a_drive_keeps_its_data_at_its_root_and_moves_the_old() {
        let volume = tempfile::tempdir().unwrap();
        let photos = volume.path().join("Photos");
        fs::create_dir_all(photos.join(".syncflow/trash/s")).unwrap();
        fs::write(photos.join(".syncflow/node.json"), r#"{"id":"ssd"}"#).unwrap();
        fs::write(photos.join(".syncflow/trash/s/a.txt"), "a").unwrap();
        let folder = LocalEndpoint::new(&photos);
        let root = resolved(volume.path());
        let metadata = metadata_on(&folder, &root).unwrap();
        assert!(metadata.starts_with(root.join(".syncflow/folders")));
        settle(&folder, &metadata).unwrap();
        assert!(metadata.join("node.json").is_file());
        assert!(metadata.join("trash/s/a.txt").is_file());
        assert!(!photos.join(".syncflow").exists());

        // Mounted elsewhere, it is found again.
        let moved = tempfile::tempdir().unwrap();
        fs::create_dir(moved.path().join("Photos")).unwrap();
        let again = metadata_on(
            &LocalEndpoint::new(&moved.path().join("Photos")),
            &resolved(moved.path()),
        )
        .unwrap();
        assert_eq!(again.file_name(), metadata.file_name());
    }
}
