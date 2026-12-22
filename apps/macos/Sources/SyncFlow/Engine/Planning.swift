import Foundation

// Sync planning: classify every path before touching anything.
//
// Planning is a pure function of (source manifest, destination manifest,
// mode, last checkpoint). The checkpoint is the manifest of the last
// *verified* successful sync for the relationship; it is what lets two-way
// mode tell "changed on one side" apart from "changed on both sides"
// (a conflict).
//
// Mode semantics (plan §4), mirroring syncflow_engine/planning.py:
//
// - Backup (send-only): source wins; a destination-only file is kept,
//   never deleted, even if it disappeared from the source.
// - Mirror: destination reflects source; destination-only files are
//   deleted (execution moves them to trash, never hard-deletes).
// - Two-way: changes flow both directions; deletions propagate; a path
//   changed on both sides since the checkpoint — or deleted on one side
//   and modified on the other — is a conflict, never silently resolved.

enum Planning {

    /// Classify every path in source/destination/checkpoint for `mode`.
    static func buildPlan(source: Manifest,
                          destination: Manifest,
                          mode: SyncMode,
                          checkpoint: [String: FileEntry] = [:]) -> SyncPlan {
        var actions: [PlanAction] = []
        let paths = Set(source.entries.keys)
            .union(destination.entries.keys)
            .union(checkpoint.keys)
            .sorted()
        for path in paths {
            let src = source.entries[path]
            let dst = destination.entries[path]
            let base = checkpoint[path]
            let action: PlanAction?
            switch mode {
            case .backup:
                action = planBackup(path: path, src: src, dst: dst)
            case .mirror:
                action = planMirror(path: path, src: src, dst: dst)
            case .twoWay:
                action = planTwoWay(path: path, src: src, dst: dst, base: base)
            }
            if let action = action {
                actions.append(action)
            }
        }
        return SyncPlan(mode: mode,
                        sourceRoot: source.root,
                        destRoot: destination.root,
                        actions: actions)
    }

    /// The agreed state after a fully successful run, for the checkpoint.
    ///
    /// Destination-only files kept by backup mode and paths deleted on
    /// both sides have no direction and are not part of the agreed state.
    static func checkpointEntries(plan: SyncPlan) -> [String: FileEntry] {
        var entries: [String: FileEntry] = [:]
        for action in plan.actions {
            if action.kind == .delete || action.direction == nil {
                continue
            }
            let winner = action.direction == .destinationToSource
                ? action.destEntry : action.sourceEntry
            if let winner = winner {
                entries[action.path] = winner
            }
        }
        return entries
    }

    // MARK: - Per-mode classification

    private static func planBackup(path: String,
                                   src: FileEntry?,
                                   dst: FileEntry?) -> PlanAction? {
        if let src = src, dst == nil {
            return PlanAction(kind: .add, path: path,
                              direction: .sourceToDestination,
                              reason: "new in source",
                              sourceEntry: src, destEntry: dst)
        }
        if let src = src, let dst = dst {
            if src.hash == dst.hash {
                return PlanAction(kind: .unchanged, path: path,
                                  direction: .sourceToDestination,
                                  reason: "identical",
                                  sourceEntry: src, destEntry: dst)
            }
            return PlanAction(
                kind: .update, path: path,
                direction: .sourceToDestination,
                reason: "source differs; overwritten destination copy is preserved in versions",
                sourceEntry: src, destEntry: dst)
        }
        if dst != nil {
            // The defining backup rule: deletions never propagate.
            return PlanAction(
                kind: .unchanged, path: path, direction: nil,
                reason: "destination-only; backup mode never deletes destination copies",
                sourceEntry: src, destEntry: dst)
        }
        return nil
    }

    private static func planMirror(path: String,
                                   src: FileEntry?,
                                   dst: FileEntry?) -> PlanAction? {
        if let src = src, dst == nil {
            return PlanAction(kind: .add, path: path,
                              direction: .sourceToDestination,
                              reason: "new in source",
                              sourceEntry: src, destEntry: dst)
        }
        if let src = src, let dst = dst {
            if src.hash == dst.hash {
                return PlanAction(kind: .unchanged, path: path,
                                  direction: .sourceToDestination,
                                  reason: "identical",
                                  sourceEntry: src, destEntry: dst)
            }
            return PlanAction(
                kind: .update, path: path,
                direction: .sourceToDestination,
                reason: "source differs; overwritten destination copy is preserved in versions",
                sourceEntry: src, destEntry: dst)
        }
        if dst != nil {
            return PlanAction(
                kind: .delete, path: path, direction: .deleteDestination,
                reason: "not in source; mirror removes it from destination (moved to trash)",
                sourceEntry: src, destEntry: dst)
        }
        return nil
    }

    private static func planTwoWay(path: String,
                                   src: FileEntry?,
                                   dst: FileEntry?,
                                   base: FileEntry?) -> PlanAction? {
        if let src = src, let dst = dst {
            if src.hash == dst.hash {
                return PlanAction(kind: .unchanged, path: path,
                                  direction: .sourceToDestination,
                                  reason: "identical",
                                  sourceEntry: src, destEntry: dst)
            }
            if let base = base, src.hash == base.hash {
                return PlanAction(
                    kind: .update, path: path,
                    direction: .destinationToSource,
                    reason: "changed on destination only since checkpoint",
                    sourceEntry: src, destEntry: dst)
            }
            if let base = base, dst.hash == base.hash {
                return PlanAction(
                    kind: .update, path: path,
                    direction: .sourceToDestination,
                    reason: "changed on source only since checkpoint",
                    sourceEntry: src, destEntry: dst)
            }
            let reason = base != nil
                ? "changed on both sides since checkpoint"
                : "added independently on both sides with different content"
            return PlanAction(kind: .conflict, path: path, direction: nil,
                              reason: reason,
                              sourceEntry: src, destEntry: dst)
        }
        if let src = src, dst == nil {
            guard let base = base else {
                return PlanAction(kind: .add, path: path,
                                  direction: .sourceToDestination,
                                  reason: "new in source",
                                  sourceEntry: src, destEntry: dst)
            }
            if src.hash == base.hash {
                return PlanAction(
                    kind: .delete, path: path, direction: .deleteSource,
                    reason: "deleted on destination since checkpoint; propagating deletion (moved to trash)",
                    sourceEntry: src, destEntry: dst)
            }
            return PlanAction(
                kind: .conflict, path: path, direction: nil,
                reason: "deleted on destination but modified on source since checkpoint",
                sourceEntry: src, destEntry: dst)
        }
        if let dst = dst, src == nil {
            guard let base = base else {
                return PlanAction(kind: .add, path: path,
                                  direction: .destinationToSource,
                                  reason: "new in destination",
                                  sourceEntry: src, destEntry: dst)
            }
            if dst.hash == base.hash {
                return PlanAction(
                    kind: .delete, path: path, direction: .deleteDestination,
                    reason: "deleted on source since checkpoint; propagating deletion (moved to trash)",
                    sourceEntry: src, destEntry: dst)
            }
            return PlanAction(
                kind: .conflict, path: path, direction: nil,
                reason: "deleted on source but modified on destination since checkpoint",
                sourceEntry: src, destEntry: dst)
        }
        // In checkpoint only: deleted on both sides. Nothing to do; the
        // path simply drops out of the next checkpoint.
        return PlanAction(kind: .unchanged, path: path, direction: nil,
                          reason: "deleted on both sides",
                          sourceEntry: src, destEntry: dst)
    }
}
