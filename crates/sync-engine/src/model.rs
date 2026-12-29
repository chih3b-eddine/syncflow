//! Core types: file entries, manifests and planned actions.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::hash::HASH_ALGORITHM;

/// Current manifest JSON schema version.
pub const MANIFEST_SCHEMA_VERSION: u32 = 1;

fn default_schema_version() -> u32 {
    MANIFEST_SCHEMA_VERSION
}

fn default_hash_algorithm() -> String {
    HASH_ALGORITHM.to_string()
}

/// One file in a manifest. `path` is relative to the scanned root and
/// POSIX-separated (`Photos/2026/img.jpg`) on every platform.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileEntry {
    pub path: String,
    pub size: u64,
    /// Modification time, seconds since the Unix epoch (fractional).
    pub mtime: f64,
    /// Lowercase hex content hash (see [`HASH_ALGORITHM`]).
    pub hash: String,
}

/// A snapshot of a folder: relative path to [`FileEntry`], sorted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default = "default_hash_algorithm")]
    pub hash_algorithm: String,
    #[serde(default)]
    pub root: String,
    #[serde(default)]
    pub scanned_at: String,
    #[serde(default)]
    pub entries: BTreeMap<String, FileEntry>,
}

impl Manifest {
    /// An empty manifest for `root`, stamped with the current schema
    /// version and hash algorithm.
    pub fn new(root: String) -> Self {
        Manifest {
            schema_version: MANIFEST_SCHEMA_VERSION,
            hash_algorithm: HASH_ALGORITHM.to_string(),
            root,
            scanned_at: String::new(),
            entries: BTreeMap::new(),
        }
    }
}

/// What planning decided to do with one path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActionKind {
    Add,
    Update,
    Delete,
    Unchanged,
    Conflict,
}

/// Where a change goes. For deletions, the side that loses the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Direction {
    SourceToDestination,
    DestinationToSource,
    DeleteDestination,
    DeleteSource,
}

/// One classified path; see [`crate::plan::build_plan`].
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PlanAction {
    pub(crate) kind: ActionKind,
    pub(crate) path: String,
    pub(crate) direction: Option<Direction>,
    pub(crate) source_entry: Option<FileEntry>,
    pub(crate) dest_entry: Option<FileEntry>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_json_shape_matches_reference() {
        let mut manifest = Manifest::new("/data".to_string());
        manifest.entries.insert(
            "a.txt".to_string(),
            FileEntry {
                path: "a.txt".to_string(),
                size: 3,
                mtime: 1_700_000_000.5,
                hash: "abc".to_string(),
            },
        );
        let value = serde_json::to_value(&manifest).unwrap();
        assert_eq!(value["schema_version"], 1);
        assert_eq!(value["hash_algorithm"], "blake3");
        assert_eq!(value["root"], "/data");
        assert_eq!(value["entries"]["a.txt"]["size"], 3);
        // Defaults fill in for a minimal document.
        let minimal: Manifest = serde_json::from_str(r#"{"root": "/x"}"#).unwrap();
        assert_eq!(minimal.schema_version, MANIFEST_SCHEMA_VERSION);
        assert_eq!(minimal.hash_algorithm, "blake3");
        assert!(minimal.entries.is_empty());
    }
}
