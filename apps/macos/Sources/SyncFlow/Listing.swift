import Foundation
import SyncFlowEngine

// What the Files and Duplicates screens show, derived from the overview.

extension DeviceSummary: Identifiable {}
extension TrashedFile: Identifiable {}

/// A file or folder as listed, with the files inside it.
struct Entry: Identifiable {
    let name: String
    let path: String
    let isFolder: Bool
    let files: [OverviewFile]

    var id: String { path }
    var size: UInt64 { files.reduce(0) { $0 + $1.size } }
}

/// The contents of `directory`, or every file matching `query`.
func entries(_ files: [OverviewFile], in directory: String, matching query: String) -> [Entry] {
    let search = query.trimmingCharacters(in: .whitespaces)
    if !search.isEmpty {
        return files.compactMap { file in
            let name = (file.path as NSString).lastPathComponent
            guard name.localizedCaseInsensitiveContains(search) else { return nil }
            return Entry(name: name, path: file.path, isFolder: false, files: [file])
        }
    }
    let prefix = directory.isEmpty ? "" : directory + "/"
    let inside = files.filter { $0.path.hasPrefix(prefix) }
    let grouped = Dictionary(grouping: inside) { file in
        String(file.path.dropFirst(prefix.count).prefix { $0 != "/" })
    }
    return grouped
        .map { name, files in
            let path = prefix + name
            return Entry(name: name, path: path, isFolder: files[0].path != path, files: files)
        }
        .sorted { left, right in
            if left.isFolder != right.isFolder { return left.isFolder }
            return left.name.localizedCaseInsensitiveCompare(right.name) == .orderedAscending
        }
}

/// Groups of identical files, largest saving first; the first of each group
/// is the suggested one to keep.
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
