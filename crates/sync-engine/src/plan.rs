//! Classifies every path before anything is touched.
//! The base (what both sides held after the last sync) tells one-sided changes from conflicts.

use std::collections::{BTreeMap, BTreeSet};

use crate::model::{ActionKind, Direction, FileEntry, Manifest, PlanAction};

/// Compare both sides with what they held after the last sync.
pub(crate) fn build_plan(
    source: &Manifest,
    destination: &Manifest,
    base: &BTreeMap<String, FileEntry>,
) -> Vec<PlanAction> {
    let mut paths: BTreeSet<&String> = BTreeSet::new();
    paths.extend(source.entries.keys());
    paths.extend(destination.entries.keys());
    paths.extend(base.keys());
    paths
        .into_iter()
        .map(|path| {
            plan_path(
                path,
                source.entries.get(path),
                destination.entries.get(path),
                base.get(path),
            )
        })
        .collect()
}

/// Compare both sides when files only go from `source` to `destination`.
/// Files only the destination has are deletions, which a backup then leaves alone; `known_only`
/// limits them to files both sides once held.
pub(crate) fn build_one_way_plan(
    source: &Manifest,
    destination: &Manifest,
    base: &BTreeMap<String, FileEntry>,
    known_only: bool,
) -> Vec<PlanAction> {
    let paths: BTreeSet<&String> = source
        .entries
        .keys()
        .chain(destination.entries.keys())
        .collect();
    paths
        .into_iter()
        .map(|path| {
            let src = source.entries.get(path);
            let dst = destination.entries.get(path);
            let known = |dst: &FileEntry| base.get(path).is_some_and(|b| b.hash == dst.hash);
            let to_destination = Some(Direction::SourceToDestination);
            let (kind, direction) = match (src, dst) {
                (Some(src), Some(dst)) if src.hash == dst.hash => (ActionKind::Unchanged, None),
                (Some(_), Some(_)) => (ActionKind::Update, to_destination),
                (Some(_), None) => (ActionKind::Add, to_destination),
                (None, Some(dst)) if !known_only || known(dst) => {
                    (ActionKind::Delete, Some(Direction::DeleteDestination))
                }
                (None, _) => (ActionKind::Unchanged, None),
            };
            PlanAction {
                kind,
                path: path.clone(),
                direction,
                source_entry: src.cloned(),
                dest_entry: dst.cloned(),
            }
        })
        .collect()
}

/// Pair deletions with additions of the same content: `(old_path, new_path)` renames.
/// Empty files are only paired when the name changed in letter case alone.
pub(crate) fn detect_renames(actions: &[PlanAction]) -> Vec<(String, String)> {
    let mut used: BTreeSet<&str> = BTreeSet::new();
    let mut renames = Vec::new();
    for removed in actions {
        if removed.kind != ActionKind::Delete {
            continue;
        }
        let on_destination = removed.direction == Some(Direction::DeleteDestination);
        let old = if on_destination {
            removed.dest_entry.as_ref()
        } else {
            removed.source_entry.as_ref()
        };
        let Some(old) = old else {
            continue;
        };
        let wanted = if on_destination {
            Direction::SourceToDestination
        } else {
            Direction::DestinationToSource
        };
        let added = actions.iter().find(|candidate| {
            let entry = if on_destination {
                candidate.source_entry.as_ref()
            } else {
                candidate.dest_entry.as_ref()
            };
            candidate.kind == ActionKind::Add
                && candidate.direction == Some(wanted)
                && !used.contains(candidate.path.as_str())
                && entry.is_some_and(|entry| {
                    entry.hash == old.hash
                        && (old.size > 0 || entry.path.to_lowercase() == old.path.to_lowercase())
                })
        });
        if let Some(added) = added {
            used.insert(added.path.as_str());
            renames.push((removed.path.clone(), added.path.clone()));
        }
    }
    renames
}

fn plan_path(
    path: &str,
    src: Option<&FileEntry>,
    dst: Option<&FileEntry>,
    base: Option<&FileEntry>,
) -> PlanAction {
    let same = |a: &FileEntry, b: &FileEntry| a.hash == b.hash;
    let (kind, direction) = match (src, dst, base) {
        (Some(src), Some(dst), _) if same(src, dst) => (ActionKind::Unchanged, None),
        (Some(src), Some(_), Some(base)) if same(src, base) => {
            (ActionKind::Update, Some(Direction::DestinationToSource))
        }
        (Some(_), Some(dst), Some(base)) if same(dst, base) => {
            (ActionKind::Update, Some(Direction::SourceToDestination))
        }
        (Some(_), None, None) => (ActionKind::Add, Some(Direction::SourceToDestination)),
        (None, Some(_), None) => (ActionKind::Add, Some(Direction::DestinationToSource)),
        (Some(src), None, Some(base)) if same(src, base) => {
            (ActionKind::Delete, Some(Direction::DeleteSource))
        }
        (None, Some(dst), Some(base)) if same(dst, base) => {
            (ActionKind::Delete, Some(Direction::DeleteDestination))
        }
        // Gone from both sides: it only has to be forgotten.
        (None, None, _) => (ActionKind::Unchanged, None),
        // Changed on both sides, or changed on one and deleted on the other.
        _ => (ActionKind::Conflict, None),
    };
    PlanAction {
        kind,
        path: path.to_string(),
        direction,
        source_entry: src.cloned(),
        dest_entry: dst.cloned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(root: &str, files: &[(&str, &str)]) -> Manifest {
        let mut manifest = Manifest::new(root.to_string());
        for (path, hash) in files {
            manifest.entries.insert(
                path.to_string(),
                FileEntry {
                    path: path.to_string(),
                    size: 1,
                    mtime: 0.0,
                    hash: hash.to_string(),
                },
            );
        }
        manifest
    }

    fn base(files: &[(&str, &str)]) -> BTreeMap<String, FileEntry> {
        manifest("base", files).entries
    }

    fn of_kind(actions: &[PlanAction], kind: ActionKind) -> Vec<&PlanAction> {
        actions.iter().filter(|a| a.kind == kind).collect()
    }

    #[test]
    fn two_way_both_changed_is_conflict() {
        let source = manifest("src", &[("doc.txt", "src-hash")]);
        let dest = manifest("dst", &[("doc.txt", "dst-hash")]);
        let base = base(&[("doc.txt", "base-hash")]);
        let plan = build_plan(&source, &dest, &base);
        assert_eq!(of_kind(&plan, ActionKind::Conflict).len(), 1);
        assert_eq!(of_kind(&plan, ActionKind::Conflict)[0].direction, None);
    }

    #[test]
    fn two_way_one_side_changed_flows_from_changed_side() {
        let source = manifest("src", &[("doc.txt", "base-hash")]);
        let dest = manifest("dst", &[("doc.txt", "new-hash")]);
        let base = base(&[("doc.txt", "base-hash")]);
        let plan = build_plan(&source, &dest, &base);
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].kind, ActionKind::Update);
        assert_eq!(plan[0].direction, Some(Direction::DestinationToSource));
    }

    #[test]
    fn two_way_delete_vs_modify_is_conflict_but_plain_delete_propagates() {
        let base = base(&[("a.txt", "base"), ("b.txt", "base")]);
        // a.txt: deleted on source, modified on destination -> conflict.
        // b.txt: deleted on source, untouched on destination -> delete.
        let source = manifest("src", &[]);
        let dest = manifest("dst", &[("a.txt", "modified"), ("b.txt", "base")]);
        let plan = build_plan(&source, &dest, &base);
        assert_eq!(of_kind(&plan, ActionKind::Conflict).len(), 1);
        assert_eq!(of_kind(&plan, ActionKind::Conflict)[0].path, "a.txt");
        assert_eq!(of_kind(&plan, ActionKind::Delete).len(), 1);
        assert_eq!(of_kind(&plan, ActionKind::Delete)[0].path, "b.txt");
    }

    #[test]
    fn two_way_without_base_independent_adds_conflict() {
        let source = manifest("src", &[("same-name.txt", "one")]);
        let dest = manifest("dst", &[("same-name.txt", "two")]);
        let plan = build_plan(&source, &dest, &BTreeMap::new());
        assert_eq!(of_kind(&plan, ActionKind::Conflict).len(), 1);
    }
}
