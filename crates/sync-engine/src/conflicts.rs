//! Conflict listing and resolution actions (plan §10). Port of
//! `syncflow_engine/conflicts.py`.
//!
//! A sync conflict keeps the destination version at the original path
//! and saves the incoming (source) version beside it as
//! `<stem>.syncflow-conflict-<stamp><suffix>`. Resolution is an explicit
//! user action, recorded in history; nothing is hard-deleted.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::scan::scan_directory;
use crate::sync::metadata_root_for;
use crate::transfer::preserve_file;
use crate::util;

pub const KEEP_BOTH: &str = "keep-both";
pub const KEEP_SOURCE: &str = "keep-source";
pub const KEEP_DESTINATION: &str = "keep-destination";
pub const RESOLUTIONS: [&str; 3] = [KEEP_BOTH, KEEP_SOURCE, KEEP_DESTINATION];

/// An unresolved conflict copy found in a destination tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflict {
    /// Relative path of the destination version.
    pub original_path: String,
    /// Relative path of the preserved source version.
    pub conflict_copy: String,
    pub stamp: String,
}

/// Parse a conflict-copy relative path, or return None.
/// Mirrors the Python regex `^(.+)\.syncflow-conflict-([^./]+)(\.[^./]+)?$`
/// on the basename.
pub fn parse_conflict_name(relative_path: &str) -> Option<Conflict> {
    let (parent, name) = match relative_path.rfind('/') {
        Some(index) => (&relative_path[..index], &relative_path[index + 1..]),
        None => ("", relative_path),
    };
    let marker = ".syncflow-conflict-";
    let marker_index = name.find(marker)?;
    let stem = &name[..marker_index];
    if stem.is_empty() {
        return None;
    }
    let rest = &name[marker_index + marker.len()..];
    let (stamp, suffix) = match rest.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < rest.len() => (&rest[..dot], &rest[dot..]),
        _ => (rest, ""),
    };
    if stamp.is_empty() || stamp.contains('/') {
        return None;
    }
    let original_name = format!("{stem}{suffix}");
    let original_path = if parent.is_empty() {
        original_name
    } else {
        format!("{parent}/{original_name}")
    };
    Some(Conflict {
        original_path,
        conflict_copy: relative_path.to_string(),
        stamp: stamp.to_string(),
    })
}

/// Find unresolved conflict copies under a destination/library root.
pub fn list_conflicts(directory: &Path) -> Result<Vec<Conflict>> {
    let manifest = scan_directory(directory)?;
    let mut conflicts: Vec<Conflict> = manifest
        .entries
        .keys()
        .filter_map(|path| parse_conflict_name(path))
        .collect();
    conflicts.sort_by(|a, b| a.conflict_copy.cmp(&b.conflict_copy));
    Ok(conflicts)
}

/// Apply a resolution to one conflict copy and record it in history.
/// Returns the history record (with `history_path` added), mirroring
/// the Python return shape.
pub fn resolve_conflict(directory: &Path, conflict_copy: &str, resolution: &str) -> Result<Value> {
    if !RESOLUTIONS.contains(&resolution) {
        return Err(Error::InvalidInput(format!(
            "unknown resolution {resolution:?}; expected one of {RESOLUTIONS:?}"
        )));
    }
    let parsed = parse_conflict_name(conflict_copy).ok_or_else(|| {
        Error::InvalidInput(format!("not a SyncFlow conflict copy: {conflict_copy:?}"))
    })?;
    let metadata = metadata_root_for(directory)?;
    let stamp = format!(
        "{}-{}",
        util::timestamp_slug(),
        &util::generate_uuid_v4().replace('-', "")[..8]
    );
    let copy_path = util::resolve_under(directory, &parsed.conflict_copy)?;
    let original_path = util::resolve_under(directory, &parsed.original_path)?;
    if !copy_path.is_file() {
        return Err(Error::InvalidInput(format!(
            "conflict copy not found: {}",
            copy_path.display()
        )));
    }

    let mut preserved: Option<String> = None;
    let resulting_path: String;
    match resolution {
        KEEP_BOTH => {
            let (parent, name) = match parsed.original_path.rfind('/') {
                Some(index) => (
                    parsed.original_path[..index].to_string(),
                    parsed.original_path[index + 1..].to_string(),
                ),
                None => (String::new(), parsed.original_path.clone()),
            };
            let (stem, suffix) = match name.rfind('.') {
                Some(dot) if dot > 0 => (name[..dot].to_string(), name[dot..].to_string()),
                _ => (name.clone(), String::new()),
            };
            let mut counter = 1;
            let kept_rel = loop {
                let kept_name = if counter == 1 {
                    format!("{stem} (kept copy){suffix}")
                } else {
                    format!("{stem} (kept copy {counter}){suffix}")
                };
                let rel = if parent.is_empty() {
                    kept_name
                } else {
                    format!("{parent}/{kept_name}")
                };
                if !util::resolve_under(directory, &rel)?.exists() {
                    break rel;
                }
                counter += 1;
            };
            let kept_path = util::resolve_under(directory, &kept_rel)?;
            move_file(&copy_path, &kept_path)?;
            resulting_path = kept_rel;
        }
        KEEP_SOURCE => {
            if original_path.is_file() {
                preserved = Some(util::path_string(&preserve_file(
                    &original_path,
                    &metadata.join("versions").join(&stamp),
                    &parsed.original_path,
                )?));
            }
            if let Some(parent) = original_path.parent() {
                fs::create_dir_all(parent)?;
            }
            move_file(&copy_path, &original_path)?;
            resulting_path = parsed.original_path.clone();
        }
        _ => {
            // KEEP_DESTINATION
            preserved = Some(util::path_string(&preserve_file(
                &copy_path,
                &metadata.join("trash").join(&stamp),
                &parsed.conflict_copy,
            )?));
            resulting_path = parsed.original_path.clone();
        }
    }

    let now = util::utc_now_iso();
    let mut record = json!({
        "transaction_id": util::generate_uuid_v4(),
        "mode": "conflict-resolution",
        "source": util::path_string(directory),
        "destination": util::path_string(directory),
        "started_at": now,
        "finished_at": now,
        "success": true,
        "counts": {"applied": 1, "unchanged": 0, "conflict": 0,
                   "failed": 0, "cancelled": 0},
        "checkpoint_updated": false,
        "resolution": resolution,
        "original_path": parsed.original_path,
        "conflict_copy": parsed.conflict_copy,
        "resulting_path": resulting_path,
        "preserved_path": preserved,
        "actions": [],
    });
    let history_dir = metadata.join("history");
    fs::create_dir_all(&history_dir)?;
    let history_path = history_dir.join(format!("{stamp}.json"));
    util::write_json_atomic(&history_path, &record)?;
    record["history_path"] = json!(util::path_string(&history_path));
    Ok(record)
}

fn move_file(source: &Path, destination: &Path) -> Result<()> {
    match fs::rename(source, destination) {
        Ok(()) => Ok(()),
        Err(_) => {
            fs::copy(source, destination)?;
            fs::remove_file(source)?;
            Ok(())
        }
    }
}
