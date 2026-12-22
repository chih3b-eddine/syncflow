import Foundation

// Directory scanning/indexing into a manifest.
//
// Scanning is the reconciliation source of truth (plan §9): FSEvents may
// hint that something changed, but a scan decides what is actually there.
// Operating-system noise is ignored, and SyncFlow's own metadata directory
// is never indexed as user data when scanning a library root.

enum Scanner {

    /// Names that are OS noise wherever they appear (plan §9, §12.2).
    static let ignoredNames: Set<String> = [
        ".DS_Store", ".Spotlight-V100", ".Trashes", ".fseventsd"
    ]

    /// Metadata directory names at a scanned root that are never user
    /// data: `SyncFlow` for a portable library (plan §6.2), `.syncflow`
    /// for the metadata a plain (non-library) destination accumulates.
    static let rootMetadataDirs: Set<String> = ["SyncFlow", ".syncflow"]

    /// True if `name` is OS noise (including AppleDouble `._*` files).
    static func isIgnoredName(_ name: String) -> Bool {
        ignoredNames.contains(name) || name.hasPrefix("._")
    }

    /// Index every regular file under `root` into a Manifest.
    ///
    /// Relative paths use POSIX separators. Symlinks are not followed or
    /// indexed (a prototype limitation shared with the Python engine; the
    /// Rust engine must decide symlink semantics explicitly). Empty
    /// directories are not tracked.
    static func scan(root: URL) throws -> Manifest {
        let fm = FileManager.default
        let standardizedRoot = root.standardizedFileURL
        var isDirectory: ObjCBool = false
        guard fm.fileExists(atPath: standardizedRoot.path,
                            isDirectory: &isDirectory),
              isDirectory.boolValue else {
            throw SyncEngineError.notDirectory(standardizedRoot.path)
        }

        let keys: [URLResourceKey] = [
            .isRegularFileKey, .isDirectoryKey, .isSymbolicLinkKey,
            .fileSizeKey, .contentModificationDateKey
        ]
        guard let enumerator = fm.enumerator(
            at: standardizedRoot,
            includingPropertiesForKeys: keys,
            options: [.skipsPackageDescendants],
            errorHandler: { _, _ in true }) else {
            throw SyncEngineError.notDirectory(standardizedRoot.path)
        }

        var entries: [String: FileEntry] = [:]
        while let url = enumerator.nextObject() as? URL {
            let name = url.lastPathComponent
            let values = try? url.resourceValues(forKeys: Set(keys))
            let isDir = values?.isDirectory ?? false
            guard let rel = relativePath(of: url, root: standardizedRoot) else {
                continue
            }
            if isIgnoredName(name) {
                if isDir { enumerator.skipDescendants() }
                continue
            }
            if isDir {
                if !rel.contains("/") && rootMetadataDirs.contains(name) {
                    enumerator.skipDescendants()
                }
                continue
            }
            if values?.isSymbolicLink == true { continue }
            guard values?.isRegularFile == true else { continue }
            let size = Int64(values?.fileSize ?? 0)
            let mtime = values?.contentModificationDate?
                .timeIntervalSince1970 ?? 0
            entries[rel] = FileEntry(
                path: rel,
                size: size,
                mtime: mtime,
                hash: try Hasher.hashFile(at: url))
        }

        return Manifest(root: standardizedRoot.path,
                        scannedAt: TimeFormat.iso(Date()),
                        entries: entries)
    }

    /// POSIX relative path of `url` under `root`, or nil if outside.
    static func relativePath(of url: URL, root: URL) -> String? {
        let rootPath = root.standardizedFileURL.path
        let path = url.standardizedFileURL.path
        let prefix = rootPath == "/" ? "/" : rootPath + "/"
        guard path.hasPrefix(prefix) else { return nil }
        return String(path.dropFirst(prefix.count))
    }
}
