import Foundation
import SyncFlowEngine

// What the Files and Duplicates screens show, derived from the overview.

extension DeviceSummary: Identifiable {}
extension TrashedFile: Identifiable {}

func extensionOf(_ path: String) -> String {
    (path as NSString).pathExtension.lowercased()
}

private func fileName(_ path: String) -> String {
    (path as NSString).lastPathComponent
}

// MARK: Files

enum SortBy: String, CaseIterable {
    case name = "Name"
    case type = "Type"
    case date = "Date"

    var help: String {
        switch self {
        case .name: return "Name"
        case .type: return "Type (extension)"
        case .date: return "Date modified, newest first"
        }
    }
}

enum DeviceFilter: Hashable {
    case on(String)
    case notOn(String)
    case onlyHere
}

/// Where the Files screen is and how it is narrowed and ordered.
struct FileView: Equatable {
    var directory = ""
    var query = ""
    var fileExtension = ""
    var device: DeviceFilter?
    var sort = SortBy.name

    var filtering: Bool {
        !query.trimmingCharacters(in: .whitespaces).isEmpty || !fileExtension.isEmpty
            || device != nil
    }
}

/// A file or folder as listed, with the files inside it.
struct Entry: Identifiable {
    let name: String
    let path: String
    let isFolder: Bool
    let files: [OverviewFile]

    var id: String { path }
    var size: UInt64 { files.reduce(0) { $0 + $1.size } }
    var modified: Double { files.map(\.mtime).max() ?? 0 }
}

private func matches(_ file: OverviewFile, _ view: FileView) -> Bool {
    let query = view.query.trimmingCharacters(in: .whitespaces)
    if !query.isEmpty && !fileName(file.path).localizedCaseInsensitiveContains(query) {
        return false
    }
    if !view.fileExtension.isEmpty && extensionOf(file.path) != view.fileExtension { return false }
    switch view.device {
    case nil: return true
    case .on(let id): return file.syncedTo.contains(id)
    case .notOn(let id): return !file.syncedTo.contains(id)
    case .onlyHere: return file.syncedTo.isEmpty
    }
}

/// The current folder's contents, or every matching file in and below it.
func entries(_ files: [OverviewFile], _ view: FileView) -> [Entry] {
    let prefix = view.directory.isEmpty ? "" : view.directory + "/"
    let inside = files.filter { $0.path.hasPrefix(prefix) }
    let listed: [Entry]
    if view.filtering {
        listed = inside.filter { matches($0, view) }.map {
            Entry(name: fileName($0.path), path: $0.path, isFolder: false, files: [$0])
        }
    } else {
        let grouped = Dictionary(grouping: inside) { file in
            String(file.path.dropFirst(prefix.count).prefix { $0 != "/" })
        }
        listed = grouped.map { name, below in
            let path = prefix + name
            return Entry(name: name, path: path, isFolder: below[0].path != path, files: below)
        }
    }
    func byName(_ left: Entry, _ right: Entry) -> Bool {
        let order = left.name.localizedCaseInsensitiveCompare(right.name)
        return order == .orderedSame ? left.path < right.path : order == .orderedAscending
    }
    return listed.sorted { left, right in
        if left.isFolder != right.isFolder { return left.isFolder }
        switch view.sort {
        case .name:
            break
        case .type:
            let a = left.isFolder ? "" : extensionOf(left.name)
            let b = right.isFolder ? "" : extensionOf(right.name)
            if a != b { return a < b }
        case .date:
            if left.modified != right.modified { return left.modified > right.modified }
        }
        return byName(left, right)
    }
}

/// The extensions present, most common first.
func extensions(_ files: [OverviewFile]) -> [String] {
    Dictionary(grouping: files.map { extensionOf($0.path) }.filter { !$0.isEmpty }) { $0 }
        .map { (name: $0.key, count: $0.value.count) }
        .sorted { ($1.count, $0.name) < ($0.count, $1.name) }
        .map(\.name)
}

// MARK: Conflicts

/// Which version kept its name, and what the other one is called now.
func conflictMessage(_ conflicts: [ConflictCopy], here: String, there: String) -> String {
    func fileName(_ path: String) -> String { String(path.split(separator: "/").last ?? "") }
    guard let first = conflicts.first else { return "" }
    let name = fileName(first.path)
    if conflicts.count > 1 {
        return "\(conflicts.count) files changed on both sides, such as \(name). Both versions "
            + "were kept: the older one has “syncflow-conflict” in its name."
    }
    let mine = first.keptFrom == .thisDevice
    return "\(name) changed on both sides. It is now the version from \(mine ? here : there); "
        + "the one from \(mine ? there : here) is \(fileName(first.copy))."
}

// MARK: Duplicates

/// Which copy of each file to keep when choosing for all groups at once.
enum KeepRule: Hashable {
    case shortest
    case newest
    case oldest
    /// Prefer a copy outside this folder.
    case outside(String)
    case everything
}

/// Groups of identical files, largest saving first, shortest path first
/// inside each group.
func duplicateGroups(_ files: [OverviewFile]) -> [[OverviewFile]] {
    Dictionary(grouping: files.filter { $0.size > 0 }, by: \.hash)
        .values
        .filter { $0.count > 1 }
        .map { group in
            group.sorted { ($0.path.count, $0.path) < ($1.path.count, $1.path) }
        }
        .sorted { left, right in
            let leftSaving = left[0].size * UInt64(left.count - 1)
            let rightSaving = right[0].size * UInt64(right.count - 1)
            return (leftSaving, right[0].path) > (rightSaving, left[0].path)
        }
}

/// The paths `rule` would remove; one copy of every group always stays.
func removals(_ groups: [[OverviewFile]], _ rule: KeepRule) -> Set<String> {
    var removed: Set<String> = []
    for group in groups {
        let kept: OverviewFile?
        switch rule {
        case .everything: continue
        case .shortest: kept = group.first
        case .newest: kept = group.max { $0.mtime < $1.mtime }
        case .oldest: kept = group.min { $0.mtime < $1.mtime }
        case .outside(let folder):
            kept = group.first { !$0.path.hasPrefix(folder + "/") } ?? group.first
        }
        removed.formUnion(group.map(\.path).filter { $0 != kept?.path })
    }
    return removed
}

/// The top folders holding the most duplicate copies, to offer as "Not in …".
func duplicateFolders(_ groups: [[OverviewFile]]) -> [String] {
    let folders = groups.flatMap { $0 }.compactMap { file -> String? in
        guard let slash = file.path.firstIndex(of: "/") else { return nil }
        return String(file.path[..<slash])
    }
    return Dictionary(grouping: folders) { $0 }
        .map { (name: $0.key, count: $0.value.count) }
        .sorted { ($1.count, $0.name) < ($0.count, $1.name) }
        .prefix(3)
        .map(\.name)
}
