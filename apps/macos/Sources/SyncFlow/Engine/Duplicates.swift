import Foundation

// Duplicate and name-collision detection (plan §10).
//
// SyncFlow distinguishes these cases because they need different user
// actions:
//
// - Exact duplicate — content hashes match; safe to review for cleanup.
// - Name collision — same filename, different content; *not* duplicates,
//   and deleting one would lose data.

/// Files with identical content (same hash and size).
struct DuplicateGroup: Equatable, Identifiable {
    var hash: String
    var size: Int64
    var paths: [String]

    var id: String { hash }
    /// Bytes that would be freed by keeping a single copy.
    var reclaimableBytes: Int64 { size * Int64(max(0, paths.count - 1)) }
}

/// Files sharing a filename but holding different content.
struct NameCollision: Equatable, Identifiable {
    var name: String
    var paths: [String]
    var hashes: [String]

    var id: String { name }
}

enum Duplicates {

    static func findExactDuplicates(manifest: Manifest) -> [DuplicateGroup] {
        var byHash: [String: [String]] = [:]
        var sizes: [String: Int64] = [:]
        for entry in manifest.entries.values {
            byHash[entry.hash, default: []].append(entry.path)
            sizes[entry.hash] = entry.size
        }
        let groups = byHash.compactMap { hash, paths -> DuplicateGroup? in
            guard paths.count > 1 else { return nil }
            return DuplicateGroup(hash: hash,
                                  size: sizes[hash] ?? 0,
                                  paths: paths.sorted())
        }
        return groups.sorted { $0.paths.lexicographicallyPrecedes($1.paths) }
    }

    static func findNameCollisions(manifest: Manifest) -> [NameCollision] {
        var byName: [String: [(path: String, hash: String)]] = [:]
        for entry in manifest.entries.values {
            let name = (entry.path as NSString).lastPathComponent
            byName[name, default: []].append((path: entry.path, hash: entry.hash))
        }
        var collisions: [NameCollision] = []
        for (name, items) in byName {
            let hashes = Set(items.map { $0.hash })
            if items.count > 1 && hashes.count > 1 {
                collisions.append(NameCollision(
                    name: name,
                    paths: items.map { $0.path }.sorted(),
                    hashes: hashes.sorted()))
            }
        }
        return collisions.sorted { $0.name < $1.name }
    }
}
