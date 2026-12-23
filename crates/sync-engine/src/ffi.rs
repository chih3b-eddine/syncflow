//! UniFFI surface for the native apps (plan §5.2).
//!
//! This module is the adapter layer between the engine's internal model
//! types ([`crate::model`], [`crate::library`], [`crate::duplicates`]) and
//! the types Swift (macOS) and Kotlin (Android) call. It replaces the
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
//! Progress callbacks, pause/cancel and connection adapters are future
//! interface additions, deliberately absent for now: each call is one
//! blocking scan/plan/sync operation, so native callers should run it off
//! the UI thread.

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use crate::duplicates;
use crate::error::Error as EngineError;
use crate::library;
use crate::model;

/// Error type crossing the FFI boundary. Mirrors [`crate::Error`] with the
/// message preserved; the original error kinds stay distinguishable so
/// native UIs can react differently to e.g. integrity failures.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Error)]
pub enum SyncError {
    Io { message: String },
    Json { message: String },
    Integrity { message: String },
    InvalidInput { message: String },
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SyncError::Io { message } => write!(f, "io error: {message}"),
            SyncError::Json { message } => write!(f, "json error: {message}"),
            SyncError::Integrity { message } => write!(f, "integrity error: {message}"),
            SyncError::InvalidInput { message } => write!(f, "invalid input: {message}"),
        }
    }
}

impl std::error::Error for SyncError {}

impl From<EngineError> for SyncError {
    fn from(error: EngineError) -> Self {
        match error {
            EngineError::Io(err) => SyncError::Io {
                message: err.to_string(),
            },
            EngineError::Json(err) => SyncError::Json {
                message: err.to_string(),
            },
            EngineError::Integrity(message) => SyncError::Integrity { message },
            EngineError::InvalidInput(message) => SyncError::InvalidInput { message },
        }
    }
}

type FfiResult<T> = Result<T, SyncError>;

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
}

impl From<model::ActionStatus> for ActionStatus {
    fn from(status: model::ActionStatus) -> Self {
        match status {
            model::ActionStatus::Applied => ActionStatus::Applied,
            model::ActionStatus::Unchanged => ActionStatus::Unchanged,
            model::ActionStatus::Conflict => ActionStatus::Conflict,
            model::ActionStatus::Failed => ActionStatus::Failed,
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
}

impl From<model::SyncPlan> for SyncPlan {
    fn from(plan: model::SyncPlan) -> Self {
        SyncPlan {
            mode: plan.mode.into(),
            source_root: plan.source_root,
            dest_root: plan.dest_root,
            actions: plan.actions.into_iter().map(PlanAction::from).collect(),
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
    pub checkpoint_path: Option<String>,
    pub journal_path: Option<String>,
    pub history_path: Option<String>,
    /// Derived in Rust: true only when nothing failed and no conflict is
    /// unresolved — the gate for advancing the checkpoint.
    pub success: bool,
}

impl From<model::SyncResult> for SyncResult {
    fn from(result: model::SyncResult) -> Self {
        let success = result.success();
        SyncResult {
            transaction_id: result.transaction_id,
            mode: result.mode.into(),
            source_root: result.source_root,
            dest_root: result.dest_root,
            started_at: result.started_at,
            finished_at: result.finished_at,
            results: result.results.into_iter().map(ActionResult::from).collect(),
            checkpoint_path: result.checkpoint_path,
            journal_path: result.journal_path,
            history_path: result.history_path,
            success,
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

/// The engine facade exposed to Swift/Kotlin. Stateless: each call is one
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

    /// Dry-run classification; modifies nothing.
    pub fn plan_directories(
        &self,
        source_dir: String,
        dest_dir: String,
        mode: SyncMode,
    ) -> FfiResult<SyncPlan> {
        let plan = crate::sync::plan_directories(
            &PathBuf::from(source_dir),
            &PathBuf::from(dest_dir),
            mode.into(),
        )?;
        Ok(plan.into())
    }

    /// Execute a sync; the checkpoint advances only on a fully
    /// successful run.
    pub fn sync_directories(
        &self,
        source_dir: String,
        dest_dir: String,
        mode: SyncMode,
    ) -> FfiResult<SyncResult> {
        let result = crate::sync::sync_directories(
            &PathBuf::from(source_dir),
            &PathBuf::from(dest_dir),
            mode.into(),
        )?;
        Ok(result.into())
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
