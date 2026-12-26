import SwiftUI
import SyncFlowEngine

struct StatsView: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        ScreenScroll {
            if let overview = model.overview {
                cards(overview)
            } else {
                Note("Nothing to show yet.")
            }
        }
    }

    private func cards(_ overview: Overview) -> some View {
        let files = overview.files
        let devices = overview.devices
        let total = files.count
        let everywhere = files.filter { file in
            devices.allSatisfy { file.syncedTo.contains($0.id) }
        }.count
        let share = total == 0 || devices.isEmpty ? "–" : "\(everywhere * 100 / total)%"
        let sizes = Dictionary(grouping: files) { Category.of($0.path) }
            .mapValues { $0.reduce(UInt64(0)) { $0 + $1.size } }

        return LazyVGrid(columns: cardColumns, spacing: 16) {
            GlassCard {
                Note("In your sync folder")
                Text(formatBytes(overview.totalBytes))
                    .font(.system(size: 34, weight: .bold))
                HStack {
                    figure(total.formatted(), "files")
                    figure(overview.folders.formatted(), "folders")
                    figure(share, "on every device")
                }
            }
            GlassCard(index: 1) {
                Heading("Files per device")
                Meter(label: model.deviceName, detail: total.formatted(),
                      fraction: total == 0 ? 0 : 1)
                ForEach(devices) { device in
                    let have = files.filter { $0.syncedTo.contains(device.id) }.count
                    let missing = total - have
                    Meter(label: device.name,
                          detail: missing == 0 ? have.formatted()
                              : "\(have.formatted()) · \(missing.formatted()) missing",
                          fraction: total == 0 ? 0 : Double(have) / Double(total))
                }
                Note("As of each device's last sync.")
            }
            GlassCard(index: 2) {
                Heading("What takes the space")
                ForEach(Category.allCases, id: \.self) { category in
                    let size = sizes[category] ?? 0
                    Meter(label: category.rawValue, detail: formatBytes(size),
                          fraction: overview.totalBytes == 0
                              ? 0 : Double(size) / Double(overview.totalBytes))
                }
            }
        }
    }

    private func figure(_ value: String, _ name: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(value).font(.system(size: 20, weight: .bold))
            Note(name)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
