import SwiftUI
import SyncFlowEngine

struct StatsView: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        ScreenScroll {
            if let overview = model.overview {
                LazyVGrid(columns: cardColumns, spacing: 16) {
                    DeviceStats(name: model.deviceName, seen: "now",
                                usage: overview.usage)
                    ForEach(Array(overview.devices.enumerated()), id: \.element.id) { index, device in
                        DeviceStats(
                            name: device.name,
                            seen: device.syncedAt.isEmpty
                                ? "never synced" : "last sync \(ago(device.syncedAt))",
                            usage: device.usage,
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

private struct DeviceStats: View {
    @Environment(\.palette) var palette
    let name: String
    let seen: String
    let usage: Usage
    var index = 0
    @State var chosen: FileKind?

    var body: some View {
        GlassCard(index: index) {
            HStack {
                Heading(name)
                Spacer()
                Note(seen)
            }
            HStack {
                figure(usage.files.formatted(), "files")
                figure(usage.folders.formatted(), "folders")
                figure(formatBytes(usage.bytes), "total")
            }
            if !usage.kinds.isEmpty {
                bar
                if let slice = usage.kinds.first(where: { $0.kind == chosen }) {
                    ItemRow {
                        dot(slice.kind)
                        Text(slice.kind.label).font(.system(size: 14, weight: .semibold))
                        Spacer()
                        Note("\(count(Int(slice.files), "file")) · \(formatBytes(slice.bytes)) · "
                            + "\(usage.bytes == 0 ? 0 : slice.bytes * 100 / usage.bytes)%")
                    }
                }
                FlowLayout(spacing: 10) {
                    ForEach(usage.kinds, id: \.kind) { slice in
                        HStack(spacing: 5) {
                            dot(slice.kind)
                            Note(slice.kind.label)
                        }
                    }
                }
            }
        }
    }

    private var bar: some View {
        let slices = usage.kinds
        // Small groups keep enough width to be clicked.
        let weights = slices.map { slice in
            max(usage.bytes == 0 ? 0 : Double(slice.bytes) / Double(usage.bytes), 0.05)
        }
        let sum = weights.reduce(0, +)
        let gap: CGFloat = 3

        return GeometryReader { area in
            let usable = max(area.size.width - gap * CGFloat(slices.count - 1), 0)
            HStack(spacing: gap) {
                ForEach(Array(zip(slices, weights)), id: \.0.kind) { slice, weight in
                    let picked = chosen == slice.kind
                    Button {
                        chosen = picked ? nil : slice.kind
                    } label: {
                        RoundedRectangle(cornerRadius: 6)
                            .fill(Color(hex: slice.kind.hex))
                            .overlay(RoundedRectangle(cornerRadius: 6)
                                .strokeBorder(palette.text, lineWidth: picked ? 2 : 0))
                            .frame(height: picked ? 30 : 16)
                            .frame(width: usable * CGFloat(weight / sum), height: 44)
                    }
                    .buttonStyle(Bounce(corner: 8))
                    .help(slice.kind.label)
                    .accessibilityLabel("\(slice.kind.label) on \(name)")
                }
            }
            .animation(.spring(response: 0.3, dampingFraction: 0.6), value: chosen)
        }
        .frame(height: 44)
    }

    private func dot(_ kind: FileKind) -> some View {
        RoundedRectangle(cornerRadius: 3)
            .fill(Color(hex: kind.hex))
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
