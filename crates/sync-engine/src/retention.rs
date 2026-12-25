//! Version/trash retention and pruning (plan §11). Port of
//! `syncflow_engine/retention.py`.
//!
//! Preserved copies live under `versions/<stamp>/<relative path>` and
//! `trash/<stamp>/<relative path>`. Pruning is explicit and supports
//! dry-run; SyncFlow never prunes silently, and a report lists exactly
//! what was removed.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::sync::metadata_root_for;
use crate::util;

/// What a prune removed (or would remove, for dry-run).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PruneReport {
    pub dry_run: bool,
    pub removed: Vec<String>,
    pub kept: u64,
    pub bytes_reclaimed: u64,
}

/// Parse the leading UTC timestamp of a stamp directory name
/// (`YYYYMMDDTHHMMSS[.ffffff]Z...`) into epoch seconds.
fn stamp_epoch(stamp: &str) -> Option<f64> {
    let bytes = stamp.as_bytes();
    if bytes.len() < 16 || bytes[8] != b'T' {
        return None;
    }
    let parse = |range: std::ops::Range<usize>| -> Option<i64> { stamp.get(range)?.parse().ok() };
    let (year, month, day) = (parse(0..4)?, parse(4..6)?, parse(6..8)?);
    let (hour, minute, second) = (parse(9..11)?, parse(11..13)?, parse(13..15)?);
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    // Days since epoch via the civil calendar algorithm (Howard Hinnant).
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some((days * 86_400 + hour * 3600 + minute * 60 + second) as f64)
}

/// Map relative file path -> [(stamp, preserved path), ...] oldest first.
fn collect(root: &Path) -> BTreeMap<String, Vec<(String, PathBuf)>> {
    let mut by_file: BTreeMap<String, Vec<(String, PathBuf)>> = BTreeMap::new();
    let Ok(entries) = fs::read_dir(root) else {
        return by_file;
    };
    let mut stamp_dirs: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    stamp_dirs.sort();
    for stamp_dir in stamp_dirs {
        let stamp = stamp_dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut files = Vec::new();
        collect_files(&stamp_dir, &mut files);
        files.sort();
        for path in files {
            if let Ok(rel) = path.strip_prefix(&stamp_dir) {
                let rel = rel.to_string_lossy().replace('\\', "/");
                by_file.entry(rel).or_default().push((stamp.clone(), path));
            }
        }
    }
    by_file
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_files(&path, out);
            } else if path.is_file() {
                out.push(path);
            }
        }
    }
}

fn prune_root(
    root: &Path,
    max_versions_per_file: Option<usize>,
    cutoff_epoch: Option<f64>,
    report: &mut PruneReport,
) -> Result<()> {
    for copies in collect(root).values() {
        // Copies are oldest-first (stamp names sort chronologically).
        for (index, (stamp, path)) in copies.iter().enumerate() {
            let too_many = max_versions_per_file
                .map(|max| index + max < copies.len())
                .unwrap_or(false);
            let too_old = match (cutoff_epoch, stamp_epoch(stamp)) {
                (Some(cutoff), Some(stamp_time)) => stamp_time < cutoff,
                _ => false,
            };
            if too_many || too_old {
                report.removed.push(util::path_string(path));
                report.bytes_reclaimed += fs::metadata(path).map(|m| m.len()).unwrap_or(0);
                if !report.dry_run {
                    fs::remove_file(path)?;
                }
            } else {
                report.kept += 1;
            }
        }
    }
    if !report.dry_run && root.is_dir() {
        // Remove stamp directories left empty.
        if let Ok(entries) = fs::read_dir(root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    let mut files = Vec::new();
                    collect_files(&path, &mut files);
                    if files.is_empty() {
                        let _ = fs::remove_dir_all(&path);
                    }
                }
            }
        }
    }
    Ok(())
}

/// Prune `versions/` (and optionally `trash/`) for a destination.
///
/// At least one of `max_versions_per_file` / `max_age_days` is required,
/// so an accidental bare prune cannot delete everything.
pub fn prune_preserved(
    directory: &Path,
    max_versions_per_file: Option<usize>,
    max_age_days: Option<f64>,
    include_trash: bool,
    max_total_bytes: Option<u64>,
    dry_run: bool,
) -> Result<PruneReport> {
    if max_versions_per_file.is_none() && max_age_days.is_none() && max_total_bytes.is_none() {
        return Err(Error::InvalidInput(
            "specify a version count, maximum age or size quota; \
             refusing to prune without a retention policy"
                .to_string(),
        ));
    }
    let metadata = metadata_root_for(directory)?;
    let cutoff = max_age_days.map(|days| util::epoch_now_secs() - days * 86_400.0);
    let mut report = PruneReport {
        dry_run,
        ..PruneReport::default()
    };
    prune_root(
        &metadata.join("versions"),
        max_versions_per_file,
        cutoff,
        &mut report,
    )?;
    if include_trash {
        prune_root(
            &metadata.join("trash"),
            max_versions_per_file,
            cutoff,
            &mut report,
        )?;
    }
    if let Some(quota) = max_total_bytes {
        let mut roots = vec![metadata.join("versions")];
        if include_trash {
            roots.push(metadata.join("trash"));
        }
        apply_quota(&roots, quota, &mut report)?;
    }
    Ok(report)
}

/// Drop the oldest surviving copies until those left fit in `quota` bytes.
fn apply_quota(roots: &[PathBuf], quota: u64, report: &mut PruneReport) -> Result<()> {
    // Already listed by the age/count rules (still on disk in a dry run).
    let gone: BTreeSet<String> = report.removed.iter().cloned().collect();
    let mut copies: Vec<(String, PathBuf, u64)> = Vec::new();
    for root in roots {
        for (stamp, path) in collect(root).into_values().flatten() {
            if !gone.contains(&util::path_string(&path)) {
                let size = fs::metadata(&path)?.len();
                copies.push((stamp, path, size));
            }
        }
    }
    copies.sort();
    let mut total: u64 = copies.iter().map(|copy| copy.2).sum();
    for (_, path, size) in copies {
        if total <= quota {
            break;
        }
        total -= size;
        report.removed.push(util::path_string(&path));
        report.bytes_reclaimed += size;
        report.kept = report.kept.saturating_sub(1);
        if !report.dry_run {
            fs::remove_file(path)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_drops_oldest_copies_first() {
        let dir = std::env::temp_dir().join(format!("sf-quota-{}", util::generate_uuid_v4()));
        for stamp in ["20260101T000000Z-a", "20260201T000000Z-b"] {
            let stamp_dir = dir.join(".syncflow/versions").join(stamp);
            fs::create_dir_all(&stamp_dir).unwrap();
            fs::write(stamp_dir.join("f.txt"), "12345").unwrap();
        }
        let dry = prune_preserved(&dir, None, None, true, Some(5), true).unwrap();
        assert_eq!((dry.removed.len(), dry.kept), (1, 1));
        let real = prune_preserved(&dir, None, None, true, Some(5), false).unwrap();
        assert!(real.removed[0].contains("20260101"));
        assert!(dir
            .join(".syncflow/versions/20260201T000000Z-b/f.txt")
            .is_file());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stamp_epoch_parses_known_timestamp() {
        // 2026-12-23T00:00:00Z
        assert_eq!(stamp_epoch("20261223T000000Z-abc"), Some(1_797_984_000.0));
        assert_eq!(stamp_epoch("not-a-stamp"), None);
    }
}
