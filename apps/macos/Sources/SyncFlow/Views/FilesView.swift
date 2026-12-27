import SwiftUI
import SyncFlowEngine

struct FilesView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette

    var body: some View {
        let view = model.fileView
        let listed = entries(model.overview?.files ?? [], view)
        let filters = (view.fileExtension.isEmpty ? 0 : 1) + (view.device == nil ? 0 : 1)

        ScrollView {
            LazyVStack(alignment: .leading, spacing: 10) {
                PathBar(root: (model.folder as NSString).lastPathComponent,
                        directory: view.directory, open: open)
                Field(placeholder: "Search by name", text: $model.fileView.query)
                HStack(spacing: 8) {
                    ToolChip(title: filters == 0 ? "Filter" : "Filtered (\(filters))",
                             selected: filters > 0,
                             symbol: "line.3.horizontal.decrease") { model.sheet = .filter }
                    ToolChip(title: "Sort: \(view.sort.rawValue)",
                             symbol: "arrow.up.arrow.down") { model.sheet = .sort }
                }
                if model.overview != nil && listed.isEmpty {
                    Note(view.filtering ? "Nothing matches." : "This folder is empty.")
                }
                ForEach(listed) { entry in
                    row(entry)
                }
            }
            .padding(.horizontal, 24)
            .padding(.top, 8)
            .padding(.bottom, 130)
        }
    }

    private func open(_ directory: String) {
        model.fileView = FileView(directory: directory, sort: model.fileView.sort)
    }

    private func row(_ entry: Entry) -> some View {
        ItemRow(action: {
            if entry.isFolder {
                open(entry.path)
            } else if let file = entry.files.first {
                model.sheet = .preview(file, duplicate: nil)
            }
        }, folder: entry.isFolder) {
            if entry.isFolder {
                Image(systemName: "folder.fill")
                    .font(.system(size: 19))
                    .foregroundColor(.white)
                    .frame(width: 46, height: 46)
                    .background(Brand.button, in: RoundedRectangle(cornerRadius: 16,
                                                                   style: .continuous))
            } else {
                IconTile(symbol: symbol(entry.name))
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(entry.name).lineLimit(1)
                Note(detail(entry))
            }
            Spacer()
            tags(entry)
        }
    }

    private func symbol(_ name: String) -> String {
        switch Category.of(name) {
        case .photos: return "photo"
        case .music: return "music.note"
        case .videos: return "film"
        default: return "doc"
        }
    }

    private func detail(_ entry: Entry) -> String {
        let rest = "\(formatBytes(entry.size)) · \(day(entry.modified))"
        return entry.isFolder ? "\(count(entry.files.count, "file")) · \(rest)" : rest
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

/// Where you are; every step can be clicked. No background, to set it apart.
private struct PathBar: View {
    @Environment(\.palette) var palette
    let root: String
    let directory: String
    let open: (String) -> Void

    var body: some View {
        let parts = directory.split(separator: "/").map(String.init)
        let names = [root] + parts
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 2) {
                ForEach(Array(names.enumerated()), id: \.offset) { index, name in
                    if index > 0 { Note("›") }
                    Button {
                        open(parts.prefix(index).joined(separator: "/"))
                    } label: {
                        Text(name)
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundColor(index == parts.count
                                ? palette.text : palette.accentText)
                            .lineLimit(1)
                            .padding(.horizontal, 6)
                            .frame(minHeight: 28)
                    }
                    .buttonStyle(Bounce(corner: 10))
                }
            }
        }
    }
}
