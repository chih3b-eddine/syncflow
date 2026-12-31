//! Sync of two folders, compared with what both held after their last sync.
//! It goes both ways or from one side only, see [`crate::rules`].
//! Deletions need approval; replaced and deleted files are kept in `versions/` and `trash/`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::conflicts::conflict_relative_path;
use crate::control::{CancellationToken, SyncProgress};
use crate::lease::{acquire_lease, DestinationLease, DEFAULT_LEASE_TTL};
use crate::local::{move_verified, LocalEndpoint};
use crate::model::{ActionKind, Direction, FileEntry, Manifest, PlanAction};
use crate::network::{apply_exclusions, is_excluded, PeerError, PeerResult};
use crate::place;
use crate::plan::{build_one_way_plan, build_plan, detect_renames};
use crate::rules::{SyncMode, Way};
use crate::scan::{scan_directory_with_cache, ScanCache};
use crate::transfer::{
    copy_resumable, move_into_place, preserve_file, staging_paths, DEFAULT_CHUNK_SIZE,
};
use crate::util;

pub(crate) const LINKS_DIR: &str = "links";
/// The least time between two progress reports during a file.
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
pub(crate) const NODE_FILE: &str = "node.json";
const APPROVALS_FILE: &str = "approved-deletions.json";
/// A mirror that may delete without asking still asks about more files than this, if they
/// are also over a quarter of the target: the source may have lost them by accident.
const MANY_DELETIONS: usize = 10;

/// Deletions the user has already agreed to, per rule: path to the content
/// hash that was approved for removal.
type Approvals = BTreeMap<String, BTreeMap<String, String>>;

fn read_approvals(state_dir: &Path) -> PeerResult<Approvals> {
    let path = state_dir.join(APPROVALS_FILE);
    if !path.is_file() {
        return Ok(Approvals::new());
    }
    Ok(serde_json::from_str(&fs::read_to_string(path)?)?)
}

/// Agree in advance that these files may be deleted on the other side of
/// `rules` the next time each is synced.
pub(crate) fn approve_deletions(
    state_dir: &Path,
    rules: &[String],
    files: &[FileEntry],
) -> PeerResult<()> {
    if rules.is_empty() {
        return Ok(());
    }
    let mut approvals = read_approvals(state_dir)?;
    for id in rules {
        validate_node_id(id)?;
        let paths = approvals.entry(id.clone()).or_default();
        for file in files {
            paths.insert(file.path.clone(), file.hash.clone());
        }
    }
    fs::create_dir_all(state_dir)?;
    util::write_json_atomic(&state_dir.join(APPROVALS_FILE), &approvals)?;
    Ok(())
}

pub(crate) fn remove_approvals(state_dir: &Path, rule: &str) -> PeerResult<()> {
    let mut approvals = read_approvals(state_dir)?;
    if approvals.remove(rule).is_some() {
        util::write_json_atomic(&state_dir.join(APPROVALS_FILE), &approvals)?;
    }
    Ok(())
}

/// Older versions kept these records under the other side's id instead of the rule's.
pub(crate) fn rename_link(state_dir: &Path, old: &str, new: &str) -> PeerResult<()> {
    let (from, to) = (base_path(state_dir, old)?, base_path(state_dir, new)?);
    if from.is_file() && !to.exists() {
        fs::rename(from, to)?;
    }
    let mut approvals = read_approvals(state_dir)?;
    if let Some(approved) = approvals.remove(old) {
        approvals.insert(new.to_string(), approved);
        util::write_json_atomic(&state_dir.join(APPROVALS_FILE), &approvals)?;
    }
    Ok(())
}

/// Stable identity of a device or SSD folder, kept in its state directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Node {
    id: String,
}

/// Read the node id stored under `directory`, creating one on first use.
pub fn node_id(directory: &Path) -> PeerResult<String> {
    let path = directory.join(NODE_FILE);
    if let Ok(text) = fs::read_to_string(&path) {
        let node: Node = serde_json::from_str(&text)?;
        validate_node_id(&node.id)?;
        return Ok(node.id);
    }
    fs::create_dir_all(directory)?;
    let node = Node {
        id: util::generate_uuid_v4(),
    };
    util::write_json_atomic(&path, &node)?;
    Ok(node.id)
}

/// Node ids name files on disk and arrive from peers.
pub(crate) fn validate_node_id(id: &str) -> PeerResult<()> {
    let valid = !id.is_empty()
        && id.len() <= 64
        && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if valid {
        Ok(())
    } else {
        Err(PeerError::InvalidInput(format!("invalid device id {id:?}")))
    }
}

/// What two folders had in common after their last sync. Each side keeps
/// its own copy; the one with the higher generation is the newer.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LinkBase {
    #[serde(default)]
    pub generation: u64,
    /// The folder this copy was recorded for.
    #[serde(default)]
    pub root: String,
    #[serde(default)]
    pub synced_at: String,
    /// The source, once the other side has become its mirror.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub mirror_of: String,
    #[serde(default)]
    pub entries: BTreeMap<String, FileEntry>,
}

/// A side's memory of a rule.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "state", content = "base", rename_all = "lowercase")]
pub enum StoredBase {
    /// Never synced (or the record was lost).
    Absent,
    /// Recorded for a different folder, so it must not be used: files
    /// missing from the new folder were never deleted by anyone.
    Stale,
    Current(LinkBase),
}

fn base_path(state_dir: &Path, rule: &str) -> PeerResult<PathBuf> {
    validate_node_id(rule)?;
    Ok(state_dir.join(LINKS_DIR).join(format!("{rule}.json")))
}

pub fn load_base(state_dir: &Path, rule: &str, root: &Path) -> PeerResult<StoredBase> {
    let path = base_path(state_dir, rule)?;
    if !path.is_file() {
        return Ok(StoredBase::Absent);
    }
    let base: LinkBase = serde_json::from_str(&fs::read_to_string(path)?)?;
    Ok(if base.root == util::path_string(root) {
        StoredBase::Current(base)
    } else {
        StoredBase::Stale
    })
}

pub(crate) fn has_base(state_dir: &Path, rule: &str) -> PeerResult<bool> {
    Ok(base_path(state_dir, rule)?.is_file())
}

pub fn save_base(state_dir: &Path, rule: &str, base: &LinkBase) -> PeerResult<()> {
    let path = base_path(state_dir, rule)?;
    fs::create_dir_all(state_dir.join(LINKS_DIR))?;
    // One entry per file, so not indented: smaller and faster.
    util::write_bytes_atomic(&path, &serde_json::to_vec(base)?)?;
    Ok(())
}

pub fn remove_base(state_dir: &Path, rule: &str) -> PeerResult<()> {
    let path = base_path(state_dir, rule)?;
    if path.is_file() {
        fs::remove_file(path)?;
    }
    Ok(())
}

fn newest(mine: StoredBase, theirs: StoredBase) -> LinkBase {
    match (mine, theirs) {
        (StoredBase::Stale, _) | (_, StoredBase::Stale) => LinkBase::default(),
        (StoredBase::Current(a), StoredBase::Current(b)) => {
            if b.generation > a.generation {
                b
            } else {
                a
            }
        }
        (StoredBase::Current(base), StoredBase::Absent)
        | (StoredBase::Absent, StoredBase::Current(base)) => base,
        (StoredBase::Absent, StoredBase::Absent) => LinkBase::default(),
    }
}

/// One side of a sync: a folder on this machine, or a paired device.
/// Lets a copy be stopped, and reports the bytes it moves.
pub struct Transfer<'a> {
    pub cancel: &'a CancellationToken,
    /// Called with the bytes moved since the last call.
    pub moved: &'a mut dyn FnMut(u64),
}

/// What a side shows when a sync starts.
pub struct Opened {
    pub files: Manifest,
    pub base: StoredBase,
}

/// The rule two folders are synced by.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Link {
    pub id: String,
    pub way: Way,
}

pub trait Folder {
    fn id(&self) -> &str;
    /// Everything in the folder, and this side's memory of the rule.
    fn open(&mut self, link: &Link) -> PeerResult<Opened>;
    /// Copy `entry` out of this folder to `destination` on this machine.
    fn fetch(
        &mut self,
        entry: &FileEntry,
        destination: &Path,
        transfer: &mut Transfer<'_>,
    ) -> PeerResult<()>;
    /// Store the file at `source` as `entry`, keeping any replaced copy.
    fn put(
        &mut self,
        entry: &FileEntry,
        source: &Path,
        transfer: &mut Transfer<'_>,
    ) -> PeerResult<()>;
    /// Move `entry` to the trash, unless it changed since it was listed.
    fn remove(&mut self, entry: &FileEntry) -> PeerResult<()>;
    /// Rename without copying; fails if the content is not `hash`.
    fn rename(&mut self, from: &str, to: &str, hash: &str) -> PeerResult<()>;
    /// Remember the outcome of this sync.
    fn save(&mut self, link: &Link, base: &LinkBase) -> PeerResult<()>;
}

/// A sync folder on a disk attached to this machine.
pub struct LocalFolder {
    endpoint: LocalEndpoint,
    /// Where this side's node id and link bases live.
    state_dir: PathBuf,
    metadata: PathBuf,
    id: String,
    stamp: String,
    /// The device whose limit on old copies applies, if not this one.
    limit_from: Option<PathBuf>,
    /// Held from [`Folder::open`] so two syncs cannot interleave.
    lease: Option<DestinationLease>,
}

impl LocalFolder {
    /// A sync folder of this device; its identity and history are kept
    /// in the app's private `state_dir`.
    pub fn device(root: &Path, state_dir: &Path) -> PeerResult<Self> {
        Self::open_root(root, Some(state_dir))
    }

    /// A sync folder on an SSD or USB drive, which carries its own
    /// identity so any computer or phone recognises it.
    pub fn drive(root: &Path) -> PeerResult<Self> {
        Self::open_root(root, None)
    }

    /// Limit the old copies on this drive as on the device with this `state_dir`.
    pub fn limit_copies_as(mut self, state_dir: &Path) -> Self {
        self.limit_from = Some(state_dir.to_path_buf());
        self
    }

    fn open_root(root: &Path, state_dir: Option<&Path>) -> PeerResult<Self> {
        // A missing folder must be an error: scanning it as empty would
        // look like the user deleted everything.
        if !root.is_dir() {
            return Err(PeerError::InvalidInput(format!(
                "sync folder is not available: {}",
                root.display()
            )));
        }
        let endpoint = LocalEndpoint::new(root);
        let metadata = match state_dir {
            Some(state_dir) => place::device_metadata(&endpoint, state_dir)?,
            None => place::drive_metadata(&endpoint)?,
        };
        place::settle(&endpoint, &metadata)?;
        for subdir in ["versions", "trash", "staging", "manifests"] {
            fs::create_dir_all(metadata.join(subdir))?;
        }
        place::note_origin(&endpoint.root, &metadata);
        let state_dir = state_dir.map_or_else(|| metadata.clone(), Path::to_path_buf);
        let id = node_id(&state_dir)?;
        let stamp = format!("{}-{}", util::timestamp_slug(), &util::unique_suffix()[..6]);
        Ok(LocalFolder {
            endpoint,
            state_dir,
            metadata,
            id,
            stamp,
            limit_from: None,
            lease: None,
        })
    }

    pub fn root(&self) -> &Path {
        &self.endpoint.root
    }

    /// Where versions, trash and staged downloads are kept.
    pub(crate) fn metadata(&self) -> &Path {
        &self.metadata
    }

    /// Current contents, re-hashing only files that changed.
    pub fn scan(&self) -> PeerResult<Manifest> {
        let cache_path = self.metadata.join("manifests").join("folder-cache.json");
        let mut cache = ScanCache::load(&cache_path);
        let manifest = scan_directory_with_cache(&self.endpoint.root, &mut cache)?;
        // Losing the cache only costs a re-hash next time.
        let _ = cache.save(&cache_path);
        Ok(manifest)
    }

    fn resolve(&self, relative_path: &str) -> PeerResult<PathBuf> {
        crate::network::resolve_peer_path(&self.endpoint.root, relative_path)
    }

    pub(crate) fn path_of(&self, relative_path: &str) -> PeerResult<PathBuf> {
        self.resolve(relative_path)
    }

    /// Refuse to go on while a sync uses this folder, and keep syncs away
    /// until this value is dropped.
    pub(crate) fn lock(&mut self) -> PeerResult<()> {
        if self.lease.is_none() {
            let lease = acquire_lease(&self.metadata, DEFAULT_LEASE_TTL)?;
            self.lease = Some(lease);
        }
        Ok(())
    }

    /// Refuse to change anything once another sync has taken over.
    fn ensure_held(&self) -> PeerResult<()> {
        match &self.lease {
            Some(lease) => Ok(lease.ensure_held()?),
            None => Ok(()),
        }
    }

    /// Move `source` to `path`, keeping what was there in `versions/`.
    pub(crate) fn replace(&self, path: &str, source: &Path) -> PeerResult<()> {
        self.ensure_held()?;
        let target = self.resolve(path)?;
        if target.is_file() {
            let versions = self.metadata.join("versions").join(&self.stamp);
            preserve_file(&target, &versions, path)?;
        }
        move_into_place(source, &target).map_err(|err| explain_name(path, err.into()))
    }

    pub(crate) fn staging(&self, relative_path: &str) -> (PathBuf, PathBuf) {
        staging_paths(&self.metadata.join("staging"), relative_path)
    }

    /// Move a fully verified staged file into the folder.
    pub(crate) fn install(&self, entry: &FileEntry, staged: &Path) -> PeerResult<()> {
        self.replace(&entry.path, staged)?;
        util::set_mtime_best_effort(&self.resolve(&entry.path)?, entry.mtime);
        Ok(())
    }
}

/// Say so when a file most likely failed because of its name: phones and USB
/// drives refuse some characters that a Mac allows.
fn explain_name(path: &str, err: PeerError) -> PeerError {
    let refused = path.split('/').any(|name| {
        name.ends_with(['.', ' ']) || name.contains(['<', '>', ':', '"', '|', '?', '*', '\\'])
    });
    if !refused {
        return err;
    }
    PeerError::InvalidInput(format!(
        "{path} has a name this device or drive cannot store; rename it without \
         < > : \" | ? * \\ and without a dot or space at the end ({err})"
    ))
}

impl Folder for LocalFolder {
    fn id(&self) -> &str {
        &self.id
    }

    fn open(&mut self, link: &Link) -> PeerResult<Opened> {
        self.lock()?;
        let base = load_base(&self.state_dir, &link.id, &self.endpoint.root)?;
        Ok(Opened {
            files: self.scan()?,
            base,
        })
    }

    fn fetch(
        &mut self,
        entry: &FileEntry,
        destination: &Path,
        transfer: &mut Transfer<'_>,
    ) -> PeerResult<()> {
        let source = self.resolve(&entry.path)?;
        let sidecar = destination.with_extension("sidecar");
        let mut done = 0;
        copy_resumable(
            &source,
            destination,
            &sidecar,
            &entry.path,
            entry.size,
            &entry.hash,
            DEFAULT_CHUNK_SIZE,
            transfer.cancel,
            &mut |offset| {
                (transfer.moved)(offset - done);
                done = offset;
                Ok(())
            },
        )?;
        let _ = fs::remove_file(sidecar);
        Ok(())
    }

    fn put(
        &mut self,
        entry: &FileEntry,
        source: &Path,
        transfer: &mut Transfer<'_>,
    ) -> PeerResult<()> {
        crate::storage::ensure_free_space(&self.endpoint.root, entry.size)?;
        let (part, sidecar) = self.staging(&entry.path);
        let mut done = 0;
        copy_resumable(
            source,
            &part,
            &sidecar,
            &entry.path,
            entry.size,
            &entry.hash,
            DEFAULT_CHUNK_SIZE,
            transfer.cancel,
            &mut |offset| {
                (transfer.moved)(offset - done);
                done = offset;
                Ok(())
            },
        )?;
        self.install(entry, &part)?;
        let _ = fs::remove_file(sidecar);
        Ok(())
    }

    fn remove(&mut self, entry: &FileEntry) -> PeerResult<()> {
        self.ensure_held()?;
        let target = self.resolve(&entry.path)?;
        if !target.is_file() {
            return Ok(());
        }
        if crate::hash::hash_file(&target)? != entry.hash {
            return Err(PeerError::Integrity(format!(
                "{} changed since it was listed, so it was not deleted",
                entry.path
            )));
        }
        preserve_file(
            &target,
            &self.metadata.join("trash").join(&self.stamp),
            &entry.path,
        )?;
        prune_empty_parents(&self.endpoint.root, &target);
        Ok(())
    }

    fn rename(&mut self, from: &str, to: &str, hash: &str) -> PeerResult<()> {
        self.ensure_held()?;
        let source = self.resolve(from)?;
        self.resolve(to)?;
        if !move_verified(&self.endpoint, from, to, hash) {
            let failure = PeerError::Integrity(format!("could not rename {from} to {to}"));
            return Err(explain_name(to, failure));
        }
        prune_empty_parents(&self.endpoint.root, &source);
        Ok(())
    }

    fn save(&mut self, link: &Link, base: &LinkBase) -> PeerResult<()> {
        self.ensure_held()?;
        let mut base = base.clone();
        base.root = util::path_string(&self.endpoint.root);
        save_base(&self.state_dir, &link.id, &base)?;
        let limit =
            crate::home::old_copies_limit(self.limit_from.as_ref().unwrap_or(&self.state_dir));
        crate::retention::prune(&self.metadata, limit);
        Ok(())
    }
}

/// Remove directories that a deletion or move left empty.
fn prune_empty_parents(root: &Path, removed: &Path) {
    let mut current = removed.parent();
    while let Some(directory) = current {
        if directory == root || !directory.starts_with(root) || fs::remove_dir(directory).is_err() {
            break;
        }
        current = directory.parent();
    }
}

/// The user's answer to "this file was deleted on one side".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum Decision {
    /// Delete it on the other side too (it goes to the trash).
    Delete,
    /// Keep it, and copy it back to where it was deleted. In a mirror nothing is copied
    /// back, and the next sync asks again.
    Keep,
}

/// Which side of the sync, seen from the device running it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
pub enum Side {
    #[default]
    ThisDevice,
    OtherDevice,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct PendingDeletion {
    pub path: String,
    pub size: u64,
    pub deleted_on: Side,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct FailedFile {
    pub path: String,
    pub error: String,
    /// The side that was to change; `None` for a conflict, which changes both.
    #[serde(default)]
    pub side: Option<Side>,
}

/// The two versions of a file changed on both sides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ConflictCopy {
    pub path: String,
    /// Whose version kept the name; the later edit does.
    pub kept_from: Side,
    /// The new name of the other side's version.
    pub copy: String,
}

/// What a sync did, or with `dry_run` what it would do.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct FolderSyncReport {
    pub sent: Vec<String>,
    pub received: Vec<String>,
    pub deleted_here: Vec<String>,
    pub deleted_there: Vec<String>,
    /// Files changed on both sides; both versions were kept.
    pub conflicts: Vec<String>,
    /// Where each version in `conflicts` went.
    pub conflict_copies: Vec<ConflictCopy>,
    /// Deletions waiting for a [`Decision`]; nothing happened to them.
    pub pending_deletions: Vec<PendingDeletion>,
    pub failed: Vec<FailedFile>,
    pub bytes_total: u64,
    pub cancelled: bool,
    /// How it was synced, and from which side if one way.
    pub mode: SyncMode,
    pub source: Side,
}

impl FolderSyncReport {
    /// True when both folders now match.
    pub fn complete(&self) -> bool {
        self.pending_deletions.is_empty() && self.failed.is_empty() && !self.cancelled
    }
}

#[derive(Default)]
pub struct FolderSyncOptions<'a> {
    pub decisions: BTreeMap<String, Decision>,
    /// Ignore rules; matching files are neither copied nor deleted.
    pub exclusions: Vec<String>,
    /// Let a mirror delete files without asking, except the first time and when there are many.
    pub mirror_deletes: bool,
    /// Only report what would happen.
    pub dry_run: bool,
    pub cancel: CancellationToken,
    pub progress: Option<&'a dyn Fn(&SyncProgress)>,
}

/// One change to apply, in order.
enum Step {
    Send(FileEntry),
    Receive(FileEntry),
    DeleteHere(FileEntry),
    DeleteThere(FileEntry),
    MoveHere(FileEntry, String),
    MoveThere(FileEntry, String),
    /// Both sides changed: the older version is renamed, then both
    /// versions are copied to both sides.
    Conflict {
        mine: FileEntry,
        theirs: FileEntry,
        keep_mine: bool,
        copy: String,
    },
}

impl Step {
    /// The side this changes, or `None` for both.
    fn side(&self) -> Option<Side> {
        match self {
            Step::Receive(_) | Step::DeleteHere(_) | Step::MoveHere(..) => Some(Side::ThisDevice),
            Step::Send(_) | Step::DeleteThere(_) | Step::MoveThere(..) => Some(Side::OtherDevice),
            Step::Conflict { .. } => None,
        }
    }

    fn path(&self) -> &str {
        match self {
            Step::Send(e) | Step::Receive(e) | Step::DeleteHere(e) | Step::DeleteThere(e) => {
                &e.path
            }
            Step::MoveHere(e, _) | Step::MoveThere(e, _) => &e.path,
            Step::Conflict { mine, .. } => &mine.path,
        }
    }

    fn bytes(&self) -> u64 {
        match self {
            Step::Send(e) | Step::Receive(e) => e.size,
            Step::Conflict { mine, theirs, .. } => mine.size + theirs.size,
            _ => 0,
        }
    }
}

struct Planned {
    steps: Vec<Step>,
    report: FolderSyncReport,
    /// The base after this sync, before the steps are applied.
    base: BTreeMap<String, FileEntry>,
    /// The user chose to keep files that a mirror should not have.
    kept_extra: bool,
}

fn renamed(entry: &FileEntry, path: &str) -> FileEntry {
    FileEntry {
        path: path.to_string(),
        ..entry.clone()
    }
}

/// Classify every path, with this device as the source of the plan.
fn classify(
    mine: &Manifest,
    theirs: &Manifest,
    known: &BTreeMap<String, FileEntry>,
    mode: SyncMode,
    source: Side,
) -> Vec<PlanAction> {
    if mode == SyncMode::TwoWay {
        return build_plan(mine, theirs, known);
    }
    let known_only = mode == SyncMode::Backup;
    if source == Side::ThisDevice {
        return build_one_way_plan(mine, theirs, known, known_only);
    }
    let mut actions = build_one_way_plan(theirs, mine, known, known_only);
    for action in &mut actions {
        action.direction = match action.direction {
            Some(Direction::SourceToDestination) => Some(Direction::DestinationToSource),
            Some(Direction::DeleteDestination) => Some(Direction::DeleteSource),
            other => other,
        };
        std::mem::swap(&mut action.source_entry, &mut action.dest_entry);
    }
    actions
}

fn plan(
    mine: &Manifest,
    theirs: &Manifest,
    base: &BTreeMap<String, FileEntry>,
    decisions: &BTreeMap<String, Decision>,
    (mode, source): (SyncMode, Side),
    options: &FolderSyncOptions<'_>,
) -> Planned {
    let mine = apply_exclusions(mine, &options.exclusions);
    let theirs = apply_exclusions(theirs, &options.exclusions);
    let known: BTreeMap<String, FileEntry> = base
        .iter()
        .filter(|(path, _)| !is_excluded(path, &options.exclusions))
        .map(|(path, entry)| (path.clone(), entry.clone()))
        .collect();
    let actions = classify(&mine, &theirs, &known, mode, source);

    // Carry the old base forward; only settled paths change below. Paths
    // gone from both sides are dropped.
    let mut next = base.clone();
    next.retain(|path, _| {
        mine.entries.contains_key(path)
            || theirs.entries.contains_key(path)
            || is_excluded(path, &options.exclusions)
    });

    let mut steps = Vec::new();
    let mut report = FolderSyncReport {
        mode,
        source,
        ..Default::default()
    };
    let mut kept_extra = false;
    let mut handled: BTreeSet<String> = BTreeSet::new();

    // A rename loses nothing, so it needs no approval.
    for (old, new) in detect_renames(&actions) {
        let Some(removed) = actions.iter().find(|a| a.path == old) else {
            continue;
        };
        let step = match removed.direction {
            Some(Direction::DeleteDestination) => theirs
                .entries
                .get(&old)
                .map(|e| Step::MoveThere(e.clone(), new.clone())),
            _ => mine
                .entries
                .get(&old)
                .map(|e| Step::MoveHere(e.clone(), new.clone())),
        };
        if let Some(step) = step {
            steps.push(step);
            handled.insert(old);
            handled.insert(new);
        }
    }

    for action in &actions {
        if handled.contains(&action.path) {
            continue;
        }
        let decision = decisions.get(&action.path);
        if action.kind == ActionKind::Delete && decision != Some(&Decision::Delete) {
            // Nothing is ever copied back to the source.
            let stays = match mode {
                SyncMode::TwoWay => false,
                SyncMode::Mirror => decision == Some(&Decision::Keep),
                SyncMode::Backup => true,
            };
            if stays {
                kept_extra = true;
                next.remove(&action.path);
                continue;
            }
        }
        plan_action(
            action,
            &mine,
            &theirs,
            decisions,
            &mut next,
            &mut steps,
            &mut report,
        );
    }
    report.bytes_total = steps.iter().map(Step::bytes).sum();
    Planned {
        steps,
        report,
        base: next,
        kept_extra,
    }
}

fn plan_action(
    action: &PlanAction,
    mine: &Manifest,
    theirs: &Manifest,
    decisions: &BTreeMap<String, Decision>,
    next: &mut BTreeMap<String, FileEntry>,
    steps: &mut Vec<Step>,
    report: &mut FolderSyncReport,
) {
    let path = &action.path;
    let here = mine.entries.get(path);
    let there = theirs.entries.get(path);
    match action.kind {
        ActionKind::Unchanged => match (here, there) {
            (Some(entry), Some(_)) => {
                next.insert(path.clone(), entry.clone());
            }
            // An extra file in a backup: no longer something both sides hold.
            _ => {
                next.remove(path);
            }
        },
        ActionKind::Add | ActionKind::Update => match action.direction {
            Some(Direction::SourceToDestination) => {
                steps.extend(here.cloned().map(Step::Send));
            }
            _ => steps.extend(there.cloned().map(Step::Receive)),
        },
        ActionKind::Delete => {
            let deleted_on = if here.is_some() {
                Side::OtherDevice
            } else {
                Side::ThisDevice
            };
            let Some(survivor) = here.or(there) else {
                return;
            };
            match (decisions.get(path), deleted_on) {
                (Some(Decision::Delete), Side::OtherDevice) => {
                    steps.push(Step::DeleteHere(survivor.clone()));
                }
                (Some(Decision::Delete), Side::ThisDevice) => {
                    steps.push(Step::DeleteThere(survivor.clone()));
                }
                (Some(Decision::Keep), Side::OtherDevice) => {
                    steps.push(Step::Send(survivor.clone()));
                }
                (Some(Decision::Keep), Side::ThisDevice) => {
                    steps.push(Step::Receive(survivor.clone()));
                }
                (None, _) => report.pending_deletions.push(PendingDeletion {
                    path: path.clone(),
                    size: survivor.size,
                    deleted_on,
                }),
            }
        }
        ActionKind::Conflict => match (here, there) {
            (Some(here), Some(there)) => {
                let keep_mine = here.mtime >= there.mtime;
                let stamp = util::timestamp_slug();
                steps.push(Step::Conflict {
                    mine: here.clone(),
                    theirs: there.clone(),
                    keep_mine,
                    copy: conflict_relative_path(path, &stamp),
                });
            }
            // Deleted on one side, edited on the other: the edit wins.
            (Some(here), None) => steps.push(Step::Send(here.clone())),
            (None, Some(there)) => steps.push(Step::Receive(there.clone())),
            (None, None) => {}
        },
    }
}

/// Make two sync folders match, by the rule `link`. `mine` is the device running the sync.
pub fn sync_folders(
    mine: &mut LocalFolder,
    other: &mut dyn Folder,
    link: &Link,
    options: &FolderSyncOptions<'_>,
) -> PeerResult<FolderSyncReport> {
    let my_id = mine.id().to_string();
    if other.id() == my_id {
        return Err(PeerError::InvalidInput(
            "a folder cannot be synced with itself".to_string(),
        ));
    }
    mine.lock()?;
    let theirs = other.open(link)?;
    let ours = mine.open(link)?;
    let (my_files, their_files) = (ours.files, theirs.files);
    let base = newest(ours.base, theirs.base);
    let way = &link.way;
    let source = way.source_side(&my_id);

    let mut approvals = read_approvals(&mine.state_dir)?;
    let mut approved = approvals.remove(&link.id).unwrap_or_default();
    // An approval only covers the exact content the user saw.
    approved.retain(|path, hash| {
        !my_files.entries.contains_key(path)
            && their_files.entries.get(path).map(|e| &e.hash) == Some(&*hash)
    });
    let mut decisions = options.decisions.clone();
    for path in approved.keys() {
        decisions.entry(path.clone()).or_insert(Decision::Delete);
    }
    let how = (way.mode, source);
    let mut planned = plan(
        &my_files,
        &their_files,
        &base.entries,
        &decisions,
        how,
        options,
    );
    // The first time, the user must see what a mirror deletes.
    let settled = base.mirror_of == way.source;
    if options.mirror_deletes && way.is_mirror() && settled {
        let pending = &planned.report.pending_deletions;
        let target = match source {
            Side::ThisDevice => &their_files,
            Side::OtherDevice => &my_files,
        };
        let many = pending.len() > MANY_DELETIONS && pending.len() * 4 > target.entries.len();
        if !pending.is_empty() && !many {
            for file in pending {
                decisions.insert(file.path.clone(), Decision::Delete);
            }
            planned = plan(
                &my_files,
                &their_files,
                &base.entries,
                &decisions,
                how,
                options,
            );
        }
    }
    let Planned {
        steps,
        mut report,
        base: mut next,
        kept_extra,
    } = planned;

    if options.dry_run {
        for step in &steps {
            describe(step, &mut report);
        }
        return Ok(report);
    }

    let mut progress = SyncProgress {
        files_done: 0,
        files_total: steps.len() as u64,
        bytes_done: 0,
        bytes_total: report.bytes_total,
        current_path: None,
    };
    for step in &steps {
        if options.cancel.is_cancelled() {
            report.cancelled = true;
            break;
        }
        progress.current_path = Some(step.path().to_string());
        emit(options, &progress);
        let after = progress.bytes_done + step.bytes();
        let applied = {
            let mut shown = Instant::now();
            let mut moved = |bytes: u64| {
                progress.bytes_done = (progress.bytes_done + bytes).min(after);
                if shown.elapsed() >= PROGRESS_INTERVAL {
                    shown = Instant::now();
                    emit(options, &progress);
                }
            };
            let mut transfer = Transfer {
                cancel: &options.cancel,
                moved: &mut moved,
            };
            apply(step, mine, other, &mut next, &mut transfer)
        };
        match applied {
            Ok(()) => describe(step, &mut report),
            // A broken connection cannot continue.
            Err(err @ PeerError::Protocol(_)) => return Err(err),
            // Stopped during a file; what was copied is kept for next time.
            Err(PeerError::Cancelled(_)) => {
                report.cancelled = true;
                break;
            }
            Err(err) => report.failed.push(FailedFile {
                path: step.path().to_string(),
                error: err.detail(),
                side: step.side(),
            }),
        }
        progress.files_done += 1;
        progress.bytes_done = after;
        emit(options, &progress);
    }

    let record = LinkBase {
        generation: base.generation + 1,
        root: String::new(),
        synced_at: util::utc_now_iso(),
        mirror_of: if way.is_mirror() && (settled || (report.complete() && !kept_extra)) {
            way.source.clone()
        } else {
            String::new()
        },
        entries: next,
    };
    // Keep only approvals that could not be carried out yet.
    approved.retain(|path, _| record.entries.contains_key(path));
    if !approved.is_empty() {
        approvals.insert(link.id.clone(), approved);
    }
    if mine.state_dir.join(APPROVALS_FILE).is_file() {
        util::write_json_atomic(&mine.state_dir.join(APPROVALS_FILE), &approvals)?;
    }
    mine.save(link, &record)?;
    other.save(link, &record)?;
    Ok(report)
}

fn emit(options: &FolderSyncOptions<'_>, progress: &SyncProgress) {
    if let Some(callback) = options.progress {
        callback(progress);
    }
}

fn describe(step: &Step, report: &mut FolderSyncReport) {
    let path = step.path().to_string();
    match step {
        Step::Send(_) => report.sent.push(path),
        Step::Receive(_) => report.received.push(path),
        Step::DeleteHere(_) => report.deleted_here.push(path),
        Step::DeleteThere(_) => report.deleted_there.push(path),
        Step::MoveHere(_, to) => report.received.push(to.clone()),
        Step::MoveThere(_, to) => report.sent.push(to.clone()),
        Step::Conflict {
            keep_mine, copy, ..
        } => {
            report.conflict_copies.push(ConflictCopy {
                path: path.clone(),
                kept_from: if *keep_mine {
                    Side::ThisDevice
                } else {
                    Side::OtherDevice
                },
                copy: copy.clone(),
            });
            report.conflicts.push(path);
        }
    }
}

/// Copy a file from the other side into this folder.
fn receive(
    mine: &mut LocalFolder,
    other: &mut dyn Folder,
    entry: &FileEntry,
    transfer: &mut Transfer<'_>,
) -> PeerResult<()> {
    crate::storage::ensure_free_space(mine.root(), entry.size)?;
    let (part, sidecar) = mine.staging(&entry.path);
    if let Some(parent) = part.parent() {
        fs::create_dir_all(parent)?;
    }
    other.fetch(entry, &part, transfer)?;
    mine.install(entry, &part)?;
    let _ = fs::remove_file(sidecar);
    Ok(())
}

fn send(
    mine: &mut LocalFolder,
    other: &mut dyn Folder,
    entry: &FileEntry,
    transfer: &mut Transfer<'_>,
) -> PeerResult<()> {
    let source = mine.path_of(&entry.path)?;
    other.put(entry, &source, transfer)
}

fn apply(
    step: &Step,
    mine: &mut LocalFolder,
    other: &mut dyn Folder,
    base: &mut BTreeMap<String, FileEntry>,
    transfer: &mut Transfer<'_>,
) -> PeerResult<()> {
    match step {
        Step::Send(entry) => {
            send(mine, other, entry, transfer)?;
            base.insert(entry.path.clone(), entry.clone());
        }
        Step::Receive(entry) => {
            receive(mine, other, entry, transfer)?;
            base.insert(entry.path.clone(), entry.clone());
        }
        Step::DeleteHere(entry) => {
            mine.remove(entry)?;
            base.remove(&entry.path);
        }
        Step::DeleteThere(entry) => {
            other.remove(entry)?;
            base.remove(&entry.path);
        }
        Step::MoveHere(entry, to) => {
            mine.rename(&entry.path, to, &entry.hash)?;
            base.remove(&entry.path);
            base.insert(to.clone(), renamed(entry, to));
        }
        Step::MoveThere(entry, to) => {
            other.rename(&entry.path, to, &entry.hash)?;
            base.remove(&entry.path);
            base.insert(to.clone(), renamed(entry, to));
        }
        Step::Conflict {
            mine: here,
            theirs: there,
            keep_mine,
            copy,
        } => {
            let loser = if *keep_mine { there } else { here };
            let loser_copy = renamed(loser, copy);
            if *keep_mine {
                other.rename(&there.path, copy, &there.hash)?;
                send(mine, other, here, transfer)?;
                receive(mine, other, &loser_copy, transfer)?;
                base.insert(here.path.clone(), here.clone());
            } else {
                mine.rename(&here.path, copy, &here.hash)?;
                receive(mine, other, there, transfer)?;
                send(mine, other, &loser_copy, transfer)?;
                base.insert(there.path.clone(), there.clone());
            }
            base.insert(copy.clone(), loser_copy);
        }
    }
    Ok(())
}

/// How one side's files compare with what it last shared with another,
/// without contacting it. Drives the device cards, file tags and stats.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkStatus {
    /// Empty if never synced.
    pub synced_at: String,
    /// New or edited here since then.
    pub waiting: Vec<String>,
    /// Deleted here since then.
    pub deleted: Vec<String>,
}

/// [`link_status`] with only what a sync by this rule would settle. In a copy of the other side
/// those are the files that were edited or deleted here: they come back. What was added here is
/// left for the next sync, which may ask about it.
pub(crate) fn link_status_by(
    current: &Manifest,
    base: &StoredBase,
    way: &Way,
    me: &str,
) -> LinkStatus {
    let mut status = link_status(current, base);
    if way.source_side(me) == Side::OtherDevice {
        if let StoredBase::Current(base) = base {
            status
                .waiting
                .retain(|path| base.entries.contains_key(path));
        } else {
            status.waiting.clear();
        }
        status.waiting.append(&mut status.deleted);
        status.waiting.sort();
    } else if way.mode == SyncMode::Backup {
        status.deleted.clear();
    }
    status
}

pub fn link_status(current: &Manifest, base: &StoredBase) -> LinkStatus {
    let empty = LinkBase::default();
    let base = match base {
        StoredBase::Current(base) => base,
        _ => &empty,
    };
    LinkStatus {
        synced_at: base.synced_at.clone(),
        waiting: current
            .entries
            .iter()
            .filter(|(path, entry)| base.entries.get(*path).map(|b| &b.hash) != Some(&entry.hash))
            .map(|(path, _)| path.clone())
            .collect(),
        deleted: base
            .entries
            .keys()
            .filter(|path| !current.entries.contains_key(*path))
            .cloned()
            .collect(),
    }
}
