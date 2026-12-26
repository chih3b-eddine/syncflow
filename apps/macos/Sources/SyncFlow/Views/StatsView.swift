import SwiftUI
import SyncFlowEngine

/// A file on some device: what the cards count.
private struct Held {
    let path: String
    let size: UInt64
}

struct StatsView: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        ScreenScroll {
            if let overview = model.overview {
                LazyVGrid(columns: cardColumns, spacing: 16) {
                    DeviceStats(name: model.deviceName, seen: "now",
                                files: overview.files.map { Held(path: $0.path, size: $0.size) })
                    ForEach(Array(overview.devices.enumerated()), id: \.element.id) { index, device in
                        DeviceStats(
                            name: device.name,
                            seen: device.syncedAt.isEmpty
                                ? "never synced" : "last sync \(ago(device.syncedAt))",
                            files: device.contents.map { Held(path: $0.path, size: $0.size) },
                            index: index + 1)
                    }
                }
                Note("Other devices show what they held at their last sync. "
                    + "Click a colour for details.")
            } else {
                Note("Nothing to show yet.")
            }
        }
    }
}

private func folderCount(_ files: [Held]) -> Int {
    var folders: Set<Substring> = []
    for file in files {
        for index in file.path.indices where file.path[index] == "/" {
            folders.insert(file.path[..<index])
        }
    }
    return folders.count
}

/// How much of a device one kind of file takes.
private struct Slice: Identifiable {
    let category: Category
    let files: Int
    let size: UInt64

    var id: Category { category }
}

private struct DeviceStats: View {
    @Environment(\.palette) var palette
    let name: String
    let seen: String
    let files: [Held]
    var index = 0
    @State var chosen: Category?

    var body: some View {
        let byType = Dictionary(grouping: files) { Category.of($0.path) }
        let slices: [Slice] = Category.allCases.compactMap { category in
            guard let inside = byType[category] else { return nil }
            return Slice(category: category, files: inside.count,
                         size: inside.reduce(0) { $0 + $1.size })
        }
        let total = files.reduce(UInt64(0)) { $0 + $1.size }

        GlassCard(index: index) {
            HStack {
                Heading(name)
                Spacer()
                Note(seen)
            }
            HStack {
                figure(files.count.formatted(), "files")
                figure(folderCount(files).formatted(), "folders")
                figure(formatBytes(total), "total")
            }
            if !files.isEmpty {
                bar(slices, total: total)
                if let slice = slices.first(where: { $0.category == chosen }) {
                    ItemRow {
                        dot(slice.category)
                        Text(slice.category.rawValue).font(.system(size: 14, weight: .semibold))
                        Spacer()
                        Note("\(count(slice.files, "file")) · \(formatBytes(slice.size)) · "
                            + "\(total == 0 ? 0 : slice.size * 100 / total)%")
                    }
                }
                FlowLayout(spacing: 10) {
                    ForEach(slices) { slice in
                        HStack(spacing: 5) {
                            dot(slice.category)
                            Note(slice.category.rawValue)
                        }
                    }
                }
            }
        }
    }

    private func bar(_ slices: [Slice], total: UInt64) -> some View {
        // Small groups keep enough width to be clicked.
        let weights = slices.map { slice in
            max(total == 0 ? 0 : Double(slice.size) / Double(total), 0.05)
        }
        let sum = weights.reduce(0, +)
        let gap: CGFloat = 3

        return GeometryReader { area in
            let usable = max(area.size.width - gap * CGFloat(slices.count - 1), 0)
            HStack(spacing: gap) {
                ForEach(Array(zip(slices, weights)), id: \.0.id) { slice, weight in
                    let picked = chosen == slice.category
                    Button {
                        chosen = picked ? nil : slice.category
                    } label: {
                        RoundedRectangle(cornerRadius: 6)
                            .fill(Color(hex: slice.category.hex))
                            .overlay(RoundedRectangle(cornerRadius: 6)
                                .strokeBorder(palette.text, lineWidth: picked ? 2 : 0))
                            .frame(height: picked ? 30 : 16)
                            .frame(width: usable * CGFloat(weight / sum), height: 44)
                    }
                    .buttonStyle(Bounce(corner: 8))
                    .help(slice.category.rawValue)
                    .accessibilityLabel("\(slice.category.rawValue) on \(name)")
                }
            }
            .animation(.spring(response: 0.3, dampingFraction: 0.6), value: chosen)
        }
        .frame(height: 44)
    }

    private func dot(_ category: Category) -> some View {
        RoundedRectangle(cornerRadius: 3)
            .fill(Color(hex: category.hex))
            .frame(width: 9, height: 9)
    }

    private func figure(_ value: String, _ name: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(value).font(.system(size: 20, weight: .bold))
            Note(name)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
