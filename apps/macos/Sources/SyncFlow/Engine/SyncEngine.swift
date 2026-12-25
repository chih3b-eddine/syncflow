import Foundation

// The sync-engine boundary.
//
// The shared synchronization engine is Rust (crates/sync-engine, the
// single source of truth, ADR 0003), exposed to Swift and Kotlin
// through UniFFI. This protocol is that boundary in Swift: the UI and
// stores depend only on `SyncEngine` and the value types in
// EngineModels.swift, never on an implementation. The sole
// implementation is `RustSyncEngine`, a thin mapping layer over the
// UniFFI bindings; there is no Swift sync logic. Network/USB
// connection adapters (§5.2, §8) plug in behind the same surface and
// must not invent separate sync semantics.
//
// Contract every implementation must keep (plan §3.4, §4, §9):
// - A file is recorded as synced only after hash verification.
// - Nothing is silently discarded: overwrites go to versions/, deletions
//   to trash/, conflicts preserve both versions.
// - The checkpoint advances only on a fully successful run.
// - Every run leaves a journal + history record, including failed and
//   cancelled runs — failures are visible, never hidden.

/// Thread-safe cancellation flag shared between UI and a running sync.
/// Cancellation is cooperative: it is checked between actions and
/// between transfer chunks, so a file is never left half-renamed.
final class CancellationToken {
    private let lock = NSLock()
    private var cancelled = false

    /// Set by the engine for the duration of a run so UI cancellation
    /// forwards into the Rust cancel handle immediately, not only at
    /// the next progress callback.
    var onCancel: (() -> Void)?

    func cancel() {
        lock.lock()
        cancelled = true
        let handler = onCancel
        lock.unlock()
        handler?()
    }

    var isCancelled: Bool {
        lock.lock()
        defer { lock.unlock() }
        return cancelled
    }
}

/// Progress snapshot emitted during a sync run. Delivered on the engine's
/// background queue; the UI layer is responsible for hopping to main.
struct SyncProgress: Equatable, Sendable {
    var phase: String
    var currentPath: String?
    var completedActions: Int
    var totalActions: Int
    var bytesTransferred: Int64
    var totalBytes: Int64

    var fraction: Double {
        if totalBytes > 0 {
            return min(1.0, Double(bytesTransferred) / Double(totalBytes))
        }
        if totalActions > 0 {
            return Double(completedActions) / Double(totalActions)
        }
        return 1.0
    }

    static let idle = SyncProgress(
        phase: "Idle", currentPath: nil, completedActions: 0,
        totalActions: 0, bytesTransferred: 0, totalBytes: 0)
}

enum SyncEngineError: Error, LocalizedError {
    case notDirectory(String)
    case sameDirectory
    case nestedDirectories(source: String, destination: String)
    case integrity(path: String, expected: String, actual: String)
    case pathEscapesRoot(String)

    var errorDescription: String? {
        switch self {
        case .notDirectory(let path):
            return "Not a directory: \(path)"
        case .sameDirectory:
            return "Source and destination are the same directory."
        case .nestedDirectories(let source, let destination):
            return "Source and destination must not be nested inside "
                + "each other (\(source) vs \(destination))."
        case .integrity(let path, let expected, let actual):
            return "Hash verification failed for \(path): expected "
                + "\(expected), got \(actual). Partial file discarded; "
                + "destination left untouched."
        case .pathEscapesRoot(let path):
            return "Path escapes endpoint root: \(path)"
        }
    }
}

protocol SyncEngine {
    /// Dry-run: scan both sides and classify, without modifying anything.
    /// A destination that does not exist yet plans as empty.
    func plan(source: URL, destination: URL, mode: SyncMode) throws -> SyncPlan

    /// Execute a sync between two local directories and return the result.
    ///
    /// The destination directory is created if it does not exist. Sync
    /// state (checkpoint, journal, history, versions, trash, staging)
    /// lives in the destination's metadata root: `SyncFlow/` for a
    /// portable library, `.syncflow/` for a plain directory.
    ///
    /// Per-file failures and cancellation are reported inside the result
    /// rather than thrown, so the run is always recorded in history.
    /// Throws only for setup errors (bad roots, unreadable source).
    ///
    /// A non-empty `selection` of paths relative to `source` limits the
    /// run to those files and folders.
    func sync(source: URL,
              destination: URL,
              mode: SyncMode,
              selection: [String],
              progress: @escaping @Sendable (SyncProgress) -> Void,
              cancellation: CancellationToken) throws -> SyncRunResult

    /// Scan a folder for exact duplicates and name collisions.
    func scanDuplicates(folder: URL) throws -> DuplicateScan

    /// Recognize a portable SyncFlow library at a volume/folder root,
    /// or nil if it is not one (or cannot be read).
    func recognizeLibrary(at url: URL) -> LibraryInfo?

    /// Resolve a conflict copy inside the destination tree. Nothing
    /// is hard-deleted; the decision is recorded in history.
    func resolveConflict(destinationRoot: URL,
                         conflictCopyPath: String,
                         choice: ConflictChoice) throws
}

extension SyncEngine {
    /// Sync everything under `source`.
    func sync(source: URL, destination: URL, mode: SyncMode,
              progress: @escaping @Sendable (SyncProgress) -> Void,
              cancellation: CancellationToken) throws -> SyncRunResult {
        try sync(source: source, destination: destination, mode: mode,
                 selection: [], progress: progress,
                 cancellation: cancellation)
    }

    /// Convenience for callers that do not need progress/cancellation.
    func sync(source: URL, destination: URL,
              mode: SyncMode) throws -> SyncRunResult {
        try sync(source: source, destination: destination, mode: mode,
                 progress: { _ in }, cancellation: CancellationToken())
    }
}
