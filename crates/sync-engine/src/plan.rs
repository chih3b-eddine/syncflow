//! Classifies every path before anything is touched.
//! The checkpoint (state after the last good sync) tells one-sided changes from conflicts.

use std::collections::{BTreeMap, BTreeSet};

use crate::model::{ActionKind, Direction, FileEntry, Manifest, PlanAction, SyncMode, SyncPlan};

/// Classify every path in source/destination/checkpoint for `mode`.
pub fn build_plan(
    source: &Manifest,
    destination: &Manifest,
    mode: SyncMode,
    checkpoint: Option<&BTreeMap<String, FileEntry>>,
) -> SyncPlan {
    let empty: BTreeMap<String, FileEntry> = BTreeMap::new();
    let checkpoint = checkpoint.unwrap_or(&empty);

    let mut paths: BTreeSet<String> = BTreeSet::new();
    paths.extend(source.entries.keys().cloned());
    paths.extend(destination.entries.keys().cloned());
    paths.extend(checkpoint.keys().cloned());

    let mut actions: Vec<PlanAction> = Vec::new();
    for path in &paths {
        let src = source.entries.get(path);
        let dst = destination.entries.get(path);
        let base = checkpoint.get(path);
        let action = match mode {
            SyncMode::Backup => plan_backup(path, src, dst),
            SyncMode::Mirror => plan_mirror(path, src, dst),
            SyncMode::TwoWay => plan_two_way(path, src, dst, base),
        };
        if let Some(action) = action {
            actions.push(action);
        }
    }

    SyncPlan {
        mode,
        source_root: source.root.clone(),
        dest_root: destination.root.clone(),
        actions,
    }
}

/// Pair deletions with additions of the same content: `(old_path, new_path)` renames.
/// Empty files are only paired when the name changed in letter case alone.
pub fn detect_renames(plan: &SyncPlan) -> Vec<(String, String)> {
    let mut used: BTreeSet<&str> = BTreeSet::new();
    let mut renames = Vec::new();
    for removed in &plan.actions {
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
        let added = plan.actions.iter().find(|candidate| {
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

fn action(
    kind: ActionKind,
    path: &str,
    direction: Option<Direction>,
    reason: &str,
    src: Option<&FileEntry>,
    dst: Option<&FileEntry>,
) -> PlanAction {
    PlanAction::new(
        kind,
        path.to_string(),
        direction,
        reason,
        src.cloned(),
        dst.cloned(),
    )
}

fn plan_backup(path: &str, src: Option<&FileEntry>, dst: Option<&FileEntry>) -> Option<PlanAction> {
    match (src, dst) {
        (Some(_), None) => Some(action(
            ActionKind::Add,
            path,
            Some(Direction::SourceToDestination),
            "new in source",
            src,
            dst,
        )),
        (Some(src_entry), Some(dst_entry)) => {
            if src_entry.hash == dst_entry.hash {
                Some(action(
                    ActionKind::Unchanged,
                    path,
                    Some(Direction::SourceToDestination),
                    "identical",
                    src,
                    dst,
                ))
            } else {
                Some(action(
                    ActionKind::Update,
                    path,
                    Some(Direction::SourceToDestination),
                    "source differs; overwritten destination copy is preserved in versions",
                    src,
                    dst,
                ))
            }
        }
        (None, Some(_)) => {
            // The defining backup rule: deletions never propagate.
            Some(action(
                ActionKind::Unchanged,
                path,
                None,
                "destination-only; backup mode never deletes destination copies",
                src,
                dst,
            ))
        }
        // Checkpoint-only path: backup has nothing to say about it.
        (None, None) => None,
    }
}

fn plan_mirror(path: &str, src: Option<&FileEntry>, dst: Option<&FileEntry>) -> Option<PlanAction> {
    match (src, dst) {
        (Some(_), None) => Some(action(
            ActionKind::Add,
            path,
            Some(Direction::SourceToDestination),
            "new in source",
            src,
            dst,
        )),
        (Some(src_entry), Some(dst_entry)) => {
            if src_entry.hash == dst_entry.hash {
                Some(action(
                    ActionKind::Unchanged,
                    path,
                    Some(Direction::SourceToDestination),
                    "identical",
                    src,
                    dst,
                ))
            } else {
                Some(action(
                    ActionKind::Update,
                    path,
                    Some(Direction::SourceToDestination),
                    "source differs; overwritten destination copy is preserved in versions",
                    src,
                    dst,
                ))
            }
        }
        (None, Some(_)) => Some(action(
            ActionKind::Delete,
            path,
            Some(Direction::DeleteDestination),
            "not in source; mirror removes it from destination (moved to trash)",
            src,
            dst,
        )),
        (None, None) => None,
    }
}

fn plan_two_way(
    path: &str,
    src: Option<&FileEntry>,
    dst: Option<&FileEntry>,
    base: Option<&FileEntry>,
) -> Option<PlanAction> {
    match (src, dst) {
        (Some(src_entry), Some(dst_entry)) => {
            if src_entry.hash == dst_entry.hash {
                return Some(action(
                    ActionKind::Unchanged,
                    path,
                    Some(Direction::SourceToDestination),
                    "identical",
                    src,
                    dst,
                ));
            }
            if let Some(base_entry) = base {
                if src_entry.hash == base_entry.hash {
                    return Some(action(
                        ActionKind::Update,
                        path,
                        Some(Direction::DestinationToSource),
                        "changed on destination only since checkpoint",
                        src,
                        dst,
                    ));
                }
                if dst_entry.hash == base_entry.hash {
                    return Some(action(
                        ActionKind::Update,
                        path,
                        Some(Direction::SourceToDestination),
                        "changed on source only since checkpoint",
                        src,
                        dst,
                    ));
                }
            }
            let reason = if base.is_some() {
                "changed on both sides since checkpoint"
            } else {
                "added independently on both sides with different content"
            };
            Some(action(ActionKind::Conflict, path, None, reason, src, dst))
        }
        (Some(src_entry), None) => match base {
            None => Some(action(
                ActionKind::Add,
                path,
                Some(Direction::SourceToDestination),
                "new in source",
                src,
                dst,
            )),
            Some(base_entry) if src_entry.hash == base_entry.hash => Some(action(
                ActionKind::Delete,
                path,
                Some(Direction::DeleteSource),
                "deleted on destination since checkpoint; propagating deletion (moved to trash)",
                src,
                dst,
            )),
            Some(_) => Some(action(
                ActionKind::Conflict,
                path,
                None,
                "deleted on destination but modified on source since checkpoint",
                src,
                dst,
            )),
        },
        (None, Some(dst_entry)) => match base {
            None => Some(action(
                ActionKind::Add,
                path,
                Some(Direction::DestinationToSource),
                "new in destination",
                src,
                dst,
            )),
            Some(base_entry) if dst_entry.hash == base_entry.hash => Some(action(
                ActionKind::Delete,
                path,
                Some(Direction::DeleteDestination),
                "deleted on source since checkpoint; propagating deletion (moved to trash)",
                src,
                dst,
            )),
            Some(_) => Some(action(
                ActionKind::Conflict,
                path,
                None,
                "deleted on source but modified on destination since checkpoint",
                src,
                dst,
            )),
        },
        // In checkpoint only: deleted on both sides. Nothing to do; the
        // path simply drops out of the next checkpoint.
        (None, None) => Some(action(
            ActionKind::Unchanged,
            path,
            None,
            "deleted on both sides",
            src,
            dst,
        )),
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

    fn checkpoint(files: &[(&str, &str)]) -> BTreeMap<String, FileEntry> {
        manifest("checkpoint", files).entries
    }

    #[test]
    fn backup_never_plans_deletion() {
        let source = manifest("src", &[("kept.txt", "a")]);
        let dest = manifest("dst", &[("kept.txt", "a"), ("gone-from-source.txt", "b")]);
        let plan = build_plan(&source, &dest, SyncMode::Backup, None);
        assert!(plan.deletions().is_empty());
        let dest_only = plan
            .actions
            .iter()
            .find(|a| a.path == "gone-from-source.txt")
            .unwrap();
        assert_eq!(dest_only.kind, ActionKind::Unchanged);
        assert_eq!(dest_only.direction, None);
    }

    #[test]
    fn mirror_plans_delete_to_trash() {
        let source = manifest("src", &[]);
        let dest = manifest("dst", &[("extra.txt", "b")]);
        let plan = build_plan(&source, &dest, SyncMode::Mirror, None);
        assert_eq!(plan.deletions().len(), 1);
        assert_eq!(
            plan.deletions()[0].direction,
            Some(Direction::DeleteDestination)
        );
    }

    #[test]
    fn two_way_both_changed_is_conflict() {
        let source = manifest("src", &[("doc.txt", "src-hash")]);
        let dest = manifest("dst", &[("doc.txt", "dst-hash")]);
        let base = checkpoint(&[("doc.txt", "base-hash")]);
        let plan = build_plan(&source, &dest, SyncMode::TwoWay, Some(&base));
        assert_eq!(plan.conflicts().len(), 1);
        assert_eq!(plan.conflicts()[0].direction, None);
    }

    #[test]
    fn two_way_one_side_changed_flows_from_changed_side() {
        let source = manifest("src", &[("doc.txt", "base-hash")]);
        let dest = manifest("dst", &[("doc.txt", "new-hash")]);
        let base = checkpoint(&[("doc.txt", "base-hash")]);
        let plan = build_plan(&source, &dest, SyncMode::TwoWay, Some(&base));
        assert_eq!(plan.actions.len(), 1);
        assert_eq!(plan.actions[0].kind, ActionKind::Update);
        assert_eq!(
            plan.actions[0].direction,
            Some(Direction::DestinationToSource)
        );
    }

    #[test]
    fn two_way_delete_vs_modify_is_conflict_but_plain_delete_propagates() {
        let base = checkpoint(&[("a.txt", "base"), ("b.txt", "base")]);
        // a.txt: deleted on source, modified on destination -> conflict.
        // b.txt: deleted on source, untouched on destination -> delete.
        let source = manifest("src", &[]);
        let dest = manifest("dst", &[("a.txt", "modified"), ("b.txt", "base")]);
        let plan = build_plan(&source, &dest, SyncMode::TwoWay, Some(&base));
        assert_eq!(plan.conflicts().len(), 1);
        assert_eq!(plan.conflicts()[0].path, "a.txt");
        assert_eq!(plan.deletions().len(), 1);
        assert_eq!(plan.deletions()[0].path, "b.txt");
    }

    #[test]
    fn two_way_without_checkpoint_independent_adds_conflict() {
        let source = manifest("src", &[("same-name.txt", "one")]);
        let dest = manifest("dst", &[("same-name.txt", "two")]);
        let plan = build_plan(&source, &dest, SyncMode::TwoWay, None);
        assert_eq!(plan.conflicts().len(), 1);
    }
}
