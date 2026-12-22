import Foundation

// Local persistence: one JSON document in Application Support holding this
// Mac's relationships, trusted devices, folder bookmarks and run history.
// Writes are atomic (temp file + rename). This is a local index/cache in
// the sense of plan §6.4 — the portable truth about synced data lives in
// the destination's own SyncFlow/ or .syncflow/ metadata, never only here.

/// Everything persisted for this Mac.
struct PersistedState: Codable {
    var relationships: [Relationship] = []
    var devices: [TrustedDevice] = []
    var folders: [FolderRef] = []
    var history: [HistoryRecord] = []
}

enum AppStore {

    /// ~/Library/Application Support/SyncFlow (created on demand).
    static var directory: URL {
        let base = FileManager.default.urls(
            for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? FileManager.default.homeDirectoryForCurrentUser
        let dir = base.appendingPathComponent("SyncFlow", isDirectory: true)
        try? FileManager.default.createDirectory(
            at: dir, withIntermediateDirectories: true)
        return dir
    }

    static var stateFile: URL {
        directory.appendingPathComponent("appstate.json")
    }

    /// Load persisted state; a missing or unreadable file yields an empty
    /// state (first launch) rather than a crash. The unreadable file is
    /// left in place for inspection instead of being overwritten silently
    /// on load — the next save replaces it atomically.
    static func load() -> PersistedState {
        guard FileManager.default.fileExists(atPath: stateFile.path),
              let state = try? JSONCoding.read(PersistedState.self,
                                               from: stateFile) else {
            return PersistedState()
        }
        return state
    }

    static func save(_ state: PersistedState) throws {
        try JSONCoding.writeAtomic(state, to: stateFile)
    }
}

/// Security-scoped bookmarks (plan §12.2): how a sandboxed app keeps
/// access to user-picked folders and removable volumes across launches.
/// In the current unsandboxed SwiftPM build bookmarks still resolve to
/// the same URLs, so behavior is identical when the signed .app ships.
enum Bookmarks {

    /// Create bookmark data for a user-picked URL, or nil if the system
    /// refuses (access then lasts only for this session).
    static func make(for url: URL) -> Data? {
        try? url.bookmarkData(options: [.withSecurityScope],
                              includingResourceValuesForKeys: nil,
                              relativeTo: nil)
    }

    /// Resolve bookmark data back to a URL. Returns nil if the bookmark
    /// is stale beyond repair or the volume is not mounted.
    static func resolve(_ data: Data) -> URL? {
        var isStale = false
        guard let url = try? URL(resolvingBookmarkData: data,
                                 options: [.withSecurityScope],
                                 relativeTo: nil,
                                 bookmarkDataIsStale: &isStale) else {
            return nil
        }
        return url
    }
}
