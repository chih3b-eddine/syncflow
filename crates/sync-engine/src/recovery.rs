//! Crash-recovery replay for interrupted sync runs.
//!
//! Every run writes its journal as `in_progress` before touching files
//! and finalizes it at the end, so a crash, kill or SSD unplug leaves
//! an `in_progress` journal behind as a recovery marker. Recovery — run
//! automatically at the start of every sync (under the destination
//! lease, so a live run's journal is never mistaken for a crashed one)
//! and on demand via [`crate::sync::recover_destination`] — replays
//! that marker:
//!
//! 1. Each `in_progress` journal is marked `recovered` (with a
//!    `recovered_at` timestamp and a staging summary). The checkpoint
//!    is *not* touched: the interrupted run never advanced it, so the
//!    next plan re-derives everything from scans, and files that were
//!    verified and renamed before the crash simply re-plan as
//!    unchanged.
//! 2. Staging sidecars are validated against their `.part` files. A
//!    `.part` longer than the sidecar's durable `bytes_written` has a
//!    torn tail (crash between chunk write and sidecar update) and is
//!    truncated back to the checkpointed offset so resume appends after
//!    trustworthy bytes. A `.part` shorter than claimed has its sidecar
//!    corrected down to the actual length. Corrupt sidecars and orphan
//!    `.part` files are reported as not resumable and left in place —
//!    the next transfer of that path restarts it from scratch, and
//!    nothing is deleted on suspicion.
//!
//! Recovery never moves user files and never advances a checkpoint; it
//! only makes the interrupted state explicit and safe to resume from.

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::Result;
use crate::transfer::TransferSidecar;
use crate::util;

/// What recovery found and did for one staging `.part` + sidecar pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagingRecovery {
    /// Relative path from the sidecar, when it could be read.
    pub relative_path: Option<String>,
    /// Path of the `.part` file (or sidecar, for a sidecar whose `.part`
    /// is missing).
    pub part_path: String,
    /// Bytes in the `.part` file when recovery inspected it.
    pub part_bytes: u64,
    /// Durable bytes the sidecar claimed, when it could be read.
    pub sidecar_bytes: Option<u64>,
    /// True when the pair can be resumed by the next transfer of the
    /// same content (sidecar readable, `.part` present, sizes sane).
    pub resumable: bool,
    /// What recovery did: `kept`, `truncated_to_sidecar`,
    /// `sidecar_corrected`, or why the pair is not resumable.
    pub action: String,
}

/// Outcome of a recovery pass over a destination's metadata root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryReport {
    /// Journal files that were `in_progress` and are now `recovered`.
    pub recovered_journals: Vec<String>,
    /// Transaction IDs of those journals, in the same order.
    pub recovered_transaction_ids: Vec<String>,
    /// Staging validation results; only populated when at least one
    /// journal was recovered (staging left by a *cancelled* run is
    /// intentionally resumable and is not touched).
    pub staging: Vec<StagingRecovery>,
    /// Always true: recovery never advances or rewrites a checkpoint.
    /// Reported explicitly so callers can surface it.
    pub checkpoint_untouched: bool,
}

impl RecoveryReport {
    pub fn empty() -> Self {
        RecoveryReport {
            recovered_journals: Vec::new(),
            recovered_transaction_ids: Vec::new(),
            staging: Vec::new(),
            checkpoint_untouched: true,
        }
    }

    /// True when an interrupted run was found and marked recovered.
    pub fn recovered_anything(&self) -> bool {
        !self.recovered_journals.is_empty()
    }
}

/// Recover interrupted runs under `metadata_root`. The caller must hold
/// the destination lease (or otherwise know no sync is running):
/// recovery assumes any `in_progress` journal belongs to a dead run.
pub(crate) fn recover_metadata_root(metadata_root: &Path) -> Result<RecoveryReport> {
    let journal_dir = metadata_root.join("journal");
    if !journal_dir.is_dir() {
        return Ok(RecoveryReport::empty());
    }
    let mut journal_paths: Vec<PathBuf> = Vec::new();
    for child in fs::read_dir(&journal_dir)? {
        let child = child?;
        if child.path().extension().is_some_and(|ext| ext == "json") {
            journal_paths.push(child.path());
        }
    }
    journal_paths.sort();

    let mut interrupted: Vec<(PathBuf, Value)> = Vec::new();
    for path in journal_paths {
        // Unreadable/corrupt journals are skipped, like history loading:
        // recovery must not fail a sync over one damaged record, and the
        // file stays on disk for a human to inspect.
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(record) = serde_json::from_str::<Value>(&text) {
                if record.get("status").and_then(Value::as_str) == Some("in_progress") {
                    interrupted.push((path, record));
                }
            }
        }
    }
    if interrupted.is_empty() {
        return Ok(RecoveryReport::empty());
    }

    let staging = validate_staging(&metadata_root.join("staging"))?;
    let recovered_at = util::utc_now_iso();
    let mut report = RecoveryReport {
        recovered_journals: Vec::new(),
        recovered_transaction_ids: Vec::new(),
        staging,
        checkpoint_untouched: true,
    };
    for (path, mut record) in interrupted {
        if let Some(transaction_id) = record.get("transaction_id").and_then(Value::as_str) {
            report
                .recovered_transaction_ids
                .push(transaction_id.to_string());
        }
        record["status"] = json!("recovered");
        record["recovered_at"] = json!(recovered_at);
        record["checkpoint_updated"] = json!(false);
        record["recovery"] = json!({
            "staging": serde_json::to_value(&report.staging)?,
            "checkpoint_untouched": true,
            "note": "interrupted run found under the destination lease; \
                     checkpoint left as the last verified state, staging \
                     validated for resume, files re-planned by next sync",
        });
        util::write_json_atomic(&path, &record)?;
        report.recovered_journals.push(util::path_string(&path));
    }
    Ok(report)
}

/// Validate every staging pair in `staging_dir`, repairing torn tails
/// and over-claiming sidecars as described in the module docs.
fn validate_staging(staging_dir: &Path) -> Result<Vec<StagingRecovery>> {
    if !staging_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut sidecars: Vec<PathBuf> = Vec::new();
    let mut parts: Vec<PathBuf> = Vec::new();
    for child in fs::read_dir(staging_dir)? {
        let path = child?.path();
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name.ends_with(".part.json") {
            sidecars.push(path);
        } else if name.ends_with(".part") {
            parts.push(path);
        }
    }
    sidecars.sort();
    parts.sort();

    let mut results: Vec<StagingRecovery> = Vec::new();
    let mut paired_parts: Vec<PathBuf> = Vec::new();
    for sidecar_path in &sidecars {
        let part_path = PathBuf::from(
            sidecar_path
                .to_string_lossy()
                .strip_suffix(".json")
                .unwrap_or_default()
                .to_string(),
        );
        paired_parts.push(part_path.clone());
        results.push(validate_pair(&part_path, sidecar_path)?);
    }
    for part_path in &parts {
        if !paired_parts.contains(part_path) {
            results.push(StagingRecovery {
                relative_path: None,
                part_path: util::path_string(part_path),
                part_bytes: fs::metadata(part_path).map(|m| m.len()).unwrap_or(0),
                sidecar_bytes: None,
                resumable: false,
                action: "orphan_part_without_sidecar_left_in_place".to_string(),
            });
        }
    }
    Ok(results)
}

fn validate_pair(part_path: &Path, sidecar_path: &Path) -> Result<StagingRecovery> {
    let part_bytes = fs::metadata(part_path).map(|m| m.len()).ok();
    let sidecar: Option<TransferSidecar> = fs::read_to_string(sidecar_path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok());
    let base = |relative_path, sidecar_bytes, resumable, action: &str| StagingRecovery {
        relative_path,
        part_path: util::path_string(part_path),
        part_bytes: part_bytes.unwrap_or(0),
        sidecar_bytes,
        resumable,
        action: action.to_string(),
    };
    let sidecar = match sidecar {
        Some(sidecar) => sidecar,
        None => return Ok(base(None, None, false, "corrupt_sidecar_left_in_place")),
    };
    let relative_path = Some(sidecar.relative_path.clone());
    let part_bytes = match part_bytes {
        Some(bytes) => bytes,
        None => {
            return Ok(base(
                relative_path,
                Some(sidecar.bytes_written),
                false,
                "part_file_missing",
            ))
        }
    };
    if sidecar.bytes_written > sidecar.source_size || part_bytes > sidecar.source_size {
        return Ok(base(
            relative_path,
            Some(sidecar.bytes_written),
            false,
            "staging_larger_than_source_left_in_place",
        ));
    }
    if part_bytes > sidecar.bytes_written {
        // Torn tail: bytes beyond the durable checkpoint cannot be
        // trusted. Truncate so resume appends after verified-durable
        // bytes (the final hash check still gates the rename).
        OpenOptions::new()
            .write(true)
            .open(part_path)?
            .set_len(sidecar.bytes_written)?;
        return Ok(base(
            relative_path,
            Some(sidecar.bytes_written),
            true,
            "truncated_to_sidecar",
        ));
    }
    if part_bytes < sidecar.bytes_written {
        // Sidecar claimed more than survived; correct it down so the
        // recorded checkpoint matches the bytes actually present.
        let mut corrected = sidecar.clone();
        corrected.bytes_written = part_bytes;
        corrected.updated_at = util::utc_now_iso();
        util::write_json_atomic(sidecar_path, &corrected)?;
        return Ok(base(
            relative_path,
            Some(sidecar.bytes_written),
            true,
            "sidecar_corrected",
        ));
    }
    Ok(base(
        relative_path,
        Some(sidecar.bytes_written),
        true,
        "kept",
    ))
}
