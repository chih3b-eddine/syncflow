import Foundation

// LocalSyncEngine: the Swift implementation of the SyncEngine boundary
// for local folders and directly attached volumes (including the
// portable SSD library). It is a faithful port of the tested Python
// reference engine (syncflow_engine/sync.py + transfer.py):
//
// - Writes are serialized: one file at a time, one transaction at a time.
// - Bytes land in a staging `.part` file with a JSON sidecar recording
//   which source content (size + hash) the partial bytes belong to. If
//   the process dies or the SSD is unplugged, the next run resumes from
//   the durable offset instead of restarting (plan §9).
// - Only after the completed `.part` file's SHA-256 matches the expected
//   source hash is it moved into place. A mismatch discards the partial
//   file; the destination keeps its previous content and the file is
//   never marked synced.
// - Overwritten files are preserved in `versions/`; deletions move to
//   `trash/`; conflicts keep both versions as a `.syncflow-conflict-`
//   copy beside the destination file. Nothing is silently discarded.
// - Every run writes a journal entry (started as `in_progress`, so a
//   crash or unplug leaves a recovery marker) and a history record,
//   including failed and cancelled runs.
// - The checkpoint manifest advances only on a fully successful run
//   (no failures, no unresolved conflicts, not cancelled). A failed file
//   is therefore never marked synced; it is simply re-planned next run,
//   where already-verified files show up as unchanged.

final class LocalSyncEngine: SyncEngine {

    /// 1 MiB; benchmark before finalizing (plan §16).
    var chunkSize: Int = 1024 * 1024

    private let fm = FileManager.default

    // MARK: - Library recognition & metadata layout

    /// Metadata directory name for a portable library (plan §6.2).
    static let libraryMetadataDirName = "SyncFlow"
    /// Metadata directory name for a plain (non-library) destination.
    static let plainMetadataDirName = ".syncflow"

    /// The library at `root` if one exists there, else nil. A portable
    /// library is a folder containing `SyncFlow/library.json`.
    static func libraryInfo(at root: URL) -> LibraryInfo? {
        let libraryJSON = root
            .appendingPathComponent(libraryMetadataDirName)
            .appendingPathComponent("library.json")
        guard FileManager.default.fileExists(atPath: libraryJSON.path),
              var info = try? JSONCoding.read(LibraryInfo.self,
                                              from: libraryJSON) else {
            return nil
        }
        info.rootPath = root.standardizedFileURL.path
        return info
    }

    static func isLibrary(at root: URL) -> Bool {
        libraryInfo(at: root) != nil
    }

    /// Where manifests/journal/history/versions/trash/staging live for a
    /// destination: the portable `SyncFlow/` directory for a library,
    /// `.syncflow/` inside a plain directory, so sync state travels with
    /// the data in both cases.
    static func metadataRoot(for root: URL) -> URL {
        let dirName = isLibrary(at: root)
            ? libraryMetadataDirName : plainMetadataDirName
        return root.appendingPathComponent(dirName)
    }

    // MARK: - Planning

    func plan(source: URL, destination: URL, mode: SyncMode) throws -> SyncPlan {
        let sourceRoot = source.standardizedFileURL
        let destRoot = destination.standardizedFileURL
        try validateRoots(source: sourceRoot, destination: destRoot)
        let checkpoint = loadCheckpoint(
            metadataRoot: Self.metadataRoot(for: destRoot),
            source: sourceRoot, destination: destRoot, mode: mode)
        // A destination that does not exist yet plans as empty.
        let destManifest: Manifest
        if isDirectory(destRoot) {
            destManifest = try Scanner.scan(root: destRoot)
        } else {
            destManifest = Manifest(root: destRoot.path,
                                    scannedAt: TimeFormat.iso(Date()))
        }
        return Planning.buildPlan(source: try Scanner.scan(root: sourceRoot),
                                  destination: destManifest,
                                  mode: mode,
                                  checkpoint: checkpoint ?? [:])
    }

    // MARK: - Execution

    func sync(source: URL,
              destination: URL,
              mode: SyncMode,
              progress: @escaping (SyncProgress) -> Void,
              cancellation: CancellationToken) throws -> SyncRunResult {
        let sourceRoot = source.standardizedFileURL
        let destRoot = destination.standardizedFileURL
        try validateRoots(source: sourceRoot, destination: destRoot)
        guard isDirectory(sourceRoot) else {
            throw SyncEngineError.notDirectory(sourceRoot.path)
        }
        try fm.createDirectory(at: destRoot, withIntermediateDirectories: true)

        let metadata = Self.metadataRoot(for: destRoot)
        for subdir in ["manifests/checkpoints", "history", "journal",
                       "versions", "trash", "staging"] {
            try fm.createDirectory(
                at: metadata.appendingPathComponent(subdir),
                withIntermediateDirectories: true)
        }

        progress(SyncProgress(phase: "Scanning", currentPath: nil,
                              completedActions: 0, totalActions: 0,
                              bytesTransferred: 0, totalBytes: 0))
        let checkpoint = loadCheckpoint(metadataRoot: metadata,
                                        source: sourceRoot,
                                        destination: destRoot, mode: mode)
        let plan = Planning.buildPlan(
            source: try Scanner.scan(root: sourceRoot),
            destination: try Scanner.scan(root: destRoot),
            mode: mode,
            checkpoint: checkpoint ?? [:])

        let transactionID = UUID().uuidString
        let startedAt = Date()
        let stamp = "\(TimeFormat.slug(startedAt))-\(transactionID.prefix(8).lowercased())"

        // Journal first, as in_progress: a crash or unplug from here on
        // leaves a recovery marker instead of silent partial state.
        let journalURL = metadata.appendingPathComponent("journal")
            .appendingPathComponent("\(stamp).json")
        var journal = JournalRecord(
            transactionID: transactionID, status: "in_progress", mode: mode,
            source: sourceRoot.path, destination: destRoot.path,
            startedAt: TimeFormat.iso(startedAt), finishedAt: nil,
            plannedActions: plan.changes, counts: nil,
            checkpointUpdated: false, historyRecord: nil)
        try JSONCoding.writeAtomic(journal, to: journalURL)

        let totalBytes = plan.bytesToTransfer
        var completedActions = 0
        var bytesTransferred: Int64 = 0
        var results: [ActionResult] = []
        var cancelled = false

        for action in plan.actions {
            if cancellation.isCancelled {
                cancelled = true
                if action.kind != .unchanged {
                    results.append(ActionResult(
                        action: action, status: .failed,
                        detail: "cancelled before this file was processed; "
                            + "it will be re-planned on the next run"))
                } else {
                    results.append(ActionResult(
                        action: action, status: .unchanged,
                        detail: action.reason))
                }
                completedActions += 1
                continue
            }
            progress(SyncProgress(
                phase: phaseName(for: action), currentPath: action.path,
                completedActions: completedActions,
                totalActions: plan.actions.count,
                bytesTransferred: bytesTransferred, totalBytes: totalBytes))
            let result = execute(action: action,
                                 sourceRoot: sourceRoot, destRoot: destRoot,
                                 metadata: metadata, stamp: stamp,
                                 cancellation: cancellation,
                                 onBytes: { delta in
                                     bytesTransferred += delta
                                     progress(SyncProgress(
                                         phase: "Transferring",
                                         currentPath: action.path,
                                         completedActions: completedActions,
                                         totalActions: plan.actions.count,
                                         bytesTransferred: bytesTransferred,
                                         totalBytes: totalBytes))
                                 })
            if cancellation.isCancelled && result.status == .failed {
                cancelled = true
            }
            results.append(result)
            completedActions += 1
        }

        let finishedAt = Date()
        var runResult = SyncRunResult(
            transactionID: transactionID, mode: mode,
            sourceRoot: sourceRoot.path, destRoot: destRoot.path,
            startedAt: startedAt, finishedAt: finishedAt, results: results,
            cancelled: cancelled, checkpointUpdated: false,
            journalPath: journalURL.path, historyPath: nil)

        // The checkpoint advances only on a fully successful run.
        if runResult.success {
            let checkpointURL = checkpointPath(metadataRoot: metadata,
                                               source: sourceRoot,
                                               destination: destRoot,
                                               mode: mode)
            let record = CheckpointRecord(
                schemaVersion: 1, mode: mode, source: sourceRoot.path,
                destination: destRoot.path, transactionID: transactionID,
                updatedAt: TimeFormat.iso(finishedAt),
                entries: Planning.checkpointEntries(plan: plan),
                hashAlgorithm: Hasher.algorithm)
            try JSONCoding.writeAtomic(record, to: checkpointURL)
            runResult.checkpointUpdated = true
        }

        let historyURL = metadata.appendingPathComponent("history")
            .appendingPathComponent("\(stamp).json")
        let history = HistoryFileRecord(
            transactionID: transactionID, mode: mode,
            source: sourceRoot.path, destination: destRoot.path,
            startedAt: TimeFormat.iso(startedAt),
            finishedAt: TimeFormat.iso(finishedAt),
            success: runResult.success, cancelled: cancelled,
            counts: countsDictionary(runResult),
            checkpointUpdated: runResult.checkpointUpdated,
            actions: results.filter { $0.kind != .unchanged })
        try JSONCoding.writeAtomic(history, to: historyURL)
        runResult.historyPath = historyURL.path

        journal.status = runResult.success
            ? "completed" : "completed_with_issues"
        journal.finishedAt = TimeFormat.iso(finishedAt)
        journal.counts = countsDictionary(runResult)
        journal.checkpointUpdated = runResult.checkpointUpdated
        journal.historyRecord = historyURL.path
        try JSONCoding.writeAtomic(journal, to: journalURL)

        progress(SyncProgress(
            phase: runResult.success ? "Done" : "Finished with issues",
            currentPath: nil, completedActions: plan.actions.count,
            totalActions: plan.actions.count,
            bytesTransferred: bytesTransferred, totalBytes: totalBytes))
        return runResult
    }

    // MARK: - Action execution

    private func execute(action: PlanAction,
                         sourceRoot: URL, destRoot: URL,
                         metadata: URL, stamp: String,
                         cancellation: CancellationToken,
                         onBytes: @escaping (Int64) -> Void) -> ActionResult {
        do {
            switch action.kind {
            case .unchanged:
                return ActionResult(action: action, status: .unchanged,
                                    detail: action.reason)
            case .conflict:
                return try executeConflict(action: action,
                                           sourceRoot: sourceRoot,
                                           destRoot: destRoot, stamp: stamp)
            case .delete:
                return try executeDelete(action: action,
                                         sourceRoot: sourceRoot,
                                         destRoot: destRoot,
                                         metadata: metadata, stamp: stamp)
            case .add, .update:
                return try executeTransfer(action: action,
                                           sourceRoot: sourceRoot,
                                           destRoot: destRoot,
                                           metadata: metadata, stamp: stamp,
                                           cancellation: cancellation,
                                           onBytes: onBytes)
            }
        } catch {
            // A per-file failure must not abort the whole run; it is
            // recorded, the checkpoint does not advance, and the file is
            // re-planned next run.
            return ActionResult(action: action, status: .failed,
                                detail: "\(error.localizedDescription)")
        }
    }

    private func executeTransfer(action: PlanAction,
                                 sourceRoot: URL, destRoot: URL,
                                 metadata: URL, stamp: String,
                                 cancellation: CancellationToken,
                                 onBytes: @escaping (Int64) -> Void) throws -> ActionResult {
        let senderRoot: URL
        let receiverRoot: URL
        let entry: FileEntry
        if action.direction == .destinationToSource {
            senderRoot = destRoot
            receiverRoot = sourceRoot
            guard let destEntry = action.destEntry else {
                throw SyncEngineError.pathEscapesRoot(action.path)
            }
            entry = destEntry
        } else {
            senderRoot = sourceRoot
            receiverRoot = destRoot
            guard let sourceEntry = action.sourceEntry else {
                throw SyncEngineError.pathEscapesRoot(action.path)
            }
            entry = sourceEntry
        }
        let senderPath = try resolve(root: senderRoot, relativePath: action.path)
        let receiverPath = try resolve(root: receiverRoot, relativePath: action.path)
        let (partPath, sidecarPath) = stagingPaths(
            stagingDir: metadata.appendingPathComponent("staging"),
            relativePath: action.path)

        let resumedFrom = try copyResumable(
            sourcePath: senderPath, partPath: partPath,
            sidecarPath: sidecarPath, relativePath: action.path,
            expectedSize: entry.size, expectedHash: entry.hash,
            cancellation: cancellation, onBytes: onBytes)

        var preserved: URL?
        if fm.fileExists(atPath: receiverPath.path) {
            // Verified replacement is ready; only now move the old copy
            // aside into versions/ — never silently discarded.
            preserved = try preserveFile(
                existingPath: receiverPath,
                preserveRoot: metadata.appendingPathComponent("versions")
                    .appendingPathComponent(stamp),
                relativePath: action.path)
        }
        try moveIntoPlace(partPath: partPath, targetPath: receiverPath)
        try? fm.removeItem(at: sidecarPath)
        let mtime = Date(timeIntervalSince1970: entry.mtime)
        try? fm.setAttributes([.modificationDate: mtime],
                              ofItemAtPath: receiverPath.path)

        var detail = "transferred and hash-verified"
        if resumedFrom > 0 {
            detail += "; resumed from byte \(resumedFrom)"
        }
        return ActionResult(action: action, status: .applied, detail: detail,
                            preservedPath: preserved?.path)
    }

    private func executeDelete(action: PlanAction,
                               sourceRoot: URL, destRoot: URL,
                               metadata: URL, stamp: String) throws -> ActionResult {
        let root = action.direction == .deleteSource ? sourceRoot : destRoot
        let target = try resolve(root: root, relativePath: action.path)
        guard fm.fileExists(atPath: target.path) else {
            return ActionResult(action: action, status: .applied,
                                detail: "already absent; nothing to delete")
        }
        let preserved = try preserveFile(
            existingPath: target,
            preserveRoot: metadata.appendingPathComponent("trash")
                .appendingPathComponent(stamp),
            relativePath: action.path)
        return ActionResult(action: action, status: .applied,
                            detail: "moved to trash (recoverable)",
                            preservedPath: preserved.path)
    }

    /// Preserve both versions and report the conflict as unresolved.
    private func executeConflict(action: PlanAction,
                                 sourceRoot: URL, destRoot: URL,
                                 stamp: String) throws -> ActionResult {
        if let sourceEntry = action.sourceEntry, action.destEntry != nil {
            // Keep the destination version in place; save the incoming
            // (source) version next to it under a clearly marked name.
            let conflictRel = Self.conflictRelativePath(
                for: action.path, stamp: stamp)
            let conflictPath = try resolve(root: destRoot,
                                           relativePath: conflictRel)
            try fm.createDirectory(
                at: conflictPath.deletingLastPathComponent(),
                withIntermediateDirectories: true)
            let sourcePath = try resolve(root: sourceRoot,
                                         relativePath: action.path)
            var uniqueConflictPath = conflictPath
            var attempt = 2
            while fm.fileExists(atPath: uniqueConflictPath.path) {
                let name = conflictPath.lastPathComponent as NSString
                let stem = name.deletingPathExtension
                let ext = name.pathExtension
                let uniqueName = ext.isEmpty
                    ? "\(stem)-\(attempt)" : "\(stem)-\(attempt).\(ext)"
                uniqueConflictPath = conflictPath
                    .deletingLastPathComponent()
                    .appendingPathComponent(uniqueName)
                attempt += 1
            }
            try fm.copyItem(at: sourcePath, to: uniqueConflictPath)
            let actual = try Hasher.hashFile(at: uniqueConflictPath)
            guard actual == sourceEntry.hash else {
                try? fm.removeItem(at: uniqueConflictPath)
                throw SyncEngineError.integrity(
                    path: action.path, expected: sourceEntry.hash,
                    actual: actual)
            }
            return ActionResult(
                action: action, status: .conflict,
                detail: "\(action.reason); destination version kept, "
                    + "source version saved as "
                    + "\(uniqueConflictPath.lastPathComponent) — resolve manually",
                conflictCopy: uniqueConflictPath.path)
        }
        // Delete-vs-modify: the surviving file is the only copy. Keep it.
        let survivor = action.sourceEntry != nil ? "source" : "destination"
        return ActionResult(
            action: action, status: .conflict,
            detail: "\(action.reason); \(survivor) version kept untouched "
                + "— resolve manually")
    }

    /// `Photos/cat.jpg` -> `Photos/cat.syncflow-conflict-<stamp>.jpg`
    static func conflictRelativePath(for relativePath: String,
                                     stamp: String) -> String {
        let nsPath = relativePath as NSString
        let directory = nsPath.deletingLastPathComponent
        let fileName = nsPath.lastPathComponent as NSString
        let stem = fileName.deletingPathExtension
        let ext = fileName.pathExtension
        let conflictName = ext.isEmpty
            ? "\(stem).syncflow-conflict-\(stamp)"
            : "\(stem).syncflow-conflict-\(stamp).\(ext)"
        return directory.isEmpty
            ? conflictName : "\(directory)/\(conflictName)"
    }

    // MARK: - Transfer primitives

    private func stagingPaths(stagingDir: URL,
                              relativePath: String) -> (part: URL, sidecar: URL) {
        let key = String(Hasher.hash(string: relativePath).prefix(16))
        let name = (relativePath as NSString).lastPathComponent
        let part = stagingDir.appendingPathComponent(
            "\(key)-\(name.isEmpty ? "file" : name).part")
        return (part, part.appendingPathExtension("json"))
    }

    /// Copy `sourcePath` into the staging `.part` file, resuming if a
    /// trustworthy partial exists. Returns the offset resumed from.
    /// Throws SyncEngineError.integrity if the completed content does not
    /// match `expectedHash`; the partial is discarded in that case.
    private func copyResumable(sourcePath: URL,
                               partPath: URL,
                               sidecarPath: URL,
                               relativePath: String,
                               expectedSize: Int64,
                               expectedHash: String,
                               cancellation: CancellationToken,
                               onBytes: @escaping (Int64) -> Void) throws -> Int64 {
        try fm.createDirectory(at: partPath.deletingLastPathComponent(),
                               withIntermediateDirectories: true)
        var offset = resumeOffset(partPath: partPath, sidecarPath: sidecarPath,
                                  relativePath: relativePath,
                                  expectedSize: expectedSize,
                                  expectedHash: expectedHash)
        let resumedFrom = offset
        try writeSidecar(sidecarPath: sidecarPath, relativePath: relativePath,
                         expectedSize: expectedSize, expectedHash: expectedHash,
                         bytesWritten: offset)
        if offset > 0 {
            onBytes(offset)
        }

        if !fm.fileExists(atPath: partPath.path) {
            fm.createFile(atPath: partPath.path, contents: nil)
        }
        let reader = try FileHandle(forReadingFrom: sourcePath)
        defer { try? reader.close() }
        let writer = try FileHandle(forWritingTo: partPath)
        defer { try? writer.close() }
        try reader.seek(toOffset: UInt64(offset))
        try writer.seek(toOffset: UInt64(offset))
        if offset == 0 {
            try writer.truncate(atOffset: 0)
        }

        while offset < expectedSize {
            if cancellation.isCancelled {
                // Leave .part + sidecar in place: the next run resumes.
                throw SyncCancellationError()
            }
            let remaining = expectedSize - offset
            let toRead = Int(min(Int64(chunkSize), remaining))
            guard let chunk = try reader.read(upToCount: toRead),
                  !chunk.isEmpty else {
                break // source shrank mid-copy; hash check will fail
            }
            try writer.write(contentsOf: chunk)
            try writer.synchronize()
            offset += Int64(chunk.count)
            onBytes(Int64(chunk.count))
            try writeSidecar(sidecarPath: sidecarPath,
                             relativePath: relativePath,
                             expectedSize: expectedSize,
                             expectedHash: expectedHash,
                             bytesWritten: offset)
        }
        try writer.close()
        try reader.close()

        let actualHash = try Hasher.hashFile(at: partPath)
        guard offset == expectedSize && actualHash == expectedHash else {
            try? fm.removeItem(at: partPath)
            try? fm.removeItem(at: sidecarPath)
            throw SyncEngineError.integrity(path: relativePath,
                                            expected: expectedHash,
                                            actual: actualHash)
        }
        return resumedFrom
    }

    private func resumeOffset(partPath: URL, sidecarPath: URL,
                              relativePath: String,
                              expectedSize: Int64,
                              expectedHash: String) -> Int64 {
        guard fm.fileExists(atPath: partPath.path),
              let sidecar = try? JSONCoding.read(StagingSidecar.self,
                                                 from: sidecarPath),
              sidecar.relativePath == relativePath,
              sidecar.sourceSize == expectedSize,
              sidecar.sourceHash == expectedHash,
              let attributes = try? fm.attributesOfItem(atPath: partPath.path),
              let size = attributes[.size] as? NSNumber else {
            return 0
        }
        let offset = size.int64Value
        return offset <= expectedSize ? offset : 0
    }

    private func writeSidecar(sidecarPath: URL, relativePath: String,
                              expectedSize: Int64, expectedHash: String,
                              bytesWritten: Int64) throws {
        let sidecar = StagingSidecar(
            relativePath: relativePath, sourceSize: expectedSize,
            sourceHash: expectedHash, bytesWritten: bytesWritten,
            updatedAt: TimeFormat.iso(Date()))
        try JSONCoding.writeAtomic(sidecar, to: sidecarPath)
    }

    /// Move a verified `.part` file onto its destination. Same-volume
    /// moves are atomic renames; cross-volume (e.g. two-way sync writing
    /// back to the source device) copies into the target directory first,
    /// then renames within it, so the target path never holds a partial
    /// file.
    func moveIntoPlace(partPath: URL, targetPath: URL) throws {
        try fm.createDirectory(at: targetPath.deletingLastPathComponent(),
                               withIntermediateDirectories: true)
        do {
            try fm.moveItem(at: partPath, to: targetPath)
            return
        } catch {
            // Fall through to copy-then-rename (different volume, or the
            // target reappeared). If the target now exists, preserve the
            // caller's invariant by failing loudly instead of clobbering.
            if fm.fileExists(atPath: targetPath.path) {
                throw error
            }
        }
        let tmp = targetPath.deletingLastPathComponent()
            .appendingPathComponent(
                ".\(targetPath.lastPathComponent).syncflow-tmp-\(UUID().uuidString.prefix(8).lowercased())")
        do {
            try fm.copyItem(at: partPath, to: tmp)
            let handle = try FileHandle(forWritingTo: tmp)
            try handle.synchronize()
            try handle.close()
            try fm.moveItem(at: tmp, to: targetPath)
        } catch {
            try? fm.removeItem(at: tmp)
            throw error
        }
        try? fm.removeItem(at: partPath)
    }

    /// Move `existingPath` under `preserveRoot` keeping its relative path.
    /// Used for overwritten files (versions/) and deletions (trash/):
    /// SyncFlow never silently discards user data (plan §4, §10, §11).
    @discardableResult
    func preserveFile(existingPath: URL, preserveRoot: URL,
                      relativePath: String) throws -> URL {
        var destination = preserveRoot.appendingPathComponent(relativePath)
        try fm.createDirectory(at: destination.deletingLastPathComponent(),
                               withIntermediateDirectories: true)
        if fm.fileExists(atPath: destination.path) {
            let name = destination.lastPathComponent as NSString
            let stem = name.deletingPathExtension
            let ext = name.pathExtension
            let suffix = UUID().uuidString.prefix(6).lowercased()
            let uniqueName = ext.isEmpty
                ? "\(stem)-\(suffix)" : "\(stem)-\(suffix).\(ext)"
            destination = destination.deletingLastPathComponent()
                .appendingPathComponent(uniqueName)
        }
        try fm.moveItem(at: existingPath, to: destination)
        return destination
    }

    // MARK: - Checkpoint & records

    private func checkpointPath(metadataRoot: URL, source: URL,
                                destination: URL, mode: SyncMode) -> URL {
        let key = String(Hasher.hash(
            string: "\(source.path)|\(destination.path)|\(mode.rawValue)")
            .prefix(32))
        return metadataRoot.appendingPathComponent("manifests/checkpoints")
            .appendingPathComponent("\(key).json")
    }

    private func loadCheckpoint(metadataRoot: URL, source: URL,
                                destination: URL,
                                mode: SyncMode) -> [String: FileEntry]? {
        let path = checkpointPath(metadataRoot: metadataRoot, source: source,
                                  destination: destination, mode: mode)
        guard fm.fileExists(atPath: path.path),
              let record = try? JSONCoding.read(CheckpointRecord.self,
                                                from: path),
              record.hashAlgorithm == Hasher.algorithm else {
            // Missing, unreadable, or written with a different hash
            // algorithm (e.g. the Python prototype's blake2b-256):
            // ignore it and re-plan from scratch rather than compare
            // hashes across algorithms.
            return nil
        }
        return record.entries
    }

    private func countsDictionary(_ result: SyncRunResult) -> [String: Int] {
        [
            "applied": result.count(of: .applied),
            "unchanged": result.count(of: .unchanged),
            "conflict": result.count(of: .conflict),
            "failed": result.count(of: .failed)
        ]
    }

    // MARK: - Helpers

    private func validateRoots(source: URL, destination: URL) throws {
        if source.path == destination.path {
            throw SyncEngineError.sameDirectory
        }
        if Self.isPath(destination.path, inside: source.path)
            || Self.isPath(source.path, inside: destination.path) {
            throw SyncEngineError.nestedDirectories(
                source: source.path, destination: destination.path)
        }
    }

    /// Resolve a manifest-relative path, refusing to escape the root.
    func resolve(root: URL, relativePath: String) throws -> URL {
        let candidate = root.appendingPathComponent(relativePath)
            .standardizedFileURL
        guard candidate.path == root.path
            || Self.isPath(candidate.path, inside: root.path) else {
            throw SyncEngineError.pathEscapesRoot(relativePath)
        }
        return candidate
    }

    /// True if `path` is strictly inside directory `root` (root "/" safe).
    static func isPath(_ path: String, inside root: String) -> Bool {
        let prefix = root == "/" ? "/" : root + "/"
        return path.hasPrefix(prefix) && path != root
    }

    private func isDirectory(_ url: URL) -> Bool {
        var isDir: ObjCBool = false
        return fm.fileExists(atPath: url.path, isDirectory: &isDir)
            && isDir.boolValue
    }

    private func phaseName(for action: PlanAction) -> String {
        switch action.kind {
        case .add, .update: return "Transferring"
        case .delete: return "Moving to trash"
        case .conflict: return "Preserving conflict"
        case .unchanged: return "Checking"
        }
    }
}

// MARK: - On-disk record shapes (snake_case JSON, shared with other clients)

private struct CheckpointRecord: Codable {
    var schemaVersion: Int
    var mode: SyncMode
    var source: String
    var destination: String
    var transactionID: String
    var updatedAt: String
    var entries: [String: FileEntry]
    var hashAlgorithm: String?

    enum CodingKeys: String, CodingKey {
        case schemaVersion = "schema_version"
        case mode, source, destination
        case transactionID = "transaction_id"
        case updatedAt = "updated_at"
        case entries
        case hashAlgorithm = "hash_algorithm"
    }
}

private struct JournalRecord: Codable {
    var transactionID: String
    var status: String
    var mode: SyncMode
    var source: String
    var destination: String
    var startedAt: String
    var finishedAt: String?
    var plannedActions: [PlanAction]
    var counts: [String: Int]?
    var checkpointUpdated: Bool
    var historyRecord: String?

    enum CodingKeys: String, CodingKey {
        case transactionID = "transaction_id"
        case status, mode, source, destination
        case startedAt = "started_at"
        case finishedAt = "finished_at"
        case plannedActions = "planned_actions"
        case counts
        case checkpointUpdated = "checkpoint_updated"
        case historyRecord = "history_record"
    }
}

private struct HistoryFileRecord: Codable {
    var transactionID: String
    var mode: SyncMode
    var source: String
    var destination: String
    var startedAt: String
    var finishedAt: String
    var success: Bool
    var cancelled: Bool
    var counts: [String: Int]
    var checkpointUpdated: Bool
    var actions: [ActionResult]

    enum CodingKeys: String, CodingKey {
        case transactionID = "transaction_id"
        case mode, source, destination
        case startedAt = "started_at"
        case finishedAt = "finished_at"
        case success, cancelled, counts
        case checkpointUpdated = "checkpoint_updated"
        case actions
    }
}

private struct StagingSidecar: Codable {
    var relativePath: String
    var sourceSize: Int64
    var sourceHash: String
    var bytesWritten: Int64
    var updatedAt: String

    enum CodingKeys: String, CodingKey {
        case relativePath = "relative_path"
        case sourceSize = "source_size"
        case sourceHash = "source_hash"
        case bytesWritten = "bytes_written"
        case updatedAt = "updated_at"
    }
}

/// The error thrown inside a transfer when the user cancels. The partial
/// `.part` + sidecar stay in staging so the next run resumes; the action
/// is recorded as failed with a cancellation detail.
struct SyncCancellationError: Error, LocalizedError {
    var errorDescription: String? {
        "cancelled during transfer; partial file kept in staging for resume"
    }
}
