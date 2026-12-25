import AppKit
import SwiftUI

// Files (plan §13): browse bookmarked folders and connected volumes,
// search/filter, select files, check duplicates, and hand a folder to
// the Sync setup as source or destination. Folders picked through
// NSOpenPanel are kept with security-scoped bookmarks so access
// survives relaunches (plan §12.2). OS noise (.DS_Store, ._*,
// .Spotlight-V100, .Trashes, .fseventsd) is hidden, matching the engine.

struct FileItem: Identifiable, Equatable {
    var name: String
    var path: String
    var isDirectory: Bool
    var size: Int64
    var modified: Date?

    var id: String { path }
}

struct FilesView: View {
    @EnvironmentObject private var appState: AppState

    @State private var rootPath: String = ""
    @State private var currentPath: String = ""
    @State private var items: [FileItem] = []
    @State private var selection: Set<String> = []
    @State private var searchText: String = ""
    @State private var loadError: String?
    @State private var isScanningDuplicates = false
    @State private var duplicateSummary: String?
    @State private var duplicateGroups: [DuplicateGroup] = []
    @State private var nameCollisions: [NameCollision] = []

    var body: some View {
        HStack(alignment: .top, spacing: 16) {
            locationsCard
                .frame(width: 260)
            browserCard
        }
        .padding(20)
        .navigationTitle("Files")
        .onAppear {
            if currentPath.isEmpty {
                if let first = appState.folders.first {
                    selectRoot(path: appState.resolvedURL(for: first).path)
                } else if let library = appState.libraries.first {
                    selectRoot(path: library.path)
                } else {
                    selectRoot(
                        path: FileManager.default
                            .homeDirectoryForCurrentUser.path)
                }
            }
        }
    }

    // MARK: - Locations

    private var locationsCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            SectionHeader(title: "Locations", systemImage: "folder")
            Button {
                if let url = pickFolder(
                    message: "Choose a folder to browse and sync.") {
                    appState.addFolder(url: url)
                    selectRoot(path: url.path)
                }
            } label: {
                Label("Add Folder…", systemImage: "plus.circle")
            }

            if !appState.folders.isEmpty {
                Text("Bookmarked Folders")
                    .font(.caption)
                    .fontWeight(.semibold)
                    .foregroundColor(Theme.textSecondary)
                ForEach(appState.folders) { folder in
                    HStack(spacing: 8) {
                        Button {
                            selectRoot(
                                path: appState.resolvedURL(for: folder).path)
                        } label: {
                            Label(folder.name, systemImage: "folder.fill")
                                .foregroundColor(
                                    isSelectedRoot(folder.path)
                                        ? Theme.accentSoft
                                        : Theme.textPrimary)
                        }
                        .buttonStyle(.plain)
                        Spacer()
                        Button {
                            appState.removeFolder(id: folder.id)
                        } label: {
                            Image(systemName: "xmark.circle")
                                .foregroundColor(Theme.textSecondary)
                        }
                        .buttonStyle(.plain)
                        .help("Remove bookmark (files are not touched)")
                    }
                }
            }

            if !appState.volumes.isEmpty {
                Text("Volumes")
                    .font(.caption)
                    .fontWeight(.semibold)
                    .foregroundColor(Theme.textSecondary)
                ForEach(appState.volumes) { volume in
                    Button {
                        selectRoot(path: volume.path)
                    } label: {
                        Label(volume.library?.name ?? volume.name,
                              systemImage: volume.isLibrary
                                ? "externaldrive.fill" : "externaldrive")
                            .foregroundColor(isSelectedRoot(volume.path)
                                ? Theme.accentSoft : Theme.textPrimary)
                    }
                    .buttonStyle(.plain)
                }
            }

            Text("Folders are remembered with security-scoped bookmarks; "
                + "removing one never deletes files.")
                .font(.caption)
                .foregroundColor(Theme.textSecondary)
            Spacer()
        }
        .syncCard()
    }

    private func isSelectedRoot(_ path: String) -> Bool {
        rootPath == path
    }

    // MARK: - Browser

    private var filteredItems: [FileItem] {
        if searchText.isEmpty { return items }
        return items.filter {
            $0.name.localizedCaseInsensitiveContains(searchText)
        }
    }

    private var browserCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 10) {
                Button {
                    navigateUp()
                } label: {
                    Image(systemName: "arrow.up")
                }
                .disabled(currentPath == rootPath || currentPath.isEmpty)
                .help("Up one folder")
                Text(currentPath.isEmpty ? "No folder selected" : currentPath)
                    .font(.subheadline)
                    .foregroundColor(Theme.textPrimary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Spacer()
                Button {
                    loadItems()
                } label: {
                    Image(systemName: "arrow.clockwise")
                }
                .help("Reload")
            }

            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass")
                    .foregroundColor(Theme.textSecondary)
                TextField("Filter by name", text: $searchText)
                    .textFieldStyle(.roundedBorder)
            }

            if let loadError = loadError {
                Label(loadError, systemImage: "exclamationmark.triangle.fill")
                    .foregroundColor(Theme.warning)
                    .font(.subheadline)
            }

            List(filteredItems) { item in
                fileRow(item)
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .frame(minHeight: 240)

            selectionBar
            duplicatesSection
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity,
               alignment: .topLeading)
        .syncCard()
    }

    private func fileRow(_ item: FileItem) -> some View {
        HStack(spacing: 10) {
            Button {
                toggleSelection(item.path)
            } label: {
                Image(systemName: selection.contains(item.path)
                    ? "checkmark.square.fill" : "square")
                    .foregroundColor(selection.contains(item.path)
                        ? Theme.accent : Theme.textSecondary)
            }
            .buttonStyle(.plain)

            Image(systemName: item.isDirectory ? "folder.fill" : "doc")
                .foregroundColor(item.isDirectory
                    ? Theme.accentSoft : Theme.textSecondary)

            VStack(alignment: .leading, spacing: 2) {
                Text(item.name)
                    .foregroundColor(Theme.textPrimary)
                    .lineLimit(1)
                Text(item.isDirectory
                    ? "Folder"
                    : "\(Format.bytes(item.size))"
                        + (item.modified.map {
                            " · \(Format.date($0))"
                        } ?? ""))
                    .font(.caption)
                    .foregroundColor(Theme.textSecondary)
            }

            Spacer()

            if item.isDirectory {
                Button {
                    currentPath = item.path
                    selection.removeAll()
                    loadItems()
                } label: {
                    Image(systemName: "chevron.right")
                        .foregroundColor(Theme.textSecondary)
                }
                .buttonStyle(.plain)
                .help("Open folder")
            }
            Button {
                NSWorkspace.shared.activateFileViewerSelecting(
                    [URL(fileURLWithPath: item.path)])
            } label: {
                Image(systemName: "eye")
                    .foregroundColor(Theme.textSecondary)
            }
            .buttonStyle(.plain)
            .help("Reveal in Finder")
        }
        .listRowBackground(Color.clear)
    }

    private var selectionBar: some View {
        HStack(spacing: 10) {
            Text(selection.isEmpty
                ? "Nothing selected"
                : "\(selection.count) selected")
                .font(.caption)
                .foregroundColor(Theme.textSecondary)
            Spacer()
            Button("Copy Selected To…") {
                copySelected()
            }
            .disabled(selection.isEmpty || appState.activeJob != nil)
            Button("Use Folder as Source") {
                appState.pendingSourcePath = currentPath
                appState.selectedTab = .sync
            }
            .disabled(currentPath.isEmpty)
            Button("Use Folder as Destination") {
                appState.pendingDestinationPath = currentPath
                appState.selectedTab = .sync
            }
            .disabled(currentPath.isEmpty)
            Button(isScanningDuplicates
                ? "Scanning…" : "Check Duplicates") {
                checkDuplicates()
            }
            .disabled(currentPath.isEmpty || isScanningDuplicates)
        }
    }

    @ViewBuilder
    private var duplicatesSection: some View {
        if let duplicateSummary = duplicateSummary {
            Divider().background(Theme.border)
            VStack(alignment: .leading, spacing: 8) {
                SectionHeader(title: "Duplicates & Name Collisions",
                              systemImage: "doc.on.doc")
                Text(duplicateSummary)
                    .font(.subheadline)
                    .foregroundColor(Theme.textSecondary)
                ForEach(duplicateGroups) { group in
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Exact duplicates · "
                            + "\(Format.bytes(group.size)) each · "
                            + "\(Format.bytes(group.reclaimableBytes)) "
                            + "reclaimable")
                            .font(.caption)
                            .fontWeight(.semibold)
                            .foregroundColor(Theme.accentSoft)
                        ForEach(group.paths, id: \.self) { path in
                            Text(path)
                                .font(.caption)
                                .foregroundColor(Theme.textPrimary)
                        }
                    }
                }
                ForEach(nameCollisions) { collision in
                    VStack(alignment: .leading, spacing: 2) {
                        Text("Same name, different content: "
                            + collision.name)
                            .font(.caption)
                            .fontWeight(.semibold)
                            .foregroundColor(Theme.warning)
                        ForEach(collision.paths, id: \.self) { path in
                            Text(path)
                                .font(.caption)
                                .foregroundColor(Theme.textPrimary)
                        }
                    }
                }
                Text("Review only — SyncFlow never deletes duplicates "
                    + "automatically.")
                    .font(.caption)
                    .foregroundColor(Theme.textSecondary)
            }
        }
    }

    // MARK: - Loading

    private func selectRoot(path: String) {
        rootPath = path
        currentPath = path
        selection.removeAll()
        duplicateSummary = nil
        duplicateGroups = []
        nameCollisions = []
        loadItems()
    }

    private func navigateUp() {
        let parent = URL(fileURLWithPath: currentPath)
            .deletingLastPathComponent().path
        if parent.count >= rootPath.count {
            currentPath = parent
            selection.removeAll()
            loadItems()
        }
    }

    private func toggleSelection(_ path: String) {
        if selection.contains(path) {
            selection.remove(path)
        } else {
            selection.insert(path)
        }
    }

    private func copySelected() {
        guard let destination = pickFolder(
            message: "Copy the selected items into this folder.")
        else { return }
        // The selection is cleared on navigation, so every selected item
        // is a direct child of the current folder.
        let names = selection
            .map { URL(fileURLWithPath: $0).lastPathComponent }
            .sorted()
        if let error = appState.copySelection(
            names, from: URL(fileURLWithPath: currentPath), to: destination) {
            loadError = error
        } else {
            loadError = nil
            selection.removeAll()
        }
    }

    // Presentational mirror of the Rust engine's scan ignore lists
    // (crates/sync-engine/src/scan.rs) so the file browser hides the
    // same OS noise / metadata the engine never indexes. The engine
    // remains authoritative; this only affects display.
    private static let ignoredNames: Set<String> = [
        ".DS_Store", ".Spotlight-V100", ".Trashes", ".fseventsd",
        "Thumbs.db", "desktop.ini"
    ]
    private static let rootMetadataDirs: Set<String> = ["SyncFlow", ".syncflow"]

    private static func isIgnoredName(_ name: String) -> Bool {
        ignoredNames.contains(name) || name.hasPrefix("._")
    }

    private func loadItems() {
        guard !currentPath.isEmpty else { return }
        let url = URL(fileURLWithPath: currentPath)
        let scoped = url.startAccessingSecurityScopedResource()
        defer {
            if scoped { url.stopAccessingSecurityScopedResource() }
        }
        do {
            let keys: [URLResourceKey] = [
                .isDirectoryKey, .fileSizeKey, .contentModificationDateKey
            ]
            let urls = try FileManager.default.contentsOfDirectory(
                at: url, includingPropertiesForKeys: keys, options: [])
            items = urls.compactMap { child -> FileItem? in
                if Self.isIgnoredName(child.lastPathComponent) {
                    return nil
                }
                // Hide SyncFlow metadata at a browsed root, as the
                // engine does when scanning.
                if currentPath == rootPath
                    && Self.rootMetadataDirs
                        .contains(child.lastPathComponent) {
                    return nil
                }
                let values = try? child.resourceValues(forKeys: Set(keys))
                return FileItem(
                    name: child.lastPathComponent,
                    path: child.path,
                    isDirectory: values?.isDirectory ?? false,
                    size: Int64(values?.fileSize ?? 0),
                    modified: values?.contentModificationDate)
            }.sorted { lhs, rhs in
                if lhs.isDirectory != rhs.isDirectory {
                    return lhs.isDirectory
                }
                return lhs.name.localizedCaseInsensitiveCompare(rhs.name)
                    == .orderedAscending
            }
            loadError = nil
        } catch {
            items = []
            loadError = "Could not read this folder: "
                + error.localizedDescription
        }
    }

    private func checkDuplicates() {
        isScanningDuplicates = true
        duplicateSummary = nil
        appState.scanDuplicates(folder: URL(fileURLWithPath: currentPath)) {
            result in
            isScanningDuplicates = false
            switch result {
            case .success(let scan):
                duplicateGroups = scan.duplicates
                nameCollisions = scan.collisions
                duplicateSummary = "Scanned \(scan.fileCount) file(s): "
                    + "\(scan.duplicates.count) duplicate group(s), "
                    + "\(scan.collisions.count) name collision(s)."
            case .failure(let error):
                duplicateSummary = "Duplicate scan failed: "
                    + error.localizedDescription
            }
        }
    }
}
