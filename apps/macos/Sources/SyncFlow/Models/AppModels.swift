import Foundation

// App-level data models, persisted as JSON in Application Support
// (see Stores/Persistence.swift). Portable sync state — checkpoints,
// journal, history, versions, trash — lives with the destination data
// itself (SyncFlow/ for a library, .syncflow/ otherwise); these models
// are only this Mac's local view: relationships it manages, devices it
// trusts, folders it has bookmarks for, and its run/conflict history.

/// Main navigation sections (plan §13).
enum AppTab: String, CaseIterable, Identifiable {
    case home
    case files
    case sync
    case activity
    case devices

    var id: String { rawValue }

    var title: String {
        switch self {
        case .home: return "Home"
        case .files: return "Files"
        case .sync: return "Sync"
        case .activity: return "Activity"
        case .devices: return "Devices"
        }
    }

    var systemImage: String {
        switch self {
        case .home: return "house"
        case .files: return "folder"
        case .sync: return "arrow.triangle.2.circlepath"
        case .activity: return "clock.arrow.circlepath"
        case .devices: return "laptopcomputer"
        }
    }
}

/// A configured folder relationship: source, destination, mode (plan §4).
/// Security-scoped bookmark data is captured when the folders are picked
/// so access survives relaunches under the App Sandbox (plan §12.2).
struct Relationship: Codable, Identifiable, Equatable {
    var id: UUID = UUID()
    var name: String
    var sourcePath: String
    var destinationPath: String
    var mode: SyncMode
    var sourceBookmark: Data?
    var destinationBookmark: Data?
    var createdAt: Date = Date()
    var lastRunAt: Date?
    /// Short human status of the last run, e.g. "Synced", "2 conflicts".
    var lastStatus: String?
}

enum DeviceKind: String, Codable, CaseIterable, Identifiable {
    case phone
    case mac
    case other

    var id: String { rawValue }

    var displayName: String {
        switch self {
        case .phone: return "Phone"
        case .mac: return "Mac"
        case .other: return "Other device"
        }
    }

    var systemImage: String {
        switch self {
        case .phone: return "iphone"
        case .mac: return "laptopcomputer"
        case .other: return "desktopcomputer"
        }
    }
}

/// A device this Mac trusts (plan §8.3 pairing, §13 Devices).
/// Pairing currently records trust locally; the network/USB transport
/// that makes a paired device reachable arrives with the connection
/// adapters, so a trusted device is not claimed to be "connected".
struct TrustedDevice: Codable, Identifiable, Equatable {
    var id: UUID = UUID()
    var name: String
    var kind: DeviceKind
    var pairedAt: Date = Date()
    var lastSeenAt: Date?
    /// Set when trust is revoked; the record stays visible until removed
    /// so revocation is auditable rather than silent.
    var revokedAt: Date?

    var isRevoked: Bool { revokedAt != nil }
}

/// A user-picked folder kept across launches via a security-scoped
/// bookmark (plan §12.2). `path` is the last known location for display;
/// the bookmark is authoritative when resolving access.
struct FolderRef: Codable, Identifiable, Equatable {
    var id: UUID = UUID()
    var name: String
    var path: String
    var bookmarkData: Data?
}

/// How the user resolved a conflict. Recorded in the history store.
enum ConflictChoice: String, Codable, CaseIterable {
    case keepBoth
    case keepSource
    case keepDestination

    var displayName: String {
        switch self {
        case .keepBoth: return "Keep Both"
        case .keepSource: return "Keep Source"
        case .keepDestination: return "Keep Destination"
        }
    }
}

/// One unresolved/resolved conflict, with everything needed to resolve it
/// later: both roots, the relative path, and the preserved conflict copy.
struct ConflictRecord: Codable, Identifiable, Equatable {
    var id: UUID = UUID()
    var path: String
    var reason: String
    var detail: String
    var conflictCopyPath: String?
    var sourceRoot: String
    var destinationRoot: String
    var resolution: ConflictChoice?
    var resolvedAt: Date?

    var isResolved: Bool { resolution != nil }
}

/// One sync run as shown in Activity. The destination also keeps its own
/// portable history record (written by the Rust engine); this is
/// the local index.
struct HistoryRecord: Codable, Identifiable, Equatable {
    var id: UUID = UUID()
    var relationshipID: UUID?
    var relationshipName: String
    var mode: SyncMode
    var sourcePath: String
    var destinationPath: String
    var startedAt: Date
    var finishedAt: Date
    /// "success" | "issues" | "cancelled" | "failed"
    var status: String
    var appliedCount: Int
    var unchangedCount: Int
    var conflictCount: Int
    var failedCount: Int
    /// Human-readable per-file lines for applied/failed/conflict actions.
    var detailLines: [String]
    var conflicts: [ConflictRecord]

    var unresolvedConflicts: [ConflictRecord] {
        conflicts.filter { !$0.isResolved }
    }
}

/// A mounted volume, with its SyncFlow library identity if it has one.
struct VolumeInfo: Identifiable, Equatable {
    var name: String
    var path: String
    var isRemovable: Bool
    var isEjectable: Bool
    var totalBytes: Int64
    var freeBytes: Int64
    var library: LibraryInfo?

    var id: String { path }
    var isLibrary: Bool { library != nil }
    var usedFraction: Double {
        totalBytes > 0 ? Double(totalBytes - freeBytes) / Double(totalBytes) : 0
    }
}

/// A conflict plus the history record that owns it (for list identity).
struct ConflictRef: Identifiable {
    var historyID: UUID
    var relationshipName: String
    var conflict: ConflictRecord

    var id: UUID { conflict.id }
}

/// A sync run currently in flight, for Home / Sync / menu-bar status.
struct ActiveJob: Identifiable, Equatable {
    var id: UUID = UUID()
    var relationshipID: UUID
    var relationshipName: String
    var startedAt: Date
    var progress: SyncProgress
}
