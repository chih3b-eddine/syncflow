//! Decides when a device should be synced without being asked, so both apps do it alike.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::folder::{validate_node_id, LinkStatus};
use crate::model::Manifest;
use crate::network::PeerResult;
use crate::retention::stamp_epoch;
use crate::util;

const AUTO_FILE: &str = "auto-sync.json";
/// After an error, such as the other device being in use.
const RETRY_AFTER: u64 = 5 * 60;
/// When a sync finished but some files could not be copied.
const REPEAT_AFTER: u64 = 60 * 60;
/// How often a plugged-in drive is synced.
const DAY: u64 = 24 * 60 * 60;

/// The last automatic sync of one rule.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Attempt {
    change_id: String,
    at: u64,
    finished: bool,
}

type Attempts = BTreeMap<String, Attempt>;

fn read(state_dir: &Path) -> Attempts {
    // Losing this only costs one extra sync.
    fs::read_to_string(state_dir.join(AUTO_FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// Identifies the changes a device lacks; empty when it lacks none.
pub(crate) fn change_id(status: &LinkStatus, current: &Manifest) -> String {
    if status.waiting.is_empty() && status.deleted.is_empty() {
        return String::new();
    }
    let mut hasher = blake3::Hasher::new();
    for path in &status.waiting {
        let hash = current.entries.get(path).map_or("", |entry| &entry.hash);
        hasher.update(format!("{path}\0{hash}\n").as_bytes());
    }
    for path in &status.deleted {
        hasher.update(format!("{path}\0\n").as_bytes());
    }
    hasher.finalize().to_hex().to_string()
}

/// Whether an automatic rule with a drive should run: once a day.
pub(crate) fn is_drive_due(state_dir: &Path, rule: &str, status: &LinkStatus) -> bool {
    let day_ago = util::epoch_now_secs() - DAY as f64;
    let is_recent =
        stamp_epoch(&status.synced_at.replace(['-', ':'], "")).is_some_and(|at| at > day_ago);
    if is_recent {
        return false;
    }
    let attempts = read(state_dir);
    attempts.get(rule).is_none_or(|last| {
        let elapsed = now().checked_sub(last.at).unwrap_or(u64::MAX);
        elapsed >= if last.finished { DAY } else { RETRY_AFTER }
    })
}

/// Marks changes made on the other device, whose syncs are remembered apart from those of
/// changes made here.
const THERE: &str = "there:";

/// The id here of changes that the other device calls `change_id`.
pub(crate) fn id_from_there(change_id: &str) -> String {
    if change_id.is_empty() {
        return String::new();
    }
    format!("{THERE}{change_id}")
}

/// Under which name a sync started by these changes is remembered.
fn attempt_of(rule: &str, change_id: &str) -> String {
    if change_id.starts_with(THERE) {
        format!("{THERE}{rule}")
    } else {
        rule.to_string()
    }
}

/// Whether an automatic rule with a device should run. `has_files` unless there are only
/// deletions.
pub(crate) fn is_due(state_dir: &Path, id: &str, change_id: &str, has_files: bool) -> bool {
    if change_id.is_empty() {
        return false;
    }
    let attempts = read(state_dir);
    let Some(last) = attempts.get(&attempt_of(id, change_id)) else {
        return true;
    };
    due_after(last, change_id, has_files, now())
}

fn due_after(last: &Attempt, change_id: &str, has_files: bool, now: u64) -> bool {
    // A clock set back must not stop syncing for good.
    let elapsed = now.checked_sub(last.at).unwrap_or(u64::MAX);
    if !last.finished {
        return elapsed >= RETRY_AFTER;
    }
    // Deletions alone are asked about once, not again every hour.
    last.change_id != change_id || (has_files && elapsed >= REPEAT_AFTER)
}

/// Remember an automatic sync, so the same changes are not tried again at once.
/// `change_id` is the one from the overview, or from the other device, that started it.
pub fn note_auto_sync(
    state_dir: &Path,
    id: &str,
    change_id: &str,
    finished: bool,
) -> PeerResult<()> {
    validate_node_id(id)?;
    let mut attempts = read(state_dir);
    attempts.insert(
        attempt_of(id, change_id),
        Attempt {
            change_id: change_id.to_string(),
            at: now(),
            finished,
        },
    );
    util::write_json_atomic(&state_dir.join(AUTO_FILE), &attempts)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tries_again_later_but_not_at_once() {
        let mut last = Attempt {
            change_id: "a".to_string(),
            at: 10_000,
            finished: true,
        };
        assert!(due_after(&last, "b", true, 10_001));
        assert!(!due_after(&last, "a", true, 10_000 + REPEAT_AFTER - 1));
        assert!(due_after(&last, "a", true, 10_000 + REPEAT_AFTER));
        assert!(!due_after(&last, "a", false, 10_000 + REPEAT_AFTER));
        assert!(due_after(&last, "a", true, 5));

        last.finished = false;
        assert!(!due_after(&last, "b", true, 10_001));
        assert!(due_after(&last, "a", false, 10_000 + RETRY_AFTER));
    }
}
