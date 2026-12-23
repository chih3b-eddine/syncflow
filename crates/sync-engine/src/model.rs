//! Core data model: file entries, manifests, plans and sync results.
//!
//! These types are the Rust equivalent of the shared schemas the plan puts
//! in `shared/schemas/` (§18) and mirror `models.py` in the Python
//! reference engine field-for-field. Manifests are plain versioned JSON so
//! any client (Rust engine, Android, macOS) can read them; the one
//! deliberate difference is the hash algorithm (`blake3` here,
//! `blake2b-256` in the Python prototype — see `crates/README.md`).

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::hash::HASH_ALGORITHM;
use crate::util;

/// Current manifest JSON schema version.
pub const MANIFEST_SCHEMA_VERSION: u32 = 1;

fn default_schema_version() -> u32 {
    MANIFEST_SCHEMA_VERSION
}

fn default_hash_algorithm() -> String {
    HASH_ALGORITHM.to_string()
}

/// One file in a manifest. `path` is relative to the scanned root and
/// POSIX-separated (`Photos/2026/img.jpg`) on every platform.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileEntry {
    pub path: String,
    pub size: u64,
    /// Modification time, seconds since the Unix epoch (fractional).
    pub mtime: f64,
    /// Lowercase hex content hash (see [`HASH_ALGORITHM`]).
    pub hash: String,
}

/// A snapshot of a directory tree: relative path -> [`FileEntry`].
/// Entries are kept in a `BTreeMap` so serialization is sorted and stable,
/// exactly like the Python reference's sorted JSON output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default = "default_hash_algorithm")]
    pub hash_algorithm: String,
    #[serde(default)]
    pub root: String,
    #[serde(default)]
    pub scanned_at: String,
    #[serde(default)]
    pub entries: BTreeMap<String, FileEntry>,
}

impl Manifest {
    /// An empty manifest for `root`, stamped with the current schema
    /// version and hash algorithm.
    pub fn new(root: String) -> Self {
        Manifest {
            schema_version: MANIFEST_SCHEMA_VERSION,
            hash_algorithm: HASH_ALGORITHM.to_string(),
            root,
            scanned_at: String::new(),
            entries: BTreeMap::new(),
        }
    }

    /// Total size of all files in the manifest, in bytes.
    pub fn total_bytes(&self) -> u64 {
        self.entries.values().map(|entry| entry.size).sum()
    }

    /// Write this manifest to `path` as JSON, atomically (plan §6.4).
    pub fn save(&self, path: &Path) -> Result<()> {
        util::write_json_atomic(path, self)
    }

    /// Load a manifest previously written with [`Manifest::save`].
    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path)?;
        let manifest: Manifest = serde_json::from_str(&text)?;
        Ok(manifest)
    }
}

/// Synchronization modes from plan §4, configured per relationship.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncMode {
    /// Send-only: source wins; source deletions never delete destination
    /// copies.
    Backup,
    /// Destination reflects source; destination-only files are deleted
    /// (execution moves them to trash, never hard-deletes).
    Mirror,
    /// Both directions; deletions propagate; a path changed on both sides
    /// since the checkpoint — or deleted on one side and modified on the
    /// other — is a conflict, never silently resolved.
    TwoWay,
}

impl SyncMode {
    /// Storage value, matching the Python reference (`two_way`).
    pub fn as_str(&self) -> &'static str {
        match self {
            SyncMode::Backup => "backup",
            SyncMode::Mirror => "mirror",
            SyncMode::TwoWay => "two_way",
        }
    }

    /// Name as shown to users / on a command line (`two-way`).
    pub fn cli_name(&self) -> &'static str {
        match self {
            SyncMode::Backup => "backup",
            SyncMode::Mirror => "mirror",
            SyncMode::TwoWay => "two-way",
        }
    }

    /// Parse a mode string (`backup` | `mirror` | `two-way` | `two_way`),
    /// case-insensitively, like the Python reference's `from_cli`.
    pub fn parse(value: &str) -> Result<Self> {
        let normalized = value.trim().to_lowercase().replace('-', "_");
        match normalized.as_str() {
            "backup" => Ok(SyncMode::Backup),
            "mirror" => Ok(SyncMode::Mirror),
            "two_way" => Ok(SyncMode::TwoWay),
            _ => Err(Error::InvalidInput(format!(
                "unknown sync mode {value:?}; expected backup, mirror or two-way"
            ))),
        }
    }
}

impl fmt::Display for SyncMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.cli_name())
    }
}

impl FromStr for SyncMode {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self> {
        SyncMode::parse(value)
    }
}

/// What planning decided to do with one path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    Add,
    Update,
    Delete,
    Unchanged,
    Conflict,
}

impl ActionKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ActionKind::Add => "add",
            ActionKind::Update => "update",
            ActionKind::Delete => "delete",
            ActionKind::Unchanged => "unchanged",
            ActionKind::Conflict => "conflict",
        }
    }
}

impl fmt::Display for ActionKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Direction an action flows. Serialized values match the Python
/// reference exactly (`destination` / `source` for deletions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Direction {
    #[serde(rename = "source_to_destination")]
    SourceToDestination,
    #[serde(rename = "destination_to_source")]
    DestinationToSource,
    #[serde(rename = "destination")]
    DeleteDestination,
    #[serde(rename = "source")]
    DeleteSource,
}

impl Direction {
    pub fn as_str(&self) -> &'static str {
        match self {
            Direction::SourceToDestination => "source_to_destination",
            Direction::DestinationToSource => "destination_to_source",
            Direction::DeleteDestination => "destination",
            Direction::DeleteSource => "source",
        }
    }
}

impl fmt::Display for Direction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One classified path in a sync plan (see [`crate::plan::build_plan`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanAction {
    pub kind: ActionKind,
    /// Relative POSIX path the action applies to.
    pub path: String,
    pub direction: Option<Direction>,
    /// Human-readable explanation, shown in journals/history and UIs.
    pub reason: String,
    pub source_entry: Option<FileEntry>,
    pub dest_entry: Option<FileEntry>,
}

impl PlanAction {
    pub fn new(
        kind: ActionKind,
        path: String,
        direction: Option<Direction>,
        reason: &str,
        source_entry: Option<FileEntry>,
        dest_entry: Option<FileEntry>,
    ) -> Self {
        PlanAction {
            kind,
            path,
            direction,
            reason: reason.to_string(),
            source_entry,
            dest_entry,
        }
    }
}

/// The dry-run result of comparing source, destination and checkpoint.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncPlan {
    pub mode: SyncMode,
    pub source_root: String,
    pub dest_root: String,
    pub actions: Vec<PlanAction>,
}

impl SyncPlan {
    /// All actions of one kind, in plan (path-sorted) order.
    pub fn by_kind(&self, kind: ActionKind) -> Vec<&PlanAction> {
        self.actions.iter().filter(|a| a.kind == kind).collect()
    }

    pub fn conflicts(&self) -> Vec<&PlanAction> {
        self.by_kind(ActionKind::Conflict)
    }

    pub fn deletions(&self) -> Vec<&PlanAction> {
        self.by_kind(ActionKind::Delete)
    }

    /// Actions that would modify something (everything but unchanged).
    pub fn changes(&self) -> Vec<&PlanAction> {
        self.actions
            .iter()
            .filter(|a| a.kind != ActionKind::Unchanged)
            .collect()
    }

    /// Count of actions per kind name; every kind is present, even at 0.
    pub fn counts(&self) -> BTreeMap<String, usize> {
        let mut result: BTreeMap<String, usize> = [
            ActionKind::Add,
            ActionKind::Update,
            ActionKind::Delete,
            ActionKind::Unchanged,
            ActionKind::Conflict,
        ]
        .iter()
        .map(|kind| (kind.as_str().to_string(), 0usize))
        .collect();
        for action in &self.actions {
            *result.entry(action.kind.as_str().to_string()).or_insert(0) += 1;
        }
        result
    }
}

/// Outcome status of executing one [`PlanAction`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionStatus {
    Applied,
    Unchanged,
    Conflict,
    Failed,
    /// Not executed (or stopped mid-transfer) because the caller
    /// cancelled the run. A stopped transfer's partial file remains in
    /// staging, resumable by the next run.
    Cancelled,
}

impl ActionStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            ActionStatus::Applied => "applied",
            ActionStatus::Unchanged => "unchanged",
            ActionStatus::Conflict => "conflict",
            ActionStatus::Failed => "failed",
            ActionStatus::Cancelled => "cancelled",
        }
    }
}

impl fmt::Display for ActionStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Outcome of executing one [`PlanAction`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionResult {
    pub action: PlanAction,
    pub status: ActionStatus,
    pub detail: String,
    /// Bytes already present in staging when a transfer resumed (0 = fresh).
    pub resumed_from_bytes: u64,
    /// Where an overwritten/deleted file was preserved (versions/trash).
    pub preserved_path: Option<String>,
    /// Where the source version was saved for a both-changed conflict.
    pub conflict_copy: Option<String>,
}

impl ActionResult {
    pub fn new(action: PlanAction, status: ActionStatus, detail: String) -> Self {
        ActionResult {
            action,
            status,
            detail,
            resumed_from_bytes: 0,
            preserved_path: None,
            conflict_copy: None,
        }
    }
}

/// Outcome of a whole sync run, including where records were written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncResult {
    pub transaction_id: String,
    pub mode: SyncMode,
    pub source_root: String,
    pub dest_root: String,
    pub started_at: String,
    pub finished_at: String,
    pub results: Vec<ActionResult>,
    /// Set only when the checkpoint advanced (fully successful run).
    pub checkpoint_path: Option<String>,
    pub journal_path: Option<String>,
    pub history_path: Option<String>,
    /// True when the caller cancelled the run. A cancelled run never
    /// advances the checkpoint; files verified before cancellation stay
    /// in place and re-plan as unchanged next run.
    #[serde(default)]
    pub cancelled: bool,
    /// Recovery replay performed at sync start, when an interrupted
    /// previous run was found under the destination lease.
    #[serde(default)]
    pub recovery: Option<crate::recovery::RecoveryReport>,
}

impl SyncResult {
    pub fn failures(&self) -> Vec<&ActionResult> {
        self.results
            .iter()
            .filter(|r| r.status == ActionStatus::Failed)
            .collect()
    }

    pub fn conflicts(&self) -> Vec<&ActionResult> {
        self.results
            .iter()
            .filter(|r| r.status == ActionStatus::Conflict)
            .collect()
    }

    pub fn applied(&self) -> Vec<&ActionResult> {
        self.results
            .iter()
            .filter(|r| r.status == ActionStatus::Applied)
            .collect()
    }

    /// True only if nothing failed, no conflict is unresolved and the
    /// run was not cancelled. This is the gate for advancing the
    /// checkpoint.
    pub fn success(&self) -> bool {
        !self.cancelled && self.failures().is_empty() && self.conflicts().is_empty()
    }

    /// Count of results per status name; every status is present, even at 0.
    pub fn counts(&self) -> BTreeMap<String, usize> {
        let mut result: BTreeMap<String, usize> = [
            ActionStatus::Applied,
            ActionStatus::Unchanged,
            ActionStatus::Conflict,
            ActionStatus::Failed,
            ActionStatus::Cancelled,
        ]
        .iter()
        .map(|status| (status.as_str().to_string(), 0usize))
        .collect();
        for item in &self.results {
            *result.entry(item.status.as_str().to_string()).or_insert(0) += 1;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_mode_parse_and_names() {
        assert_eq!(SyncMode::parse("backup").unwrap(), SyncMode::Backup);
        assert_eq!(SyncMode::parse(" Mirror ").unwrap(), SyncMode::Mirror);
        assert_eq!(SyncMode::parse("two-way").unwrap(), SyncMode::TwoWay);
        assert_eq!(SyncMode::parse("two_way").unwrap(), SyncMode::TwoWay);
        assert!(SyncMode::parse("sideways").is_err());
        assert_eq!(SyncMode::TwoWay.as_str(), "two_way");
        assert_eq!(SyncMode::TwoWay.cli_name(), "two-way");
        assert_eq!(SyncMode::TwoWay.to_string(), "two-way");
    }

    #[test]
    fn manifest_json_shape_matches_reference() {
        let mut manifest = Manifest::new("/data".to_string());
        manifest.entries.insert(
            "a.txt".to_string(),
            FileEntry {
                path: "a.txt".to_string(),
                size: 3,
                mtime: 1_700_000_000.5,
                hash: "abc".to_string(),
            },
        );
        let value = serde_json::to_value(&manifest).unwrap();
        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["hash_algorithm"], "blake3");
        assert_eq!(value["root"], "/data");
        assert_eq!(value["entries"]["a.txt"]["size"], 3);
        // Defaults fill in for a minimal document, like the Python loader.
        let minimal: Manifest = serde_json::from_str(r#"{"root": "/x"}"#).unwrap();
        assert_eq!(minimal.schema_version, MANIFEST_SCHEMA_VERSION);
        assert_eq!(minimal.hash_algorithm, "blake3");
        assert!(minimal.entries.is_empty());
    }
}
