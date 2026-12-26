import SwiftUI
import SyncFlowEngine

struct FilesView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette
    @State private var directory = ""
    @State private var query = ""

    var body: some View {
        let listed = entries(model.overview?.files ?? [], in: directory, matching: query)
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 10) {
                Field(placeholder: "Search in your sync folder", text: $query)
                if directory.isEmpty {
                    Note("Sync folder")
                } else {
                    ItemRow(action: up) {
                        Note("‹  Sync folder › "
                            + directory.split(separator: "/").joined(separator: " › "))
                    }
                }
                if model.overview != nil && listed.isEmpty {
                    Note(query.isEmpty ? "This folder is empty." : "Nothing matches.")
                }
                ForEach(listed) { entry in
                    row(entry)
                }
            }
            .padding(.horizontal, 24)
            .padding(.top, 8)
            .padding(.bottom, 110)
        }
        // A different sync folder has different subfolders.
        .onChange(of: model.folder) { _ in directory = "" }
    }

    private func up() {
        directory = (directory as NSString).deletingLastPathComponent
    }

    private func row(_ entry: Entry) -> some View {
        ItemRow(action: entry.isFolder ? { directory = entry.path } : nil) {
            IconTile(symbol: entry.isFolder ? "folder" : "doc")
            VStack(alignment: .leading, spacing: 2) {
                Text(entry.name).lineLimit(1)
                Note(entry.isFolder
                    ? "\(count(entry.files.count, "file")) · \(formatBytes(entry.size))"
                    : formatBytes(entry.size))
            }
            Spacer()
            tags(entry)
        }
    }

    @ViewBuilder
    private func tags(_ entry: Entry) -> some View {
        let devices = model.overview?.devices ?? []
        if !devices.isEmpty {
            HStack(spacing: 6) {
                if entry.files.allSatisfy({ $0.syncedTo.isEmpty }) {
                    Chip("Only here")
                } else {
                    ForEach(devices) { device in
                        chip(device, entry)
                    }
                }
            }
        }
    }

    private func chip(_ device: DeviceSummary, _ entry: Entry) -> Chip {
        let have = entry.files.filter { $0.syncedTo.contains(device.id) }.count
        if have == entry.files.count { return Chip("✓ \(device.name)", color: palette.ok) }
        if have > 0 {
            return Chip("\(have) of \(entry.files.count) on \(device.name)", color: palette.warn)
        }
        return Chip("Not on \(device.name)", color: palette.warn)
    }
}
