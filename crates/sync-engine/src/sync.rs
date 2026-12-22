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
//!   failures, no unresolved conflicts). A failed file is therefore never
//!   marked synced; it is simply re-planned next run, where
//!   already-verified files show up as unchanged.
//!
//! Sync state (checkpoint, journal, history, versions, trash, staging)
//! lives in the destination's metadata root: `SyncFlow/` for a portable
//! library, `.syncflow/` for a plain directory.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;
use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::hash::{hash_bytes, hash_file};
use crate::library::{recognize_library, METADATA_DIR_NAME};
use crate::model::{
    ActionKind, ActionResult, ActionStatus, Direction, FileEntry, Manifest, PlanAction, SyncMode,
    SyncPlan, SyncResult,
};
use crate::plan::build_plan;
use crate::scan::scan_directory;
use crate::transfer::{copy_resumable, move_into_place, preserve_file, staging_paths};
use crate::util;

/// Current checkpoint JSON schema version.
pub const CHECKPOINT_SCHEMA_VERSION: u32 = 1;

/// Metadata directory name for a plain (non-library) destination.
pub const PLAIN_METADATA_DIR_NAME: &str = ".syncflow";

/// A sync endpoint backed by a local directory. This stands in for a
/// directly attached SSD or a local folder; USB/Wi-Fi/remote adapters are
/// future work and must expose the same surface (scan, resolve a relative
/// path, expose a metadata root) without inventing separate sync
/// semantics (plan §5.2). Nothing here fakes a network or USB connection.
struct LocalEndpoint {
    root: PathBuf,
}

impl LocalEndpoint {
    fn new(path: &Path) -> Result<Self> {
        Ok(LocalEndpoint {
            root: absolute_normalized(path)?,
        })
    }

    fn is_library(&self) -> Result<bool> {
        Ok(recognize_library(&self.root)?.is_some())
    }

    /// Where manifests/journal/history/versions/trash/staging live.
    fn metadata_root(&self) -> Result<PathBuf> {
        if self.is_library()? {
            Ok(self.root.join(METADATA_DIR_NAME))
        } else {
            Ok(self.root.join(PLAIN_METADATA_DIR_NAME))
        }
    }

    fn scan(&self) -> Result<Manifest> {
        scan_directory(&self.root)
    }

    fn resolve(&self, relative_path: &str) -> Result<PathBuf> {
        util::resolve_under(&self.root, relative_path)
    }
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

fn checkpoint_path(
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
    let source = LocalEndpoint::new(source_dir)?;
    let dest = LocalEndpoint::new(dest_dir)?;
    validate_roots(&source, &dest)?;
    let checkpoint = load_checkpoint(&dest.metadata_root()?, &source.root, &dest.root, mode)?;
    let dest_manifest = if dest.root.is_dir() {
        dest.scan()?
    } else {
        Manifest::new(util::path_string(&dest.root))
    };
    Ok(build_plan(
        &source.scan()?,
        &dest_manifest,
        mode,
        checkpoint.as_ref(),
    ))
}

/// Execute a sync between two local directories with the default chunk
/// size and return the result. The destination directory is created if it
/// does not exist.
pub fn sync_directories(source_dir: &Path, dest_dir: &Path, mode: SyncMode) -> Result<SyncResult> {
    sync_directories_with_chunk_size(
        source_dir,
        dest_dir,
        mode,
        crate::transfer::DEFAULT_CHUNK_SIZE,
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

    let checkpoint = load_checkpoint(&metadata, &source.root, &dest.root, mode)?;
    let plan = build_plan(&source.scan()?, &dest.scan()?, mode, checkpoint.as_ref());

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
    util::write_json_atomic(&journal_path, &journal)?;

    let mut results: Vec<ActionResult> = Vec::new();
    for action in &plan.actions {
        results.push(execute_action(
            action, &source, &dest, &metadata, &stamp, chunk_size,
        ));
    }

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
    };

    // The checkpoint advances only on a fully successful, verified run.
    if result.success() {
        let path = checkpoint_path(&metadata, &source.root, &dest.root, mode);
        let record = json!({
            "schema_version": CHECKPOINT_SCHEMA_VERSION,
            "mode": mode.cli_name(),
            "source": util::path_string(&source.root),
            "destination": util::path_string(&dest.root),
            "transaction_id": transaction_id,
            "updated_at": finished_at,
            "hash_algorithm": crate::hash::HASH_ALGORITHM,
            "entries": checkpoint_entries(&plan),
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
        "counts": result.counts(),
        "checkpoint_updated": result.checkpoint_path.is_some(),
        "actions": history_actions,
    });
    util::write_json_atomic(&history_path, &history_record)?;
    result.history_path = Some(util::path_string(&history_path));

    journal["status"] = json!(if result.success() {
        "completed"
    } else {
        "completed_with_issues"
    });
    journal["finished_at"] = json!(finished_at);
    journal["counts"] = json!(result.counts());
    journal["checkpoint_updated"] = json!(result.checkpoint_path.is_some());
    journal["history_record"] = json!(util::path_string(&history_path));
    util::write_json_atomic(&journal_path, &journal)?;

    Ok(result)
}

/// The agreed state after a fully successful run, for the checkpoint.
/// Destination-only files kept by backup mode and paths deleted on both
/// sides have no direction and are not part of the agreed state.
fn checkpoint_entries(plan: &SyncPlan) -> BTreeMap<String, FileEntry> {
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
fn action_json(action: &PlanAction) -> Value {
    json!({
        "kind": action.kind.as_str(),
        "path": action.path,
        "direction": action.direction.map(|direction| direction.as_str()),
        "reason": action.reason,
    })
}

/// Journal/history shape of an action result, matching the Python reference.
fn result_json(result: &ActionResult) -> Value {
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

fn execute_action(
    action: &PlanAction,
    source: &LocalEndpoint,
    dest: &LocalEndpoint,
    metadata: &Path,
    stamp: &str,
    chunk_size: usize,
) -> ActionResult {
    // Per-file failure must not abort the whole run (plan §3.4).
    match execute_action_inner(action, source, dest, metadata, stamp, chunk_size) {
        Ok(result) => result,
        Err(err) => ActionResult::new(action.clone(), ActionStatus::Failed, format!("{err}")),
    }
}

fn execute_action_inner(
    action: &PlanAction,
    source: &LocalEndpoint,
    dest: &LocalEndpoint,
    metadata: &Path,
    stamp: &str,
    chunk_size: usize,
) -> Result<ActionResult> {
    match action.kind {
        ActionKind::Unchanged => Ok(ActionResult::new(
            action.clone(),
            ActionStatus::Unchanged,
            action.reason.clone(),
        )),
        ActionKind::Conflict => execute_conflict(action, source, dest, stamp),
        ActionKind::Delete => execute_delete(action, source, dest, metadata, stamp),
        ActionKind::Add | ActionKind::Update => {
            execute_transfer(action, source, dest, metadata, stamp, chunk_size)
        }
    }
}

fn execute_transfer(
    action: &PlanAction,
    source: &LocalEndpoint,
    dest: &LocalEndpoint,
    metadata: &Path,
    stamp: &str,
    chunk_size: usize,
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
    let resumed_from = copy_resumable(
        &sender_path,
        &part_path,
        &sidecar_path,
        &action.path,
        entry.size,
        &entry.hash,
        chunk_size,
    )?;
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
fn conflict_relative_path(relative_path: &str, stamp: &str) -> String {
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
