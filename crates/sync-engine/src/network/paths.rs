//! Ignore rules, and checks on paths that come from other devices.

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum GlobToken {
    Literal(char),
    Star,
    Question,
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
}

pub(super) fn parse_glob(pattern: &str) -> Vec<GlobToken> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        match chars[index] {
            '*' => {
                tokens.push(GlobToken::Star);
                index += 1;
            }
            '?' => {
                tokens.push(GlobToken::Question);
                index += 1;
            }
            '[' => {
                // As in fnmatch: [!...] negates, a leading ']' is literal, and so is an unclosed
                // '['.
                let mut cursor = index + 1;
                let negated = cursor < chars.len() && chars[cursor] == '!';
                if negated {
                    cursor += 1;
                }
                let class_start = cursor;
                if cursor < chars.len() && chars[cursor] == ']' {
                    cursor += 1;
                }
                while cursor < chars.len() && chars[cursor] != ']' {
                    cursor += 1;
                }
                if cursor >= chars.len() || cursor == class_start {
                    tokens.push(GlobToken::Literal('['));
                    index += 1;
                    continue;
                }
                let inner = &chars[class_start..cursor];
                let mut ranges = Vec::new();
                let mut inner_index = 0;
                while inner_index < inner.len() {
                    if inner_index + 2 < inner.len() && inner[inner_index + 1] == '-' {
                        ranges.push((inner[inner_index], inner[inner_index + 2]));
                        inner_index += 3;
                    } else {
                        ranges.push((inner[inner_index], inner[inner_index]));
                        inner_index += 1;
                    }
                }
                tokens.push(GlobToken::Class { negated, ranges });
                index = cursor + 1;
            }
            other => {
                tokens.push(GlobToken::Literal(other));
                index += 1;
            }
        }
    }
    tokens
}

/// Whole-string glob match with `*`, `?` and `[...]` classes, like
/// fnmatch: case-sensitive, and `*` crosses `/`.
pub(crate) fn glob_match(pattern: &str, value: &str) -> bool {
    let tokens = parse_glob(pattern);
    let chars: Vec<char> = value.chars().collect();
    // Classic DP over (token, char) prefixes.
    let mut previous = vec![false; chars.len() + 1];
    previous[0] = true;
    for token in &tokens {
        let mut current = vec![false; chars.len() + 1];
        match token {
            GlobToken::Star => {
                current[0] = previous[0];
                for index in 1..=chars.len() {
                    current[index] = previous[index] || current[index - 1];
                }
            }
            GlobToken::Question => {
                current[1..].copy_from_slice(&previous[..chars.len()]);
            }
            GlobToken::Literal(expected) => {
                for index in 1..=chars.len() {
                    current[index] = previous[index - 1] && chars[index - 1] == *expected;
                }
            }
            GlobToken::Class { negated, ranges } => {
                for index in 1..=chars.len() {
                    let ch = chars[index - 1];
                    let inside = ranges.iter().any(|(low, high)| *low <= ch && ch <= *high);
                    current[index] = previous[index - 1] && (inside != *negated);
                }
            }
        }
        previous = current;
    }
    previous[chars.len()]
}

/// True if a path matches any exclusion glob (path or basename match),
/// as in `sync.py::is_excluded`.
pub(crate) fn is_excluded(relative_path: &str, exclusions: &[String]) -> bool {
    let name = relative_path.rsplit('/').next().unwrap_or(relative_path);
    exclusions
        .iter()
        .any(|pattern| glob_match(pattern, relative_path) || glob_match(pattern, name))
}

pub(crate) fn apply_exclusions(manifest: &Manifest, exclusions: &[String]) -> Manifest {
    if exclusions.is_empty() {
        return manifest.clone();
    }
    let mut filtered = manifest.clone();
    filtered
        .entries
        .retain(|path, _| !is_excluded(path, exclusions));
    filtered
}

pub(super) fn filtered_checkpoint(
    checkpoint: Option<BTreeMap<String, crate::model::FileEntry>>,
    exclusions: &[String],
) -> Option<BTreeMap<String, crate::model::FileEntry>> {
    checkpoint.map(|entries| {
        entries
            .into_iter()
            .filter(|(path, _)| !is_excluded(path, exclusions))
            .collect()
    })
}

/// Validate a path sent by a peer. Our own metadata folders are refused.
pub(super) fn validate_relative_path(relative_path: &str) -> PeerResult<()> {
    util::resolve_under(Path::new("/"), relative_path)?;
    let first_segment = relative_path.split('/').next().unwrap_or("");
    if ROOT_METADATA_DIRS.contains(&first_segment) {
        return Err(PeerError::InvalidInput(format!(
            "path addresses SyncFlow metadata and is never synced: {relative_path:?}"
        )));
    }
    Ok(())
}

/// Resolve a path sent by a peer, refusing escapes and symlinks below the root.
pub(crate) fn resolve_peer_path(root: &Path, relative_path: &str) -> PeerResult<PathBuf> {
    validate_relative_path(relative_path)?;
    let resolved = util::resolve_under(root, relative_path)?;
    let mut current = root.to_path_buf();
    for segment in relative_path.split('/') {
        current.push(segment);
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if metadata.file_type().is_symlink() {
                    return Err(PeerError::InvalidInput(format!(
                        "path traverses a symlink and is refused: {relative_path:?}"
                    )));
                }
            }
            Err(_) => break,
        }
    }
    Ok(resolved)
}

/// Validate a manifest sent by a peer, including its hash algorithm.
pub(crate) fn validate_peer_manifest(manifest: &Manifest) -> PeerResult<()> {
    if manifest.schema_version != crate::model::MANIFEST_SCHEMA_VERSION {
        return Err(PeerError::Protocol(format!(
            "unsupported manifest schema version {} (this peer speaks {})",
            manifest.schema_version,
            crate::model::MANIFEST_SCHEMA_VERSION
        )));
    }
    if manifest.hash_algorithm != HASH_ALGORITHM {
        return Err(PeerError::Protocol(format!(
            "unsupported hash algorithm {:?}: this peer uses {HASH_ALGORITHM}",
            manifest.hash_algorithm
        )));
    }
    for (path, entry) in &manifest.entries {
        validate_relative_path(path)?;
        if entry.path != *path {
            return Err(PeerError::Protocol(format!(
                "manifest entry path mismatch: key {path:?} vs entry {:?}",
                entry.path
            )));
        }
        if entry.hash.len() != 64 || !entry.hash.chars().all(|ch| ch.is_ascii_hexdigit()) {
            return Err(PeerError::Protocol(format!(
                "manifest entry {path:?} has a malformed hash"
            )));
        }
        if !entry.mtime.is_finite() {
            return Err(PeerError::Protocol(format!(
                "manifest entry {path:?} has a non-finite mtime"
            )));
        }
    }
    Ok(())
}
