import SwiftUI
import SyncFlowEngine

/// A screen that scrolls under the floating dock, so it ends with room for it.
struct ScreenScroll<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        ScrollView {
            VStack(spacing: 16, content: content)
                .padding(.horizontal, 24)
                .padding(.top, 8)
                .padding(.bottom, 130)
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
            CompactGrid {
                thisDevice
                ForEach(Array((model.overview?.devices ?? []).enumerated()), id: \.element.id) {
                    DeviceCard(device: $0.element, index: $0.offset + 1)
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
                        Note("Press + at the top to pair your phone, or to add an SSD. Then add a "
                            + "rule to choose which folders are kept in sync.")
                    }
                }
            }
        }
    }

    private var thisDevice: some View {
        GlassCard {
            HStack(spacing: 12) {
                IconTile(symbol: "laptopcomputer")
                VStack(alignment: .leading, spacing: 2) {
                    Heading(model.deviceName)
                    Note("This Mac")
                }
                Spacer()
                Chip("This Mac", color: palette.accentText)
            }
            if let overview = model.overview {
                Note("\(count(Int(overview.usage.files), "file")) · "
                    + "\(count(Int(overview.usage.folders), "folder")) · \(formatBytes(overview.usage.bytes))")
            }
        }
    }
}

private struct DeviceCard: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette
    let device: DeviceSummary
    let index: Int

    private var online: Bool { model.connected.contains(device.id) }
    private var isDrive: Bool { device.kind == .drive }
    private var rules: [RuleSummary] {
        model.overview?.rules.filter { $0.device == device.id } ?? []
    }

    var body: some View {
        GlassCard(index: index) {
            HStack(spacing: 12) {
                IconTile(symbol: deviceSymbol(device))
                VStack(alignment: .leading, spacing: 2) {
                    Heading(device.name)
                    Note(connection, color: online ? palette.ok : palette.mute)
                }
                Spacer()
                RoundButton(symbol: "ellipsis", label: "Remove \(device.name)", filled: false) {
                    model.sheet = .remove(device)
                }
            }
            ItemRow(action: {
                if rules.isEmpty {
                    model.newRule(with: device.id)
                } else {
                    model.deviceFilter = device.id
                    model.show(.rules)
                }
            }) {
                Text(rules.isEmpty ? "No rules yet" : rules.map(\.name).joined(separator: ", "))
                    .font(.system(size: 14))
                    .lineLimit(2)
                Spacer()
                Note(rules.isEmpty ? "Add a rule" : count(rules.count, "rule"),
                     color: palette.accentText)
            }
        }
    }

    private var connection: String {
        if online && model.onUsb.contains(device.id) { return "● Connected over USB" }
        if online { return isDrive ? "● Plugged in" : "● Connected over Wi-Fi" }
        return isDrive ? "○ Paired · not plugged in" : "○ Paired · not reachable"
    }
}
