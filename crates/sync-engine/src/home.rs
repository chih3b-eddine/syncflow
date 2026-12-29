//! What the apps show and do around syncing: paired devices and drives,
//! the state of each file, duplicate cleaning and recently deleted files.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::folder::{self, Folder, LocalFolder, StoredBase};
use crate::folder_net::list_partners;
use crate::model::{FileEntry, Manifest};
use crate::network::{PeerError, PeerResult};
use crate::util;

const DRIVES_FILE: &str = "drives.json";

/// How long deleted and replaced files can be restored.
const KEEP_DAYS: f64 = 30.0;

/// An SSD or USB drive this device syncs with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Drive {
    pub id: String,
    pub name: String,
    /// The sync folder on the drive, as mounted on this device.
    pub path: String,
}

pub fn list_drives(state_dir: &Path) -> PeerResult<Vec<Drive>> {
    let path = state_dir.join(DRIVES_FILE);
    if !path.is_file() {
        return Ok(Vec::new());
    }
    Ok(serde_json::from_str(&fs::read_to_string(path)?)?)
}

fn write_drives(state_dir: &Path, drives: &[Drive]) -> PeerResult<()> {
    fs::create_dir_all(state_dir)?;
    util::write_json_atomic(&state_dir.join(DRIVES_FILE), &drives)?;
    Ok(())
}

/// Remember the sync folder on a drive. Adding a drive again (for example
/// after it mounted at a new path) updates it.
pub fn add_drive(state_dir: &Path, name: &str, path: &Path) -> PeerResult<Drive> {
    let drive = Drive {
        id: LocalFolder::drive(path)?.id().to_string(),
        name: name.to_string(),
        path: util::path_string(path),
    };
    let mut drives = list_drives(state_dir)?;
    drives.retain(|other| other.id != drive.id);
    drives.push(drive.clone());
    drives.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    write_drives(state_dir, &drives)?;
    Ok(drive)
}

/// Forget a drive. Nothing on it is touched.
pub fn remove_drive(state_dir: &Path, id: &str) -> PeerResult<()> {
    let mut drives = list_drives(state_dir)?;
    drives.retain(|drive| drive.id != id);
    write_drives(state_dir, &drives)?;
    folder::remove_base(state_dir, id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum DeviceKind {
    Device,
    Drive,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct DeviceSummary {
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub platform: String,
    /// Its sync folder; empty until first contact.
    pub folder: String,
    /// Empty if never synced.
    pub synced_at: String,
    /// Files it held after the last sync.
    pub shared_files: u64,
    pub shared_bytes: u64,
    /// Changes made here that it does not have yet.
    pub waiting: u64,
    /// The files it held after the last sync.
    pub contents: Vec<DeviceFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct DeviceFile {
    pub path: String,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct OverviewFile {
    pub path: String,
    pub size: u64,
    pub mtime: f64,
    /// Content hash; equal hashes are duplicates.
    pub hash: String,
    /// Ids of the devices and drives that had this exact content at their
    /// last sync.
    pub synced_to: Vec<String>,
}

/// Everything the Home, Files, Duplicates and Dashboard screens show.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct Overview {
    pub files: Vec<OverviewFile>,
    pub folders: u64,
    pub total_bytes: u64,
    pub devices: Vec<DeviceSummary>,
}

fn folder_count(manifest: &Manifest) -> u64 {
    let mut folders = BTreeSet::new();
    for path in manifest.entries.keys() {
        folders.extend(path.match_indices('/').map(|(end, _)| &path[..end]));
    }
    folders.len() as u64
}

/// Scan the sync folder and compare it with every device's last sync.
/// Works offline.
pub fn overview(root: &Path, state_dir: &Path) -> PeerResult<Overview> {
    let local = LocalFolder::device(root, state_dir)?;
    let manifest = local.scan()?;

    let mut devices: Vec<DeviceSummary> = list_partners(state_dir)?
        .into_iter()
        .map(|p| summary(p.id, p.name, DeviceKind::Device, p.platform, p.folder))
        .collect();
    devices.extend(
        list_drives(state_dir)?
            .into_iter()
            .map(|d| summary(d.id, d.name, DeviceKind::Drive, String::new(), d.path)),
    );

    let mut synced_to: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    for device in &mut devices {
        let base = folder::load_base(state_dir, &device.id, local.root())?;
        let status = folder::link_status(&manifest, &base);
        device.synced_at = status.synced_at;
        device.shared_files = status.shared_files;
        device.shared_bytes = status.shared_bytes;
        device.waiting = (status.waiting.len() + status.deleted.len()) as u64;
        if let StoredBase::Current(base) = base {
            device.contents = base
                .entries
                .values()
                .map(|entry| DeviceFile {
                    path: entry.path.clone(),
                    size: entry.size,
                })
                .collect();
            for (path, entry) in &manifest.entries {
                if base.entries.get(path).map(|b| &b.hash) == Some(&entry.hash) {
                    synced_to.entry(path).or_default().push(device.id.clone());
                }
            }
        }
    }

    Ok(Overview {
        folders: folder_count(&manifest),
        total_bytes: manifest.entries.values().map(|e| e.size).sum(),
        files: manifest
            .entries
            .values()
            .map(|entry| OverviewFile {
                path: entry.path.clone(),
                size: entry.size,
                mtime: entry.mtime,
                hash: entry.hash.clone(),
                synced_to: synced_to.remove(entry.path.as_str()).unwrap_or_default(),
            })
            .collect(),
        devices,
    })
}

fn summary(
    id: String,
    name: String,
    kind: DeviceKind,
    platform: String,
    folder: String,
) -> DeviceSummary {
    DeviceSummary {
        id,
        name,
        kind,
        platform,
        folder,
        synced_at: String::new(),
        shared_files: 0,
        shared_bytes: 0,
        waiting: 0,
        contents: Vec::new(),
    }
}

/// Move duplicates to the trash and approve deleting them on `also_on` at the next sync.
/// Refuses to remove the last copy.
pub fn remove_duplicates(
    root: &Path,
    state_dir: &Path,
    paths: &[String],
    also_on: &[String],
) -> PeerResult<u64> {
    let mut local = LocalFolder::device(root, state_dir)?;
    let manifest = local.scan()?;
    let removing: BTreeSet<&str> = paths.iter().map(String::as_str).collect();
    let kept: BTreeSet<&str> = manifest
        .entries
        .values()
        .filter(|entry| !removing.contains(entry.path.as_str()))
        .map(|entry| entry.hash.as_str())
        .collect();
    let mut doomed: Vec<FileEntry> = Vec::new();
    for path in &removing {
        let entry = manifest.entries.get(*path).ok_or_else(|| {
            PeerError::InvalidInput(format!("{path} is no longer there; search again"))
        })?;
        if !kept.contains(entry.hash.as_str()) {
            return Err(PeerError::InvalidInput(format!(
                "{path} is the last copy of its content"
            )));
        }
        doomed.push(entry.clone());
    }
    folder::approve_deletions(state_dir, also_on, &doomed)?;
    for entry in &doomed {
        local.remove(entry)?;
    }
    Ok(doomed.len() as u64)
}

/// A deleted file that can still be restored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct TrashedFile {
    /// Identifies this copy for [`restore_trashed`].
    pub id: String,
    pub path: String,
    pub size: u64,
    /// Where the copy sits on this device, so apps can preview it.
    pub location: String,
}

fn trash_dir(root: &Path, state_dir: &Path) -> PeerResult<PathBuf> {
    Ok(LocalFolder::device(root, state_dir)?
        .metadata()
        .join("trash"))
}

fn list_files(directory: &Path, prefix: &str, out: &mut Vec<(String, u64)>) -> PeerResult<()> {
    for child in fs::read_dir(directory)? {
        let child = child?;
        let name = format!("{prefix}{}", child.file_name().to_string_lossy());
        let metadata = child.metadata()?;
        if metadata.is_dir() {
            list_files(&child.path(), &format!("{name}/"), out)?;
        } else if metadata.is_file() {
            out.push((name, metadata.len()));
        }
    }
    Ok(())
}

/// Remove deleted and replaced files kept for more than 30 days.
pub(crate) fn prune_old_copies(root: &Path) -> PeerResult<()> {
    crate::retention::prune_preserved(root, None, Some(KEEP_DAYS), true, None, false)?;
    Ok(())
}

/// Recently deleted files, newest first. Copies older than 30 days are
/// removed for good here.
pub fn list_trash(root: &Path, state_dir: &Path) -> PeerResult<Vec<TrashedFile>> {
    prune_old_copies(root)?;
    let trash = trash_dir(root, state_dir)?;
    let mut files = Vec::new();
    if trash.is_dir() {
        list_files(&trash, "", &mut files)?;
    }
    let mut trashed: Vec<TrashedFile> = files
        .into_iter()
        .filter_map(|(id, size)| {
            let path = id.split_once('/')?.1.to_string();
            let location = trash.join(&id).to_string_lossy().into_owned();
            Some(TrashedFile {
                id,
                path,
                size,
                location,
            })
        })
        .collect();
    trashed.sort_by(|a, b| b.id.cmp(&a.id));
    Ok(trashed)
}

/// Put a deleted file back. If something else now has its name, it is
/// restored beside it.
pub fn restore_trashed(root: &Path, state_dir: &Path, id: &str) -> PeerResult<String> {
    let local = LocalFolder::device(root, state_dir)?;
    let source = util::resolve_under(&local.metadata().join("trash"), id)?;
    let (_, path) = id
        .split_once('/')
        .ok_or_else(|| PeerError::InvalidInput("not a trash entry".to_string()))?;
    let mut restored = path.to_string();
    if local.path_of(&restored)?.exists() {
        restored = crate::sync::conflict_relative_path(path, &util::timestamp_slug())
            .replace("conflict", "restored");
    }
    crate::transfer::move_into_place(&source, &local.path_of(&restored)?)?;
    Ok(restored)
}
