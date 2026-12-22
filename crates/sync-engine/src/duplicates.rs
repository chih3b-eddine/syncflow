//! Duplicate and name-collision detection (plan §10).
//!
//! SyncFlow distinguishes these cases because they need different user
//! actions:
//!
//! - **Exact duplicate** — content hashes match; safe to review for cleanup.
//! - **Name collision** — same filename, different content; *not*
//!   duplicates, and deleting one would lose data.
//!
//! Mirrors `duplicates.py` in the Python reference engine. Detection is a
//! pure function of a manifest; nothing here deletes anything.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::model::Manifest;

/// Files with identical content (same hash and size).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuplicateGroup {
    pub hash: String,
    pub size: u64,
    /// Relative POSIX paths, sorted.
    pub paths: Vec<String>,
}

/// Files sharing a filename but holding different content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NameCollision {
    /// The shared basename, e.g. `IMG_0001.jpg`.
    pub name: String,
    /// Relative POSIX paths, sorted.
    pub paths: Vec<String>,
    /// Distinct content hashes among `paths`, sorted.
    pub hashes: Vec<String>,
}

/// Group manifest entries whose content hash matches another entry.
pub fn find_exact_duplicates(manifest: &Manifest) -> Vec<DuplicateGroup> {
    let mut by_hash: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut sizes: BTreeMap<String, u64> = BTreeMap::new();
    for entry in manifest.entries.values() {
        by_hash
            .entry(entry.hash.clone())
            .or_default()
            .push(entry.path.clone());
        sizes.insert(entry.hash.clone(), entry.size);
    }
    let mut groups: Vec<DuplicateGroup> = by_hash
        .into_iter()
        .filter(|(_, paths)| paths.len() > 1)
        .map(|(hash, mut paths)| {
            paths.sort();
            let size = sizes.get(&hash).copied().unwrap_or(0);
            DuplicateGroup { hash, size, paths }
        })
        .collect();
    groups.sort_by_key(|group| group.paths.clone());
    groups
}

/// Find basenames used by multiple files with *different* content.
pub fn find_name_collisions(manifest: &Manifest) -> Vec<NameCollision> {
    let mut by_name: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for entry in manifest.entries.values() {
        let name = entry
            .path
            .rsplit('/')
            .next()
            .unwrap_or(entry.path.as_str())
            .to_string();
        by_name
            .entry(name)
            .or_default()
            .push((entry.path.clone(), entry.hash.clone()));
    }
    let mut collisions: Vec<NameCollision> = Vec::new();
    for (name, items) in by_name {
        let hashes: BTreeSet<String> = items.iter().map(|(_, hash)| hash.clone()).collect();
        if items.len() > 1 && hashes.len() > 1 {
            let mut paths: Vec<String> = items.into_iter().map(|(path, _)| path).collect();
            paths.sort();
            collisions.push(NameCollision {
                name,
                paths,
                hashes: hashes.into_iter().collect(),
            });
        }
    }
    collisions.sort_by_key(|collision| collision.name.clone());
    collisions
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FileEntry;

    fn manifest(files: &[(&str, &str, u64)]) -> Manifest {
        let mut manifest = Manifest::new("root".to_string());
        for (path, hash, size) in files {
            manifest.entries.insert(
                path.to_string(),
                FileEntry {
                    path: path.to_string(),
                    size: *size,
                    mtime: 0.0,
                    hash: hash.to_string(),
                },
            );
        }
        manifest
    }

    #[test]
    fn exact_duplicates_and_name_collisions_are_distinct() {
        let manifest = manifest(&[
            ("Photos/a.jpg", "hash-1", 10),
            ("Backup/a.jpg", "hash-1", 10),
            ("Other/a.jpg", "hash-2", 12),
            ("unique.txt", "hash-3", 1),
        ]);
        let duplicates = find_exact_duplicates(&manifest);
        assert_eq!(duplicates.len(), 1);
        assert_eq!(duplicates[0].hash, "hash-1");
        assert_eq!(duplicates[0].size, 10);
        assert_eq!(
            duplicates[0].paths,
            vec!["Backup/a.jpg".to_string(), "Photos/a.jpg".to_string()]
        );

        let collisions = find_name_collisions(&manifest);
        assert_eq!(collisions.len(), 1);
        assert_eq!(collisions[0].name, "a.jpg");
        assert_eq!(collisions[0].paths.len(), 3);
        assert_eq!(collisions[0].hashes.len(), 2);
    }

    #[test]
    fn no_duplicates_in_unique_manifest() {
        let manifest = manifest(&[("a.txt", "h1", 1), ("b.txt", "h2", 2)]);
        assert!(find_exact_duplicates(&manifest).is_empty());
        assert!(find_name_collisions(&manifest).is_empty());
    }
}
