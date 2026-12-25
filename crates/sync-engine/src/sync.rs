//! Sync execution: apply a plan with journaling and verified checkpoints.
//!
//! Safety rules enforced here (plan §3.4, §4, §6.5, §9), identical to
//! `sync.py` in the Python reference engine:
//!
//! - Writes are serialized: one file at a time, one transaction at a time.
//! - A file is recorded as synced only after its transferred content
//!   passes hash verification and is atomically renamed into place.
//! - Overwritten files are preserved in `versions/`; deletions move to
//!   `trash/`; conflicts keep both versions. Nothing is silently discarded.
//! - Every run writes a journal entry (started as `in_progress` so a crash
//!   or unplug leaves a recovery marker) and a history record, including
//!   failed runs — failures are visible, never hidden.
//! - The checkpoint manifest advances only on a fully successful run (no
//!   failures, no unresolved conflicts, not cancelled). A failed file is
//!   therefore never marked synced; it is simply re-planned next run,
//!   where already-verified files show up as unchanged.
//! - One writer per destination: the destination lease ([`crate::lease`])
//!   is held for the whole run and released on completion, cancellation
//!   and error. Under the lease, an `in_progress` journal from a crashed
//!   run is recovered before planning ([`crate::recovery`]).
//! - Cancellation is cooperative (between files and transfer chunks);
//!   a cancelled run is journaled/history-recorded as cancelled and
//!   leaves partial transfers resumable in staging.
//!
//! Sync state (checkpoint, journal, history, versions, trash, staging)
//! lives in the destination's metadata root: `SyncFlow/` for a portable
//! library, `.syncflow/` for a plain directory.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::control::{CancellationToken, SyncProgress};
use crate::error::{Error, Result};
use crate::hash::{hash_bytes, hash_file};
use crate::lease::{acquire_lease, DestinationLease, DEFAULT_LEASE_TTL};
use crate::library::{recognize_library, METADATA_DIR_NAME};
use crate::model::{
    ActionKind, ActionResult, ActionStatus, Direction, FileEntry, Manifest, PlanAction, SyncMode,
    SyncPlan, SyncResult,
};
use crate::plan::build_plan;
use crate::plan::detect_renames;
use crate::recovery::{recover_metadata_root, RecoveryReport};
use crate::scan::{scan_directory, scan_directory_with_cache, ScanCache};
use crate::storage::ensure_free_space;
use crate::transfer::{
    copy_resumable_with_control, move_into_place, preserve_file, staging_paths, DEFAULT_CHUNK_SIZE,
};
use crate::util;

/// Current checkpoint JSON schema version.
pub const CHECKPOINT_SCHEMA_VERSION: u32 = 1;

/// Metadata directory name for a plain (non-library) destination.
pub const PLAIN_METADATA_DIR_NAME: &str = ".syncflow";

/// A sync endpoint backed by a local directory. This stands in for a
/// directly attached SSD or a local folder; the Wi-Fi peer adapter in
/// [`crate::network`] reuses this same surface (scan, resolve a relative
/// path, expose a metadata root) so network sync shares local sync
/// semantics instead of inventing separate ones (plan §5.2).
pub(crate) struct LocalEndpoint {
    pub(crate) root: PathBuf,
}

impl LocalEndpoint {
    pub(crate) fn new(path: &Path) -> Result<Self> {
        Ok(LocalEndpoint {
            root: absolute_normalized(path)?,
        })
    }

    fn is_library(&self) -> Result<bool> {
        Ok(recognize_library(&self.root)?.is_some())
    }

    /// Where manifests/journal/history/versions/trash/staging live.
    pub(crate) fn metadata_root(&self) -> Result<PathBuf> {
        if self.is_library()? {
            Ok(self.root.join(METADATA_DIR_NAME))
        } else {
            Ok(self.root.join(PLAIN_METADATA_DIR_NAME))
        }
    }

    pub(crate) fn scan(&self) -> Result<Manifest> {
        scan_directory(&self.root)
    }

    /// Scan reusing hashes recorded under `metadata`. The cache lives
    /// with the destination so nothing is ever written into a source.
    fn scan_cached(&self, metadata: &Path, persist: bool) -> Result<Manifest> {
        let key = hash_bytes(util::path_string(&self.root).as_bytes());
        let path = metadata
            .join("manifests")
            .join("scan-cache")
            .join(format!("{}.json", &key[..32]));
        let mut cache = ScanCache::load(&path);
        let manifest = scan_directory_with_cache(&self.root, &mut cache)?;
        if persist {
            // Losing the cache only costs a re-hash next time.
            let _ = path.parent().map(fs::create_dir_all);
            let _ = cache.save(&path);
        }
        Ok(manifest)
    }

    pub(crate) fn resolve(&self, relative_path: &str) -> Result<PathBuf> {
        util::resolve_under(&self.root, relative_path)
    }
}

/// Move `old` to `new` on the side the rename applies to. Returns false,
/// changing nothing, unless the old file still has the planned content and
/// the new path is free.
fn apply_rename(
    action: &PlanAction,
    old: &str,
    new: &str,
    source: &LocalEndpoint,
    dest: &LocalEndpoint,
) -> bool {
    let on_destination = matches!(
        action.direction,
        Some(Direction::DeleteDestination) | Some(Direction::SourceToDestination)
    );
    let (side, entry) = if on_destination {
        (
            dest,
            action.source_entry.as_ref().or(action.dest_entry.as_ref()),
        )
    } else {
        (
            source,
            action.dest_entry.as_ref().or(action.source_entry.as_ref()),
        )
    };
    let Some(entry) = entry else {
        return false;
    };
    move_verified(side, old, new, &entry.hash)
}

/// Rename `old` to `new` under `side` if `old` still hashes to `hash` and
/// `new` is free. Changes nothing when it returns false.
pub(crate) fn move_verified(side: &LocalEndpoint, old: &str, new: &str, hash: &str) -> bool {
    let (Ok(from), Ok(to)) = (side.resolve(old), side.resolve(new)) else {
        return false;
    };
    if to.exists() || hash_file(&from).ok().as_deref() != Some(hash) {
        return false;
    }
    if to.parent().is_some_and(|p| fs::create_dir_all(p).is_err()) {
        return false;
    }
    fs::rename(&from, &to).is_ok()
}

/// Whether `path` is inside `selection` (empty selects everything).
fn is_selected(path: &str, selection: &[String]) -> bool {
    selection.is_empty()
        || selection.iter().any(|chosen| {
            path.strip_prefix(chosen.trim_end_matches('/'))
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
}

/// Bytes a plan will write in `direction`. Renames are moves and cost none.
pub(crate) fn incoming_bytes(plan: &SyncPlan, direction: Direction) -> u64 {
    let moved: BTreeSet<String> = detect_renames(plan).into_iter().map(|r| r.1).collect();
    plan.actions
        .iter()
        .filter(|action| action.direction == Some(direction))
        .filter(|action| matches!(action.kind, ActionKind::Add | ActionKind::Update))
        .filter(|action| !moved.contains(&action.path))
        .filter_map(|action| match direction {
            Direction::DestinationToSource => action.dest_entry.as_ref(),
            _ => action.source_entry.as_ref(),
        })
        .map(|entry| entry.size)
        .sum()
}

/// Where sync state for a destination directory lives: `SyncFlow/` if it
/// is a portable library, `.syncflow/` otherwise.
pub fn metadata_root_for(directory: &Path) -> Result<PathBuf> {
    LocalEndpoint::new(directory)?.metadata_root()
}

/// Absolute, lexically normalized form of `path`, with the longest
/// existing ancestor canonicalized so symlinked parents (e.g. macOS
/// `/var` -> `/private/var`) resolve the same way whether or not the
/// final components exist yet. Checkpoint keys depend on this stability.
fn absolute_normalized(path: &Path) -> Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    let mut normalized = PathBuf::new();
    for component in absolute.components() {
        match component {
            Component::RootDir => normalized.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            Component::Normal(_) | Component::Prefix(_) => {
                normalized.push(component.as_os_str());
            }
        }
    }
    // Canonicalize the longest existing ancestor, then re-append the rest.
    let mut ancestor = normalized.clone();
    let mut suffix: Vec<OsString> = Vec::new();
    while !ancestor.exists() {
        match ancestor.file_name() {
            Some(name) => {
                suffix.push(name.to_os_string());
                ancestor.pop();
            }
            None => break,
        }
    }
    let mut resolved = fs::canonicalize(&ancestor).unwrap_or(ancestor);
    for segment in suffix.iter().rev() {
        resolved.push(segment);
    }
    Ok(resolved)
}

fn validate_roots(source: &LocalEndpoint, dest: &LocalEndpoint) -> Result<()> {
    if source.root == dest.root {
        return Err(Error::InvalidInput(
            "source and destination are the same directory".to_string(),
        ));
    }
    if source.root.starts_with(&dest.root) || dest.root.starts_with(&source.root) {
        return Err(Error::InvalidInput(format!(
            "source and destination must not be nested inside each other ({} vs {})",
            source.root.display(),
            dest.root.display()
        )));
    }
    Ok(())
}

pub(crate) fn checkpoint_path(
    metadata_root: &Path,
    source_root: &Path,
    dest_root: &Path,
    mode: SyncMode,
) -> PathBuf {
    // Keyed by relationship identity. The Python reference uses BLAKE2b
    // here; this engine uses BLAKE3, so Python checkpoints are not found
    // by the Rust engine (safe: see the migration note in crates/README.md).
    let key_source = format!(
        "{}|{}|{}",
        source_root.display(),
        dest_root.display(),
        mode.as_str()
    );
    let hash = hash_bytes(key_source.as_bytes());
    let key = &hash[..32];
    metadata_root
        .join("manifests")
        .join("checkpoints")
        .join(format!("{key}.json"))
}

#[derive(Debug, Deserialize)]
struct CheckpointFile {
    #[serde(default)]
    entries: BTreeMap<String, FileEntry>,
}

/// Load the last verified checkpoint entries for a relationship, if any.
pub fn load_checkpoint(
    metadata_root: &Path,
    source_root: &Path,
    dest_root: &Path,
    mode: SyncMode,
) -> Result<Option<BTreeMap<String, FileEntry>>> {
    let path = checkpoint_path(metadata_root, source_root, dest_root, mode);
    if !path.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(&path)?;
    let checkpoint: CheckpointFile = serde_json::from_str(&text)?;
    Ok(Some(checkpoint.entries))
}

/// Dry-run: scan both sides and classify, without modifying anything.
/// A destination that does not exist yet plans as empty; sync creates it.
pub fn plan_directories(source_dir: &Path, dest_dir: &Path, mode: SyncMode) -> Result<SyncPlan> {
    plan_directories_with_exclusions(source_dir, dest_dir, mode, &[])
}

/// [`plan_directories`] with exclusion globs, matching the filtering
/// [`sync_directories_with_control`] applies via
/// [`SyncOptions::exclusions`]: excluded paths are invisible to
/// planning on both sides (and in the checkpoint), so a mirror plan
/// never proposes deleting an excluded destination file. This is the
/// plan a caller must show for mirror confirmation when the sync that
/// follows will run with the same exclusions.
pub fn plan_directories_with_exclusions(
    source_dir: &Path,
    dest_dir: &Path,
    mode: SyncMode,
    exclusions: &[String],
) -> Result<SyncPlan> {
    let source = LocalEndpoint::new(source_dir)?;
    let dest = LocalEndpoint::new(dest_dir)?;
    validate_roots(&source, &dest)?;
    let checkpoint = load_checkpoint(&dest.metadata_root()?, &source.root, &dest.root, mode)?;
    let checkpoint = checkpoint.map(|entries| {
        entries
            .into_iter()
            .filter(|(path, _)| !crate::network::is_excluded(path, exclusions))
            .collect()
    });
    let dest_manifest = if dest.root.is_dir() {
        dest.scan_cached(&dest.metadata_root()?, false)?
    } else {
        Manifest::new(util::path_string(&dest.root))
    };
    Ok(build_plan(
        &crate::network::apply_exclusions(
            &source.scan_cached(&dest.metadata_root()?, false)?,
            exclusions,
        ),
        &crate::network::apply_exclusions(&dest_manifest, exclusions),
        mode,
        checkpoint.as_ref(),
    ))
}

/// Tunables for a sync run beyond source/destination/mode.
#[derive(Debug, Clone)]
pub struct SyncOptions {
    /// Transfer chunk size in bytes (fsync + sidecar checkpoint per
    /// chunk). Must be greater than zero.
    pub chunk_size: usize,
    /// Destination lease time-to-live; see [`crate::lease`]. The holder
    /// heartbeats every TTL/4, and a crashed holder's destination can
    /// be taken over once this expires.
    pub lease_ttl: Duration,
    /// Identity recorded in the destination lease file and shown in
    /// contention errors. Pass a stable device/app ID if available;
    /// `None` mints a fresh UUID per run.
    pub lease_owner_id: Option<String>,
    /// Exclusion globs (fnmatch, path or basename match): matching
    /// paths are invisible to planning on both sides, so mirror mode
    /// never deletes an excluded destination file (Python
    /// `exclusions=` semantics).
    pub exclusions: Vec<String>,
    /// When not empty, only these relative files or folders take part.
    /// Everything else is invisible to planning on both sides, and keeps
    /// its checkpoint entry.
    pub selection: Vec<String>,
}

impl Default for SyncOptions {
    fn default() -> Self {
        SyncOptions {
            chunk_size: DEFAULT_CHUNK_SIZE,
            lease_ttl: DEFAULT_LEASE_TTL,
            lease_owner_id: None,
            exclusions: Vec::new(),
            selection: Vec::new(),
        }
    }
}

impl SyncOptions {
    fn validate(&self) -> Result<()> {
        if self.chunk_size == 0 {
            return Err(Error::InvalidInput(
                "chunk_size must be greater than zero".to_string(),
            ));
        }
        if self.lease_ttl.is_zero() {
            return Err(Error::InvalidInput(
                "lease_ttl must be greater than zero".to_string(),
            ));
        }
        Ok(())
    }
}

/// Execute a sync between two local directories with the default chunk
/// size and return the result. The destination directory is created if it
/// does not exist.
pub fn sync_directories(source_dir: &Path, dest_dir: &Path, mode: SyncMode) -> Result<SyncResult> {
    sync_directories_with_control(
        source_dir,
        dest_dir,
        mode,
        &SyncOptions::default(),
        None,
        &CancellationToken::new(),
    )
}

/// [`sync_directories`] with an explicit transfer chunk size (mainly for
/// tests and future benchmarking, plan §16).
pub fn sync_directories_with_chunk_size(
    source_dir: &Path,
    dest_dir: &Path,
    mode: SyncMode,
    chunk_size: usize,
) -> Result<SyncResult> {
    let options = SyncOptions {
        chunk_size,
        ..SyncOptions::default()
    };
    sync_directories_with_control(
        source_dir,
        dest_dir,
        mode,
        &options,
        None,
        &CancellationToken::new(),
    )
}

/// Replay crash recovery for a destination without syncing: mark any
/// `in_progress` journal from an interrupted run as `recovered`,
/// validate staging sidecars for resume, and return a report. The
/// checkpoint is never touched. Runs under the destination lease, so it
/// is refused with [`Error::LeaseHeld`] while a sync is live; a
/// destination with no metadata yet recovers nothing and creates
/// nothing.
pub fn recover_destination(dest_dir: &Path) -> Result<RecoveryReport> {
    let dest = LocalEndpoint::new(dest_dir)?;
    let metadata = dest.metadata_root()?;
    if !metadata.is_dir() {
        return Ok(RecoveryReport::empty());
    }
    let lease = acquire_lease(&metadata, None, DEFAULT_LEASE_TTL)?;
    let report = recover_metadata_root(&metadata);
    drop(lease);
    report
}

/// Execute a sync with progress reporting and cooperative cancellation.
///
/// `progress`, when supplied, receives a [`SyncProgress`] snapshot after
/// planning, before each actionable file, after each transfer chunk,
/// after each file, and once at the end (including for a cancelled
/// run). Scanning/planning itself reports no progress and is not
/// cancellable; cancellation takes effect between files and between
/// transfer chunks. A cancelled run returns `Ok` with
/// `result.cancelled == true`: journal and history record the
/// cancellation, the checkpoint does not advance, already-verified
/// files stay in place, and a stopped transfer's `.part` + sidecar
/// remain in staging for resume — nothing is half-renamed.
///
/// The destination lease (see [`crate::lease`]) is held for the whole
/// run and released on completion, cancellation and error; a concurrent
/// sync to the same destination is refused with [`Error::LeaseHeld`]
/// before it writes anything. Under the lease, any `in_progress`
/// journal from a crashed previous run is recovered first (see
/// [`crate::recovery`]) and reported in `result.recovery`.
pub fn sync_directories_with_control(
    source_dir: &Path,
    dest_dir: &Path,
    mode: SyncMode,
    options: &SyncOptions,
    progress: Option<&dyn Fn(&SyncProgress)>,
    cancel: &CancellationToken,
) -> Result<SyncResult> {
    options.validate()?;
    let chunk_size = options.chunk_size;
    let source = LocalEndpoint::new(source_dir)?;
    let dest = LocalEndpoint::new(dest_dir)?;
    validate_roots(&source, &dest)?;
    if !source.root.is_dir() {
        return Err(Error::InvalidInput(format!(
            "source is not a directory: {}",
            source.root.display()
        )));
    }
    fs::create_dir_all(&dest.root)?;

    let metadata = dest.metadata_root()?;
    for subdir in [
        "manifests/checkpoints",
        "history",
        "journal",
        "versions",
        "trash",
        "staging",
    ] {
        fs::create_dir_all(metadata.join(subdir))?;
    }

    // One writer per destination. Held until every return path below
    // (drop releases it), including cancellation and errors.
    let lease = acquire_lease(
        &metadata,
        options.lease_owner_id.as_deref(),
        options.lease_ttl,
    )?;

    // Under the lease, an in_progress journal can only belong to a dead
    // run: replay recovery before planning so staging is trustworthy.
    let recovery = recover_metadata_root(&metadata)?;

    let previous = load_checkpoint(&metadata, &source.root, &dest.root, mode)?;
    let checkpoint = previous.clone().map(|entries| {
        entries
            .into_iter()
            .filter(|(path, _)| {
                !crate::network::is_excluded(path, &options.exclusions)
                    && is_selected(path, &options.selection)
            })
            .collect()
    });
    let mut source_manifest = crate::network::apply_exclusions(
        &source.scan_cached(&metadata, true)?,
        &options.exclusions,
    );
    let mut dest_manifest =
        crate::network::apply_exclusions(&dest.scan_cached(&metadata, true)?, &options.exclusions);
    for manifest in [&mut source_manifest, &mut dest_manifest] {
        manifest
            .entries
            .retain(|path, _| is_selected(path, &options.selection));
    }
    let plan = build_plan(&source_manifest, &dest_manifest, mode, checkpoint.as_ref());
    // A scan longer than the lease TTL with a contender waiting could
    // have lost the lease; abort before writing the journal.
    lease.ensure_held()?;
    ensure_free_space(
        &dest.root,
        incoming_bytes(&plan, Direction::SourceToDestination),
    )?;
    ensure_free_space(
        &source.root,
        incoming_bytes(&plan, Direction::DestinationToSource),
    )?;

    let transaction_id = util::generate_uuid_v4();
    let stamp = format!(
        "{}-{}",
        util::timestamp_slug(),
        transaction_id.chars().take(8).collect::<String>()
    );
    let started_at = util::utc_now_iso();
    let journal_path = metadata.join("journal").join(format!("{stamp}.json"));
    let planned_actions: Vec<Value> = plan
        .actions
        .iter()
        .filter(|action| action.kind != ActionKind::Unchanged)
        .map(action_json)
        .collect();
    let mut journal = json!({
        "transaction_id": transaction_id,
        "status": "in_progress",
        "mode": mode.cli_name(),
        "source": util::path_string(&source.root),
        "destination": util::path_string(&dest.root),
        "started_at": started_at,
        "planned_actions": planned_actions,
    });
    if recovery.recovered_anything() {
        journal["recovery"] = serde_json::to_value(&recovery)?;
    }
    util::write_json_atomic(&journal_path, &journal)?;

    let mut tracker = ProgressTracker::new(progress, &plan);
    tracker.emit();
    let mut results: Vec<ActionResult> = Vec::new();
    let mut cancelled = false;
    let mut abort_error: Option<Error> = None;
    // Both halves of each detected rename, keyed by either path.
    let mut renames: BTreeMap<String, (String, String)> = BTreeMap::new();
    for (old, new) in detect_renames(&plan) {
        renames.insert(old.clone(), (old.clone(), new.clone()));
        renames.insert(new.clone(), (old, new));
    }
    let mut moved: BTreeSet<String> = BTreeSet::new();
    for action in &plan.actions {
        if action.kind == ActionKind::Unchanged {
            results.push(ActionResult::new(
                action.clone(),
                ActionStatus::Unchanged,
                action.reason.clone(),
            ));
            continue;
        }
        if cancelled {
            results.push(ActionResult::new(
                action.clone(),
                ActionStatus::Cancelled,
                "not started: sync cancelled by caller".to_string(),
            ));
            continue;
        }
        if abort_error.is_some() {
            results.push(ActionResult::new(
                action.clone(),
                ActionStatus::Failed,
                "not started: sync aborted (destination lease lost)".to_string(),
            ));
            continue;
        }
        if action.kind != ActionKind::Unchanged {
            // Cancellation and lease loss are checked between files;
            // transfers also check between chunks. Pause blocks here
            // (and between chunks) until resumed or cancelled.
            cancel.wait_while_paused();
            if cancel.is_cancelled() {
                cancelled = true;
                results.push(ActionResult::new(
                    action.clone(),
                    ActionStatus::Cancelled,
                    "not started: sync cancelled by caller".to_string(),
                ));
                continue;
            }
            if let Err(err) = lease.ensure_held() {
                results.push(ActionResult::new(
                    action.clone(),
                    ActionStatus::Failed,
                    format!("{err}"),
                ));
                abort_error = Some(err);
                continue;
            }
            tracker.begin_file(&action.path);
        }
        if let Some((old, new)) = renames.get(&action.path) {
            if moved.contains(new) || apply_rename(action, old, new, &source, &dest) {
                moved.insert(new.clone());
                let detail = format!("moved {old} -> {new} without copying");
                results.push(ActionResult::new(
                    action.clone(),
                    ActionStatus::Applied,
                    detail,
                ));
                tracker.finish_file();
                continue;
            }
            // Could not move: fall back to copy + trash below.
        }
        match execute_action(
            action,
            &source,
            &dest,
            &metadata,
            &stamp,
            chunk_size,
            cancel,
            &mut tracker,
            &lease,
        ) {
            Ok(result) => {
                if action.kind != ActionKind::Unchanged {
                    tracker.finish_file();
                }
                results.push(result);
            }
            Err(Error::Cancelled(message)) => {
                cancelled = true;
                results.push(ActionResult::new(
                    action.clone(),
                    ActionStatus::Cancelled,
                    message,
                ));
            }
            Err(err @ Error::LeaseHeld(_)) => {
                results.push(ActionResult::new(
                    action.clone(),
                    ActionStatus::Failed,
                    format!("{err}"),
                ));
                abort_error = Some(err);
            }
            Err(err) => {
                // execute_action converts per-file failures to results;
                // anything else reaching here is treated the same way
                // rather than aborting the run record.
                if action.kind != ActionKind::Unchanged {
                    tracker.finish_file();
                }
                results.push(ActionResult::new(
                    action.clone(),
                    ActionStatus::Failed,
                    format!("{err}"),
                ));
            }
        }
    }
    if !cancelled && abort_error.is_none() {
        tracker.current_path = None;
    }
    tracker.emit();

    let finished_at = util::utc_now_iso();
    let mut result = SyncResult {
        transaction_id: transaction_id.clone(),
        mode,
        source_root: util::path_string(&source.root),
        dest_root: util::path_string(&dest.root),
        started_at: started_at.clone(),
        finished_at: finished_at.clone(),
        results,
        checkpoint_path: None,
        journal_path: Some(util::path_string(&journal_path)),
        history_path: None,
        cancelled,
        recovery: if recovery.recovered_anything() {
            Some(recovery.clone())
        } else {
            None
        },
    };

    // The checkpoint advances only on a fully successful, verified run.
    if result.success() {
        let mut entries = checkpoint_entries(&plan);
        if !options.selection.is_empty() {
            let untouched = previous
                .into_iter()
                .flatten()
                .filter(|(path, _)| !is_selected(path, &options.selection));
            entries.extend(untouched);
        }
        let path = checkpoint_path(&metadata, &source.root, &dest.root, mode);
        let record = json!({
            "schema_version": CHECKPOINT_SCHEMA_VERSION,
            "mode": mode.cli_name(),
            "source": util::path_string(&source.root),
            "destination": util::path_string(&dest.root),
            "transaction_id": transaction_id,
            "updated_at": finished_at,
            "hash_algorithm": crate::hash::HASH_ALGORITHM,
            "entries": entries,
        });
        util::write_json_atomic(&path, &record)?;
        result.checkpoint_path = Some(util::path_string(&path));
    }

    let history_path = metadata.join("history").join(format!("{stamp}.json"));
    let history_actions: Vec<Value> = result
        .results
        .iter()
        .filter(|item| item.action.kind != ActionKind::Unchanged)
        .map(result_json)
        .collect();
    let history_record = json!({
        "transaction_id": transaction_id,
        "mode": mode.cli_name(),
        "source": util::path_string(&source.root),
        "destination": util::path_string(&dest.root),
        "started_at": started_at,
        "finished_at": finished_at,
        "success": result.success(),
        "cancelled": cancelled,
        "counts": result.counts(),
        "checkpoint_updated": result.checkpoint_path.is_some(),
        "recovered_journals": recovery.recovered_journals,
        "actions": history_actions,
    });
    util::write_json_atomic(&history_path, &history_record)?;
    result.history_path = Some(util::path_string(&history_path));

    journal["status"] = json!(if abort_error.is_some() {
        "failed"
    } else if cancelled {
        "cancelled"
    } else if result.success() {
        "completed"
    } else {
        "completed_with_issues"
    });
    journal["finished_at"] = json!(finished_at);
    journal["cancelled"] = json!(cancelled);
    journal["counts"] = json!(result.counts());
    journal["checkpoint_updated"] = json!(result.checkpoint_path.is_some());
    journal["history_record"] = json!(util::path_string(&history_path));
    util::write_json_atomic(&journal_path, &journal)?;

    // Release explicitly so the lease is gone before the caller (or a
    // follow-up sync) observes the result; drop would do it anyway.
    drop(lease);
    match abort_error {
        // The run record above is complete and visible; the caller
        // still gets the clear lease error rather than a result that
        // looks like ordinary per-file failure.
        Some(err) => Err(err),
        None => Ok(result),
    }
}

/// Accumulates [`SyncProgress`] snapshots for one run. See
/// [`crate::control::SyncProgress`] for the counting rules.
struct ProgressTracker<'a> {
    callback: Option<&'a dyn Fn(&SyncProgress)>,
    files_done: u64,
    files_total: u64,
    bytes_total: u64,
    bytes_completed: u64,
    current_path: Option<String>,
    current_file_bytes: u64,
}

impl<'a> ProgressTracker<'a> {
    fn new(callback: Option<&'a dyn Fn(&SyncProgress)>, plan: &SyncPlan) -> Self {
        let mut files_total = 0u64;
        let mut bytes_total = 0u64;
        for action in &plan.actions {
            if action.kind == ActionKind::Unchanged {
                continue;
            }
            files_total += 1;
            if matches!(action.kind, ActionKind::Add | ActionKind::Update) {
                let entry = if action.direction == Some(Direction::DestinationToSource) {
                    &action.dest_entry
                } else {
                    &action.source_entry
                };
                if let Some(entry) = entry {
                    bytes_total += entry.size;
                }
            }
        }
        ProgressTracker {
            callback,
            files_done: 0,
            files_total,
            bytes_total,
            bytes_completed: 0,
            current_path: None,
            current_file_bytes: 0,
        }
    }

    fn emit(&self) {
        if let Some(callback) = self.callback {
            callback(&SyncProgress {
                files_done: self.files_done,
                files_total: self.files_total,
                bytes_done: self.bytes_completed + self.current_file_bytes,
                bytes_total: self.bytes_total,
                current_path: self.current_path.clone(),
            });
        }
    }

    fn begin_file(&mut self, path: &str) {
        self.current_path = Some(path.to_string());
        self.current_file_bytes = 0;
        self.emit();
    }

    /// Transfer chunk checkpoint: record durable bytes for the current
    /// file, emit, and abort the transfer if the lease was lost.
    fn chunk_bytes(&mut self, bytes: u64, lease: &DestinationLease) -> Result<()> {
        lease.ensure_held()?;
        self.current_file_bytes = bytes;
        self.emit();
        Ok(())
    }

    fn finish_file(&mut self) {
        self.files_done += 1;
        self.bytes_completed += self.current_file_bytes;
        self.current_file_bytes = 0;
        self.emit();
    }
}

/// The agreed state after a fully successful run, for the checkpoint.
/// Destination-only files kept by backup mode and paths deleted on both
/// sides have no direction and are not part of the agreed state.
pub(crate) fn checkpoint_entries(plan: &SyncPlan) -> BTreeMap<String, FileEntry> {
    let mut entries: BTreeMap<String, FileEntry> = BTreeMap::new();
    for action in &plan.actions {
        if action.kind == ActionKind::Delete || action.direction.is_none() {
            continue;
        }
        let winner = if action.direction == Some(Direction::DestinationToSource) {
            &action.dest_entry
        } else {
            &action.source_entry
        };
        if let Some(entry) = winner {
            entries.insert(action.path.clone(), entry.clone());
        }
    }
    entries
}

/// Journal/history shape of a plan action, matching the Python reference.
pub(crate) fn action_json(action: &PlanAction) -> Value {
    json!({
        "kind": action.kind.as_str(),
        "path": action.path,
        "direction": action.direction.map(|direction| direction.as_str()),
        "reason": action.reason,
    })
}

/// Journal/history shape of an action result, matching the Python reference.
pub(crate) fn result_json(result: &ActionResult) -> Value {
    json!({
        "kind": result.action.kind.as_str(),
        "path": result.action.path,
        "direction": result.action.direction.map(|direction| direction.as_str()),
        "reason": result.action.reason,
        "status": result.status.as_str(),
        "detail": result.detail,
        "resumed_from_bytes": result.resumed_from_bytes,
        "preserved_path": result.preserved_path,
        "conflict_copy": result.conflict_copy,
    })
}

#[allow(clippy::too_many_arguments)]
fn execute_action(
    action: &PlanAction,
    source: &LocalEndpoint,
    dest: &LocalEndpoint,
    metadata: &Path,
    stamp: &str,
    chunk_size: usize,
    cancel: &CancellationToken,
    tracker: &mut ProgressTracker,
    lease: &DestinationLease,
) -> Result<ActionResult> {
    // Per-file failure must not abort the whole run (plan §3.4), but
    // cancellation and lease loss must: they propagate to the sync loop.
    match execute_action_inner(
        action, source, dest, metadata, stamp, chunk_size, cancel, tracker, lease,
    ) {
        Ok(result) => Ok(result),
        Err(err @ (Error::Cancelled(_) | Error::LeaseHeld(_))) => Err(err),
        Err(err) => Ok(ActionResult::new(
            action.clone(),
            ActionStatus::Failed,
            format!("{err}"),
        )),
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_action_inner(
    action: &PlanAction,
    source: &LocalEndpoint,
    dest: &LocalEndpoint,
    metadata: &Path,
    stamp: &str,
    chunk_size: usize,
    cancel: &CancellationToken,
    tracker: &mut ProgressTracker,
    lease: &DestinationLease,
) -> Result<ActionResult> {
    match action.kind {
        ActionKind::Unchanged => Ok(ActionResult::new(
            action.clone(),
            ActionStatus::Unchanged,
            action.reason.clone(),
        )),
        ActionKind::Conflict => execute_conflict(action, source, dest, stamp),
        ActionKind::Delete => execute_delete(action, source, dest, metadata, stamp),
        ActionKind::Add | ActionKind::Update => execute_transfer(
            action, source, dest, metadata, stamp, chunk_size, cancel, tracker, lease,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_transfer(
    action: &PlanAction,
    source: &LocalEndpoint,
    dest: &LocalEndpoint,
    metadata: &Path,
    stamp: &str,
    chunk_size: usize,
    cancel: &CancellationToken,
    tracker: &mut ProgressTracker,
    lease: &DestinationLease,
) -> Result<ActionResult> {
    let (sender, receiver, entry) = if action.direction == Some(Direction::DestinationToSource) {
        (dest, source, &action.dest_entry)
    } else {
        (source, dest, &action.source_entry)
    };
    let entry = match entry {
        Some(entry) => entry,
        // Planning guarantees an entry for add/update; treat its absence
        // as a visible per-file failure rather than panicking.
        None => {
            return Err(Error::InvalidInput(format!(
                "plan action for {} has no sender entry",
                action.path
            )));
        }
    };
    let sender_path = sender.resolve(&action.path)?;
    let receiver_path = receiver.resolve(&action.path)?;
    let (part_path, sidecar_path) = staging_paths(&metadata.join("staging"), &action.path);
    let resumed_from = copy_resumable_with_control(
        &sender_path,
        &part_path,
        &sidecar_path,
        &action.path,
        entry.size,
        &entry.hash,
        chunk_size,
        cancel,
        &mut |bytes| tracker.chunk_bytes(bytes, lease),
    )?;
    // Last chance to stop before the rename: a cancel that arrived
    // during verification leaves the verified `.part` resumable and the
    // receiver's previous copy exactly as it was.
    if cancel.is_cancelled() {
        return Err(Error::Cancelled(format!(
            "transfer of {} cancelled before rename; verified partial file \
             left in staging for resume",
            action.path
        )));
    }
    lease.ensure_held()?;
    let mut preserved: Option<PathBuf> = None;
    if receiver_path.is_file() {
        // Verified replacement is ready; only now move the old copy aside.
        preserved = Some(preserve_file(
            &receiver_path,
            &metadata.join("versions").join(stamp),
            &action.path,
        )?);
    }
    move_into_place(&part_path, &receiver_path)?;
    let _ = fs::remove_file(&sidecar_path);
    util::set_mtime_best_effort(&receiver_path, entry.mtime);

    let mut detail = "transferred and hash-verified".to_string();
    if resumed_from > 0 {
        detail.push_str(&format!("; resumed from byte {resumed_from}"));
    }
    let mut result = ActionResult::new(action.clone(), ActionStatus::Applied, detail);
    result.resumed_from_bytes = resumed_from;
    result.preserved_path = preserved.map(|path| util::path_string(&path));
    Ok(result)
}

fn execute_delete(
    action: &PlanAction,
    source: &LocalEndpoint,
    dest: &LocalEndpoint,
    metadata: &Path,
    stamp: &str,
) -> Result<ActionResult> {
    let endpoint = if action.direction == Some(Direction::DeleteSource) {
        source
    } else {
        dest
    };
    let target = endpoint.resolve(&action.path)?;
    if !target.is_file() {
        return Ok(ActionResult::new(
            action.clone(),
            ActionStatus::Applied,
            "already absent; nothing to delete".to_string(),
        ));
    }
    let preserved = preserve_file(&target, &metadata.join("trash").join(stamp), &action.path)?;
    let mut result = ActionResult::new(
        action.clone(),
        ActionStatus::Applied,
        "moved to trash (recoverable)".to_string(),
    );
    result.preserved_path = Some(util::path_string(&preserved));
    Ok(result)
}

/// Preserve both versions and report the conflict as unresolved.
fn execute_conflict(
    action: &PlanAction,
    source: &LocalEndpoint,
    dest: &LocalEndpoint,
    stamp: &str,
) -> Result<ActionResult> {
    if let (Some(source_entry), Some(_dest_entry)) = (&action.source_entry, &action.dest_entry) {
        // Keep the destination version in place; save the incoming
        // (source) version next to it under a clearly marked conflict name.
        let conflict_rel = conflict_relative_path(&action.path, stamp);
        let conflict_path = dest.resolve(&conflict_rel)?;
        if let Some(parent) = conflict_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(source.resolve(&action.path)?, &conflict_path)?;
        if hash_file(&conflict_path)? != source_entry.hash {
            let _ = fs::remove_file(&conflict_path);
            return Err(Error::Integrity(format!(
                "conflict copy for {} failed hash verification",
                action.path
            )));
        }
        let mut result = ActionResult::new(
            action.clone(),
            ActionStatus::Conflict,
            format!(
                "{}; destination version kept, source version saved as {conflict_rel} \
                 — resolve manually",
                action.reason
            ),
        );
        result.conflict_copy = Some(util::path_string(&conflict_path));
        return Ok(result);
    }
    // Delete-vs-modify: the surviving file is the only copy. Keep it.
    let survivor = if action.source_entry.is_some() {
        "source"
    } else {
        "destination"
    };
    Ok(ActionResult::new(
        action.clone(),
        ActionStatus::Conflict,
        format!(
            "{}; {survivor} version kept untouched — resolve manually",
            action.reason
        ),
    ))
}

/// `dir/name.ext` -> `dir/name.syncflow-conflict-<stamp>.ext`, following
/// Python `PurePosixPath` stem/suffix rules (a leading-dot name such as
/// `.hidden` has no suffix).
pub(crate) fn conflict_relative_path(relative_path: &str, stamp: &str) -> String {
    let (parent, name) = match relative_path.rfind('/') {
        Some(index) => (&relative_path[..index], &relative_path[index + 1..]),
        None => ("", relative_path),
    };
    let (stem, suffix) = match name.rfind('.') {
        Some(index) if index > 0 => (&name[..index], &name[index..]),
        _ => (name, ""),
    };
    let conflict_name = format!("{stem}.syncflow-conflict-{stamp}{suffix}");
    if parent.is_empty() {
        conflict_name
    } else {
        format!("{parent}/{conflict_name}")
    }
}

/// Return history run records for a library/destination, newest first.
/// Unreadable or corrupt records are skipped, as in the Python reference.
pub fn load_history(directory: &Path) -> Result<Vec<Value>> {
    let endpoint = LocalEndpoint::new(directory)?;
    let history_dir = endpoint.metadata_root()?.join("history");
    if !history_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut paths: Vec<PathBuf> = Vec::new();
    for child in fs::read_dir(&history_dir)? {
        let child = child?;
        let is_json = child
            .path()
            .extension()
            .is_some_and(|ext| ext.to_str() == Some("json"));
        if is_json {
            paths.push(child.path());
        }
    }
    paths.sort();
    let mut records: Vec<Value> = Vec::new();
    for path in paths {
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(record) = serde_json::from_str::<Value>(&text) {
                records.push(record);
            }
        }
    }
    records.sort_by(|a, b| {
        let a_started = a.get("started_at").and_then(Value::as_str).unwrap_or("");
        let b_started = b.get("started_at").and_then(Value::as_str).unwrap_or("");
        b_started.cmp(a_started)
    });
    Ok(records)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conflict_names_follow_stem_suffix_rules() {
        assert_eq!(
            conflict_relative_path("docs/report.pdf", "STAMP"),
            "docs/report.syncflow-conflict-STAMP.pdf"
        );
        assert_eq!(
            conflict_relative_path("archive.tar.gz", "STAMP"),
            "archive.tar.syncflow-conflict-STAMP.gz"
        );
        assert_eq!(
            conflict_relative_path(".hidden", "STAMP"),
            ".hidden.syncflow-conflict-STAMP"
        );
        assert_eq!(
            conflict_relative_path("README", "STAMP"),
            "README.syncflow-conflict-STAMP"
        );
    }
}
