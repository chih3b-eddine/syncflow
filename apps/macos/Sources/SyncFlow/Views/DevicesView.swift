import SwiftUI
import SyncFlowEngine

/// A screen that scrolls under the floating dock, so it ends with room for it.
struct ScreenScroll<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        ScrollView {
            VStack(spacing: 10, content: content)
                .padding(.horizontal, 16)
                .padding(.top, 2)
                .padding(.bottom, 84)
        }
    }
}

func deviceSymbol(_ device: DeviceSummary) -> String {
    if device.kind == .drive { return "externaldrive" }
    return device.platform == "android" ? "iphone" : "laptopcomputer"
}

struct DevicesView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette

    var body: some View {
        ScreenScroll {
            FlatList {
                FlatRow(height: 26) {
                    Color.clear.frame(width: 18, height: 1)
                    ColumnTitle("Device").frame(maxWidth: .infinity, alignment: .leading)
                    ColumnTitle("Status").frame(maxWidth: .infinity, alignment: .leading)
                    ColumnTitle("Rules").frame(maxWidth: .infinity, alignment: .leading)
                    Color.clear.frame(width: 30, height: 1)
                }
                thisDevice
                ForEach(model.overview?.devices ?? []) { DeviceRow(device: $0) }
            }
            if model.usbPhone == .waiting {
                GlassCard {
                    Heading("Phone on the cable")
                    Note("Unlock it and open SyncFlow. If Android asks whether to open "
                        + "SyncFlow for this USB accessory, choose OK.")
                }
            }
            if model.overview?.devices.isEmpty == true {
                GlassCard(index: 1) {
                    Heading("Add your first device")
                    Note("Press “Add a device” at the top to pair your phone, or to add an SSD. "
                        + "Then add a rule to choose which folders are kept in sync.")
                }
            }
        }
    }

    private var thisDevice: some View {
        FlatRow(height: 44) {
            Image(systemName: "laptopcomputer").frame(width: 18)
            Text(model.deviceName).fontWeight(.semibold).lineLimit(1)
                .frame(maxWidth: .infinity, alignment: .leading)
            Chip("This Mac", color: palette.accentText)
                .frame(maxWidth: .infinity, alignment: .leading)
            Group {
                if let overview = model.overview {
                    Note("\(count(Int(overview.usage.files), "file")) · "
                        + "\(count(Int(overview.usage.folders), "folder")) · "
                        + formatBytes(overview.usage.bytes))
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Color.clear.frame(width: 30, height: 1)
        }
    }
}

private struct DeviceRow: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette
    let device: DeviceSummary

    private var online: Bool { model.connected.contains(device.id) }
    private var isDrive: Bool { device.kind == .drive }
    private var rules: [RuleSummary] {
        model.overview?.rules.filter { $0.device == device.id } ?? []
    }

    var body: some View {
        FlatRow(height: 44) {
            Image(systemName: deviceSymbol(device)).frame(width: 18)
            Text(device.name).fontWeight(.semibold).lineLimit(1)
                .frame(maxWidth: .infinity, alignment: .leading)
            Text(connection)
                .font(.system(size: 13))
                .foregroundColor(online ? palette.ok : palette.mute)
                .lineLimit(1)
                .frame(maxWidth: .infinity, alignment: .leading)
            RowOpener(action: {
                if rules.isEmpty {
                    model.newRule(with: device.id)
                } else {
                    model.deviceFilter = device.id
                    model.show(.rules)
                }
            }) {
                (Text(rules.isEmpty ? "No rules yet" : rules.map(\.name).joined(separator: ", "))
                    + Text(rules.isEmpty ? " · Add a rule" : " · \(count(rules.count, "rule"))")
                        .foregroundColor(palette.accentText))
                    .font(.system(size: 13))
                    .lineLimit(1)
            }
            RoundButton(symbol: "ellipsis", label: "Remove \(device.name)", filled: false) {
                model.sheet = .remove(device)
            }
        }
    }

    private var connection: String {
        if online && model.onUsb.contains(device.id) { return "● Connected over USB" }
        if online { return isDrive ? "● Plugged in" : "● Connected over Wi-Fi" }
        return isDrive ? "○ Paired · not plugged in" : "○ Paired · not reachable"
    }
}
