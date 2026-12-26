//! UniFFI surface for the native apps (plan §5.2).
//!
//! This module is the adapter layer between the engine's internal model
//! types ([`crate::model`], [`crate::library`], [`crate::duplicates`]) and
//! the types Swift (macOS), Kotlin (Android) and Python (the CLI)
//! call. It replaces the
//! earlier UDL contract (`uniffi/syncflow.udl`, retired when the bindings
//! were wired up): UniFFI's proc-macro mode keeps the interface definition
//! in the Rust source, so the contract cannot drift from the
//! implementation. The exposed names and shapes are the ones the UDL
//! defined.
//!
//! Mapping notes:
//! - Paths cross as `String` and become [`PathBuf`] here. That suits
//!   macOS and app-private Android storage; Android Storage Access
//!   Framework URIs are not paths, so the Android client still needs an
//!   endpoint adapter before it can drive this engine over SAF folders.
//! - Manifest entries cross as a `HashMap` (UniFFI's map type); the
//!   engine's sorted `BTreeMap` is restored on the way back in.
//! - Counts that are `usize` internally cross as `u64` (UniFFI has no
//!   `usize`).
//! - [`SyncResult::success`] is derived in Rust so callers do not
//!   reimplement the checkpoint gate.
//!
//! Each call is one blocking scan/plan/sync operation, so native callers
//! should run it off the UI thread.
//! [`SyncEngine::sync_directories_with_progress`] additionally takes a
//! [`SyncProgressListener`] callback and a [`SyncCancelHandle`] so the
//! UI can show progress and cancel cooperatively between files/chunks.
//! Connection adapters remain future interface additions.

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

/// Error type crossing the FFI boundary. Mirrors [`crate::Error`] with the
/// message preserved; the original error kinds stay distinguishable so
/// native UIs can react differently to e.g. integrity failures.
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

/// Synchronization modes from plan §4.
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
    /// Count of results per status name (`applied`/`unchanged`/
    /// `conflict`/`failed`/`cancelled`); every status is present,
    /// even at 0.
    pub counts: HashMap<String, u64>,
    pub checkpoint_path: Option<String>,
    pub journal_path: Option<String>,
    pub history_path: Option<String>,
    /// Derived in Rust: true only when nothing failed, no conflict is
    /// unresolved and the run was not cancelled — the gate for
    /// advancing the checkpoint.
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

/// Progress snapshot pushed to a [`SyncProgressListener`] during
/// [`SyncEngine::sync_directories_with_progress`]. `files_total` counts
/// actionable plan entries (unchanged paths excluded); `bytes_total`
/// sums sender sizes for add/update actions and `bytes_done` includes
/// resumed staging bytes. `current_path` is `None` in the initial and
/// final snapshots of a completed run.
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

/// Foreign-implemented progress callback. Called on the thread running
/// the sync, after planning, before each actionable file, after each
/// transfer chunk, after each file, and once at the end. Implementations
/// must be quick, must not throw/raise, and must not call back into the
/// engine; hop to the UI thread to update views. Calling `cancel()` on the run's
/// [`SyncCancelHandle`] from inside the callback is supported and is
/// the usual way to stop after a progress threshold.
#[uniffi::export(callback_interface)]
pub trait SyncProgressListener: Send + Sync {
    fn on_progress(&self, progress: SyncProgress);
}

/// Cancellation handle for one sync run. Create it, pass it to
/// [`SyncEngine::sync_directories_with_progress`], and call `cancel()`
/// from any thread to stop the run at the next file/chunk boundary.
/// One-shot: create a fresh handle per run.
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

/// Outcome of crash-recovery replay for a destination: interrupted
/// journals marked `recovered`, staging validated for resume, and the
/// checkpoint explicitly untouched.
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

/// The engine facade exposed to Swift/Kotlin/Python. Stateless: each call is one
/// scan/plan/sync operation against local directories, mirroring the free
/// functions in this crate.
#[derive(Debug, Default, uniffi::Object)]
pub struct SyncEngine;

#[uniffi::export]
impl SyncEngine {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(SyncEngine)
    }

    /// Dry-run classification; modifies nothing. `exclusions` are
    /// fnmatch globs (path or basename match): matching paths are
    /// invisible to planning on both sides, so a mirror plan never
    /// proposes deleting an excluded destination file. Pass the same
    /// exclusions the following sync will use (mirror confirmation).
    ///
    /// Breaking change: `exclusions` was added after `mode`; bindings
    /// are regenerated and no app consumed the old signature yet.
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

    /// Execute a sync; the checkpoint advances only on a fully
    /// successful run. `exclusions` behave as in
    /// [`SyncEngine::plan_directories`].
    ///
    /// Breaking change: `exclusions` was added after `mode`; bindings
    /// are regenerated and no app consumed the old signature yet.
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

    /// Execute a sync with progress callbacks and cooperative
    /// cancellation. Either argument may be `None`. A cancelled run
    /// returns a result with `cancelled == true` (not an error): the
    /// checkpoint does not advance and partial transfers stay resumable
    /// in staging. Refused with `LeaseHeld` while another sync holds
    /// the destination lease. `exclusions` behave as in
    /// [`SyncEngine::plan_directories`].
    ///
    /// Breaking change: `exclusions` was added after `mode`; bindings
    /// are regenerated and no app consumed the old signature yet.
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

    /// Replay crash recovery for a destination without syncing: mark
    /// interrupted (`in_progress`) journals recovered and validate
    /// staging for resume. Refused with `LeaseHeld` while a sync is
    /// running against the destination.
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

// ===========================================================================
// BEGIN peer-sync FFI (network.rs) — appended section.
//
// Everything below this banner is the peer-sync surface; it is kept in
// one delimited block so concurrent edits to the local-sync surface
// above merge cleanly. It exposes the client operations (discover /
// pair / sync) as free functions and the server/responder lifecycles as
// UniFFI objects with an explicit, idempotent `stop()` (dropping the
// handle also stops the underlying server). Calls block on network I/O,
// so native callers must run them off the UI thread. Progress callbacks
// are not exposed yet, matching the local-sync surface.
//
// TLS is opt-in per call; errors surface as `PeerSyncError::Tls`.
// ===========================================================================

use std::sync::Mutex;
use std::time::Duration;

use crate::network;

/// Error type for peer operations, preserving the distinctions native
/// UIs need (re-pair on `Authentication`, show the code again on
/// `Pairing`, ...). Separate from [`SyncError`] so the local-sync
/// contract above does not change.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Error)]
pub enum PeerSyncError {
    Io { detail: String },
    Json { detail: String },
    Integrity { detail: String },
    InvalidInput { detail: String },
    Authentication { detail: String },
    Pairing { detail: String },
    Protocol { detail: String },
    Tls { detail: String },
    Cancelled { detail: String },
    LeaseHeld { detail: String },
}

impl fmt::Display for PeerSyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PeerSyncError::Io { detail: message } => write!(f, "io error: {message}"),
            PeerSyncError::Json { detail: message } => write!(f, "json error: {message}"),
            PeerSyncError::Integrity { detail: message } => {
                write!(f, "integrity error: {message}")
            }
            PeerSyncError::InvalidInput { detail: message } => {
                write!(f, "invalid input: {message}")
            }
            PeerSyncError::Authentication { detail: message } => {
                write!(f, "authentication error: {message}")
            }
            PeerSyncError::Pairing { detail: message } => write!(f, "pairing error: {message}"),
            PeerSyncError::Protocol { detail: message } => {
                write!(f, "peer protocol error: {message}")
            }
            PeerSyncError::Tls { detail: message } => {
                write!(f, "TLS unsupported: {message}")
            }
            PeerSyncError::Cancelled { detail: message } => write!(f, "cancelled: {message}"),
            PeerSyncError::LeaseHeld { detail: message } => write!(f, "lease held: {message}"),
        }
    }
}

impl std::error::Error for PeerSyncError {}

impl From<network::PeerError> for PeerSyncError {
    fn from(error: network::PeerError) -> Self {
        match error {
            network::PeerError::Io(err) => PeerSyncError::Io {
                detail: err.to_string(),
            },
            network::PeerError::Json(err) => PeerSyncError::Json {
                detail: err.to_string(),
            },
            network::PeerError::Integrity(message) => PeerSyncError::Integrity { detail: message },
            network::PeerError::InvalidInput(message) => {
                PeerSyncError::InvalidInput { detail: message }
            }
            network::PeerError::Authentication(message) => {
                PeerSyncError::Authentication { detail: message }
            }
            network::PeerError::Pairing(message) => PeerSyncError::Pairing { detail: message },
            network::PeerError::Protocol(message) => PeerSyncError::Protocol { detail: message },
            network::PeerError::Tls(message) => PeerSyncError::Tls { detail: message },
            network::PeerError::Cancelled(message) => PeerSyncError::Cancelled { detail: message },
            network::PeerError::LeaseHeld(message) => PeerSyncError::LeaseHeld { detail: message },
        }
    }
}

type PeerFfiResult<T> = Result<T, PeerSyncError>;

/// A peer found by discovery. Discovery is never authentication: this
/// only says a SyncFlow device claims to exist at `host:tcp_port`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DiscoveredPeer {
    pub name: String,
    pub host: String,
    pub tcp_port: u16,
    pub protocol: Option<u32>,
    pub hash_algorithm: Option<String>,
}

impl From<network::DiscoveredPeer> for DiscoveredPeer {
    fn from(peer: network::DiscoveredPeer) -> Self {
        DiscoveredPeer {
            name: peer.name,
            host: peer.host,
            tcp_port: peer.tcp_port,
            protocol: peer.protocol,
            hash_algorithm: peer.hash_algorithm,
        }
    }
}

/// Result of pairing. Store `token` in the platform key store
/// (Keychain/Keystore); the server keeps only its salted hash.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PairingResult {
    pub device_id: String,
    pub token: String,
    pub server_name: Option<String>,
}

impl From<network::PairingResult> for PairingResult {
    fn from(result: network::PairingResult) -> Self {
        PairingResult {
            device_id: result.device_id,
            token: result.token,
            server_name: result.server_name,
        }
    }
}

/// One per-file outcome of a peer sync.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PeerActionResult {
    pub kind: ActionKind,
    pub path: String,
    pub direction: Option<Direction>,
    pub reason: String,
    pub status: ActionStatus,
    pub detail: String,
    pub resumed_from_bytes: u64,
    pub preserved_path: Option<String>,
    pub conflict_copy: Option<String>,
}

impl From<network::PeerActionResult> for PeerActionResult {
    fn from(result: network::PeerActionResult) -> Self {
        PeerActionResult {
            kind: result.kind.into(),
            path: result.path,
            direction: result.direction.map(Direction::from),
            reason: result.reason,
            status: result.status.into(),
            detail: result.detail,
            resumed_from_bytes: result.resumed_from_bytes,
            preserved_path: result.preserved_path,
            conflict_copy: result.conflict_copy,
        }
    }
}

/// Completion report of a peer sync. `success` is the server's
/// checkpoint gate: true only when nothing failed and no conflict is
/// unresolved.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PeerSyncReport {
    pub success: bool,
    pub counts: HashMap<String, u64>,
    pub results: Vec<PeerActionResult>,
    pub transaction_id: Option<String>,
    pub server_name: Option<String>,
}

impl From<network::PeerSyncReport> for PeerSyncReport {
    fn from(report: network::PeerSyncReport) -> Self {
        PeerSyncReport {
            success: report.success,
            counts: report.counts.into_iter().collect(),
            results: report
                .results
                .into_iter()
                .map(PeerActionResult::from)
                .collect(),
            transaction_id: report.transaction_id,
            server_name: report.server_name,
        }
    }
}

/// Client-side credentials issued at pairing, as persisted in the
/// state directory's `peers.json` (see [`save_peer_credentials`]).
/// `server_name` is empty when the server did not report one.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PeerCredentials {
    pub host: String,
    pub port: u16,
    pub device_id: String,
    pub token: String,
    pub server_name: String,
    pub paired_at: String,
}

impl From<network::PeerCredentials> for PeerCredentials {
    fn from(credentials: network::PeerCredentials) -> Self {
        PeerCredentials {
            host: credentials.host,
            port: credentials.port,
            device_id: credentials.device_id,
            token: credentials.token,
            server_name: credentials.server_name,
            paired_at: credentials.paired_at,
        }
    }
}

/// Persist credentials issued at pairing under `state_dir`
/// (`peers.json`, mode `0600` on Unix, keyed by `host:port`; an
/// existing entry for the same peer is replaced). Returns the file
/// path. Native apps should prefer the platform key store; this is
/// the headless/CLI store, mirroring Python `save_peer_credentials`.
#[uniffi::export]
pub fn save_peer_credentials(
    state_dir: String,
    host: String,
    port: u16,
    device_id: String,
    token: String,
    server_name: String,
) -> PeerFfiResult<String> {
    let path = network::save_peer_credentials(
        &host,
        port,
        &device_id,
        &token,
        &server_name,
        Some(Path::new(&state_dir)),
    )?;
    Ok(path.to_string_lossy().into_owned())
}

/// Load credentials previously saved for `host:port` under
/// `state_dir`, or `None` when this peer was never paired (or its
/// entry was removed). Mirrors Python `load_peer_credentials`.
#[uniffi::export]
pub fn load_peer_credentials(
    state_dir: String,
    host: String,
    port: u16,
) -> PeerFfiResult<Option<PeerCredentials>> {
    let credentials = network::load_peer_credentials(&host, port, Some(Path::new(&state_dir)))?;
    Ok(credentials.map(PeerCredentials::from))
}

/// PEM file paths and options for a TLS peer connection. A server needs
/// `cert_file` + `key_file`; a client verifies against `ca_file`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PeerTlsFiles {
    pub cert_file: Option<String>,
    pub key_file: Option<String>,
    pub ca_file: Option<String>,
    /// Encrypt without verifying the server. Testing only.
    pub insecure: bool,
}

fn peer_tls(tls: Option<PeerTlsFiles>) -> Option<network::PeerTlsConfig> {
    tls.map(|tls| network::PeerTlsConfig {
        cert_file: tls.cert_file.map(PathBuf::from),
        key_file: tls.key_file.map(PathBuf::from),
        ca_file: tls.ca_file.map(PathBuf::from),
        insecure: tls.insecure,
        fingerprint: None,
    })
}

/// How to reach and identify to a peer, shared by the client calls.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PeerConnectionConfig {
    pub host: String,
    pub port: u16,
    pub device_name: String,
    pub platform: String,
    /// `None` connects in plaintext (trusted networks only).
    pub tls: Option<PeerTlsFiles>,
}

impl PeerConnectionConfig {
    fn client(&self) -> network::PeerClient {
        network::PeerClient::new(self.client_config())
    }

    pub(crate) fn client_config(&self) -> network::PeerClientConfig {
        let mut config =
            network::PeerClientConfig::new(self.host.clone(), self.port, self.device_name.clone());
        config.platform = self.platform.clone();
        config.tls = peer_tls(self.tls.clone());
        config
    }
}

/// Render `text` (a `syncflow://pair?...` link) as a terminal QR code.
#[uniffi::export]
pub fn render_pairing_qr(text: String) -> PeerFfiResult<String> {
    use qrcode::render::unicode::Dense1x2;
    let code = qrcode::QrCode::new(text.as_bytes()).map_err(|err| PeerSyncError::InvalidInput {
        detail: format!("cannot encode QR code: {err}"),
    })?;
    // Inverted so it scans on the usual dark terminal background.
    Ok(code
        .render::<Dense1x2>()
        .dark_color(Dense1x2::Light)
        .light_color(Dense1x2::Dark)
        .build())
}

/// Generate a short pairing code (e.g. `483-920`) to show out of band
/// while a peer server offers pairing.
#[uniffi::export]
pub fn generate_pairing_code() -> PeerFfiResult<String> {
    Ok(network::generate_pairing_code()?)
}

/// Broadcast a discovery probe to `target` (`255.255.255.255` for the
/// LAN, or a specific host) and collect announcements for
/// `timeout_ms`. Blocks for the timeout.
#[uniffi::export]
pub fn discover_peers(
    timeout_ms: u64,
    port: u16,
    target: String,
) -> PeerFfiResult<Vec<DiscoveredPeer>> {
    let peers = network::discover_peers(Duration::from_millis(timeout_ms), port, &target)?;
    Ok(peers.into_iter().map(DiscoveredPeer::from).collect())
}

/// Pair with a peer using the short code it shows. Returns the device
/// id + token to store in the platform key store.
#[uniffi::export]
pub fn pair_with_peer(
    connection: PeerConnectionConfig,
    code: String,
) -> PeerFfiResult<PairingResult> {
    Ok(connection.client().pair(&code)?.into())
}

/// Sync `source_dir` with a paired peer. The server holds the
/// checkpoint/journal/history; files flow in whichever direction the
/// plan requires, resumable and hash-verified.
#[uniffi::export]
pub fn sync_with_peer(
    connection: PeerConnectionConfig,
    source_dir: String,
    mode: SyncMode,
    device_id: String,
    token: String,
    exclusions: Vec<String>,
) -> PeerFfiResult<PeerSyncReport> {
    let client = connection.client();
    let report = client.sync(
        &PathBuf::from(source_dir),
        mode.into(),
        &device_id,
        &token,
        &exclusions,
        None,
    )?;
    Ok(report.into())
}

/// Handle to a running peer server. Created by [`start_peer_server`];
/// `stop()` is idempotent and dropping the handle also stops it.
#[derive(Debug, uniffi::Object)]
pub struct PeerServerHandle {
    inner: Mutex<Option<network::PeerServer>>,
}

#[uniffi::export]
impl PeerServerHandle {
    /// The bound TCP port (useful when started with port 0).
    pub fn port(&self) -> u16 {
        self.inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .as_ref()
            .map(|server| server.port())
            .unwrap_or(0)
    }

    /// Offer or withdraw pairing with a short code shown out of band.
    pub fn set_pairing_code(&self, pairing_code: Option<String>) {
        if let Some(server) = self
            .inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .as_ref()
        {
            server.set_pairing_code(pairing_code);
        }
    }

    /// Stop accepting connections. In-flight syncs are not interrupted.
    pub fn stop(&self) {
        let server = self
            .inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .take();
        drop(server);
    }
}

/// Start serving `root` to paired peers. `state_dir` holds the device
/// registry (device-local state, never library metadata). While
/// `pairing_code` is set, new devices may pair by presenting it.
#[uniffi::export]
pub fn start_peer_server(
    root: String,
    state_dir: String,
    host: String,
    port: u16,
    name: String,
    pairing_code: Option<String>,
    tls: Option<PeerTlsFiles>,
) -> PeerFfiResult<Arc<PeerServerHandle>> {
    let mut config = network::PeerServerConfig::new(PathBuf::from(root), PathBuf::from(state_dir));
    config.host = host;
    config.port = port;
    config.name = name;
    config.pairing_code = pairing_code;
    config.tls = peer_tls(tls);
    Ok(PeerServerHandle::wrap(network::PeerServer::start(config)?))
}

impl PeerServerHandle {
    pub(crate) fn wrap(server: network::PeerServer) -> Arc<Self> {
        Arc::new(PeerServerHandle {
            inner: Mutex::new(Some(server)),
        })
    }
}

/// Handle to a running discovery responder. Created by
/// [`start_discovery_responder`]; `stop()` is idempotent.
#[derive(Debug, uniffi::Object)]
pub struct DiscoveryResponderHandle {
    inner: Mutex<Option<network::DiscoveryResponder>>,
}

#[uniffi::export]
impl DiscoveryResponderHandle {
    /// The bound UDP port (useful when started with port 0).
    pub fn port(&self) -> u16 {
        self.inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .as_ref()
            .map(|responder| responder.port())
            .unwrap_or(0)
    }

    pub fn stop(&self) {
        let responder = self
            .inner
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .take();
        drop(responder);
    }
}

/// Start answering UDP discovery probes with this device's name and the
/// TCP port its peer server listens on. Discovery is not authentication.
#[uniffi::export]
pub fn start_discovery_responder(
    name: String,
    tcp_port: u16,
    host: String,
    udp_port: u16,
) -> PeerFfiResult<Arc<DiscoveryResponderHandle>> {
    let responder = network::DiscoveryResponder::start(&name, tcp_port, &host, udp_port)?;
    Ok(Arc::new(DiscoveryResponderHandle {
        inner: Mutex::new(Some(responder)),
    }))
}

// ===========================================================================
// END peer-sync FFI (network.rs) — appended section.
// ===========================================================================

// ===========================================================================
// Relationships / queue / conflicts / retention / search / storage FFI
// (relationships.rs, queue.rs, conflicts.rs, retention.rs, search.rs,
// storage.rs) — appended section. State-directory arguments are the
// device-local state dir (`~/.syncflow` by default in the apps).
// ===========================================================================

use crate::conflicts;
use crate::queue::{self, TransferQueue};
use crate::relationships::RelationshipStore;
use crate::retention;
use crate::search::{self, SearchFilters};
use crate::storage;
use std::path::Path;

/// A persistent sync relationship (see `relationships.rs`).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Relationship {
    pub id: String,
    pub name: String,
    pub source: String,
    pub destination: String,
    pub mode: SyncMode,
    pub exclusions: Vec<String>,
    pub schedule: Option<String>,
    pub enabled: bool,
    pub created_at: String,
    pub last_run_at: Option<String>,
    pub last_status: Option<String>,
}

impl From<crate::relationships::Relationship> for Relationship {
    fn from(rel: crate::relationships::Relationship) -> Self {
        Relationship {
            id: rel.id,
            name: rel.name,
            source: rel.source,
            destination: rel.destination,
            mode: rel.mode.into(),
            exclusions: rel.exclusions,
            schedule: rel.schedule,
            enabled: rel.enabled,
            created_at: rel.created_at,
            last_run_at: rel.last_run_at,
            last_status: rel.last_status,
        }
    }
}

/// One queued sync job (see `queue.rs`).
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct QueueJob {
    pub id: String,
    pub label: String,
    pub state: String,
    pub relationship_id: Option<String>,
    pub source: Option<String>,
    pub destination: Option<String>,
    pub mode: String,
    pub exclusions: Vec<String>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub detail: String,
    /// Result counts per status name once the job has run; `None`
    /// while queued/running/cancelled before execution.
    pub counts: Option<HashMap<String, u64>>,
}

impl From<queue::QueueJob> for QueueJob {
    fn from(job: queue::QueueJob) -> Self {
        QueueJob {
            id: job.id,
            label: job.label,
            state: job.state,
            relationship_id: job.relationship_id,
            source: job.source,
            destination: job.destination,
            mode: job.mode,
            exclusions: job.exclusions,
            created_at: job.created_at,
            started_at: job.started_at,
            finished_at: job.finished_at,
            detail: job.detail,
            counts: job.counts.map(counts_map),
        }
    }
}

/// An unresolved conflict copy (see `conflicts.rs`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ConflictInfo {
    pub original_path: String,
    pub conflict_copy: String,
    pub stamp: String,
}

/// What a retention prune removed (or would remove).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PruneReport {
    pub dry_run: bool,
    pub removed: Vec<String>,
    pub kept: u64,
    pub bytes_reclaimed: u64,
}

/// Capacity of the volume holding a path.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct StorageInfo {
    pub path: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
    pub free_percent: f64,
    pub low_space: bool,
}

/// A known peer device and its trust status (see `network.rs` device
/// registry). Token material is never exposed: the registry stores
/// only a salted hash, and neither it nor the salt crosses the FFI.
/// `trust` is `"trusted"` / `"pending"` / `"revoked"`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub platform: String,
    pub trust: String,
    pub created_at: String,
    pub last_seen_at: Option<String>,
}

impl From<network::Device> for Device {
    fn from(device: network::Device) -> Self {
        Device {
            id: device.id,
            name: device.name,
            platform: device.platform,
            trust: device.trust,
            created_at: device.created_at,
            last_seen_at: device.last_seen_at,
            // token_salt / token_hash deliberately dropped.
        }
    }
}

/// One recorded sync run from a destination's history (see
/// `sync.rs::load_history`). `mode` is the CLI name (`backup` /
/// `mirror` / `two-way`) as stored; `counts` keys are result status
/// names (`applied`/`unchanged`/`conflict`/`failed`/`cancelled`).
/// The per-action detail stored in the history file is not exposed;
/// callers needing it read the file under the metadata root.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HistoryRecord {
    pub transaction_id: String,
    pub mode: String,
    pub source: String,
    pub destination: String,
    pub started_at: String,
    pub finished_at: String,
    pub success: bool,
    pub cancelled: bool,
    pub counts: HashMap<String, u64>,
    pub checkpoint_updated: bool,
    pub recovered_journals: Vec<String>,
}

impl From<serde_json::Value> for HistoryRecord {
    fn from(record: serde_json::Value) -> Self {
        let text = |key: &str| {
            record
                .get(key)
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let flag = |key: &str| {
            record
                .get(key)
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false)
        };
        let counts = record
            .get("counts")
            .and_then(serde_json::Value::as_object)
            .map(|counts| {
                counts
                    .iter()
                    .map(|(name, count)| (name.clone(), count.as_u64().unwrap_or(0)))
                    .collect()
            })
            .unwrap_or_default();
        let recovered_journals = record
            .get("recovered_journals")
            .and_then(serde_json::Value::as_array)
            .map(|journals| {
                journals
                    .iter()
                    .filter_map(|journal| journal.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        HistoryRecord {
            transaction_id: text("transaction_id"),
            mode: text("mode"),
            source: text("source"),
            destination: text("destination"),
            started_at: text("started_at"),
            finished_at: text("finished_at"),
            success: flag("success"),
            cancelled: flag("cancelled"),
            counts,
            checkpoint_updated: flag("checkpoint_updated"),
            recovered_journals,
        }
    }
}

/// Map a peer-registry/state error onto [`SyncError`] for the
/// state-directory calls below, which share the local-sync error
/// type. The peer-only kinds cannot arise from registry or
/// state-directory operations; they fold into `InvalidInput` with
/// the message preserved rather than being dropped.
fn sync_error_from_peer(error: network::PeerError) -> SyncError {
    match error {
        network::PeerError::Io(err) => SyncError::Io {
            detail: err.to_string(),
        },
        network::PeerError::Json(err) => SyncError::Json {
            detail: err.to_string(),
        },
        network::PeerError::Integrity(message) => SyncError::Integrity { detail: message },
        network::PeerError::Cancelled(message) => SyncError::Cancelled { detail: message },
        network::PeerError::LeaseHeld(message) => SyncError::LeaseHeld { detail: message },
        other => SyncError::InvalidInput {
            detail: other.to_string(),
        },
    }
}

#[uniffi::export]
impl SyncEngine {
    #[allow(clippy::too_many_arguments)] // FFI surface mirrors the record fields
    pub fn create_relationship(
        &self,
        state_dir: String,
        name: String,
        source: String,
        destination: String,
        mode: SyncMode,
        exclusions: Vec<String>,
        schedule: Option<String>,
    ) -> FfiResult<Relationship> {
        let store = RelationshipStore::new(state_dir);
        Ok(store
            .create(
                &name,
                Path::new(&source),
                Path::new(&destination),
                mode.into(),
                exclusions,
                schedule,
            )?
            .into())
    }

    pub fn list_relationships(&self, state_dir: String) -> FfiResult<Vec<Relationship>> {
        Ok(RelationshipStore::new(state_dir)
            .list()?
            .into_iter()
            .map(Relationship::from)
            .collect())
    }

    /// Look up one relationship by exact id, unique id prefix, or
    /// name — e.g. to read mode/source/destination/exclusions for
    /// mirror confirmation before `run_relationship`.
    pub fn get_relationship(
        &self,
        state_dir: String,
        id_or_name: String,
    ) -> FfiResult<Relationship> {
        Ok(RelationshipStore::new(state_dir).get(&id_or_name)?.into())
    }

    pub fn delete_relationship(
        &self,
        state_dir: String,
        id_or_name: String,
    ) -> FfiResult<Relationship> {
        Ok(RelationshipStore::new(state_dir)
            .delete(&id_or_name)?
            .into())
    }

    pub fn run_relationship(&self, state_dir: String, id_or_name: String) -> FfiResult<SyncResult> {
        let result = RelationshipStore::new(state_dir).run(
            &id_or_name,
            None,
            &crate::control::CancellationToken::new(),
        )?;
        Ok(result.into())
    }

    pub fn enqueue_relationship(
        &self,
        state_dir: String,
        relationship_id: String,
        label: String,
    ) -> FfiResult<QueueJob> {
        Ok(TransferQueue::new(state_dir)?
            .enqueue_relationship(&relationship_id, &label)?
            .into())
    }

    pub fn enqueue_sync(
        &self,
        state_dir: String,
        source: String,
        destination: String,
        mode: SyncMode,
        exclusions: Vec<String>,
        label: String,
    ) -> FfiResult<QueueJob> {
        Ok(TransferQueue::new(state_dir)?
            .enqueue_sync(
                Path::new(&source),
                Path::new(&destination),
                mode.into(),
                exclusions,
                &label,
            )?
            .into())
    }

    /// Run every queued job sequentially on the calling thread
    /// (native callers run this off the UI thread).
    pub fn run_queue(&self, state_dir: String) -> FfiResult<Vec<QueueJob>> {
        Ok(TransferQueue::new(state_dir)?
            .run_all(None)
            .into_iter()
            .map(QueueJob::from)
            .collect())
    }

    pub fn list_queue_jobs(&self, state_dir: String) -> FfiResult<Vec<QueueJob>> {
        Ok(TransferQueue::new(state_dir)?
            .jobs()
            .into_iter()
            .map(QueueJob::from)
            .collect())
    }

    pub fn cancel_queue_job(&self, state_dir: String, job_id: String) -> FfiResult<QueueJob> {
        Ok(TransferQueue::new(state_dir)?.cancel(&job_id)?.into())
    }

    /// Pause a queue job. Pause/resume are in-process controls: they
    /// act only on a queue running in this same process (library
    /// use), exactly like the Python `TransferQueue.pause`. This
    /// stateless call therefore mirrors the Python CLI: it reports
    /// the job's state unchanged (a queued job stays queued; a job
    /// persisted as `running`/`paused` by a dead process is re-queued
    /// on load) rather than pausing a sync owned by another process.
    /// Use [`SyncCancelHandle::pause`] to pause a sync this process
    /// is running via `sync_directories_with_progress`.
    pub fn pause_queue_job(&self, state_dir: String, job_id: String) -> FfiResult<QueueJob> {
        Ok(TransferQueue::new(state_dir)?.pause(&job_id)?.into())
    }

    /// Resume a queue job; see [`SyncEngine::pause_queue_job`] for
    /// the in-process-only semantics this mirrors.
    pub fn resume_queue_job(&self, state_dir: String, job_id: String) -> FfiResult<QueueJob> {
        Ok(TransferQueue::new(state_dir)?.resume(&job_id)?.into())
    }

    pub fn list_conflicts(&self, directory: String) -> FfiResult<Vec<ConflictInfo>> {
        Ok(conflicts::list_conflicts(Path::new(&directory))?
            .into_iter()
            .map(|c| ConflictInfo {
                original_path: c.original_path,
                conflict_copy: c.conflict_copy,
                stamp: c.stamp,
            })
            .collect())
    }

    /// Resolve one conflict copy (`keep-both` / `keep-source` /
    /// `keep-destination`); returns the resulting relative path.
    /// Nothing is hard-deleted; the decision is recorded in history.
    pub fn resolve_conflict(
        &self,
        directory: String,
        conflict_copy: String,
        resolution: String,
    ) -> FfiResult<String> {
        let record =
            conflicts::resolve_conflict(Path::new(&directory), &conflict_copy, &resolution)?;
        Ok(record["resulting_path"]
            .as_str()
            .unwrap_or_default()
            .to_string())
    }

    pub fn prune_preserved(
        &self,
        directory: String,
        max_versions_per_file: Option<u64>,
        max_age_days: Option<f64>,
        include_trash: bool,
        max_total_bytes: Option<u64>,
        dry_run: bool,
    ) -> FfiResult<PruneReport> {
        let report = retention::prune_preserved(
            Path::new(&directory),
            max_versions_per_file.map(|n| n as usize),
            max_age_days,
            include_trash,
            max_total_bytes,
            dry_run,
        )?;
        Ok(PruneReport {
            dry_run: report.dry_run,
            removed: report.removed,
            kept: report.kept,
            bytes_reclaimed: report.bytes_reclaimed,
        })
    }

    pub fn search_directory(
        &self,
        directory: String,
        query: Option<String>,
        extension: Option<String>,
        min_size: Option<u64>,
        max_size: Option<u64>,
    ) -> FfiResult<Vec<FileEntry>> {
        let filters = SearchFilters {
            query,
            extension,
            min_size,
            max_size,
            modified_after: None,
            modified_before: None,
        };
        Ok(search::search_directory(Path::new(&directory), &filters)?
            .into_iter()
            .map(FileEntry::from)
            .collect())
    }

    pub fn storage_info(&self, path: String) -> FfiResult<StorageInfo> {
        let info = storage::storage_info(Path::new(&path))?;
        Ok(StorageInfo {
            free_percent: info.free_percent(),
            low_space: info.low_space(),
            path: info.path,
            total_bytes: info.total_bytes,
            used_bytes: info.used_bytes,
            free_bytes: info.free_bytes,
        })
    }

    /// The default device-local state directory: `$SYNCFLOW_HOME`
    /// when set (a leading `~/` is expanded), else `~/.syncflow`.
    /// Created if needed, like Python `state.default_state_dir`.
    /// Callers with an explicit `--state-dir` override pass that
    /// path to the other state-directory calls instead.
    pub fn default_state_dir(&self) -> FfiResult<String> {
        let path = network::default_state_dir(None).map_err(sync_error_from_peer)?;
        Ok(path.to_string_lossy().into_owned())
    }

    /// All registered devices in the state directory's registry.
    /// Token hashes/salts are never exposed (see [`Device`]).
    pub fn list_devices(&self, state_dir: String) -> FfiResult<Vec<Device>> {
        let devices = network::DeviceRegistry::new(state_dir)
            .list()
            .map_err(sync_error_from_peer)?;
        Ok(devices.into_iter().map(Device::from).collect())
    }

    /// Register a device; trust starts `pending` until it pairs.
    pub fn register_device(
        &self,
        state_dir: String,
        name: String,
        platform: String,
    ) -> FfiResult<Device> {
        let device = network::DeviceRegistry::new(state_dir)
            .register(&name, &platform)
            .map_err(sync_error_from_peer)?;
        Ok(device.into())
    }

    /// Rename a device looked up by exact id, exact name, or unique
    /// id prefix.
    pub fn rename_device(
        &self,
        state_dir: String,
        target: String,
        name: String,
    ) -> FfiResult<Device> {
        let device = network::DeviceRegistry::new(state_dir)
            .rename(&target, &name)
            .map_err(sync_error_from_peer)?;
        Ok(device.into())
    }

    /// Revoke a device's trust and invalidate its pairing token.
    /// The registry record is kept, marked `revoked`.
    pub fn revoke_device(&self, state_dir: String, target: String) -> FfiResult<Device> {
        let device = network::DeviceRegistry::new(state_dir)
            .revoke(&target)
            .map_err(sync_error_from_peer)?;
        Ok(device.into())
    }

    /// Recorded sync runs for a destination/library, newest first.
    /// Empty when no history exists yet; unreadable or corrupt
    /// records are skipped, as in the Python reference.
    pub fn sync_history(&self, destination: String) -> FfiResult<Vec<HistoryRecord>> {
        let records = crate::sync::load_history(Path::new(&destination))?;
        Ok(records.into_iter().map(HistoryRecord::from).collect())
    }
}
