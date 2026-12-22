//! The portable SyncFlow library (plan §6).
//!
//! A library is a directory — in the full product, the external SSD —
//! carrying its own metadata under `SyncFlow/` so any device can recognize
//! the same library by its stable ID rather than by volume name:
//!
//! ```text
//! <root>/SyncFlow/
//!   library.json        stable library_id, schema_version, name, created_at
//!   data/{Photos,Videos,Documents,Music,Other}/
//!   manifests/  history/  versions/  trash/  staging/  journal/
//! ```
//!
//! Initializing an existing library recognizes it and preserves its
//! identity; it never overwrites `library.json`. Mirrors `library.py` in
//! the Python reference engine.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::scan::scan_directory;
use crate::util;

/// Current `library.json` schema version.
pub const LIBRARY_SCHEMA_VERSION: u32 = 1;

/// Metadata directory name inside a library root.
pub const METADATA_DIR_NAME: &str = "SyncFlow";

/// User-data categories created under `SyncFlow/data/` (plan §6.2).
pub const DATA_CATEGORIES: [&str; 5] = ["Photos", "Videos", "Documents", "Music", "Other"];

/// Metadata subdirectories created under `SyncFlow/` (plan §6.2).
pub const METADATA_SUBDIRS: [&str; 6] = [
    "manifests",
    "history",
    "versions",
    "trash",
    "staging",
    "journal",
];

/// Identity of a portable library, as stored in `library.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryInfo {
    pub library_id: String,
    pub name: String,
    pub schema_version: u32,
    pub created_at: String,
    pub root: PathBuf,
    /// True only when the call that produced this value created the library.
    pub created: bool,
}

impl LibraryInfo {
    /// `<root>/SyncFlow` — where portable metadata lives.
    pub fn metadata_root(&self) -> PathBuf {
        self.root.join(METADATA_DIR_NAME)
    }

    /// `<root>/SyncFlow/data` — the categorized user-data area.
    pub fn data_root(&self) -> PathBuf {
        self.metadata_root().join("data")
    }
}

/// On-disk shape of `library.json`.
#[derive(Debug, Serialize, Deserialize)]
struct LibraryFile {
    #[serde(default = "default_format")]
    format: String,
    library_id: String,
    #[serde(default = "default_library_name")]
    name: String,
    #[serde(default = "default_schema_version")]
    schema_version: u32,
    #[serde(default)]
    created_at: String,
}

fn default_format() -> String {
    "syncflow-library".to_string()
}

fn default_library_name() -> String {
    "SyncFlow Library".to_string()
}

fn default_schema_version() -> u32 {
    LIBRARY_SCHEMA_VERSION
}

fn ensure_layout(metadata_root: &Path) -> Result<()> {
    for category in DATA_CATEGORIES {
        fs::create_dir_all(metadata_root.join("data").join(category))?;
    }
    for subdir in METADATA_SUBDIRS {
        fs::create_dir_all(metadata_root.join(subdir))?;
    }
    Ok(())
}

/// Return the library at `root` if one exists there, else `None`.
///
/// A present-but-corrupt `library.json` is an error, not `None`: silently
/// treating a damaged library as a plain directory could overwrite its
/// identity and history.
pub fn recognize_library(root: &Path) -> Result<Option<LibraryInfo>> {
    let library_json = root.join(METADATA_DIR_NAME).join("library.json");
    if !library_json.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(&library_json)?;
    let data: LibraryFile = serde_json::from_str(&text)?;
    Ok(Some(LibraryInfo {
        library_id: data.library_id,
        name: data.name,
        schema_version: data.schema_version,
        created_at: data.created_at,
        root: root.to_path_buf(),
        created: false,
    }))
}

/// Initialize a library at `root`, or recognize the existing one.
///
/// Idempotent: re-initializing preserves the original `library_id`, `name`
/// and `created_at` (a different `name` argument is ignored) and only
/// repairs any missing layout directories.
pub fn init_library(root: &Path, name: Option<&str>) -> Result<LibraryInfo> {
    fs::create_dir_all(root)?;
    if let Some(existing) = recognize_library(root)? {
        ensure_layout(&existing.metadata_root())?;
        return Ok(existing);
    }
    let metadata_root = root.join(METADATA_DIR_NAME);
    ensure_layout(&metadata_root)?;
    let library_name = match name {
        Some(name) if !name.trim().is_empty() => name.to_string(),
        _ => default_name_for_root(root),
    };
    let info = LibraryInfo {
        library_id: util::generate_uuid_v4(),
        name: library_name,
        schema_version: LIBRARY_SCHEMA_VERSION,
        created_at: util::utc_now_iso(),
        root: root.to_path_buf(),
        created: true,
    };
    let file = LibraryFile {
        format: default_format(),
        library_id: info.library_id.clone(),
        name: info.name.clone(),
        schema_version: info.schema_version,
        created_at: info.created_at.clone(),
    };
    util::write_json_atomic(&metadata_root.join("library.json"), &file)?;
    Ok(info)
}

fn default_name_for_root(root: &Path) -> String {
    // Resolve "." / ".." / symlinks so the name is the real folder name,
    // like the Python reference's `root.resolve().name`.
    let resolved = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    match resolved.file_name() {
        Some(name) => {
            let name = name.to_string_lossy().into_owned();
            if name.is_empty() {
                default_library_name()
            } else {
                name
            }
        }
        None => default_library_name(),
    }
}

/// Summary of a library: identity plus file counts per data category.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryStatus {
    pub library_id: String,
    pub name: String,
    pub schema_version: u32,
    pub created_at: String,
    pub root: String,
    pub data_categories: BTreeMap<String, usize>,
    pub data_files: usize,
    pub data_bytes: u64,
    /// Files synced to the library root beside `SyncFlow/` (plan §6.2).
    pub user_files: usize,
    pub user_bytes: u64,
    pub history_runs: usize,
}

/// Summarize the library at `root`; an error if `root` is not a library.
pub fn library_status(root: &Path) -> Result<LibraryStatus> {
    let info = match recognize_library(root)? {
        Some(info) => info,
        None => {
            return Err(Error::InvalidInput(format!(
                "{} is not a SyncFlow library (no SyncFlow/library.json)",
                root.display()
            )));
        }
    };

    let mut data_categories: BTreeMap<String, usize> = BTreeMap::new();
    let mut data_files: usize = 0;
    let mut data_bytes: u64 = 0;
    for category in DATA_CATEGORIES {
        let category_dir = info.data_root().join(category);
        let mut count: usize = 0;
        if category_dir.is_dir() {
            let (files, bytes) = count_files_recursive(&category_dir)?;
            count = files;
            data_files += files;
            data_bytes += bytes;
        }
        data_categories.insert(category.to_string(), count);
    }

    let history_dir = info.metadata_root().join("history");
    let mut history_runs: usize = 0;
    if history_dir.is_dir() {
        for child in fs::read_dir(&history_dir)? {
            let child = child?;
            let is_json = child
                .path()
                .extension()
                .is_some_and(|ext| ext.to_str() == Some("json"));
            if is_json && child.file_type()?.is_file() {
                history_runs += 1;
            }
        }
    }

    // User files synced to the library root live beside SyncFlow/ in a
    // user-friendly structure (plan §6.2); scanning ignores the metadata dir.
    let user_manifest = scan_directory(&info.root)?;

    Ok(LibraryStatus {
        library_id: info.library_id.clone(),
        name: info.name.clone(),
        schema_version: info.schema_version,
        created_at: info.created_at.clone(),
        root: util::path_string(&info.root),
        data_categories,
        data_files,
        data_bytes,
        user_files: user_manifest.entries.len(),
        user_bytes: user_manifest.total_bytes(),
        history_runs,
    })
}

/// Count regular files (not symlinks) and their total size under `dir`.
fn count_files_recursive(dir: &Path) -> Result<(usize, u64)> {
    let mut files: usize = 0;
    let mut bytes: u64 = 0;
    let mut stack: Vec<PathBuf> = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for child in fs::read_dir(&current)? {
            let child = child?;
            let file_type = child.file_type()?;
            if file_type.is_symlink() {
                continue;
            }
            if file_type.is_dir() {
                stack.push(child.path());
            } else if file_type.is_file() {
                files += 1;
                bytes += child.metadata()?.len();
            }
        }
    }
    Ok((files, bytes))
}
