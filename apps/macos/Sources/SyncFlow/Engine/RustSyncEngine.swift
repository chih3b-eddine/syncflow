import Foundation
import SyncFlowEngine

// The sole SyncEngine conformance: the Rust engine (crates/sync-engine,
// single source of truth per ADR 0003) through its UniFFI Swift
// bindings (module SyncFlowEngine, statically linked via the
// SyncFlowEngineFFI XCFramework — see scripts/build-macos-engine.sh).
//
// This file is only a mapping layer: app value types <-> generated
// UniFFI types, progress listener, cancellation. It contains no sync
// logic of its own; planning, hashing, transfer, journal/checkpoint,
// duplicates, library recognition and conflict resolution all happen
// in Rust, identically to the Python CLI and the future Android app.
//
// Generated-type names collide with app type names (SyncEngine,
// SyncMode, SyncPlan, ...), so generated types are always qualified
// with the module name below.

/// Progress listener bridging Rust callbacks to the app closure.
/// Called on the thread running the sync; the app closure hops to the
/// main queue itself (see AppState).
private final class ProgressListener: SyncFlowEngine.SyncProgressListener {
    private let handler: @Sendable (SyncProgress) -> Void

    init(handler: @escaping @Sendable (SyncProgress) -> Void) {
        self.handler = handler
    }

    func onProgress(progress: SyncFlowEngine.SyncProgress) {
        handler(RustSyncEngine.mapProgress(progress))
    }
}

final class RustSyncEngine: SyncEngine {

    private let engine = SyncFlowEngine.SyncEngine()

    // MARK: - SyncEngine

    func plan(source: URL, destination: URL, mode: SyncMode) throws -> SyncPlan {
        let plan = try engine.planDirectories(
            sourceDir: source.path,
            destDir: destination.path,
            mode: Self.mapMode(mode),
            exclusions: [])
        return Self.mapPlan(plan)
    }

    func sync(source: URL,
              destination: URL,
              mode: SyncMode,
              selection: [String],
              progress: @escaping @Sendable (SyncProgress) -> Void,
              cancellation: CancellationToken) throws -> SyncRunResult {
        let handle = SyncFlowEngine.SyncCancelHandle()
        if cancellation.isCancelled {
            handle.cancel()
        }
        // UI cancellation forwards to the Rust handle, which stops the
        // run at the next file/chunk boundary. Pause/resume exist on
        // the handle but have no UI yet; wiring a pause button is a
        // matter of calling handle.pause()/resume() the same way.
        cancellation.onCancel = { handle.cancel() }
        defer { cancellation.onCancel = nil }

        let result = try engine.syncSelection(
            sourceDir: source.path,
            destDir: destination.path,
            mode: Self.mapMode(mode),
            exclusions: [],
            selection: selection,
            listener: ProgressListener(handler: progress),
            cancelHandle: handle)
        return Self.mapResult(result)
    }

    func scanDuplicates(folder: URL) throws -> DuplicateScan {
        let manifest = try engine.scanDirectory(root: folder.path)
        let duplicates = engine.findExactDuplicates(manifest: manifest)
            .map { group in
                DuplicateGroup(hash: group.hash,
                               size: Int64(group.size),
                               paths: group.paths)
            }
        let collisions = engine.findNameCollisions(manifest: manifest)
            .map { collision in
                NameCollision(name: collision.name,
                              paths: collision.paths,
                              hashes: collision.hashes)
            }
        return DuplicateScan(fileCount: manifest.entries.count,
                             duplicates: duplicates,
                             collisions: collisions)
    }

    func recognizeLibrary(at url: URL) -> LibraryInfo? {
        // Recognition is best-effort UI decoration (volume list): a
        // volume that cannot be read simply shows as not-a-library.
        guard let info = try? engine.recognizeLibrary(root: url.path) else {
            return nil
        }
        return Self.mapLibrary(info)
    }

    func resolveConflict(destinationRoot: URL,
                         conflictCopyPath: String,
                         choice: ConflictChoice) throws {
        // The Rust engine resolves within the destination tree, where
        // the conflict copy lives; the source side reconciles on the
        // next sync. Nothing is hard-deleted (versions/trash), and
        // the decision is recorded in the destination history.
        let relativeCopy = Self.relativePath(of: conflictCopyPath,
                                             under: destinationRoot.path)
        _ = try engine.resolveConflict(
            directory: destinationRoot.path,
            conflictCopy: relativeCopy,
            resolution: Self.mapChoice(choice))
    }

    // MARK: - Mapping (static for unit tests)

    static func mapMode(_ mode: SyncMode) -> SyncFlowEngine.SyncMode {
        switch mode {
        case .backup: return .backup
        case .mirror: return .mirror
        case .twoWay: return .twoWay
        }
    }

    static func mapMode(_ mode: SyncFlowEngine.SyncMode) -> SyncMode {
        switch mode {
        case .backup: return .backup
        case .mirror: return .mirror
        case .twoWay: return .twoWay
        }
    }

    static func mapChoice(_ choice: ConflictChoice) -> String {
        switch choice {
        case .keepBoth: return "keep-both"
        case .keepSource: return "keep-source"
        case .keepDestination: return "keep-destination"
        }
    }

    static func mapProgress(
        _ progress: SyncFlowEngine.SyncProgress) -> SyncProgress {
        SyncProgress(
            phase: progress.currentPath == nil ? "Finishing" : "Syncing",
            currentPath: progress.currentPath,
            completedActions: Int(progress.filesDone),
            totalActions: Int(progress.filesTotal),
            bytesTransferred: Int64(progress.bytesDone),
            totalBytes: Int64(progress.bytesTotal))
    }

    static func mapPlan(_ plan: SyncFlowEngine.SyncPlan) -> SyncPlan {
        SyncPlan(mode: mapMode(plan.mode),
                 sourceRoot: plan.sourceRoot,
                 destRoot: plan.destRoot,
                 actions: plan.actions.map(mapAction))
    }

    static func mapResult(
        _ result: SyncFlowEngine.SyncResult) -> SyncRunResult {
        SyncRunResult(
            transactionID: result.transactionId,
            mode: mapMode(result.mode),
            sourceRoot: result.sourceRoot,
            destRoot: result.destRoot,
            startedAt: parseDate(result.startedAt),
            finishedAt: parseDate(result.finishedAt),
            results: result.results.map(mapActionResult),
            cancelled: result.cancelled,
            checkpointUpdated: result.checkpointPath != nil && result.success,
            journalPath: result.journalPath,
            historyPath: result.historyPath)
    }

    static func mapLibrary(
        _ info: SyncFlowEngine.LibraryInfo) -> LibraryInfo {
        LibraryInfo(libraryID: info.libraryId,
                    name: info.name,
                    schemaVersion: Int(info.schemaVersion),
                    createdAt: info.createdAt,
                    rootPath: info.root)
    }

    private static func mapAction(
        _ action: SyncFlowEngine.PlanAction) -> PlanAction {
        PlanAction(kind: mapKind(action.kind),
                   path: action.path,
                   direction: action.direction.map(mapDirection),
                   reason: action.reason,
                   sourceEntry: action.sourceEntry.map(mapEntry),
                   destEntry: action.destEntry.map(mapEntry))
    }

    private static func mapActionResult(
        _ result: SyncFlowEngine.ActionResult) -> ActionResult {
        ActionResult(action: mapAction(result.action),
                     status: mapStatus(result.status),
                     detail: result.detail,
                     preservedPath: result.preservedPath,
                     conflictCopy: result.conflictCopy)
    }

    private static func mapEntry(
        _ entry: SyncFlowEngine.FileEntry) -> FileEntry {
        FileEntry(path: entry.path,
                  size: Int64(entry.size),
                  mtime: entry.mtime,
                  hash: entry.hash)
    }

    private static func mapKind(
        _ kind: SyncFlowEngine.ActionKind) -> PlanActionKind {
        switch kind {
        case .add: return .add
        case .update: return .update
        case .delete: return .delete
        case .unchanged: return .unchanged
        case .conflict: return .conflict
        }
    }

    private static func mapDirection(
        _ direction: SyncFlowEngine.Direction) -> PlanDirection {
        switch direction {
        case .sourceToDestination: return .sourceToDestination
        case .destinationToSource: return .destinationToSource
        case .deleteDestination: return .deleteDestination
        case .deleteSource: return .deleteSource
        }
    }

    private static func mapStatus(
        _ status: SyncFlowEngine.ActionStatus) -> ActionStatus {
        switch status {
        case .applied: return .applied
        case .unchanged: return .unchanged
        case .conflict: return .conflict
        case .failed: return .failed
        case .cancelled: return .cancelled
        }
    }

    private static func parseDate(_ value: String) -> Date {
        ISO8601DateFormatter().date(from: value) ?? Date()
    }

    /// Conflict copies are recorded as absolute paths in app history;
    /// the Rust resolver wants the path relative to the destination.
    /// Already-relative paths pass through unchanged.
    static func relativePath(of path: String, under root: String) -> String {
        let prefix = root.hasSuffix("/") ? root : root + "/"
        if path.hasPrefix(prefix) {
            return String(path.dropFirst(prefix.count))
        }
        return path
    }
}
