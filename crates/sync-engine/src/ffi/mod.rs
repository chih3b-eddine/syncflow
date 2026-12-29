//! UniFFI interface for the apps and the CLI. Calls block, so run them off the UI thread.

mod features;
mod peer;

pub use features::*;
pub use peer::*;

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use crate::control::{CancellationToken, SyncProgress as EngineProgress};
use crate::duplicates;
use crate::error::Error as EngineError;
use crate::library;
use crate::model;
use crate::recovery::{RecoveryReport as EngineRecoveryReport, StagingRecovery as EngineStaging};

/// Engine error, as seen by the apps and the CLI.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Error)]
pub enum SyncError {
    Io {
        detail: String,
    },
    Json {
        detail: String,
    },
    Integrity {
        detail: String,
    },
    InvalidInput {
        detail: String,
    },
    Cancelled {
        detail: String,
    },
    /// Another sync holds the destination lease, or this run's lease was
    /// taken over after expiry. Retry once the other sync finishes.
    LeaseHeld {
        detail: String,
    },
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SyncError::Io { detail: message } => write!(f, "io error: {message}"),
            SyncError::Json { detail: message } => write!(f, "json error: {message}"),
            SyncError::Integrity { detail: message } => write!(f, "integrity error: {message}"),
            SyncError::InvalidInput { detail: message } => write!(f, "invalid input: {message}"),
            SyncError::Cancelled { detail: message } => write!(f, "cancelled: {message}"),
            SyncError::LeaseHeld { detail: message } => {
                write!(f, "destination lease held: {message}")
            }
        }
    }
}

impl std::error::Error for SyncError {}

impl From<EngineError> for SyncError {
    fn from(error: EngineError) -> Self {
        match error {
            EngineError::Io(err) => SyncError::Io {
                detail: err.to_string(),
            },
            EngineError::Json(err) => SyncError::Json {
                detail: err.to_string(),
            },
            EngineError::Integrity(message) => SyncError::Integrity { detail: message },
            EngineError::InvalidInput(message) => SyncError::InvalidInput { detail: message },
            EngineError::Cancelled(message) => SyncError::Cancelled { detail: message },
            EngineError::LeaseHeld(message) => SyncError::LeaseHeld { detail: message },
        }
    }
}

type FfiResult<T> = Result<T, SyncError>;

/// `usize` counts as the `u64` map UniFFI can carry. Every key the
/// engine produces is present, even at 0.
fn counts_map(counts: std::collections::BTreeMap<String, usize>) -> HashMap<String, u64> {
    counts
        .into_iter()
        .map(|(name, count)| (name, count as u64))
        .collect()
}

/// Synchronization modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SyncMode {
    Backup,
    Mirror,
    TwoWay,
}

impl From<model::SyncMode> for SyncMode {
    fn from(mode: model::SyncMode) -> Self {
        match mode {
            model::SyncMode::Backup => SyncMode::Backup,
            model::SyncMode::Mirror => SyncMode::Mirror,
            model::SyncMode::TwoWay => SyncMode::TwoWay,
        }
    }
}

impl From<SyncMode> for model::SyncMode {
    fn from(mode: SyncMode) -> Self {
        match mode {
            SyncMode::Backup => model::SyncMode::Backup,
            SyncMode::Mirror => model::SyncMode::Mirror,
            SyncMode::TwoWay => model::SyncMode::TwoWay,
        }
    }
}

/// What planning decided to do with one path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ActionKind {
    Add,
    Update,
    Delete,
    Unchanged,
    Conflict,
}

impl From<model::ActionKind> for ActionKind {
    fn from(kind: model::ActionKind) -> Self {
        match kind {
            model::ActionKind::Add => ActionKind::Add,
            model::ActionKind::Update => ActionKind::Update,
            model::ActionKind::Delete => ActionKind::Delete,
            model::ActionKind::Unchanged => ActionKind::Unchanged,
            model::ActionKind::Conflict => ActionKind::Conflict,
        }
    }
}

/// Direction an action flows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Direction {
    SourceToDestination,
    DestinationToSource,
    DeleteDestination,
    DeleteSource,
}

impl From<model::Direction> for Direction {
    fn from(direction: model::Direction) -> Self {
        match direction {
            model::Direction::SourceToDestination => Direction::SourceToDestination,
            model::Direction::DestinationToSource => Direction::DestinationToSource,
            model::Direction::DeleteDestination => Direction::DeleteDestination,
            model::Direction::DeleteSource => Direction::DeleteSource,
        }
    }
}

/// Outcome status of executing one planned action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ActionStatus {
    Applied,
    Unchanged,
    Conflict,
    Failed,
    Cancelled,
}

impl From<model::ActionStatus> for ActionStatus {
    fn from(status: model::ActionStatus) -> Self {
        match status {
            model::ActionStatus::Applied => ActionStatus::Applied,
            model::ActionStatus::Unchanged => ActionStatus::Unchanged,
            model::ActionStatus::Conflict => ActionStatus::Conflict,
            model::ActionStatus::Failed => ActionStatus::Failed,
            model::ActionStatus::Cancelled => ActionStatus::Cancelled,
        }
    }
}

/// One file in a manifest. `path` is relative and POSIX-separated;
/// `mtime` is epoch seconds, as in the manifest JSON.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FileEntry {
    pub path: String,
    pub size: u64,
    pub mtime: f64,
    pub hash: String,
}

impl From<model::FileEntry> for FileEntry {
    fn from(entry: model::FileEntry) -> Self {
        FileEntry {
            path: entry.path,
            size: entry.size,
            mtime: entry.mtime,
            hash: entry.hash,
        }
    }
}

impl From<FileEntry> for model::FileEntry {
    fn from(entry: FileEntry) -> Self {
        model::FileEntry {
            path: entry.path,
            size: entry.size,
            mtime: entry.mtime,
            hash: entry.hash,
        }
    }
}

/// A snapshot of a directory tree, keyed by relative POSIX path.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Manifest {
    pub schema_version: u32,
    pub hash_algorithm: String,
    pub root: String,
    pub scanned_at: String,
    pub entries: HashMap<String, FileEntry>,
}

impl From<model::Manifest> for Manifest {
    fn from(manifest: model::Manifest) -> Self {
        Manifest {
            schema_version: manifest.schema_version,
            hash_algorithm: manifest.hash_algorithm,
            root: manifest.root,
            scanned_at: manifest.scanned_at,
            entries: manifest
                .entries
                .into_iter()
                .map(|(path, entry)| (path, FileEntry::from(entry)))
                .collect(),
        }
    }
}

impl From<Manifest> for model::Manifest {
    fn from(manifest: Manifest) -> Self {
        model::Manifest {
            schema_version: manifest.schema_version,
            hash_algorithm: manifest.hash_algorithm,
            root: manifest.root,
            scanned_at: manifest.scanned_at,
            entries: manifest
                .entries
                .into_iter()
                .map(|(path, entry)| (path, model::FileEntry::from(entry)))
                .collect(),
        }
    }
}

/// One classified path in a sync plan.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PlanAction {
    pub kind: ActionKind,
    pub path: String,
    pub direction: Option<Direction>,
    pub reason: String,
    pub source_entry: Option<FileEntry>,
    pub dest_entry: Option<FileEntry>,
}

impl From<model::PlanAction> for PlanAction {
    fn from(action: model::PlanAction) -> Self {
        PlanAction {
            kind: action.kind.into(),
            path: action.path,
            direction: action.direction.map(Direction::from),
            reason: action.reason,
            source_entry: action.source_entry.map(FileEntry::from),
            dest_entry: action.dest_entry.map(FileEntry::from),
        }
    }
}

/// The dry-run result of comparing source, destination and checkpoint.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SyncPlan {
    pub mode: SyncMode,
    pub source_root: String,
    pub dest_root: String,
    pub actions: Vec<PlanAction>,
    /// Count of actions per kind name (`add`/`update`/`delete`/
    /// `unchanged`/`conflict`); every kind is present, even at 0.
    pub counts: HashMap<String, u64>,
}

impl From<model::SyncPlan> for SyncPlan {
    fn from(plan: model::SyncPlan) -> Self {
        let counts = counts_map(plan.counts());
        SyncPlan {
            mode: plan.mode.into(),
            source_root: plan.source_root,
            dest_root: plan.dest_root,
            actions: plan.actions.into_iter().map(PlanAction::from).collect(),
            counts,
        }
    }
}

/// Outcome of executing one planned action.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ActionResult {
    pub action: PlanAction,
    pub status: ActionStatus,
    pub detail: String,
    pub resumed_from_bytes: u64,
    pub preserved_path: Option<String>,
    pub conflict_copy: Option<String>,
}

impl From<model::ActionResult> for ActionResult {
    fn from(result: model::ActionResult) -> Self {
        ActionResult {
            action: result.action.into(),
            status: result.status.into(),
            detail: result.detail,
            resumed_from_bytes: result.resumed_from_bytes,
            preserved_path: result.preserved_path,
            conflict_copy: result.conflict_copy,
        }
    }
}

/// Outcome of a whole sync run, including where records were written.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SyncResult {
    pub transaction_id: String,
    pub mode: SyncMode,
    pub source_root: String,
    pub dest_root: String,
    pub started_at: String,
    pub finished_at: String,
    pub results: Vec<ActionResult>,
    /// Number of results per status; every status is present.
    pub counts: HashMap<String, u64>,
    pub checkpoint_path: Option<String>,
    pub journal_path: Option<String>,
    pub history_path: Option<String>,
    /// True only if nothing failed, conflicted or was cancelled.
    pub success: bool,
    /// True when the caller cancelled the run via a [`SyncCancelHandle`].
    pub cancelled: bool,
    /// Crash-recovery replay performed at sync start, when an
    /// interrupted previous run was found.
    pub recovery: Option<RecoveryReport>,
}

impl From<model::SyncResult> for SyncResult {
    fn from(result: model::SyncResult) -> Self {
        let success = result.success();
        let counts = counts_map(result.counts());
        SyncResult {
            transaction_id: result.transaction_id,
            mode: result.mode.into(),
            source_root: result.source_root,
            dest_root: result.dest_root,
            started_at: result.started_at,
            finished_at: result.finished_at,
            results: result.results.into_iter().map(ActionResult::from).collect(),
            counts,
            checkpoint_path: result.checkpoint_path,
            journal_path: result.journal_path,
            history_path: result.history_path,
            success,
            cancelled: result.cancelled,
            recovery: result.recovery.map(RecoveryReport::from),
        }
    }
}

/// Progress of a running sync.
/// Unchanged files are not counted; `bytes_done` includes resumed bytes.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncProgress {
    pub files_done: u64,
    pub files_total: u64,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub current_path: Option<String>,
}

impl From<EngineProgress> for SyncProgress {
    fn from(progress: EngineProgress) -> Self {
        SyncProgress {
            files_done: progress.files_done,
            files_total: progress.files_total,
            bytes_done: progress.bytes_done,
            bytes_total: progress.bytes_total,
            current_path: progress.current_path,
        }
    }
}

/// Progress callback, called on the sync thread.
/// It must be quick, must not throw, and may only call `cancel()`.
#[uniffi::export(callback_interface)]
pub trait SyncProgressListener: Send + Sync {
    fn on_progress(&self, progress: SyncProgress);
}

/// Cancels or pauses one sync run, from any thread. Use a new handle per run.
#[derive(Debug, Default, uniffi::Object)]
pub struct SyncCancelHandle {
    pub(crate) token: CancellationToken,
}

#[uniffi::export]
impl SyncCancelHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(SyncCancelHandle::default())
    }

    pub fn cancel(&self) {
        self.token.cancel();
    }

    pub fn is_cancelled(&self) -> bool {
        self.token.is_cancelled()
    }

    /// Pause at the next file/chunk boundary (queue pause).
    pub fn pause(&self) {
        self.token.pause();
    }

    pub fn resume(&self) {
        self.token.resume();
    }

    pub fn is_paused(&self) -> bool {
        self.token.is_paused()
    }
}

/// What crash recovery found for one staging `.part` + sidecar pair.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct StagingRecovery {
    pub relative_path: Option<String>,
    pub part_path: String,
    pub part_bytes: u64,
    pub sidecar_bytes: Option<u64>,
    pub resumable: bool,
    pub action: String,
}

impl From<EngineStaging> for StagingRecovery {
    fn from(staging: EngineStaging) -> Self {
        StagingRecovery {
            relative_path: staging.relative_path,
            part_path: staging.part_path,
            part_bytes: staging.part_bytes,
            sidecar_bytes: staging.sidecar_bytes,
            resumable: staging.resumable,
            action: staging.action,
        }
    }
}

/// What crash recovery found and repaired.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RecoveryReport {
    pub recovered_journals: Vec<String>,
    pub recovered_transaction_ids: Vec<String>,
    pub staging: Vec<StagingRecovery>,
    pub checkpoint_untouched: bool,
}

impl From<EngineRecoveryReport> for RecoveryReport {
    fn from(report: EngineRecoveryReport) -> Self {
        RecoveryReport {
            recovered_journals: report.recovered_journals,
            recovered_transaction_ids: report.recovered_transaction_ids,
            staging: report
                .staging
                .into_iter()
                .map(StagingRecovery::from)
                .collect(),
            checkpoint_untouched: report.checkpoint_untouched,
        }
    }
}

/// Files with identical content (same hash and size).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DuplicateGroup {
    pub hash: String,
    pub size: u64,
    pub paths: Vec<String>,
}

impl From<duplicates::DuplicateGroup> for DuplicateGroup {
    fn from(group: duplicates::DuplicateGroup) -> Self {
        DuplicateGroup {
            hash: group.hash,
            size: group.size,
            paths: group.paths,
        }
    }
}

/// Files sharing a filename but holding different content.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NameCollision {
    pub name: String,
    pub paths: Vec<String>,
    pub hashes: Vec<String>,
}

impl From<duplicates::NameCollision> for NameCollision {
    fn from(collision: duplicates::NameCollision) -> Self {
        NameCollision {
            name: collision.name,
            paths: collision.paths,
            hashes: collision.hashes,
        }
    }
}

/// Identity of a portable library, as stored in `library.json`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LibraryInfo {
    pub library_id: String,
    pub name: String,
    pub schema_version: u32,
    pub created_at: String,
    pub root: String,
    /// True only when the call that produced this value created the library.
    pub created: bool,
}

impl From<library::LibraryInfo> for LibraryInfo {
    fn from(info: library::LibraryInfo) -> Self {
        LibraryInfo {
            library_id: info.library_id,
            name: info.name,
            schema_version: info.schema_version,
            created_at: info.created_at,
            root: info.root.to_string_lossy().into_owned(),
            created: info.created,
        }
    }
}

/// Contents summary of a portable library.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LibraryStatus {
    pub library_id: String,
    pub name: String,
    pub schema_version: u32,
    pub created_at: String,
    pub root: String,
    pub data_categories: HashMap<String, u64>,
    pub data_files: u64,
    pub data_bytes: u64,
    pub user_files: u64,
    pub user_bytes: u64,
    pub history_runs: u64,
}

impl From<library::LibraryStatus> for LibraryStatus {
    fn from(status: library::LibraryStatus) -> Self {
        LibraryStatus {
            library_id: status.library_id,
            name: status.name,
            schema_version: status.schema_version,
            created_at: status.created_at,
            root: status.root,
            data_categories: status
                .data_categories
                .into_iter()
                .map(|(name, count)| (name, count as u64))
                .collect(),
            data_files: status.data_files as u64,
            data_bytes: status.data_bytes,
            user_files: status.user_files as u64,
            user_bytes: status.user_bytes,
            history_runs: status.history_runs as u64,
        }
    }
}

/// Stateless entry point to the engine: each call is one operation.
#[derive(Debug, Default, uniffi::Object)]
pub struct SyncEngine;

#[uniffi::export]
impl SyncEngine {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(SyncEngine)
    }

    /// Preview a sync without changing anything.
    /// Pass the same `exclusions` to the sync that follows.
    pub fn plan_directories(
        &self,
        source_dir: String,
        dest_dir: String,
        mode: SyncMode,
        exclusions: Vec<String>,
    ) -> FfiResult<SyncPlan> {
        let plan = crate::sync::plan_directories_with_exclusions(
            &PathBuf::from(source_dir),
            &PathBuf::from(dest_dir),
            mode.into(),
            &exclusions,
        )?;
        Ok(plan.into())
    }

    /// Run a sync. `exclusions` are globs, ignored on both sides.
    pub fn sync_directories(
        &self,
        source_dir: String,
        dest_dir: String,
        mode: SyncMode,
        exclusions: Vec<String>,
    ) -> FfiResult<SyncResult> {
        let options = crate::sync::SyncOptions {
            exclusions,
            ..crate::sync::SyncOptions::default()
        };
        let result = crate::sync::sync_directories_with_control(
            &PathBuf::from(source_dir),
            &PathBuf::from(dest_dir),
            mode.into(),
            &options,
            None,
            &CancellationToken::new(),
        )?;
        Ok(result.into())
    }

    /// Run a sync with progress and cancellation.
    /// A cancelled run returns `cancelled == true`, not an error, and can be resumed.
    pub fn sync_directories_with_progress(
        &self,
        source_dir: String,
        dest_dir: String,
        mode: SyncMode,
        exclusions: Vec<String>,
        listener: Option<Box<dyn SyncProgressListener>>,
        cancel_handle: Option<Arc<SyncCancelHandle>>,
    ) -> FfiResult<SyncResult> {
        self.sync_selection(
            source_dir,
            dest_dir,
            mode,
            exclusions,
            Vec::new(),
            listener,
            cancel_handle,
        )
    }

    /// Like [`Self::sync_directories_with_progress`], limited to
    /// `selection`: relative files or folders. An empty list means all.
    #[allow(clippy::too_many_arguments)]
    pub fn sync_selection(
        &self,
        source_dir: String,
        dest_dir: String,
        mode: SyncMode,
        exclusions: Vec<String>,
        selection: Vec<String>,
        listener: Option<Box<dyn SyncProgressListener>>,
        cancel_handle: Option<Arc<SyncCancelHandle>>,
    ) -> FfiResult<SyncResult> {
        let token = cancel_handle
            .as_ref()
            .map(|handle| handle.token.clone())
            .unwrap_or_default();
        let callback = listener.map(|listener| {
            move |progress: &EngineProgress| {
                listener.on_progress(SyncProgress::from(progress.clone()));
            }
        });
        let options = crate::sync::SyncOptions {
            exclusions,
            selection,
            ..crate::sync::SyncOptions::default()
        };
        let result = crate::sync::sync_directories_with_control(
            &PathBuf::from(source_dir),
            &PathBuf::from(dest_dir),
            mode.into(),
            &options,
            callback
                .as_ref()
                .map(|callback| callback as &dyn Fn(&EngineProgress)),
            &token,
        )?;
        Ok(result.into())
    }

    /// Repair what an interrupted sync left behind, without syncing.
    pub fn recover_destination(&self, dest_dir: String) -> FfiResult<RecoveryReport> {
        let report = crate::sync::recover_destination(&PathBuf::from(dest_dir))?;
        Ok(report.into())
    }

    pub fn scan_directory(&self, root: String) -> FfiResult<Manifest> {
        let manifest = crate::scan::scan_directory(&PathBuf::from(root))?;
        Ok(manifest.into())
    }

    /// Idempotent: recognizes an existing library, preserving its identity.
    pub fn init_library(&self, root: String, name: Option<String>) -> FfiResult<LibraryInfo> {
        let info = library::init_library(&PathBuf::from(root), name.as_deref())?;
        Ok(info.into())
    }

    pub fn recognize_library(&self, root: String) -> FfiResult<Option<LibraryInfo>> {
        let info = library::recognize_library(&PathBuf::from(root))?;
        Ok(info.map(LibraryInfo::from))
    }

    pub fn library_status(&self, root: String) -> FfiResult<LibraryStatus> {
        let status = library::library_status(&PathBuf::from(root))?;
        Ok(status.into())
    }

    pub fn find_exact_duplicates(&self, manifest: Manifest) -> Vec<DuplicateGroup> {
        let manifest = model::Manifest::from(manifest);
        duplicates::find_exact_duplicates(&manifest)
            .into_iter()
            .map(DuplicateGroup::from)
            .collect()
    }

    pub fn find_name_collisions(&self, manifest: Manifest) -> Vec<NameCollision> {
        let manifest = model::Manifest::from(manifest);
        duplicates::find_name_collisions(&manifest)
            .into_iter()
            .map(NameCollision::from)
            .collect()
    }

    pub fn hash_file(&self, path: String) -> FfiResult<String> {
        Ok(crate::hash::hash_file(&PathBuf::from(path))?)
    }

    /// Parse `"backup"` | `"mirror"` | `"two-way"` (case-insensitive).
    pub fn parse_sync_mode(&self, value: String) -> FfiResult<SyncMode> {
        Ok(model::SyncMode::parse(&value)?.into())
    }
}
