//! What the apps show and do around syncing: paired devices and drives,
//! the state of each file, duplicate cleaning and recently deleted files.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use crate::auto;
use crate::conflicts::{conflict_relative_path, original_of};
use crate::drives::{find_mounted, list_drives};
use crate::folder::{self, Folder, LinkStatus, LocalFolder, Side, StoredBase};
use crate::folder_net::list_partners;
use crate::hash::hash_file;
use crate::lease::{acquire_lease, DEFAULT_LEASE_TTL};
use crate::listing::{usage, FileList, OverviewFile, Usage};
use crate::local::LocalEndpoint;
use crate::model::{FileEntry, Manifest};
use crate::network::{is_excluded, PeerError, PeerResult};
use crate::place::{drive_metadata, kept_data};
use crate::retention;
use crate::rules::{list_rules, rules_at, Rule, RuleChange, RuleState, SyncMode};
use crate::util;

const OLD_COPIES_FILE: &str = "old-copies.json";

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
    /// What its folders held after their last sync.
    pub usage: Usage,
    /// Its latest sync; empty if never synced.
    pub synced_at: String,
}

/// A sync rule, with what its folder on this device holds.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RuleSummary {
    pub id: String,
    pub name: String,
    /// The id of the other device or drive.
    pub device: String,
    pub device_name: String,
    pub kind: DeviceKind,
    /// The folder here; empty until it is chosen.
    pub folder: String,
    /// The folder there, if known. On a drive, counted from its top.
    pub other_folder: String,
    pub mode: SyncMode,
    /// Where files come from, if one way.
    pub source: Side,
    pub automatic: bool,
    pub state: RuleState,
    /// A new mirror that waits for a yes, here or on the other device.
    pub change: Option<RuleChange>,
    /// Empty if never synced.
    pub synced_at: String,
    /// Changes made here that a sync would settle, ignored files aside.
    pub waiting: u64,
    /// Identifies those changes, for [`crate::note_auto_sync`].
    pub change_id: String,
    /// Whether an automatic sync should run now, if the other side can be reached.
    pub sync_due: bool,
    pub files: Arc<FileList>,
    pub usage: Usage,
    /// Files with two versions, until the user picks one.
    pub conflicts: Vec<TwoVersions>,
    /// Why the folder here cannot be read; empty if it can.
    pub problem: String,
}

/// Everything the screens show.
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct Overview {
    pub rules: Vec<RuleSummary>,
    pub devices: Vec<DeviceSummary>,
    /// All sync folders on this device together.
    pub usage: Usage,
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

/// A folder of this device, read once for all the rules that use it.
struct Seen {
    root: PathBuf,
    manifest: Manifest,
    usage: Usage,
    conflicts: Vec<TwoVersions>,
    /// Which devices had each file, with this content, at their last sync.
    synced_to: BTreeMap<String, Vec<String>>,
}

fn look(folder: &str, state_dir: &Path) -> PeerResult<Seen> {
    let local = LocalFolder::device(Path::new(folder), state_dir)?;
    let manifest = local.scan()?;
    Ok(Seen {
        root: local.root().to_path_buf(),
        usage: usage_of(&manifest.entries),
        conflicts: two_versions(&manifest),
        manifest,
        synced_to: BTreeMap::new(),
    })
}

impl Seen {
    fn list(&mut self) -> FileList {
        let mut synced_to = std::mem::take(&mut self.synced_to);
        let entries = self.manifest.entries.values();
        FileList {
            files: entries
                .map(|entry| OverviewFile {
                    path: entry.path.clone(),
                    size: entry.size,
                    mtime: entry.mtime,
                    hash: entry.hash.clone(),
                    synced_to: synced_to.remove(&entry.path).unwrap_or_default(),
                })
                .collect(),
        }
    }
}

/// What a sync of this rule would settle here, ignored files aside.
fn changes(
    current: &Manifest,
    base: &StoredBase,
    rule: &Rule,
    me: &str,
    exclusions: &[String],
) -> LinkStatus {
    let mut status = folder::link_status_by(current, base, rule.way(), me);
    status.waiting.retain(|path| !is_excluded(path, exclusions));
    status.deleted.retain(|path| !is_excluded(path, exclusions));
    status
}

/// Changes to the folder of a rule, as one device tells the other.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Changes {
    pub rule: String,
    /// New, edited, or to be brought back.
    pub files: u64,
    pub deleted: u64,
    pub id: String,
}

struct Listed {
    root: PathBuf,
    manifest: Manifest,
}

/// What changed here in the rules with `device`.
pub(crate) fn changes_for(
    state_dir: &Path,
    device: &str,
    exclusions: &[String],
) -> PeerResult<Vec<Changes>> {
    let me = folder::node_id(state_dir)?;
    let mut found = Vec::new();
    for rule in list_rules(state_dir)? {
        if rule.device != device || rule.state() != RuleState::Ready {
            continue;
        }
        // A folder that is gone says so on this device.
        let key = (state_dir.to_path_buf(), rule.folder.clone());
        let known = listed().get(&key).cloned();
        let manifest = match known {
            Some(manifest) => manifest,
            None => match look(&rule.folder, state_dir) {
                Ok(seen) => seen.manifest,
                Err(_) => continue,
            },
        };
        // A folder that is gone says so on this device.
        let Ok(local) = LocalFolder::device(Path::new(&rule.folder), state_dir) else {
            continue;
        };
        let folder = Listed {
            root: local.root().to_path_buf(),
            manifest,
        };
        let base = folder::load_base(state_dir, &rule.id, &folder.root)?;
        let status = changes(&folder.manifest, &base, &rule, &me, exclusions);
        found.push(Changes {
            id: auto::change_id(&status, &folder.manifest),
            files: status.waiting.len() as u64,
            deleted: status.deleted.len() as u64,
            rule: rule.id,
        });
    }
    Ok(found)
}

/// What [`overview_after`] listed, by records and folder. Only an app that is told of every
/// change to its folders has it kept.
static LISTED: Mutex<BTreeMap<(PathBuf, String), Manifest>> = Mutex::new(BTreeMap::new());

fn listed() -> MutexGuard<'static, BTreeMap<(PathBuf, String), Manifest>> {
    LISTED.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A sync changed the folders of `state_dir`: they are listed again.
pub(crate) fn forget_listed(state_dir: &Path) {
    listed().retain(|(records, _), _| records != state_dir);
}

/// [`look`], but only the folders `changed` are listed again; all of them with `None`.
fn look_after(folder: &str, state_dir: &Path, changed: Option<&[String]>) -> PeerResult<Seen> {
    let key = (state_dir.to_path_buf(), folder.to_string());
    let known = match changed {
        Some(changed) if !changed.iter().any(|one| one == folder) => listed().get(&key).cloned(),
        _ => None,
    };
    let Some(manifest) = known else {
        listed().remove(&key);
        let seen = look(folder, state_dir)?;
        listed().insert(key, seen.manifest.clone());
        return Ok(seen);
    };
    // Still says so if the folder is gone.
    let local = LocalFolder::device(Path::new(folder), state_dir)?;
    Ok(Seen {
        root: local.root().to_path_buf(),
        usage: usage_of(&manifest.entries),
        conflicts: two_versions(&manifest),
        manifest,
        synced_to: BTreeMap::new(),
    })
}

/// A rule with a paired device that is ready to sync.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RulePlace {
    pub device: String,
    /// The folder here.
    pub folder: String,
}

/// Where the rules with paired devices sync, without listing any folder.
pub fn rule_places(state_dir: &Path) -> PeerResult<Vec<RulePlace>> {
    let partners = list_partners(state_dir)?;
    Ok(list_rules(state_dir)?
        .into_iter()
        .filter(|rule| rule.state() == RuleState::Ready)
        .filter(|rule| partners.iter().any(|partner| partner.id == rule.device))
        .map(|rule| RulePlace {
            device: rule.device,
            folder: rule.folder,
        })
        .collect())
}

/// Read the folder of every rule and compare it with that rule's last sync.
/// Works offline.
pub fn overview(state_dir: &Path, exclusions: &[String]) -> PeerResult<Overview> {
    forget_listed(state_dir);
    overview_with(state_dir, exclusions, None)
}

/// [`overview`] for an app that is told whenever a folder changes: only the folders
/// `changed` since the last call are listed again. With `None`, all are.
pub fn overview_after(
    state_dir: &Path,
    exclusions: &[String],
    changed: Option<&[String]>,
) -> PeerResult<Overview> {
    overview_with(state_dir, exclusions, Some(changed))
}

/// `remembered` says what to list again if listings are kept.
fn overview_with(
    state_dir: &Path,
    exclusions: &[String],
    remembered: Option<Option<&[String]>>,
) -> PeerResult<Overview> {
    let me = folder::node_id(state_dir)?;
    let mut devices: Vec<DeviceSummary> = list_partners(state_dir)?
        .into_iter()
        .map(|p| device_summary(p.id, p.name, DeviceKind::Device, p.platform))
        .collect();
    let drives = list_drives(state_dir)?.into_iter();
    devices.extend(drives.map(|d| device_summary(d.id, d.name, DeviceKind::Drive, String::new())));

    let mut seen: BTreeMap<String, Result<Seen, String>> = BTreeMap::new();
    let mut counted: BTreeSet<(String, String)> = BTreeSet::new();
    let mut summaries = Vec::new();
    for rule in list_rules(state_dir)? {
        let Some(device) = devices.iter_mut().find(|device| device.id == rule.device) else {
            continue;
        };
        let mut summary = rule_summary(&rule, device, &me);
        if rule.folder.is_empty() {
            summaries.push(summary);
            continue;
        }
        let folder = seen.entry(rule.folder.clone()).or_insert_with(|| {
            let seen = match remembered {
                Some(changed) => look_after(&rule.folder, state_dir, changed),
                None => look(&rule.folder, state_dir),
            };
            seen.map_err(|err| err.detail())
        });
        let folder = match folder {
            Ok(folder) => folder,
            Err(problem) => {
                summary.problem = problem.clone();
                summaries.push(summary);
                continue;
            }
        };
        let base = folder::load_base(state_dir, &rule.id, &folder.root)?;
        let status = changes(&folder.manifest, &base, &rule, &me, exclusions);
        summary.change_id = auto::change_id(&status, &folder.manifest);
        summary.sync_due = rule.automatic()
            && rule.state() == RuleState::Ready
            && match device.kind {
                DeviceKind::Drive => auto::is_drive_due(state_dir, &rule.id, &status),
                DeviceKind::Device => auto::is_due(
                    state_dir,
                    &rule.id,
                    &summary.change_id,
                    !status.waiting.is_empty(),
                ),
            };
        summary.waiting = (status.waiting.len() + status.deleted.len()) as u64;
        summary.synced_at = status.synced_at;
        if let StoredBase::Current(base) = base {
            // Two rules can fill the same folder there.
            if counted.insert((rule.device.clone(), rule.other_folder.clone())) {
                device.usage.add(&usage_of(&base.entries));
            }
            if base.synced_at > device.synced_at {
                device.synced_at = base.synced_at.clone();
            }
            for (path, entry) in &folder.manifest.entries {
                if base.entries.get(path).map(|b| &b.hash) == Some(&entry.hash) {
                    let ids = folder.synced_to.entry(path.clone()).or_default();
                    if !ids.contains(&rule.device) {
                        ids.push(rule.device.clone());
                    }
                }
            }
        }
        summaries.push(summary);
    }

    let mut usage = Usage::default();
    for (folder, seen) in &mut seen {
        let Ok(seen) = seen else { continue };
        usage.add(&seen.usage);
        let files = Arc::new(seen.list());
        for rule in summaries.iter_mut().filter(|rule| rule.folder == *folder) {
            rule.files = Arc::clone(&files);
            rule.usage = seen.usage.clone();
            rule.conflicts = seen.conflicts.clone();
        }
    }
    Ok(Overview {
        rules: summaries,
        devices,
        usage,
    })
}

fn device_summary(id: String, name: String, kind: DeviceKind, platform: String) -> DeviceSummary {
    DeviceSummary {
        id,
        name,
        kind,
        platform,
        usage: Usage::default(),
        synced_at: String::new(),
    }
}

fn rule_summary(rule: &Rule, device: &DeviceSummary, me: &str) -> RuleSummary {
    RuleSummary {
        id: rule.id.clone(),
        name: rule.name().to_string(),
        device: device.id.clone(),
        device_name: device.name.clone(),
        kind: device.kind,
        folder: rule.folder.clone(),
        other_folder: rule.other_folder.clone(),
        mode: rule.way().mode,
        source: rule.way().source_side(me),
        automatic: rule.automatic(),
        state: rule.state(),
        change: rule.change(me),
        synced_at: String::new(),
        waiting: 0,
        change_id: String::new(),
        sync_due: false,
        files: Arc::default(),
        usage: Usage::default(),
        conflicts: Vec::new(),
        problem: String::new(),
    }
}

/// Move duplicates to the trash and approve deleting them on the other side of the rules
/// `also_on` at the next sync.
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

pub fn old_copies(state_dir: &Path) -> PeerResult<OldCopies> {
    let kept = kept_data(state_dir)?;
    let used = |area| {
        kept.iter()
            .map(|(_, data)| retention::used(data, area))
            .sum()
    };
    Ok(OldCopies {
        deleted: used(retention::TRASH),
        replaced: used(retention::VERSIONS),
        limit: old_copies_limit(state_dir),
    })
}

/// Bytes that this limit would delete, here and on the drives plugged in now.
pub fn limit_would_free(state_dir: &Path, limit: Option<u64>) -> PeerResult<u64> {
    let mut places: BTreeSet<PathBuf> = kept_data(state_dir)?.into_iter().map(|k| k.1).collect();
    let drives = list_drives(state_dir)?;
    for rule in list_rules(state_dir)? {
        let drive = drives.iter().find(|drive| drive.id == rule.device);
        if let Some(top) = drive.and_then(find_mounted) {
            let folder = LocalEndpoint::new(&top.join(&rule.other_folder));
            places.extend(drive_metadata(&folder).ok());
        }
    }
    Ok(places
        .iter()
        .map(|metadata| retention::would_free(metadata, limit))
        .sum())
}

/// Limit the space of old copies of each sync folder, here and on the drives this device syncs.
/// The oldest are deleted now if there are too many, and after each sync.
pub fn limit_old_copies(state_dir: &Path, limit: Option<u64>) -> PeerResult<()> {
    util::write_json_atomic(
        &state_dir.join(OLD_COPIES_FILE),
        &OldCopiesSetting { limit },
    )?;
    for (_, metadata) in kept_data(state_dir)? {
        // During a sync, this waits for its end.
        if let Ok(_lease) = acquire_lease(&metadata, DEFAULT_LEASE_TTL) {
            retention::prune(&metadata, limit);
        }
    }
    Ok(())
}

/// Delete all deleted files, all replaced ones, or both, for good. Only on this
/// device: drives keep theirs. Returns the bytes freed.
pub fn delete_old_copies(state_dir: &Path, deleted: bool, replaced: bool) -> PeerResult<u64> {
    let kept = kept_data(state_dir)?;
    // All at once, so a sync in one folder does not leave half of it done.
    let _leases = kept
        .iter()
        .map(|(_, metadata)| acquire_lease(metadata, DEFAULT_LEASE_TTL))
        .collect::<crate::Result<Vec<_>>>()?;
    let mut freed = 0;
    for (chosen, area) in [(deleted, retention::TRASH), (replaced, retention::VERSIONS)] {
        for (_, metadata) in kept.iter().filter(|_| chosen) {
            freed += retention::clear(metadata, area)?;
        }
    }
    Ok(freed)
}

/// A folder no rule uses any more, with old copies that can still be restored.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RetiredFolder {
    pub folder: String,
    /// Bytes of deleted and of replaced files.
    pub deleted: u64,
    pub replaced: u64,
}

pub fn retired_folders(state_dir: &Path) -> PeerResult<Vec<RetiredFolder>> {
    let used: BTreeSet<PathBuf> = list_rules(state_dir)?
        .iter()
        .filter(|rule| !rule.folder.is_empty())
        .map(|rule| LocalEndpoint::new(Path::new(&rule.folder)).root)
        .collect();
    let mut retired: Vec<RetiredFolder> = Vec::new();
    for (folder, metadata) in kept_data(state_dir)? {
        if used.contains(Path::new(&folder)) {
            continue;
        }
        // Nothing else looks at its age.
        retention::prune(&metadata, None);
        let (deleted, replaced) = (
            retention::used(&metadata, retention::TRASH),
            retention::used(&metadata, retention::VERSIONS),
        );
        if deleted + replaced > 0 {
            retired.push(RetiredFolder {
                folder,
                deleted,
                replaced,
            });
        }
    }
    Ok(retired)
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
    let others: Vec<String> = rules_at(state_dir, root)?
        .into_iter()
        .map(|rule| rule.id)
        .collect();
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
