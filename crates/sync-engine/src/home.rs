//! What the apps show and do around syncing: paired devices and drives,
//! the state of each file, duplicate cleaning and recently deleted files.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::auto;
use crate::conflicts::{conflict_relative_path, original_of};
use crate::folder::{self, Folder, LocalFolder, Side, StoredBase};
use crate::folder_net::list_partners;
use crate::hash::hash_file;
use crate::listing::{usage, FileList, OverviewFile, Usage};
use crate::local::LocalEndpoint;
use crate::model::{FileEntry, Manifest};
use crate::network::{is_excluded, PeerError, PeerResult};
use crate::place::drive_metadata;
use crate::retention;
use crate::rules::{self, SyncMode};
use crate::util;

const DRIVES_FILE: &str = "drives.json";

const OLD_COPIES_FILE: &str = "old-copies.json";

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
    // A drive that was here before remembers how it was synced.
    let me = folder::node_id(state_dir)?;
    let remembered = rules::load_rule(LocalFolder::drive(path)?.metadata(), &me)?;
    rules::agree(state_dir, &me, &drive.id, &remembered)?;
    Ok(drive)
}

/// Forget a drive. Nothing on it is touched.
pub fn remove_drive(state_dir: &Path, id: &str) -> PeerResult<()> {
    let mut drives = list_drives(state_dir)?;
    drives.retain(|drive| drive.id != id);
    write_drives(state_dir, &drives)?;
    rules::remove_rule(state_dir, id)?;
    folder::remove_base(state_dir, id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum DeviceKind {
    Device,
    Drive,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DeviceSummary {
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub platform: String,
    /// Its sync folder; empty until first contact.
    pub folder: String,
    /// Empty if never synced.
    pub synced_at: String,
    /// What it held after the last sync.
    pub usage: Usage,
    /// Changes made here that it does not have yet, ignored files aside.
    pub waiting: u64,
    /// Identifies those changes, for [`crate::note_auto_sync`].
    pub change_id: String,
    /// Whether an automatic sync should run now, if it can be reached.
    pub sync_due: bool,
    /// How it is synced, and from which side if one way; see [`crate::set_sync_mode`].
    pub mode: SyncMode,
    pub source: Side,
}

/// Everything the Home, Files, Duplicates and Dashboard screens show.
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct Overview {
    pub files: Arc<FileList>,
    pub usage: Usage,
    pub devices: Vec<DeviceSummary>,
    /// Files with two versions, until the user picks one.
    pub conflicts: Vec<TwoVersions>,
}

/// A file that was changed on two devices, and the copy that kept the other version.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TwoVersions {
    pub file: VersionFile,
    pub copy: VersionFile,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct VersionFile {
    pub path: String,
    pub size: u64,
    pub mtime: f64,
}

impl From<&FileEntry> for VersionFile {
    fn from(entry: &FileEntry) -> Self {
        VersionFile {
            path: entry.path.clone(),
            size: entry.size,
            mtime: entry.mtime,
        }
    }
}

fn two_versions(manifest: &Manifest) -> Vec<TwoVersions> {
    manifest
        .entries
        .values()
        .filter_map(|copy| {
            let original = original_of(&copy.path)?;
            Some(TwoVersions {
                file: manifest.entries.get(&original)?.into(),
                copy: copy.into(),
            })
        })
        .collect()
}

fn usage_of(entries: &BTreeMap<String, FileEntry>) -> Usage {
    usage(entries.values().map(|e| (e.path.as_str(), e.size)))
}

/// Scan the sync folder and compare it with every device's last sync.
/// Works offline.
pub fn overview(root: &Path, state_dir: &Path, exclusions: &[String]) -> PeerResult<Overview> {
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
        let rule = rules::load_rule(state_dir, &device.id)?;
        device.mode = rule.mode;
        device.source = rule.source_side(local.id());
        let mut status = folder::link_status_by(&manifest, &base, &rule, local.id());
        status.waiting.retain(|path| !is_excluded(path, exclusions));
        status.deleted.retain(|path| !is_excluded(path, exclusions));
        device.change_id = auto::change_id(&status, &manifest);
        device.sync_due = auto::is_due(state_dir, &device.id, &device.change_id, &status);
        device.synced_at = status.synced_at;
        device.waiting = (status.waiting.len() + status.deleted.len()) as u64;
        if let StoredBase::Current(base) = base {
            device.usage = usage_of(&base.entries);
            for (path, entry) in &manifest.entries {
                if base.entries.get(path).map(|b| &b.hash) == Some(&entry.hash) {
                    synced_to.entry(path).or_default().push(device.id.clone());
                }
            }
        }
    }

    let files = manifest
        .entries
        .values()
        .map(|entry| OverviewFile {
            path: entry.path.clone(),
            size: entry.size,
            mtime: entry.mtime,
            hash: entry.hash.clone(),
            synced_to: synced_to.remove(entry.path.as_str()).unwrap_or_default(),
        })
        .collect();
    Ok(Overview {
        conflicts: two_versions(&manifest),
        usage: usage_of(&manifest.entries),
        files: Arc::new(FileList { files }),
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
        usage: Usage::default(),
        waiting: 0,
        change_id: String::new(),
        sync_due: false,
        mode: SyncMode::default(),
        source: Side::default(),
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

/// A deleted or replaced file that can still be restored.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TrashedFile {
    /// Identifies this copy for [`restore_trashed`] or [`restore_replaced`].
    pub id: String,
    pub path: String,
    pub size: u64,
    /// Where the copy sits on this device, so apps can preview it.
    pub location: String,
    /// When it was deleted or replaced, in seconds since 1970.
    pub since: f64,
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

/// The space deleted and replaced files take on this device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct OldCopies {
    /// Bytes of deleted files.
    pub deleted: u64,
    /// Bytes of replaced files.
    pub replaced: u64,
    /// In bytes; none for no limit.
    pub limit: Option<u64>,
}

#[derive(Default, Serialize, Deserialize)]
struct OldCopiesSetting {
    limit: Option<u64>,
}

/// The most space old copies may take. If the setting cannot be read, nothing extra is deleted.
pub(crate) fn old_copies_limit(state_dir: &Path) -> Option<u64> {
    let text = fs::read_to_string(state_dir.join(OLD_COPIES_FILE)).ok()?;
    serde_json::from_str::<OldCopiesSetting>(&text).ok()?.limit
}

pub fn old_copies(root: &Path, state_dir: &Path) -> PeerResult<OldCopies> {
    let local = LocalFolder::device(root, state_dir)?;
    Ok(OldCopies {
        deleted: retention::used(local.metadata(), retention::TRASH),
        replaced: retention::used(local.metadata(), retention::VERSIONS),
        limit: old_copies_limit(state_dir),
    })
}

/// Bytes that this limit would delete, here and on the drives plugged in now.
pub fn limit_would_free(root: &Path, state_dir: &Path, limit: Option<u64>) -> PeerResult<u64> {
    let local = LocalFolder::device(root, state_dir)?;
    let drives = list_drives(state_dir)?;
    let drives = drives
        .iter()
        .filter_map(|drive| drive_metadata(&LocalEndpoint::new(Path::new(&drive.path))).ok());
    Ok(std::iter::once(local.metadata().to_path_buf())
        .chain(drives)
        .map(|metadata| retention::would_free(&metadata, limit))
        .sum())
}

/// Limit the space of old copies, here and on the drives this device syncs.
/// The oldest are deleted now if there are too many, and after each sync.
pub fn limit_old_copies(root: &Path, state_dir: &Path, limit: Option<u64>) -> PeerResult<()> {
    let mut local = LocalFolder::device(root, state_dir)?;
    util::write_json_atomic(
        &state_dir.join(OLD_COPIES_FILE),
        &OldCopiesSetting { limit },
    )?;
    // During a sync, this waits for its end.
    if local.lock().is_ok() {
        retention::prune(local.metadata(), limit);
    }
    Ok(())
}

/// Delete all deleted files, all replaced ones, or both, for good. Only on this
/// device: drives keep theirs. Returns the bytes freed.
pub fn delete_old_copies(
    root: &Path,
    state_dir: &Path,
    deleted: bool,
    replaced: bool,
) -> PeerResult<u64> {
    let mut local = LocalFolder::device(root, state_dir)?;
    local.lock()?;
    let mut freed = 0;
    for (chosen, area) in [(deleted, retention::TRASH), (replaced, retention::VERSIONS)] {
        if chosen {
            freed += retention::clear(local.metadata(), area)?;
        }
    }
    Ok(freed)
}

/// Delete one copy from [`list_trash`], or from [`list_replaced`] if `replaced`, for good.
pub fn delete_old_copy(root: &Path, state_dir: &Path, id: &str, replaced: bool) -> PeerResult<()> {
    let mut local = LocalFolder::device(root, state_dir)?;
    local.lock()?;
    let area = if replaced {
        retention::VERSIONS
    } else {
        retention::TRASH
    };
    let copy = util::resolve_under(&local.metadata().join(area), id)?;
    if !copy.is_file() {
        return Err(PeerError::InvalidInput(
            "that copy is no longer kept".to_string(),
        ));
    }
    fs::remove_file(copy)?;
    retention::remove_empty(local.metadata());
    Ok(())
}

/// Recently deleted files, newest first. Copies older than 30 days are
/// removed for good here.
pub fn list_trash(root: &Path, state_dir: &Path) -> PeerResult<Vec<TrashedFile>> {
    list_kept(root, state_dir, "trash")
}

/// Earlier versions of files that a sync or a restore replaced, newest first.
pub fn list_replaced(root: &Path, state_dir: &Path) -> PeerResult<Vec<TrashedFile>> {
    list_kept(root, state_dir, "versions")
}

fn list_kept(root: &Path, state_dir: &Path, area: &str) -> PeerResult<Vec<TrashedFile>> {
    let local = LocalFolder::device(root, state_dir)?;
    retention::prune(local.metadata(), None);
    let directory: PathBuf = local.metadata().join(area);
    let mut files = Vec::new();
    if directory.is_dir() {
        list_files(&directory, "", &mut files)?;
    }
    let mut kept: Vec<TrashedFile> = files
        .into_iter()
        .filter_map(|(id, size)| {
            let (stamp, path) = id.split_once('/')?;
            let since = retention::stamp_epoch(stamp).unwrap_or(0.0);
            let path = path.to_string();
            let location = directory.join(&id).to_string_lossy().into_owned();
            Some(TrashedFile {
                id,
                path,
                size,
                location,
                since,
            })
        })
        .collect();
    kept.sort_by(|a, b| b.id.cmp(&a.id));
    Ok(kept)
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
    let target = local.path_of(&restored)?;
    if target.is_file() && hash_file(&target)? == hash_file(&source)? {
        // The same file is already back.
        fs::remove_file(&source)?;
        return Ok(restored);
    }
    if target.exists() {
        restored =
            conflict_relative_path(path, &util::timestamp_slug()).replace("conflict", "restored");
    }
    crate::transfer::move_into_place(&source, &local.path_of(&restored)?)?;
    Ok(restored)
}

/// Bring back an earlier version. The version it replaces is kept in turn.
pub fn restore_replaced(root: &Path, state_dir: &Path, id: &str) -> PeerResult<String> {
    let mut local = LocalFolder::device(root, state_dir)?;
    local.lock()?;
    let source = util::resolve_under(&local.metadata().join("versions"), id)?;
    let (_, path) = id
        .split_once('/')
        .filter(|_| source.is_file())
        .ok_or_else(|| PeerError::InvalidInput("that version is no longer kept".to_string()))?;
    local.replace(path, &source)?;
    Ok(path.to_string())
}

/// What to do with a file that has two versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum KeepVersion {
    /// Keep the file; the copy goes to the trash.
    File,
    /// Put the copy in the file's place; the file goes to the old versions.
    Copy,
    /// Keep both; the copy gets an ordinary name.
    Both,
}

/// Settle a file with two versions; every device follows at its next sync,
/// without asking about the deletion again. Returns the path that was kept.
pub fn resolve_two_versions(
    root: &Path,
    state_dir: &Path,
    copy: &str,
    keep: KeepVersion,
) -> PeerResult<String> {
    let mut local = LocalFolder::device(root, state_dir)?;
    local.lock()?;
    let manifest = local.scan()?;
    let gone = || PeerError::InvalidInput(format!("{copy} is no longer there"));
    let entry = manifest.entries.get(copy).ok_or_else(gone)?;
    let original = original_of(copy).ok_or_else(gone)?;
    if keep == KeepVersion::Both {
        let free = free_name(&local, &original)?;
        local.rename(copy, &free, &entry.hash)?;
        return Ok(free);
    }
    if keep == KeepVersion::File && !manifest.entries.contains_key(&original) {
        return Err(PeerError::InvalidInput(format!(
            "{original} is no longer there, so its copy was kept"
        )));
    }
    let mut others: Vec<String> = list_partners(state_dir)?
        .into_iter()
        .map(|p| p.id)
        .collect();
    others.extend(list_drives(state_dir)?.into_iter().map(|d| d.id));
    folder::approve_deletions(state_dir, &others, std::slice::from_ref(entry))?;
    if keep == KeepVersion::File {
        local.remove(entry)?;
    } else {
        let source = local.path_of(copy)?;
        local.replace(&original, &source)?;
    }
    Ok(original)
}

/// `name 2.ext`, or the next number that is free.
fn free_name(local: &LocalFolder, path: &str) -> PeerResult<String> {
    let name_start = path.rfind('/').map_or(0, |slash| slash + 1);
    let dot = match path[name_start..].rfind('.') {
        Some(index) if index > 0 => name_start + index,
        _ => path.len(),
    };
    for number in 2..10_000 {
        let candidate = format!("{} {number}{}", &path[..dot], &path[dot..]);
        if local.path_of(&candidate)?.symlink_metadata().is_err() {
            return Ok(candidate);
        }
    }
    Err(PeerError::InvalidInput(format!("no free name for {path}")))
}
