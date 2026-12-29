//! Removes old copies in `versions/` and `trash/`: by age, and when they take too much space.

use std::fs;
use std::path::{Path, PathBuf};

use crate::util;

/// How long deleted and replaced files can be restored.
const KEEP_DAYS: f64 = 30.0;

/// Parse the leading UTC timestamp of a stamp directory name
/// (`YYYYMMDDTHHMMSS[.ffffff]Z...`) into epoch seconds.
pub(crate) fn stamp_epoch(stamp: &str) -> Option<f64> {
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

/// A deleted or replaced file.
struct OldCopy {
    /// Name of the directory it is in, which starts with the time. Sorts oldest first.
    stamp: String,
    path: PathBuf,
    size: u64,
}

/// Where replaced and deleted files are kept.
pub(crate) const VERSIONS: &str = "versions";
pub(crate) const TRASH: &str = "trash";

fn areas(metadata: &Path) -> [PathBuf; 2] {
    [VERSIONS, TRASH].map(|area| metadata.join(area))
}

/// Add every file below `directory`. What cannot be read is left alone.
fn collect(directory: &Path, stamp: Option<&str>, copies: &mut Vec<OldCopy>) {
    for child in fs::read_dir(directory).into_iter().flatten().flatten() {
        let Ok(metadata) = child.metadata() else {
            continue;
        };
        let name = child.file_name().to_string_lossy().into_owned();
        let stamp = stamp.unwrap_or(&name);
        if metadata.is_dir() {
            collect(&child.path(), Some(stamp), copies);
        } else {
            copies.push(OldCopy {
                stamp: stamp.to_string(),
                path: child.path(),
                size: metadata.len(),
            });
        }
    }
}

fn old_copies(metadata: &Path) -> Vec<OldCopy> {
    let mut copies = Vec::new();
    for area in areas(metadata) {
        collect(&area, None, &mut copies);
    }
    copies.sort_by(|a, b| (&a.stamp, &a.path).cmp(&(&b.stamp, &b.path)));
    copies
}

/// Those older than 30 days, then the oldest until the others fit in `limit` bytes.
fn doomed(metadata: &Path, limit: Option<u64>) -> Vec<OldCopy> {
    let cutoff = util::epoch_now_secs() - KEEP_DAYS * 86_400.0;
    let copies = old_copies(metadata);
    let mut left: u64 = copies.iter().map(|copy| copy.size).sum();
    copies
        .into_iter()
        .filter(|copy| {
            let too_old = stamp_epoch(&copy.stamp).is_some_and(|time| time < cutoff);
            let goes = too_old || limit.is_some_and(|limit| left > limit);
            if goes {
                left -= copy.size;
            }
            goes
        })
        .collect()
}

/// Bytes the copies in `area` take.
pub(crate) fn used(metadata: &Path, area: &str) -> u64 {
    let mut copies = Vec::new();
    collect(&metadata.join(area), None, &mut copies);
    copies.iter().map(|copy| copy.size).sum()
}

/// Remove every copy in `area` for good, and return the bytes freed. One that
/// cannot be removed does not stop the others, but is reported.
pub(crate) fn clear(metadata: &Path, area: &str) -> std::io::Result<u64> {
    let mut copies = Vec::new();
    collect(&metadata.join(area), None, &mut copies);
    let mut freed = 0;
    let mut failed = None;
    for copy in copies {
        match fs::remove_file(&copy.path) {
            Ok(()) => freed += copy.size,
            Err(err) => failed = Some(err),
        }
    }
    remove_empty(metadata);
    failed.map_or(Ok(freed), Err)
}

/// Bytes [`prune`] would free.
pub(crate) fn would_free(metadata: &Path, limit: Option<u64>) -> u64 {
    doomed(metadata, limit).iter().map(|copy| copy.size).sum()
}

/// Remove old copies for good. One that cannot be removed waits for the next time.
pub(crate) fn prune(metadata: &Path, limit: Option<u64>) {
    for copy in doomed(metadata, limit) {
        let _ = fs::remove_file(copy.path);
    }
    remove_empty(metadata);
}

/// Remove the directories that hold no copy any more.
pub(crate) fn remove_empty(metadata: &Path) {
    for area in areas(metadata) {
        for directory in fs::read_dir(area).into_iter().flatten().flatten() {
            let mut files = Vec::new();
            collect(&directory.path(), Some(""), &mut files);
            if files.is_empty() {
                let _ = fs::remove_dir_all(directory.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder with 5-byte copies kept since these times.
    fn with_copies(copies: &[&str]) -> tempfile::TempDir {
        let metadata = tempfile::tempdir().unwrap();
        for copy in copies {
            let path = metadata.path().join(copy);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "12345").unwrap();
        }
        metadata
    }

    fn left(metadata: &tempfile::TempDir) -> Vec<String> {
        old_copies(metadata.path())
            .into_iter()
            .map(|copy| util::path_string(copy.path.strip_prefix(metadata.path()).unwrap()))
            .collect()
    }

    // Far in the future, so that age does not matter.
    const FIRST: &str = "trash/29990101T000000Z-a/docs/f.txt";
    const SECOND: &str = "versions/29990201T000000Z-b/f.txt";
    const THIRD: &str = "trash/29990301T000000Z-c/f.txt";

    #[test]
    fn the_limit_drops_the_oldest_copies_first() {
        let kept = with_copies(&[THIRD, FIRST, SECOND]);
        let metadata = kept.path();
        assert_eq!((used(metadata, TRASH), used(metadata, VERSIONS)), (10, 5));
        assert_eq!(would_free(metadata, None), 0);
        assert_eq!(would_free(metadata, Some(15)), 0);
        assert_eq!(would_free(metadata, Some(14)), 5);
        assert_eq!(would_free(metadata, Some(5)), 10);
        assert_eq!(left(&kept).len(), 3);

        prune(metadata, Some(14));
        assert_eq!(left(&kept), [SECOND, THIRD]);
        assert!(!metadata.join("trash/29990101T000000Z-a").exists());
        // A copy larger than the limit cannot be kept at all.
        prune(metadata, Some(4));
        assert!(left(&kept).is_empty());
    }

    #[test]
    fn clearing_one_area_leaves_the_other() {
        let kept = with_copies(&[THIRD, FIRST, SECOND]);
        assert_eq!(clear(kept.path(), TRASH).unwrap(), 10);
        assert_eq!(left(&kept), [SECOND]);
        assert!(!kept.path().join("trash/29990101T000000Z-a").exists());
        assert_eq!(clear(kept.path(), TRASH).unwrap(), 0);
        assert_eq!(clear(kept.path(), VERSIONS).unwrap(), 5);
        assert!(left(&kept).is_empty());
    }

    #[test]
    fn copies_older_than_30_days_go_whatever_the_limit() {
        let kept = with_copies(&[
            "trash/20200101T000000Z-a/f.txt",
            "trash/unknown/f.txt",
            SECOND,
        ]);
        prune(kept.path(), None);
        assert_eq!(left(&kept), [SECOND, "trash/unknown/f.txt"]);
    }

    #[test]
    fn stamp_epoch_parses_known_timestamp() {
        // 2026-12-23T00:00:00Z
        assert_eq!(stamp_epoch("20261223T000000Z-abc"), Some(1_797_984_000.0));
        assert_eq!(stamp_epoch("not-a-stamp"), None);
    }
}
