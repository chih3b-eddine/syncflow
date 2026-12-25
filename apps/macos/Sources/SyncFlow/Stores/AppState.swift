import Combine
import Foundation

// Central app state: relationships, devices, folders, history, volumes
// and the active sync job. All mutations persist to Application Support
// (AppStore). Sync runs execute on a background queue through the
// SyncEngine boundary; progress hops back to the main queue for SwiftUI.
//
// Sleep prevention (plan §12.2): while a sync runs, a ProcessInfo
// activity assertion (`.userInitiated` + `.idleSystemSleepDisabled`)
// keeps the Mac from idle-sleeping mid-transfer. It is taken when the
// job starts and released promptly when it finishes, fails or is
// cancelled — never held while idle.

final class AppState: ObservableObject {

    @Published var selectedTab: AppTab? = .home
    @Published var relationships: [Relationship] = []
    @Published var devices: [TrustedDevice] = []
    @Published var folders: [FolderRef] = []
    @Published var history: [HistoryRecord] = []
    @Published var volumes: [VolumeInfo] = []
    @Published var activeJob: ActiveJob?
    @Published var lastError: String?

    /// Paths handed from Files ("Use as Source/Destination") to the
    /// Sync create form.
    @Published var pendingSourcePath: String = ""
    @Published var pendingDestinationPath: String = ""

    /// Pairing code shown for this Mac (plan §8.3). Local trust record
    /// only until the connection adapters land.
    @Published var pairingCode: String?
    @Published var pairingCodeExpiresAt: Date?

    private let engine: SyncEngine = RustSyncEngine()
    private var volumeMonitor: VolumeMonitor?
    private var cancellation: CancellationToken?
    private var sleepAssertion: NSObjectProtocol?

    init() {
        let persisted = AppStore.load()
        relationships = persisted.relationships
        devices = persisted.devices
        folders = persisted.folders
        history = persisted.history
        volumeMonitor = VolumeMonitor { [weak self] volumes in
            DispatchQueue.main.async {
                self?.volumes = volumes
            }
        }
    }

    // MARK: - Derived state

    var macName: String {
        Host.current().localizedName ?? ProcessInfo.processInfo.hostName
    }

    var libraries: [VolumeInfo] { volumes.filter { $0.isLibrary } }
    var removableVolumes: [VolumeInfo] { volumes.filter { $0.isRemovable } }

    var unresolvedConflicts: [ConflictRef] {
        history.flatMap { record in
            record.unresolvedConflicts.map {
                ConflictRef(historyID: record.id,
                            relationshipName: record.relationshipName,
                            conflict: $0)
            }
        }
    }

    var recentHistory: [HistoryRecord] {
        Array(history.sorted { $0.startedAt > $1.startedAt }.prefix(5))
    }

    var sortedHistory: [HistoryRecord] {
        history.sorted { $0.startedAt > $1.startedAt }
    }

    var trustedDevices: [TrustedDevice] {
        devices.filter { !$0.isRevoked }
    }

    var revokedDevices: [TrustedDevice] {
        devices.filter { $0.isRevoked }
    }

    func refreshVolumes() {
        volumeMonitor?.refresh()
    }

    // MARK: - Persistence

    func save() {
        do {
            try AppStore.save(PersistedState(
                relationships: relationships, devices: devices,
                folders: folders, history: history))
        } catch {
            lastError = "Could not save SyncFlow data: "
                + error.localizedDescription
        }
    }

    // MARK: - Folders (security-scoped bookmarks)

    func addFolder(url: URL) {
        let path = url.standardizedFileURL.path
        if folders.contains(where: { $0.path == path }) { return }
        folders.append(FolderRef(
            name: url.lastPathComponent.isEmpty ? path : url.lastPathComponent,
            path: path,
            bookmarkData: Bookmarks.make(for: url)))
        save()
    }

    func removeFolder(id: UUID) {
        folders.removeAll { $0.id == id }
        save()
    }

    /// Resolve a folder reference to a usable URL, preferring its
    /// security-scoped bookmark over the last known path.
    func resolvedURL(for folder: FolderRef) -> URL {
        if let data = folder.bookmarkData,
           let url = Bookmarks.resolve(data) {
            return url
        }
        return URL(fileURLWithPath: folder.path)
    }

    // MARK: - Relationships

    /// Returns an error message, or nil on success.
    @discardableResult
    func createRelationship(name: String, sourcePath: String,
                            destinationPath: String,
                            mode: SyncMode) -> String? {
        let source = URL(fileURLWithPath: sourcePath).standardizedFileURL
        let destination = URL(fileURLWithPath: destinationPath)
            .standardizedFileURL
        if sourcePath.trimmingCharacters(in: .whitespaces).isEmpty
            || destinationPath.trimmingCharacters(in: .whitespaces).isEmpty {
            return "Choose both a source and a destination folder."
        }
        if source.path == destination.path {
            return "Source and destination are the same folder."
        }
        if Self.isPath(destination.path, inside: source.path)
            || Self.isPath(source.path, inside: destination.path) {
            return "Source and destination must not be nested inside "
                + "each other."
        }
        let trimmedName = name.trimmingCharacters(in: .whitespaces)
        relationships.append(Relationship(
            name: trimmedName.isEmpty
                ? "\(source.lastPathComponent) → \(destination.lastPathComponent)"
                : trimmedName,
            sourcePath: source.path,
            destinationPath: destination.path,
            mode: mode,
            sourceBookmark: Bookmarks.make(for: source),
            destinationBookmark: Bookmarks.make(for: destination)))
        save()
        return nil
    }

    func deleteRelationship(id: UUID) {
        relationships.removeAll { $0.id == id }
        save()
    }

    // MARK: - Running sync

    func runSync(relationship: Relationship) {
        run(relationship, selection: [])
    }

    /// Copy the chosen items of `folder` into `destination`, without
    /// saving a relationship. Backup mode: nothing is removed.
    /// Returns an error message, or nil once the run has started.
    func copySelection(_ names: [String], from folder: URL,
                       to destination: URL) -> String? {
        let source = folder.standardizedFileURL
        let target = destination.standardizedFileURL
        if source.path == target.path
            || Self.isPath(target.path, inside: source.path)
            || Self.isPath(source.path, inside: target.path) {
            return "Choose a destination outside the source folder."
        }
        run(Relationship(
            name: "\(names.count) item(s) → \(target.lastPathComponent)",
            sourcePath: source.path,
            destinationPath: target.path,
            mode: .backup,
            sourceBookmark: Bookmarks.make(for: source),
            destinationBookmark: Bookmarks.make(for: target)),
            selection: names)
        return nil
    }

    private func run(_ relationship: Relationship, selection: [String]) {
        guard activeJob == nil else {
            lastError = "A sync is already running. Wait for it to finish "
                + "or cancel it first."
            return
        }
        let token = CancellationToken()
        cancellation = token
        activeJob = ActiveJob(relationshipID: relationship.id,
                              relationshipName: relationship.name,
                              startedAt: Date(),
                              progress: SyncProgress(
                                phase: "Starting", currentPath: nil,
                                completedActions: 0, totalActions: 0,
                                bytesTransferred: 0, totalBytes: 0))
        // Keep the Mac awake only while the transfer requires it.
        sleepAssertion = ProcessInfo.processInfo.beginActivity(
            options: [.userInitiated, .idleSystemSleepDisabled],
            reason: "SyncFlow sync: \(relationship.name)")

        let source = resolvedURL(path: relationship.sourcePath,
                                 bookmark: relationship.sourceBookmark)
        let destination = resolvedURL(
            path: relationship.destinationPath,
            bookmark: relationship.destinationBookmark)
        let scopedURLs = [source, destination].filter {
            $0.startAccessingSecurityScopedResource()
        }
        let engine = self.engine
        let mode = relationship.mode

        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            var result: SyncRunResult?
            var failure: Error?
            do {
                result = try engine.sync(
                    source: source, destination: destination, mode: mode,
                    selection: selection,
                    progress: { progress in
                        DispatchQueue.main.async {
                            self?.activeJob?.progress = progress
                        }
                    },
                    cancellation: token)
            } catch {
                failure = error
            }
            DispatchQueue.main.async {
                for url in scopedURLs {
                    url.stopAccessingSecurityScopedResource()
                }
                self?.finishSync(relationship: relationship,
                                 result: result, failure: failure)
            }
        }
    }

    func cancelActiveJob() {
        cancellation?.cancel()
        if activeJob != nil {
            activeJob?.progress.phase = "Cancelling…"
        }
    }

    private func finishSync(relationship: Relationship,
                            result: SyncRunResult?, failure: Error?) {
        if let assertion = sleepAssertion {
            ProcessInfo.processInfo.endActivity(assertion)
            sleepAssertion = nil
        }
        cancellation = nil
        activeJob = nil
        refreshVolumes()

        let record: HistoryRecord
        let statusText: String
        if let result = result {
            let conflicts = result.conflicts.map { action in
                ConflictRecord(
                    path: action.path, reason: action.reason,
                    detail: action.detail,
                    conflictCopyPath: action.conflictCopy,
                    sourceRoot: result.sourceRoot,
                    destinationRoot: result.destRoot)
            }
            let status: String
            if result.cancelled {
                status = "cancelled"
            } else if result.success {
                status = "success"
            } else {
                status = "issues"
            }
            record = HistoryRecord(
                relationshipID: relationship.id,
                relationshipName: relationship.name,
                mode: result.mode,
                sourcePath: result.sourceRoot,
                destinationPath: result.destRoot,
                startedAt: result.startedAt,
                finishedAt: result.finishedAt,
                status: status,
                appliedCount: result.count(of: .applied),
                unchangedCount: result.count(of: .unchanged),
                conflictCount: result.count(of: .conflict),
                failedCount: result.count(of: .failed),
                detailLines: result.results
                    .filter { $0.kind != .unchanged }
                    .map { "\($0.status.rawValue): \($0.path) — \($0.detail)" },
                conflicts: conflicts)
            if result.success {
                statusText = "Synced"
            } else if result.cancelled {
                statusText = "Cancelled"
            } else {
                var parts: [String] = []
                if !result.conflicts.isEmpty {
                    parts.append("\(result.conflicts.count) conflict(s)")
                }
                if !result.failures.isEmpty {
                    parts.append("\(result.failures.count) failed")
                }
                statusText = parts.isEmpty ? "Issues" : parts.joined(separator: ", ")
            }
        } else {
            let message = failure?.localizedDescription ?? "Unknown error"
            record = HistoryRecord(
                relationshipID: relationship.id,
                relationshipName: relationship.name,
                mode: relationship.mode,
                sourcePath: relationship.sourcePath,
                destinationPath: relationship.destinationPath,
                startedAt: Date(), finishedAt: Date(),
                status: "failed",
                appliedCount: 0, unchangedCount: 0,
                conflictCount: 0, failedCount: 1,
                detailLines: ["failed: \(message)"],
                conflicts: [])
            statusText = "Failed"
            lastError = "Sync failed: \(message)"
        }

        history.append(record)
        if let index = relationships.firstIndex(
            where: { $0.id == relationship.id }) {
            relationships[index].lastRunAt = record.finishedAt
            relationships[index].lastStatus = statusText
        }
        save()
    }

    /// Dry-run preview of what a relationship would do right now.
    func previewPlan(relationship: Relationship,
                     completion: @escaping (Result<SyncPlan, Error>) -> Void) {
        let source = resolvedURL(path: relationship.sourcePath,
                                 bookmark: relationship.sourceBookmark)
        let destination = resolvedURL(
            path: relationship.destinationPath,
            bookmark: relationship.destinationBookmark)
        let scopedURLs = [source, destination].filter {
            $0.startAccessingSecurityScopedResource()
        }
        let engine = self.engine
        DispatchQueue.global(qos: .userInitiated).async {
            let outcome: Result<SyncPlan, Error>
            do {
                outcome = .success(try engine.plan(
                    source: source, destination: destination,
                    mode: relationship.mode))
            } catch {
                outcome = .failure(error)
            }
            DispatchQueue.main.async {
                for url in scopedURLs {
                    url.stopAccessingSecurityScopedResource()
                }
                completion(outcome)
            }
        }
    }

    /// Scan a folder for exact duplicates and name collisions (plan §10).
    func scanDuplicates(
        folder: URL,
        completion: @escaping (Result<(fileCount: Int,
                                       duplicates: [DuplicateGroup],
                                       collisions: [NameCollision]),
                                      Error>) -> Void) {
        let scoped = folder.startAccessingSecurityScopedResource()
        DispatchQueue.global(qos: .userInitiated).async {
            let outcome: Result<(fileCount: Int,
                                 duplicates: [DuplicateGroup],
                                 collisions: [NameCollision]), Error>
            do {
                let scan = try RustSyncEngine().scanDuplicates(folder: folder)
                outcome = .success((
                    fileCount: scan.fileCount,
                    duplicates: scan.duplicates,
                    collisions: scan.collisions))
            } catch {
                outcome = .failure(error)
            }
            DispatchQueue.main.async {
                if scoped {
                    folder.stopAccessingSecurityScopedResource()
                }
                completion(outcome)
            }
        }
    }

    private func resolvedURL(path: String, bookmark: Data?) -> URL {
        if let bookmark = bookmark, let url = Bookmarks.resolve(bookmark) {
            return url
        }
        return URL(fileURLWithPath: path)
    }

    // MARK: - Conflict resolution

    /// Resolve a conflict, preserving whichever version loses (versions/
    /// or trash/ in the destination metadata) so resolution is never a
    /// silent discard. The choice is recorded in the history store.
    func resolveConflict(historyID: UUID, conflictID: UUID,
                         choice: ConflictChoice) {
        guard let historyIndex = history.firstIndex(
                where: { $0.id == historyID }),
              let conflictIndex = history[historyIndex].conflicts
                .firstIndex(where: { $0.id == conflictID }) else {
            return
        }
        let conflict = history[historyIndex].conflicts[conflictIndex]
        do {
            try applyResolution(conflict: conflict, choice: choice)
        } catch {
            lastError = "Could not resolve conflict for "
                + "\(conflict.path): \(error.localizedDescription)"
            return
        }
        history[historyIndex].conflicts[conflictIndex].resolution = choice
        history[historyIndex].conflicts[conflictIndex].resolvedAt = Date()
        save()
    }

    private func applyResolution(conflict: ConflictRecord,
                                 choice: ConflictChoice) throws {
        // Resolution happens in the Rust engine, inside the
        // destination tree where the conflict copy lives; the losing
        // version is preserved (versions/trash), never hard-deleted,
        // and the decision is recorded in destination history. The
        // source side reconciles on the next sync.
        guard let copyPath = conflict.conflictCopyPath else {
            if choice == .keepBoth {
                return
            }
            throw SyncEngineError.notDirectory(
                "conflict copy path missing for \(conflict.path)")
        }
        try engine.resolveConflict(
            destinationRoot: URL(fileURLWithPath: conflict.destinationRoot),
            conflictCopyPath: copyPath,
            choice: choice)
    }

    /// True if `path` is strictly inside directory `parent`.
    /// Presentational validation for the create form; the Rust
    /// engine enforces the same rule at sync time.
    static func isPath(_ path: String, inside parent: String) -> Bool {
        let prefix = parent.hasSuffix("/") ? parent : parent + "/"
        return path.hasPrefix(prefix)
    }

    func clearHistory() {
        history.removeAll()
        save()
    }

    // MARK: - Devices & pairing

    func generatePairingCode() {
        pairingCode = String(format: "%06d", Int.random(in: 0...999_999))
        pairingCodeExpiresAt = Date().addingTimeInterval(5 * 60)
    }

    /// Record a paired device from a short-code entry. Returns an error
    /// message, or nil on success. Until the connection adapters land
    /// (plan §8), this records local trust; it does not claim a live
    /// connection to the other device.
    @discardableResult
    func pairDevice(name: String, kind: DeviceKind, code: String) -> String? {
        let trimmedName = name.trimmingCharacters(in: .whitespaces)
        let trimmedCode = code.trimmingCharacters(in: .whitespaces)
        if trimmedName.isEmpty {
            return "Enter a name for the device."
        }
        if trimmedCode.count != 6
            || !trimmedCode.allSatisfy({ $0.isNumber }) {
            return "Enter the 6-digit pairing code shown on the other device."
        }
        if devices.contains(where: {
            !$0.isRevoked
                && $0.name.localizedCaseInsensitiveCompare(trimmedName)
                    == .orderedSame
        }) {
            return "A trusted device named “\(trimmedName)” already exists."
        }
        devices.append(TrustedDevice(name: trimmedName, kind: kind,
                                     lastSeenAt: nil))
        save()
        return nil
    }

    func renameDevice(id: UUID, name: String) {
        let trimmed = name.trimmingCharacters(in: .whitespaces)
        guard !trimmed.isEmpty,
              let index = devices.firstIndex(where: { $0.id == id }) else {
            return
        }
        devices[index].name = trimmed
        save()
    }

    func revokeDevice(id: UUID) {
        guard let index = devices.firstIndex(where: { $0.id == id }) else {
            return
        }
        devices[index].revokedAt = Date()
        save()
    }

    func removeDevice(id: UUID) {
        devices.removeAll { $0.id == id }
        save()
    }
}
