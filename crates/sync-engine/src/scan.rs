//! Directory scanning/indexing into a manifest.
//!
//! Scanning is the reconciliation source of truth (plan §9): filesystem
//! events may hint that something changed, but a scan decides what is
//! actually there. Operating-system noise is ignored, and SyncFlow's own
//! metadata directory is never indexed as user data when scanning a
//! library root. Mirrors `scanning.py` in the Python reference engine.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::error::{Error, Result};
use crate::hash::hash_file;
use crate::model::{FileEntry, Manifest};
use crate::util;

/// Names that are OS noise wherever they appear (plan §9).
pub const IGNORED_NAMES: [&str; 6] = [
    ".DS_Store",
    ".Spotlight-V100",
    ".Trashes",
    ".fseventsd",
    "Thumbs.db",
    "desktop.ini",
];

/// Metadata directory names at a scanned root that are never user data:
/// `SyncFlow` for a portable library (plan §6.2), `.syncflow` for the
/// metadata a plain (non-library) destination accumulates.
pub const ROOT_METADATA_DIRS: [&str; 2] = ["SyncFlow", ".syncflow"];

/// True if `name` is OS noise (including AppleDouble `._*` files).
pub fn is_ignored_name(name: &str) -> bool {
    IGNORED_NAMES.contains(&name) || name.starts_with("._")
}

/// Index every regular file under `root` into a [`Manifest`].
///
/// Relative paths use POSIX separators. Symlinks are not followed or
/// indexed (same limitation as the Python prototype; symlink semantics
/// must be decided explicitly before they can be synced safely). Empty
/// directories are not tracked. File names must be valid UTF-8, since
/// manifest paths are strings on every platform; a non-UTF-8 name is a
/// visible error rather than a silently skipped file.
pub fn scan_directory(root: &Path) -> Result<Manifest> {
    if !root.is_dir() {
        return Err(Error::InvalidInput(format!(
            "cannot scan {}: not a directory",
            root.display()
        )));
    }
    let mut entries: BTreeMap<String, FileEntry> = BTreeMap::new();
    scan_into(root, "", true, &mut entries)?;
    let mut manifest = Manifest::new(util::path_string(root));
    manifest.scanned_at = util::utc_now_iso();
    manifest.entries = entries;
    Ok(manifest)
}

fn scan_into(
    dir: &Path,
    relative_prefix: &str,
    is_root: bool,
    entries: &mut BTreeMap<String, FileEntry>,
) -> Result<()> {
    let mut children: Vec<fs::DirEntry> = Vec::new();
    for child in fs::read_dir(dir)? {
        children.push(child?);
    }
    // Deterministic traversal order, like the Python reference's sorted walk.
    children.sort_by_key(|child| child.file_name());

    for child in children {
        let file_name = child.file_name();
        let name = match file_name.to_str() {
            Some(name) => name.to_string(),
            None => {
                return Err(Error::InvalidInput(format!(
                    "file name is not valid UTF-8 and cannot be represented in a manifest: {}",
                    child.path().display()
                )));
            }
        };
        if is_ignored_name(&name) {
            continue;
        }
        let file_type = child.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        let relative_path = if relative_prefix.is_empty() {
            name.clone()
        } else {
            format!("{relative_prefix}/{name}")
        };
        if file_type.is_dir() {
            if is_root && ROOT_METADATA_DIRS.contains(&name.as_str()) {
                continue;
            }
            scan_into(&child.path(), &relative_path, false, entries)?;
        } else if file_type.is_file() {
            let metadata = child.metadata()?;
            let entry = FileEntry {
                path: relative_path.clone(),
                size: metadata.len(),
                mtime: util::mtime_seconds(&metadata),
                hash: hash_file(&child.path())?,
            };
            entries.insert(relative_path, entry);
        }
        // Anything else (sockets, fifos, devices) is not user file data.
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignored_names_cover_os_noise() {
        assert!(is_ignored_name(".DS_Store"));
        assert!(is_ignored_name("._photo.jpg"));
        assert!(is_ignored_name(".Spotlight-V100"));
        assert!(is_ignored_name(".Trashes"));
        assert!(is_ignored_name(".fseventsd"));
        assert!(is_ignored_name("Thumbs.db"));
        assert!(is_ignored_name("desktop.ini"));
        assert!(!is_ignored_name("photo.jpg"));
        assert!(!is_ignored_name(".hidden"));
        assert!(!is_ignored_name("SyncFlow"));
    }
}
