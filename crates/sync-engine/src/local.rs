//! A sync folder on this machine: where its metadata lives, and safe renames inside it.

use std::fs;
use std::path::{Path, PathBuf};

use crate::error::Result;
use crate::hash::hash_file;
use crate::util;

/// The folder itself. Its history only counts while `root` stays the same, so symlinks are resolved.
pub(crate) struct LocalEndpoint {
    pub(crate) root: PathBuf,
}

impl LocalEndpoint {
    pub(crate) fn new(path: &Path) -> Self {
        LocalEndpoint {
            root: fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()),
        }
    }

    /// Where manifests, old copies and unfinished copies are kept.
    pub(crate) fn metadata_root(&self) -> PathBuf {
        // Older versions could mark a folder with this file and keep everything beside it.
        let marked = self.root.join("SyncFlow");
        if marked.join("library.json").is_file() {
            marked
        } else {
            self.root.join(".syncflow")
        }
    }

    pub(crate) fn resolve(&self, relative_path: &str) -> Result<PathBuf> {
        util::resolve_under(&self.root, relative_path)
    }
}

/// Rename `old` to `new` under `side` if `old` still hashes to `hash` and
/// `new` is free. Changes nothing when it returns false.
pub(crate) fn move_verified(side: &LocalEndpoint, old: &str, new: &str, hash: &str) -> bool {
    let (Ok(from), Ok(to)) = (side.resolve(old), side.resolve(new)) else {
        return false;
    };
    // On a disk that ignores case, `Photo.jpg` "exists" when `photo.jpg` does.
    let case_only =
        to.exists() && old.to_lowercase() == new.to_lowercase() && same_file(&from, &to);
    if (to.exists() && !case_only) || hash_file(&from).ok().as_deref() != Some(hash) {
        return false;
    }
    if to.parent().is_some_and(|p| fs::create_dir_all(p).is_err()) {
        return false;
    }
    if !case_only {
        return fs::rename(&from, &to).is_ok();
    }
    // Some disks ignore a rename that only changes case, so go through another name.
    let between = from.with_file_name(format!(".syncflow-rename-{}", util::unique_suffix()));
    if fs::rename(&from, &between).is_err() {
        return false;
    }
    if fs::rename(&between, &to).is_ok() {
        return true;
    }
    let _ = fs::rename(&between, &from);
    false
}

/// Whether two paths name one file.
fn same_file(first: &Path, second: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (fs::metadata(first), fs::metadata(second)) {
            (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        match (fs::canonicalize(first), fs::canonicalize(second)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_marked_by_an_older_version_keeps_its_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let folder = LocalEndpoint::new(temp.path());
        assert!(folder.metadata_root().ends_with(".syncflow"));
        fs::create_dir(folder.root.join("SyncFlow")).unwrap();
        // A folder that only shares the name is the user's.
        assert!(folder.metadata_root().ends_with(".syncflow"));
        fs::write(folder.root.join("SyncFlow/library.json"), "{}").unwrap();
        assert!(folder.metadata_root().ends_with("SyncFlow"));
    }
}
