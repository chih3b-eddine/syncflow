import Foundation

// Core engine value types.
//
// These mirror the tested Python reference engine in `syncflow_engine/`
// (models.py / planning.py / sync.py) and the shared schemas the product
// plan puts in `shared/schemas/` (§18). Manifests, checkpoints, journals
// and history records are plain versioned JSON with snake_case keys so any
// SyncFlow client can read them. The one deliberate difference from the
// Python prototype is the content hash: this client uses SHA-256 via
// CryptoKit and records `hash_algorithm: "sha256"` in every manifest, so a
// future Rust/UniFFI engine can detect and migrate hashes instead of
// silently comparing across algorithms (the prototype records
// "blake2b-256").

/// Synchronization modes from plan §4, configured per relationship.
enum SyncMode: String, Codable, CaseIterable, Identifiable {
    /// Send-only: source wins; destination copies are never deleted.
    case backup
    /// Destination reflects source; destination-only files go to trash.
    case mirror
    /// Both directions; both-changed since checkpoint is a conflict.
    case twoWay = "two_way"

    var id: String { rawValue }

    var displayName: String {
        switch self {
        case .backup: return "Backup (send-only)"
        case .mirror: return "Mirror (receive-only)"
        case .twoWay: return "Two-Way Sync"
        }
    }

    var shortName: String {
        switch self {
        case .backup: return "Backup"
        case .mirror: return "Mirror"
        case .twoWay: return "Two-Way"
        }
    }

    /// Plain-language description shown in the mode picker.
    var plainDescription: String {
        switch self {
        case .backup:
            return "Copies new and changed files from the source to the "
                + "destination. Deleting a file from the source never "
                + "deletes the destination copy. Best for photo and "
                + "document backups."
        case .mirror:
            return "Makes the destination an exact copy of the source. "
                + "Files that exist only in the destination are removed "
                + "(moved to SyncFlow trash, where they can be recovered)."
        case .twoWay:
            return "Changes flow in both directions, including deletions. "
                + "If the same file changed on both sides, SyncFlow keeps "
                + "both versions and asks you to resolve the conflict."
        }
    }

    var deletionDescription: String {
        switch self {
        case .backup: return "Source deletions never propagate."
        case .mirror: return "Destination-only files are moved to trash."
        case .twoWay: return "Deletions propagate to the other side (to trash)."
        }
    }

    var systemImage: String {
        switch self {
        case .backup: return "arrow.up.circle"
        case .mirror: return "arrow.down.circle"
        case .twoWay: return "arrow.left.arrow.right"
        }
    }
}

/// One file in a manifest. `path` is relative and POSIX-separated.
struct FileEntry: Codable, Equatable {
    var path: String
    var size: Int64
    /// Modification time, seconds since 1970 (matches the Python engine).
    var mtime: Double
    /// Hex content hash (SHA-256 in this client).
    var hash: String
}

/// A snapshot of a directory tree: relative path -> FileEntry.
struct Manifest: Codable {
    static let schemaVersion = 1

    var schemaVersion: Int = Manifest.schemaVersion
    var hashAlgorithm: String = Hasher.algorithm
    var root: String
    var scannedAt: String
    var entries: [String: FileEntry] = [:]

    enum CodingKeys: String, CodingKey {
        case schemaVersion = "schema_version"
        case hashAlgorithm = "hash_algorithm"
        case root
        case scannedAt = "scanned_at"
        case entries
    }

    var totalBytes: Int64 {
        entries.values.reduce(0) { $0 + $1.size }
    }
}

/// Action kinds produced by planning.
enum PlanActionKind: String, Codable {
    case add
    case update
    case delete
    case unchanged
    case conflict
}

/// Directions an action can flow.
enum PlanDirection: String, Codable {
    case sourceToDestination = "source_to_destination"
    case destinationToSource = "destination_to_source"
    case deleteDestination = "destination"
    case deleteSource = "source"
}

/// One classified path in a sync plan (see Planning.swift).
struct PlanAction: Codable, Equatable, Identifiable {
    var kind: PlanActionKind
    var path: String
    var direction: PlanDirection?
    var reason: String
    var sourceEntry: FileEntry?
    var destEntry: FileEntry?

    var id: String { "\(kind.rawValue):\(path)" }

    enum CodingKeys: String, CodingKey {
        case kind, path, direction, reason
        case sourceEntry = "source_entry"
        case destEntry = "dest_entry"
    }
}

/// The dry-run result of comparing source, destination and checkpoint.
struct SyncPlan {
    var mode: SyncMode
    var sourceRoot: String
    var destRoot: String
    var actions: [PlanAction]

    var conflicts: [PlanAction] { actions.filter { $0.kind == .conflict } }
    var deletions: [PlanAction] { actions.filter { $0.kind == .delete } }
    /// Actions that would modify something (everything but unchanged).
    var changes: [PlanAction] { actions.filter { $0.kind != .unchanged } }

    func count(of kind: PlanActionKind) -> Int {
        actions.filter { $0.kind == kind }.count
    }

    /// Bytes that would be transferred by add/update actions.
    var bytesToTransfer: Int64 {
        actions.reduce(0) { total, action in
            guard action.kind == .add || action.kind == .update else { return total }
            let entry = action.direction == .destinationToSource
                ? action.destEntry : action.sourceEntry
            return total + (entry?.size ?? 0)
        }
    }
}

enum ActionStatus: String, Codable {
    case applied
    case unchanged
    case conflict
    case failed
}

/// Outcome of executing one PlanAction.
struct ActionResult: Codable, Identifiable {
    var kind: PlanActionKind
    var path: String
    var direction: PlanDirection?
    var reason: String
    var status: ActionStatus
    var detail: String
    /// Where an overwritten/deleted copy was preserved (versions/trash).
    var preservedPath: String?
    /// For conflicts: where the preserved second version lives.
    var conflictCopy: String?

    var id: String { "\(status.rawValue):\(path)" }

    enum CodingKeys: String, CodingKey {
        case kind, path, direction, reason, status, detail
        case preservedPath = "preserved_path"
        case conflictCopy = "conflict_copy"
    }

    init(action: PlanAction, status: ActionStatus, detail: String,
         preservedPath: String? = nil, conflictCopy: String? = nil) {
        self.kind = action.kind
        self.path = action.path
        self.direction = action.direction
        self.reason = action.reason
        self.status = status
        self.detail = detail
        self.preservedPath = preservedPath
        self.conflictCopy = conflictCopy
    }
}

/// Outcome of a whole sync run, including where records were written.
struct SyncRunResult {
    var transactionID: String
    var mode: SyncMode
    var sourceRoot: String
    var destRoot: String
    var startedAt: Date
    var finishedAt: Date
    var results: [ActionResult]
    var cancelled: Bool
    var checkpointUpdated: Bool
    var journalPath: String?
    var historyPath: String?

    var failures: [ActionResult] { results.filter { $0.status == .failed } }
    var conflicts: [ActionResult] { results.filter { $0.status == .conflict } }
    var applied: [ActionResult] { results.filter { $0.status == .applied } }

    /// True only if nothing failed, no conflict is unresolved, not cancelled.
    var success: Bool { failures.isEmpty && conflicts.isEmpty && !cancelled }

    func count(of status: ActionStatus) -> Int {
        results.filter { $0.status == status }.count
    }
}

/// Identity of a portable SyncFlow library, as stored in
/// `<root>/SyncFlow/library.json` (plan §6). A folder containing that file
/// is a recognized library; identity is the stable `libraryID`, never the
/// volume name.
struct LibraryInfo: Codable, Equatable, Identifiable {
    var libraryID: String
    var name: String
    var schemaVersion: Int
    var createdAt: String
    /// Absolute path of the library root. Not stored in library.json;
    /// filled in by the recognizer.
    var rootPath: String = ""

    var id: String { libraryID }

    enum CodingKeys: String, CodingKey {
        case libraryID = "library_id"
        case name
        case schemaVersion = "schema_version"
        case createdAt = "created_at"
        // rootPath is deliberately not a coding key: it is not persisted.
    }
}

/// Shared timestamp formatting (ISO-8601 UTC, filesystem-safe slugs).
enum TimeFormat {
    static func iso(_ date: Date) -> String {
        ISO8601DateFormatter().string(from: date)
    }

    /// e.g. "20261222T043000Z" — safe in file and folder names.
    static func slug(_ date: Date) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = TimeZone(secondsFromGMT: 0)
        formatter.dateFormat = "yyyyMMdd'T'HHmmss'Z'"
        return formatter.string(from: date)
    }
}

/// JSON coding shared by engine records and app persistence: pretty-printed,
/// sorted keys, ISO-8601 dates. Writes are atomic (temp file + rename via
/// `Data.write(options: .atomic)`), so a crash or SSD unplug mid-write
/// leaves either the old file or the new file, never a torn one (plan §6.4).
enum JSONCoding {
    static func encode<T: Encodable>(_ value: T) throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        encoder.dateEncodingStrategy = .iso8601
        return try encoder.encode(value)
    }

    static func decode<T: Decodable>(_ type: T.Type, from data: Data) throws -> T {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return try decoder.decode(type, from: data)
    }

    static func writeAtomic<T: Encodable>(_ value: T, to url: URL) throws {
        let data = try encode(value)
        try FileManager.default.createDirectory(
            at: url.deletingLastPathComponent(),
            withIntermediateDirectories: true)
        try data.write(to: url, options: [.atomic])
    }

    static func read<T: Decodable>(_ type: T.Type, from url: URL) throws -> T {
        let data = try Data(contentsOf: url)
        return try decode(type, from: data)
    }
}
