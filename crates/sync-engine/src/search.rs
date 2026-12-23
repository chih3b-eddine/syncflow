//! Search/filter over a manifest (plan §3.2). Port of
//! `syncflow_engine/search.py`.

use std::path::Path;

use crate::error::Result;
use crate::model::{FileEntry, Manifest};
use crate::scan::scan_directory;

/// Filters for [`search_manifest`]; all optional, combined with AND.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SearchFilters {
    /// Case-insensitive substring match on the relative path.
    pub query: Option<String>,
    /// Extension match, with or without dot, case-insensitive.
    pub extension: Option<String>,
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    pub modified_after: Option<f64>,
    pub modified_before: Option<f64>,
}

pub fn search_manifest(manifest: &Manifest, filters: &SearchFilters) -> Vec<FileEntry> {
    let ext = filters
        .extension
        .as_ref()
        .map(|e| e.to_lowercase().trim_start_matches('.').to_string());
    let needle = filters.query.as_ref().map(|q| q.to_lowercase());
    let mut results: Vec<FileEntry> = manifest
        .entries
        .values()
        .filter(|entry| {
            if let Some(needle) = &needle {
                if !entry.path.to_lowercase().contains(needle) {
                    return false;
                }
            }
            if let Some(ext) = &ext {
                let entry_ext = entry
                    .path
                    .rsplit('/')
                    .next()
                    .and_then(|name| name.rsplit_once('.'))
                    .map(|(_, e)| e.to_lowercase())
                    .unwrap_or_default();
                if &entry_ext != ext {
                    return false;
                }
            }
            if filters
                .min_size
                .map(|min| entry.size < min)
                .unwrap_or(false)
            {
                return false;
            }
            if filters
                .max_size
                .map(|max| entry.size > max)
                .unwrap_or(false)
            {
                return false;
            }
            if filters
                .modified_after
                .map(|after| entry.mtime < after)
                .unwrap_or(false)
            {
                return false;
            }
            if filters
                .modified_before
                .map(|before| entry.mtime > before)
                .unwrap_or(false)
            {
                return false;
            }
            true
        })
        .cloned()
        .collect();
    results.sort_by(|a, b| a.path.cmp(&b.path));
    results
}

/// Scan `directory` and search its manifest in one call.
pub fn search_directory(directory: &Path, filters: &SearchFilters) -> Result<Vec<FileEntry>> {
    Ok(search_manifest(&scan_directory(directory)?, filters))
}
