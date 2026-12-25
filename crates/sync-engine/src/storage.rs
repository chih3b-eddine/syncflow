//! Storage capacity / free-space reporting (plan §3.1, §3.4, §11).
//! Port of `syncflow_engine/storage.py`.
//!
//! Std has no `statvfs`, so on Unix this parses `df -k -P` output
//! (POSIX format, present on macOS and Linux); other platforms return
//! a clear error rather than fabricated numbers. No new dependency.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::util;

/// Capacity of the volume holding a path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StorageInfo {
    pub path: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
}

impl StorageInfo {
    pub fn free_percent(&self) -> f64 {
        if self.total_bytes == 0 {
            0.0
        } else {
            100.0 * self.free_bytes as f64 / self.total_bytes as f64
        }
    }

    /// Warning threshold: under 5% or under 1 GiB free.
    pub fn low_space(&self) -> bool {
        self.free_percent() < 5.0 || self.free_bytes < 1024 * 1024 * 1024
    }
}

/// Report capacity/free space for the volume containing `path`.
pub fn storage_info(path: &Path) -> Result<StorageInfo> {
    // df needs an existing path; walk up to the nearest ancestor.
    let mut target: PathBuf = path.to_path_buf();
    while !target.exists() {
        match target.parent() {
            Some(parent) if parent != target => target = parent.to_path_buf(),
            _ => break,
        }
    }
    let output = std::process::Command::new("df")
        .args(["-k", "-P"])
        .arg(&target)
        .output()
        .map_err(|err| {
            Error::InvalidInput(format!(
                "storage reporting unavailable (df failed to run: {err})"
            ))
        })?;
    if !output.status.success() {
        return Err(Error::InvalidInput(format!(
            "storage reporting unavailable (df exited with {})",
            output.status
        )));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    parse_df_output(&text)
        .map(|(total_kib, used_kib, free_kib)| StorageInfo {
            path: util::path_string(path),
            total_bytes: total_kib * 1024,
            used_bytes: used_kib * 1024,
            free_bytes: free_kib * 1024,
        })
        .ok_or_else(|| {
            Error::InvalidInput(format!(
                "storage reporting unavailable (unparseable df output: {text:?})"
            ))
        })
}

/// Free bytes left untouched by any sync, for metadata and journals.
const SPACE_RESERVE: u64 = 16 * 1024 * 1024;

/// Refuse to start writing `needed` bytes that cannot fit on the volume
/// holding `path`. Best effort: where free space cannot be read, the
/// write proceeds and fails safely in staging if the disk fills up.
pub fn ensure_free_space(path: &Path, needed: u64) -> Result<()> {
    if needed == 0 {
        return Ok(());
    }
    match storage_info(path) {
        Ok(info) => check_space(info.free_bytes, needed),
        Err(_) => Ok(()),
    }
}

fn check_space(free: u64, needed: u64) -> Result<()> {
    if needed.saturating_add(SPACE_RESERVE) <= free {
        return Ok(());
    }
    Err(Error::InvalidInput(format!(
        "not enough free space: {needed} bytes needed, {free} available"
    )))
}

/// Parse POSIX `df -k -P` output: header line, then
/// `filesystem 1024-blocks used available capacity mountpoint`.
/// Returns (total, used, free) in KiB. The filesystem field may contain
/// spaces, so numeric fields are taken from the right of the capacity
/// column positionally from the end.
fn parse_df_output(text: &str) -> Option<(u64, u64, u64)> {
    let line = text.lines().nth(1)?;
    let fields: Vec<&str> = line.split_whitespace().collect();
    if fields.len() < 6 {
        return None;
    }
    // fields[-1] mountpoint (may itself contain spaces — then this
    // positional parse still works only if mountpoint has no spaces;
    // capacity is the field ending in '%').
    let capacity_index = fields.iter().position(|f| f.ends_with('%'))?;
    if capacity_index < 3 {
        return None;
    }
    let total: u64 = fields[capacity_index - 3].parse().ok()?;
    let used: u64 = fields[capacity_index - 2].parse().ok()?;
    let free: u64 = fields[capacity_index - 1].parse().ok()?;
    Some((total, used, free))
}

/// Human-readable byte count, e.g. `1.5 GiB`.
pub fn format_bytes(count: u64) -> String {
    let mut value = count as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
        if value.abs() < 1024.0 || unit == "TiB" {
            return if unit == "B" {
                format!("{value:.0} {unit}")
            } else {
                format!("{value:.1} {unit}")
            };
        }
        value /= 1024.0;
    }
    format!("{value:.1} TiB")
}

#[cfg(test)]
mod tests {
    #[test]
    fn space_check_keeps_a_reserve() {
        assert!(super::check_space(super::SPACE_RESERVE + 10, 10).is_ok());
        assert!(super::check_space(super::SPACE_RESERVE + 9, 10).is_err());
        assert!(super::check_space(u64::MAX, u64::MAX).is_ok());
    }

    use super::{format_bytes, parse_df_output};

    #[test]
    fn parses_posix_df_output() {
        let text = "Filesystem 1024-blocks Used Available Capacity Mounted on\n\
                    /dev/disk1 1000000 400000 600000 40% /\n";
        assert_eq!(parse_df_output(text), Some((1_000_000, 400_000, 600_000)));
        assert_eq!(parse_df_output("garbage"), None);
    }

    #[test]
    fn formats_bytes_like_python() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KiB");
        assert_eq!(format_bytes(1_610_612_736), "1.5 GiB");
    }
}
