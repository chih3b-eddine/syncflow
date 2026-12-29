//! Free space of a volume.

use std::path::Path;

use crate::error::Result;

/// Free bytes on the volume holding `path`, or `None` if unknown.
#[cfg(unix)]
fn free_bytes(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `name` is a valid C string and `stats` is writable; it is only read after success.
    let stats = unsafe {
        if libc::statvfs(name.as_ptr(), stats.as_mut_ptr()) != 0 {
            return None;
        }
        stats.assume_init()
    };
    // The field widths differ between systems.
    #[allow(clippy::unnecessary_cast)]
    Some(stats.f_bavail as u64 * stats.f_frsize as u64)
}

#[cfg(not(unix))]
fn free_bytes(_path: &Path) -> Option<u64> {
    None
}

/// Free bytes left untouched by any sync, for metadata.
const SPACE_RESERVE: u64 = 16 * 1024 * 1024;

/// Refuse to write `needed` bytes that do not fit.
/// If free space is unknown, the write goes ahead and fails safely in staging.
pub(crate) fn ensure_free_space(path: &Path, needed: u64) -> Result<()> {
    if needed == 0 {
        return Ok(());
    }
    free_bytes(path).map_or(Ok(()), |free| check_space(free, needed))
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
fn format_bytes(count: u64) -> String {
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
    fn formats_bytes() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KiB");
        assert_eq!(format_bytes(1_610_612_736), "1.5 GiB");
    }
}
