//! Small shared helpers: UTC timestamps, atomic JSON writes, identifier
//! generation and safe relative-path resolution.
//!
//! Atomic replacement (write to a temp file in the same directory, fsync,
//! then rename) is the portable-metadata write strategy from the product
//! plan (§6.4): a crash or SSD unplug mid-write leaves either the old file
//! or the new file, never a torn one. This mirrors `util.py` in the Python
//! reference engine. Everything here is `std`-only: the engine's dependency
//! surface stays at blake3 + serde + serde_json, so timestamps and UUIDs
//! are produced by hand.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::error::{Error, Result};

/// Monotonic in-process counter mixed into generated identifiers so two
/// UUIDs minted in the same nanosecond still differ.
static ID_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Generate a UUIDv4-formatted identifier from std-only entropy:
/// `SystemTime` nanoseconds + process id + an atomic counter, hashed with
/// BLAKE3, with the version (4) and variant bits set.
///
/// This is an *identifier* generator (library IDs, transaction IDs), not a
/// cryptographic random source; it must never be used for keys or tokens.
/// Device secrets belong in the platform key store (plan §14).
pub fn generate_uuid_v4() -> String {
    let counter = ID_COUNTER.fetch_add(1, Ordering::SeqCst);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_nanos();
    let seed = format!(
        "syncflow-uuid|{}|{}|{}|{:p}",
        nanos,
        std::process::id(),
        counter,
        &counter,
    );
    let digest = blake3::hash(seed.as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest.as_bytes()[..16]);
    bytes[6] = (bytes[6] & 0x0f) | 0x40; // version 4
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // RFC 4122 variant
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        bytes[0],
        bytes[1],
        bytes[2],
        bytes[3],
        bytes[4],
        bytes[5],
        bytes[6],
        bytes[7],
        bytes[8],
        bytes[9],
        bytes[10],
        bytes[11],
        bytes[12],
        bytes[13],
        bytes[14],
        bytes[15],
    )
}

/// Short unique suffix for temp file names (8 hex characters).
pub fn unique_suffix() -> String {
    let uuid = generate_uuid_v4();
    uuid.chars().filter(|c| *c != '-').take(8).collect()
}

/// Broken-down UTC date/time for `SystemTime::now()`.
struct UtcParts {
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
    millis: u32,
}

fn utc_now_parts() -> UtcParts {
    let since_epoch = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO);
    let secs = since_epoch.as_secs() as i64;
    let millis = since_epoch.subsec_millis();
    let days = secs.div_euclid(86_400);
    let secs_of_day = secs.rem_euclid(86_400);
    // Civil-from-days algorithm (Howard Hinnant's public-domain formulas),
    // converting a day count since 1970-01-01 to a Gregorian date.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_prime + 2) / 5 + 1) as u32;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    } as u32;
    let year = year_of_era + era * 400 + if month <= 2 { 1 } else { 0 };
    UtcParts {
        year,
        month,
        day,
        hour: (secs_of_day / 3600) as u32,
        minute: ((secs_of_day % 3600) / 60) as u32,
        second: (secs_of_day % 60) as u32,
        millis,
    }
}

/// Current wall-clock time as seconds since the Unix epoch (fractional).
/// Used for lease expiry; see `lease.rs` for the clock-skew limits.
pub fn epoch_now_secs() -> f64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs_f64(),
        Err(err) => -err.duration().as_secs_f64(),
    }
}

/// Current UTC time as an ISO-8601 string, e.g. `2026-12-22T04:30:00+00:00`
/// (same shape as the Python reference's `utc_now_iso()`).
pub fn utc_now_iso() -> String {
    let p = utc_now_parts();
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}+00:00",
        p.year, p.month, p.day, p.hour, p.minute, p.second
    )
}

/// Filesystem-safe UTC timestamp slug with milliseconds, e.g.
/// `20261222T043000.123Z`. Millisecond precision keeps stamp-named
/// journal/history/version directories chronologically sortable even
/// for runs within the same second.
pub fn timestamp_slug() -> String {
    let p = utc_now_parts();
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}.{:03}Z",
        p.year, p.month, p.day, p.hour, p.minute, p.second, p.millis
    )
}

/// Best-effort fsync of a directory so a rename inside it is durable.
/// Ignored on platforms/filesystems that do not support it.
fn fsync_dir(path: &Path) {
    if let Ok(dir) = File::open(path) {
        let _ = dir.sync_all();
    }
}

/// Write `bytes` to `path` atomically (tmp file in same dir + fsync + rename).
pub fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    };
    fs::create_dir_all(&parent)?;
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let tmp = parent.join(format!(".{file_name}.tmp-{}", unique_suffix()));
    let write_result = (|| -> Result<()> {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if write_result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_result?;
    fsync_dir(&parent);
    Ok(())
}

/// Serialize `value` as pretty JSON and write it to `path` atomically.
pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');
    write_bytes_atomic(path, text.as_bytes())
}

/// Resolve a manifest-relative POSIX path under `root`, refusing anything
/// that could escape the root (`..`, `.`, absolute paths, empty segments).
/// Mirrors `LocalDirectoryEndpoint.resolve` in the Python reference, done
/// lexically so it also works for paths that do not exist yet.
pub fn resolve_under(root: &Path, relative_path: &str) -> Result<PathBuf> {
    if relative_path.is_empty() {
        return Err(Error::InvalidInput(
            "relative path must not be empty".to_string(),
        ));
    }
    let mut resolved = root.to_path_buf();
    for segment in relative_path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(Error::InvalidInput(format!(
                "path escapes endpoint root: {relative_path:?}"
            )));
        }
        // Reject platform separators / prefixes smuggled inside a segment.
        let segment_path = Path::new(segment);
        let mut components = segment_path.components();
        match (components.next(), components.next()) {
            (Some(Component::Normal(_)), None) => resolved.push(segment),
            _ => {
                return Err(Error::InvalidInput(format!(
                    "path escapes endpoint root: {relative_path:?}"
                )));
            }
        }
    }
    Ok(resolved)
}

/// Modification time of `metadata` as seconds since the Unix epoch
/// (fractional), matching the Python manifest's `mtime` float.
pub fn mtime_seconds(metadata: &fs::Metadata) -> f64 {
    match metadata.modified() {
        Ok(modified) => match modified.duration_since(UNIX_EPOCH) {
            Ok(duration) => duration.as_secs_f64(),
            Err(err) => -err.duration().as_secs_f64(),
        },
        Err(_) => 0.0,
    }
}

/// Best-effort: set `path`'s modification time to `mtime` (epoch seconds),
/// as the Python reference does after a verified transfer. Failure to set
/// a timestamp never fails an otherwise verified sync; content identity is
/// the hash, not the clock.
pub fn set_mtime_best_effort(path: &Path, mtime: f64) {
    let when = if mtime >= 0.0 {
        UNIX_EPOCH + Duration::from_secs_f64(mtime)
    } else {
        UNIX_EPOCH - Duration::from_secs_f64(-mtime)
    };
    if let Ok(file) = OpenOptions::new().write(true).open(path) {
        let _ = file.set_modified(when);
    }
}

/// Display form of a path for JSON records and messages.
pub fn path_string(path: &Path) -> String {
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_v4_shape_and_uniqueness() {
        let first = generate_uuid_v4();
        let second = generate_uuid_v4();
        assert_ne!(first, second);
        assert_eq!(first.len(), 36);
        let groups: Vec<&str> = first.split('-').collect();
        assert_eq!(groups.len(), 5);
        assert_eq!(groups[0].len(), 8);
        assert_eq!(groups[1].len(), 4);
        assert_eq!(groups[2].len(), 4);
        assert_eq!(groups[3].len(), 4);
        assert_eq!(groups[4].len(), 12);
        // Version nibble is 4, variant nibble is 8/9/a/b.
        assert!(groups[2].starts_with('4'));
        assert!(matches!(
            groups[3].chars().next(),
            Some('8' | '9' | 'a' | 'b')
        ));
    }

    #[test]
    fn timestamps_have_expected_shape() {
        let iso = utc_now_iso();
        assert_eq!(iso.len(), 25);
        assert!(iso.ends_with("+00:00"));
        let slug = timestamp_slug();
        assert_eq!(slug.len(), 20);
        assert!(slug.ends_with('Z'));
    }

    #[test]
    fn resolve_under_refuses_escapes() {
        let root = Path::new("/tmp/example-root");
        assert_eq!(
            resolve_under(root, "a/b.txt").unwrap(),
            PathBuf::from("/tmp/example-root/a/b.txt")
        );
        assert!(resolve_under(root, "../outside.txt").is_err());
        assert!(resolve_under(root, "a/../../outside.txt").is_err());
        assert!(resolve_under(root, "/absolute.txt").is_err());
        assert!(resolve_under(root, "").is_err());
    }
}
