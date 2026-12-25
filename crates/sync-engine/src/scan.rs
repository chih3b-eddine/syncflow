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

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::hash::{hash_file, HASH_ALGORITHM};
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
    scan_into(root, "", true, &mut entries, None)?;
    let mut manifest = Manifest::new(util::path_string(root));
    manifest.scanned_at = util::utc_now_iso();
    manifest.entries = entries;
    Ok(manifest)
}

/// Hashes remembered between runs so unchanged files are not re-read.
/// A record is reused only when size, mtime, and (on Unix) inode and
/// change time all still match; ctime moves on any content write, even
/// one that restores mtime. Deleting the cache forces a full re-hash.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ScanCache {
    #[serde(default)]
    hash_algorithm: String,
    #[serde(default)]
    records: BTreeMap<String, CacheRecord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct CacheRecord {
    size: u64,
    mtime: f64,
    identity: (u64, i64, i64),
    hash: String,
}

#[cfg(unix)]
fn identity(metadata: &fs::Metadata) -> (u64, i64, i64) {
    use std::os::unix::fs::MetadataExt;
    (metadata.ino(), metadata.ctime(), metadata.ctime_nsec())
}

#[cfg(not(unix))]
fn identity(_metadata: &fs::Metadata) -> (u64, i64, i64) {
    (0, 0, 0)
}

impl ScanCache {
    /// Load `path`; a missing, unreadable or foreign cache is just empty.
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|text| serde_json::from_str::<ScanCache>(&text).ok())
            .filter(|cache| cache.hash_algorithm == HASH_ALGORITHM)
            .unwrap_or_default()
    }

    /// Persist the cache. Best-effort by design: callers may ignore errors.
    pub fn save(&self, path: &Path) -> Result<()> {
        util::write_json_atomic(path, &serde_json::to_value(self)?)
    }
}

struct CacheRun<'a> {
    old: &'a ScanCache,
    new: BTreeMap<String, CacheRecord>,
}

/// [`scan_directory`], reusing and refreshing `cache`.
pub fn scan_directory_with_cache(root: &Path, cache: &mut ScanCache) -> Result<Manifest> {
    if !root.is_dir() {
        return scan_directory(root);
    }
    let mut entries = BTreeMap::new();
    let mut run = CacheRun {
        old: cache,
        new: BTreeMap::new(),
    };
    scan_into(root, "", true, &mut entries, Some(&mut run))?;
    let records = run.new;
    cache.records = records;
    cache.hash_algorithm = HASH_ALGORITHM.to_string();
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
    mut cache: Option<&mut CacheRun<'_>>,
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
            scan_into(
                &child.path(),
                &relative_path,
                false,
                entries,
                cache.as_deref_mut(),
            )?;
        } else if file_type.is_file() {
            let metadata = child.metadata()?;
            let size = metadata.len();
            let mtime = util::mtime_seconds(&metadata);
            let file_identity = identity(&metadata);
            let known = cache.as_deref().and_then(|run| {
                run.old.records.get(&relative_path).filter(|record| {
                    record.size == size && record.mtime == mtime && record.identity == file_identity
                })
            });
            let hash = match known {
                Some(record) => record.hash.clone(),
                None => hash_file(&child.path())?,
            };
            if let Some(run) = cache.as_deref_mut() {
                run.new.insert(
                    relative_path.clone(),
                    CacheRecord {
                        size,
                        mtime,
                        identity: file_identity,
                        hash: hash.clone(),
                    },
                );
            }
            let entry = FileEntry {
                path: relative_path.clone(),
                size,
                mtime,
                hash,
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
    fn cache_reuses_hashes_and_notices_edits() {
        let dir = std::env::temp_dir().join(format!("sf-cache-{}", util::generate_uuid_v4()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        fs::write(&file, "one").unwrap();
        let mut cache = ScanCache::default();
        let first = scan_directory_with_cache(&dir, &mut cache).unwrap();
        let cache_file = std::env::temp_dir().join(format!("{}.json", util::generate_uuid_v4()));
        cache.save(&cache_file).unwrap();
        let mut reloaded = ScanCache::load(&cache_file);
        let again = scan_directory_with_cache(&dir, &mut reloaded).unwrap();
        assert_eq!(first.entries, again.entries);

        // Same size, mtime restored: ctime still gives the edit away.
        let mtime = fs::metadata(&file).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&file, "two").unwrap();
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        let edited = scan_directory_with_cache(&dir, &mut reloaded).unwrap();
        if cfg!(unix) {
            assert_ne!(edited.entries["a.txt"].hash, first.entries["a.txt"].hash);
        }
        fs::remove_dir_all(&dir).unwrap();
        fs::remove_file(&cache_file).unwrap();
    }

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
