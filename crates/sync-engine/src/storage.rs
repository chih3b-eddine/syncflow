//! Free space of a volume.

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
#[cfg(unix)]
pub fn storage_info(path: &Path) -> Result<StorageInfo> {
    use std::os::unix::ffi::OsStrExt;
    // The call needs an existing path; walk up to the nearest ancestor.
    let mut target: PathBuf = path.to_path_buf();
    while !target.exists() {
        match target.parent() {
            Some(parent) if parent != target => target = parent.to_path_buf(),
            _ => break,
        }
    }
    let name = std::ffi::CString::new(target.as_os_str().as_bytes())
        .map_err(|_| Error::InvalidInput("path contains a NUL byte".to_string()))?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `name` is a valid C string and `stats` is writable; it is only read after success.
    let stats = unsafe {
        if libc::statvfs(name.as_ptr(), stats.as_mut_ptr()) != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        stats.assume_init()
    };
    // The field widths differ between systems.
    #[allow(clippy::unnecessary_cast)]
    let (block, total, free, unused) = (
        stats.f_frsize as u64,
        stats.f_blocks as u64,
        stats.f_bavail as u64,
        stats.f_bfree as u64,
    );
    Ok(StorageInfo {
        path: util::path_string(path),
        total_bytes: total * block,
        used_bytes: total.saturating_sub(unused) * block,
        free_bytes: free * block,
    })
}

#[cfg(not(unix))]
pub fn storage_info(_path: &Path) -> Result<StorageInfo> {
    Err(Error::InvalidInput(
        "storage reporting is not available on this system".to_string(),
    ))
}

/// Free bytes left untouched by any sync, for metadata and journals.
const SPACE_RESERVE: u64 = 16 * 1024 * 1024;

/// Refuse to write `needed` bytes that do not fit.
/// If free space is unknown, the write goes ahead and fails safely in staging.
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
    let message = format!(
        "not enough free space: {} needed, {} available",
        format_bytes(needed),
        format_bytes(free)
    );
    Err(std::io::Error::new(std::io::ErrorKind::StorageFull, message).into())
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

    use super::format_bytes;

    #[test]
    fn formats_bytes_like_python() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KiB");
        assert_eq!(format_bytes(1_610_612_736), "1.5 GiB");
    }
}
