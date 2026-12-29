//! Lists a folder's files and hashes. OS noise and SyncFlow's own metadata are skipped.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::hash::{hash_file, HASH_ALGORITHM};
use crate::model::{FileEntry, Manifest};
use crate::util;

/// Names that are OS noise wherever they appear.
pub const IGNORED_NAMES: [&str; 6] = [
    ".DS_Store",
    ".Spotlight-V100",
    ".Trashes",
    ".fseventsd",
    "Thumbs.db",
    "desktop.ini",
];

/// Metadata folders at the root: `.syncflow`, or `SyncFlow` in folders marked by an older version.
pub const ROOT_METADATA_DIRS: [&str; 2] = ["SyncFlow", ".syncflow"];

/// True if `name` is OS noise (including AppleDouble `._*` files).
pub fn is_ignored_name(name: &str) -> bool {
    IGNORED_NAMES.contains(&name) || name.starts_with("._")
}

/// List every file under `root`.
/// Symlinks, empty folders and names that are not UTF-8 are skipped.
pub fn scan_directory(root: &Path) -> Result<Manifest> {
    if !root.is_dir() {
        return Err(Error::InvalidInput(format!(
            "cannot scan {}: not a directory",
            root.display()
        )));
    }
    let mut files = Vec::new();
    scan_into(root, "", true, &mut files, None)?;
    hash_missing(&mut files)?;
    Ok(manifest_of(root, files))
}

/// Hashes kept between runs, reused only if size, mtime, inode and ctime all match.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct ScanCache {
    #[serde(default)]
    hash_algorithm: String,
    #[serde(default)]
    records: BTreeMap<String, CacheRecord>,
    /// Whether the last scan found anything new, so the cache needs saving.
    #[serde(skip)]
    changed: bool,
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

    /// Persist the cache if the last scan changed it. Best-effort by design:
    /// callers may ignore errors.
    pub fn save(&self, path: &Path) -> Result<()> {
        if !self.changed && path.is_file() {
            return Ok(());
        }
        // Read by programs only, so not indented: smaller and faster.
        util::write_bytes_atomic(path, &serde_json::to_vec(self)?)
    }
}

/// A file met while walking; `hash` is `None` until its content is read.
struct Found {
    source: PathBuf,
    path: String,
    size: u64,
    mtime: f64,
    identity: (u64, i64, i64),
    hash: Option<String>,
}

/// Hash the files that need it, several at once.
fn hash_missing(files: &mut Vec<Found>) -> Result<()> {
    let missing: Vec<usize> = (0..files.len())
        .filter(|&at| files[at].hash.is_none())
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    // More would not help: the disk becomes the limit.
    let threads = std::thread::available_parallelism()
        .map_or(1, |count| count.get())
        .min(8)
        .min(missing.len());
    let next = AtomicUsize::new(0);
    let hashed: Vec<Vec<(usize, Result<String>)>> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    while let Some(&at) = missing.get(next.fetch_add(1, Ordering::Relaxed)) {
                        done.push((at, hash_file(&files[at].source)));
                    }
                    done
                })
            })
            .collect();
        workers
            .into_iter()
            // A file must never look deleted because its worker crashed.
            .map(|worker| {
                worker
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    });
    for (at, hash) in hashed.into_iter().flatten() {
        files[at].hash = match hash {
            Ok(hash) => Some(hash),
            // Deleted during the scan: not listed.
            Err(Error::Io(err)) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => return Err(err),
        };
    }
    files.retain(|file| file.hash.is_some());
    Ok(())
}

/// [`scan_directory`], reusing and refreshing `cache`.
pub fn scan_directory_with_cache(root: &Path, cache: &mut ScanCache) -> Result<Manifest> {
    if !root.is_dir() {
        return scan_directory(root);
    }
    let mut files = Vec::new();
    scan_into(root, "", true, &mut files, Some(cache))?;
    hash_missing(&mut files)?;
    let records = files
        .iter()
        .map(|file| {
            let record = CacheRecord {
                size: file.size,
                mtime: file.mtime,
                identity: file.identity,
                hash: file.hash.clone().unwrap_or_default(),
            };
            (file.path.clone(), record)
        })
        .collect();
    cache.changed = cache.records != records || cache.hash_algorithm != HASH_ALGORITHM;
    cache.records = records;
    cache.hash_algorithm = HASH_ALGORITHM.to_string();
    Ok(manifest_of(root, files))
}

fn manifest_of(root: &Path, files: Vec<Found>) -> Manifest {
    let mut manifest = Manifest::new(util::path_string(root));
    manifest.scanned_at = util::utc_now_iso();
    manifest.entries = files
        .into_iter()
        .map(|file| {
            let entry = FileEntry {
                path: file.path.clone(),
                size: file.size,
                mtime: file.mtime,
                hash: file.hash.unwrap_or_default(),
            };
            (file.path, entry)
        })
        .collect();
    manifest
}

/// `None` when the file no longer exists.
fn unless_gone<T>(result: std::io::Result<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn scan_into(
    dir: &Path,
    relative_prefix: &str,
    is_root: bool,
    files: &mut Vec<Found>,
    cache: Option<&ScanCache>,
) -> Result<()> {
    let mut children: Vec<fs::DirEntry> = Vec::new();
    for child in fs::read_dir(dir)? {
        children.push(child?);
    }
    // Always visit files in the same order.
    children.sort_by_key(|child| child.file_name());

    for child in children {
        let file_name = child.file_name();
        let name = match file_name.to_str() {
            Some(name) => name.to_string(),
            // Such a name cannot be sent to another device, so the file is left out.
            None => continue,
        };
        if is_ignored_name(&name) {
            continue;
        }
        // A file deleted during the scan is simply not listed.
        let Some(file_type) = unless_gone(child.file_type())? else {
            continue;
        };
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
            scan_into(&child.path(), &relative_path, false, files, cache)?;
        } else if file_type.is_file() {
            let Some(metadata) = unless_gone(child.metadata())? else {
                continue;
            };
            let size = metadata.len();
            let mtime = util::mtime_seconds(&metadata);
            let file_identity = identity(&metadata);
            let known = cache.and_then(|cache| {
                cache.records.get(&relative_path).filter(|record| {
                    record.size == size && record.mtime == mtime && record.identity == file_identity
                })
            });
            files.push(Found {
                source: child.path(),
                path: relative_path,
                size,
                mtime,
                identity: file_identity,
                hash: known.map(|record| record.hash.clone()),
            });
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

    #[test]
    fn metadata_and_os_noise_are_skipped_but_not_user_folders_with_the_same_name() {
        let temp = tempfile::tempdir().unwrap();
        for path in [
            "real.txt",
            "nested/also-real.txt",
            // Only metadata at the root is ours.
            "nested/SyncFlow/kept.txt",
            ".DS_Store",
            "nested/.DS_Store",
            "._real.txt",
            ".Trashes/501/junk.txt",
            "SyncFlow/library.json",
            ".syncflow/trash/x/old.txt",
        ] {
            let file = temp.path().join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, path).unwrap();
        }
        let manifest = scan_directory(temp.path()).unwrap();
        let paths: Vec<&str> = manifest.entries.keys().map(String::as_str).collect();
        assert_eq!(
            paths,
            [
                "nested/SyncFlow/kept.txt",
                "nested/also-real.txt",
                "real.txt"
            ]
        );
    }
}
