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

/// Cards sit three across in a wide window.
let cardColumns = [GridItem(.adaptive(minimum: 300), spacing: 16, alignment: .top)]

func deviceSymbol(_ device: DeviceSummary) -> String {
    if device.kind == .drive { return "externaldrive" }
    return device.platform == "android" ? "iphone" : "laptopcomputer"
}

struct DevicesView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette

    var body: some View {
        ScreenScroll {
            LazyVGrid(columns: cardColumns, spacing: 16) {
                thisDevice
                if let conflicts = model.overview?.conflicts.count, conflicts > 0 {
                    GlassCard {
                        Heading(conflicts == 1 ? "1 file has two versions"
                            : "\(count(conflicts, "file")) have two versions")
                        Note("Changed on two devices before they synced. "
                            + "Choose which version to keep on all of them.")
                        PillButton(title: "Choose", wide: true) { model.sheet = .conflicts }
                    }
                }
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
                        Note("Press + at the top to pair your phone, or to add an SSD. Everything in "
                            + "your sync folder is then kept the same on both.")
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
            FolderPath(path: model.folder) { model.changeFolder() }
            if let overview = model.overview {
                Note("\(count(Int(overview.usage.files), "file")) · "
                    + "\(count(Int(overview.usage.folders), "folder")) · \(formatBytes(overview.usage.bytes))")
            }
        }
    }
}

struct FolderPath: View {
    @Environment(\.palette) private var palette
    let path: String
    var change: (() -> Void)?

    var body: some View {
        ItemRow(action: change) {
            Image(systemName: "folder")
            Text(path.isEmpty ? "Shown after the first sync"
                : (path as NSString).abbreviatingWithTildeInPath)
                .font(.system(size: 13))
                .lineLimit(2)
                .truncationMode(.middle)
            Spacer()
            if change != nil { Note("Change", color: palette.accentText) }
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
    private var paused: Bool { model.paused.contains(device.id) }
    private var running: RunState? {
        model.running?.deviceId == device.id ? model.running : nil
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
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 2) {
                    Note(state.text, color: state.color)
                    Note("Last sync: \(ago(device.syncedAt))")
                }
                Spacer()
                action
            }
            if let progress = running?.progress { Bar(fraction: progress) }
            // A folder is changed on the device that owns it.
            FolderPath(path: device.folder)
            ItemRow(action: { model.sheet = .mode(device) }) {
                Image(systemName: device.mode == .twoWay ? "arrow.left.arrow.right" : "arrow.right")
                Text(modeName(device.mode, from: device.source, here: "this Mac", there: device.name))
                    .font(.system(size: 13))
                    .lineLimit(2)
                Spacer()
                Note("Change", color: palette.accentText)
            }
            .disabled(running != nil)
        }
    }

    private var connection: String {
        if online && model.onUsb.contains(device.id) { return "● Connected over USB" }
        if online { return isDrive ? "● Plugged in" : "● Connected over Wi-Fi" }
        return isDrive ? "○ Paired · not plugged in" : "○ Paired · not reachable"
    }

    private var state: (text: String, color: Color) {
        if let running {
            let text = running.progress == nil ? "Comparing folders" : "Copying files"
            return (text, palette.accentText)
        }
        if paused { return ("Paused", palette.warn) }
        if device.syncedAt.isEmpty { return ("Never synced", palette.warn) }
        if device.waiting > 0 {
            return ("\(count(Int(device.waiting), "change")) to sync", palette.warn)
        }
        return ("Synced", palette.ok)
    }

    @ViewBuilder
    private var action: some View {
        if running != nil {
            PillButton(title: "Pause", primary: false,
                       symbol: "arrow.triangle.2.circlepath", spinning: true) { model.pauseSync() }
        } else if isDrive && !online {
            Chip("Plug in to sync")
        } else {
            PillButton(title: paused ? "Resume" : "Sync",
                       symbol: "arrow.triangle.2.circlepath") { model.sync(device) }
                .disabled(model.running != nil)
        }
    }
}
