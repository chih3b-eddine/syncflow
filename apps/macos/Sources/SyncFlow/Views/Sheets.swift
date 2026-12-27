import SwiftUI
import SyncFlowEngine

/// Panels that slide up over a dimmed window.
struct SheetHost: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette

    var body: some View {
        ZStack(alignment: .bottom) {
            if let sheet = model.sheet {
                Color.black.opacity(0.45)
                    .ignoresSafeArea()
                    .onTapGesture { model.close() }
                    .transition(.opacity)
                VStack(alignment: .leading, spacing: 12) {
                    HStack {
                        Heading(title(sheet))
                        Spacer()
                        RoundButton(symbol: "xmark", label: "Close") { model.close() }
                            .keyboardShortcut(.cancelAction)
                    }
                    SheetContent(sheet: sheet)
                }
                .padding(20)
                .frame(maxWidth: isPreview(sheet) ? 640 : 480)
                .glass(34, fill: palette.sheet)
                .padding(16)
                .transition(.move(edge: .bottom))
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
        .animation(model.motion.animation(0.5), value: model.sheet)
    }

    private func isPreview(_ sheet: Sheet) -> Bool {
        switch sheet {
        case .preview, .deletedPreview: return true
        default: return false
        }
    }

    private func title(_ sheet: Sheet) -> String {
        switch sheet {
        case .add: return "Add a device"
        case .addComputer: return "Computer or phone"
        case .showCode: return "Scan this code"
        case .typeCode: return "Type a code"
        case .addDrive: return "SSD or USB drive"
        case .remove(let device): return "Remove \(device.name)?"
        case .approve(let approval):
            return "\(count(approval.pending.count, "deletion")) to approve"
        case .deleted: return "Recently deleted"
        case .preview(let file, _): return (file.path as NSString).lastPathComponent
        case .deletedPreview(let file, _): return (file.path as NSString).lastPathComponent
        case .demo: return "Pop-up preview"
        case .filter: return "Filter"
        case .sort: return "Sort by"
        case .checked: return "Updates"
        }
    }
}

private struct SheetContent: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette
    let sheet: Sheet

    var body: some View {
        switch sheet {
        case let .preview(file, duplicate):
            FilePreview(url: model.location(of: file.path))
                .id(file.path)
            if let duplicate {
                Note(file.path)
                if duplicate.mayChange {
                    PillButton(title: duplicate.removing ? "Keep this copy" : "Remove this copy",
                               primary: false, wide: true,
                               color: duplicate.removing ? palette.ok : palette.bad) {
                        model.duplicateChoices[file.path] = !duplicate.removing
                        model.close()
                    }
                }
            }
        case let .deletedPreview(file, files):
            FilePreview(url: URL(fileURLWithPath: file.location))
                .id(file.id)
            PillButton(title: "Restore", wide: true) { model.restore(file) }
            PillButton(title: "Back to Recently deleted", primary: false, wide: true) {
                model.sheet = .deleted(files)
            }
        case .demo:
            ItemRow {
                Note("This is how pop-ups arrive, with your speed and easing.")
            }
            PillButton(title: "Close", wide: true) { model.close() }
            PillButton(title: "Play it again", primary: false, wide: true) { model.replayDemo() }
        case .filter:
            FilterSheet()
        case .sort:
            ForEach(SortBy.allCases, id: \.self) { sort in
                ItemRow(action: {
                    model.fileView.sort = sort
                    model.close()
                }) {
                    Text(sort.help)
                    Spacer()
                    if model.fileView.sort == sort {
                        Image(systemName: "checkmark").foregroundColor(palette.accentText)
                    }
                }
            }
        case let .checked(update, failed):
            checked(update, failed: failed)
        case .add:
            choice("Computer or phone", "Show your code, or type theirs") {
                model.sheet = .addComputer
            }
            choice("SSD or USB drive", "Plug it in and choose a folder on it") {
                model.sheet = .addDrive
            }
        case .addComputer:
            choice("Show my QR code", "Scan it with SyncFlow on your phone") { model.showCode() }
            choice("Type a code", "Shown by SyncFlow on the other device") {
                model.sheet = .typeCode
            }
        case let .showCode(link, address, code):
            codeView(link: link, address: address, code: code)
        case .typeCode:
            TypeCodeView()
        case .addDrive:
            let volumes = model.volumes()
            if volumes.isEmpty { Note("Plug in a drive, then open this again.") }
            ForEach(volumes, id: \.path) { volume in
                choice(volume.lastPathComponent, "Choose or create a folder on it") {
                    model.addDrive(volume)
                }
            }
        case .remove(let device):
            let kind = device.kind == .drive ? "drive" : "device"
            Note("It stops syncing with this \(kind). No files are deleted on either side.")
            PillButton(title: "Remove \(kind)", primary: false, wide: true, color: palette.bad) {
                model.forget(device)
            }
        case .approve(let approval):
            ApproveView(approval: approval)
        case .deleted(let files):
            if files.isEmpty { Note("Nothing was deleted in the last 30 days.") }
            if !files.isEmpty { Note("Click a file to preview it.") }
            scrolling(files.count) {
                ForEach(files.prefix(200)) { file in
                    ItemRow {
                        RowOpener(action: { model.sheet = .deletedPreview(file, files) }) {
                            Text(file.path).lineLimit(2)
                            Note(formatBytes(file.size))
                        }
                        PillButton(title: "Restore", primary: false) { model.restore(file) }
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func checked(_ update: AvailableUpdate?, failed: Bool) -> some View {
        VStack(spacing: 10) {
            Image(nsImage: Logo.image)
                .resizable()
                .frame(width: 84, height: 84)
                .clipShape(RoundedRectangle(cornerRadius: 22, style: .continuous))
                .accessibilityHidden(true)
            if failed {
                Heading("Could not check for updates")
                Note("Check your connection and try again.")
            } else if let update {
                Heading("Version \(update.version) is available")
            } else {
                Heading("SyncFlow is up to date")
                Note("You have version \(SyncFlowVersion.current).")
            }
        }
        .frame(maxWidth: .infinity)
        if let update, !failed {
            Link("Get version \(update.version)", destination: update.releaseURL)
                .foregroundColor(palette.accentText)
        }
        PillButton(title: update == nil || failed ? "OK" : "Later", wide: true) { model.close() }
    }

    private func choice(_ title: String, _ help: String, action: @escaping () -> Void) -> some View {
        ItemRow(action: action) {
            VStack(alignment: .leading, spacing: 2) {
                Heading(title)
                Note(help)
            }
        }
    }

    private func codeView(link: String, address: String, code: String) -> some View {
        VStack(spacing: 10) {
            if let image = qrImage(link) {
                // Cameras need dark on white, whatever the theme.
                Image(nsImage: image)
                    .interpolation(.none)
                    .resizable()
                    .frame(width: 220, height: 220)
                    .padding(8)
                    .background(Color.white, in: RoundedRectangle(cornerRadius: 20))
                    .accessibilityLabel("Pairing QR code")
            }
            Note("Or type address \(address) and code \(code)")
            InfinitySpinner(width: 36)
            Note("Keep this open until the other device says it is paired.")
        }
        .frame(maxWidth: .infinity)
    }
}

/// Long lists scroll inside the sheet; short ones keep it small.
@ViewBuilder
private func scrolling<Content: View>(_ rows: Int,
                                      @ViewBuilder content: () -> Content) -> some View {
    if rows > 5 {
        ScrollView { VStack(spacing: 10, content: content) }.frame(height: 340)
    } else {
        VStack(spacing: 10, content: content)
    }
}

private struct TypeCodeView: View {
    @EnvironmentObject private var model: AppModel
    @State private var address = ""
    @State private var code = ""

    var body: some View {
        Field(placeholder: "Address, for example 192.168.1.20", text: $address)
        Field(placeholder: "Pairing code", text: $code)
        Note("Scanning a QR code is safer: it also proves you reached the right device.")
        PillButton(title: "Pair", wide: true) { model.pair(address: address, code: code) }
            .disabled(address.isEmpty || code.isEmpty)
    }
}

private struct ApproveView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette
    let approval: Approval
    @State private var kept: Set<String> = []

    /// Only what was shown is answered.
    private var shown: [PendingDeletion] { Array(approval.pending.prefix(200)) }

    var body: some View {
        Note("These were deleted on one device. Nothing is removed until you confirm. "
            + "Keep puts a file back where it was deleted.")
        scrolling(shown.count) {
            ForEach(shown, id: \.path) { item in
                let keep = kept.contains(item.path)
                ItemRow(action: {
                    if keep { kept.remove(item.path) } else { kept.insert(item.path) }
                }) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(item.path).lineLimit(2)
                        Note(item.deletedOn == .thisDevice
                            ? "Deleted on this Mac" : "Deleted on \(approval.deviceName)")
                    }
                    Spacer()
                    Chip(keep ? "Keep" : "Delete", color: keep ? palette.ok : palette.bad)
                }
            }
        }
        if approval.pending.count > shown.count {
            Note("The other \(approval.pending.count - shown.count) are asked about after these.")
        }
        PillButton(title: "Confirm and finish sync", wide: true) {
            let decisions = Dictionary(uniqueKeysWithValues: shown.map {
                ($0.path, kept.contains($0.path) ? Decision.keep : Decision.delete)
            })
            model.confirm(approval, decisions: decisions)
        }
        PillButton(title: "Keep all for now", primary: false, wide: true) { model.close() }
    }
}

private struct FilterSheet: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        let files = model.overview?.files ?? []
        let devices = model.overview?.devices ?? []
        let matching = entries(files, model.fileView).count

        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                Note("File type")
                FlowLayout {
                    ForEach(Array(extensions(files).prefix(30)), id: \.self) { name in
                        let on = model.fileView.fileExtension == name
                        ToolChip(title: ".\(name)", selected: on) {
                            model.fileView.fileExtension = on ? "" : name
                        }
                    }
                }
                if !devices.isEmpty {
                    Note("Synced devices")
                    FlowLayout {
                        ForEach(devices) { device in
                            chip("On \(device.name)", .on(device.id))
                            chip("Not on \(device.name)", .notOn(device.id))
                        }
                        chip("Only here", .onlyHere)
                    }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(2)
        }
        .frame(maxHeight: 300)
        PillButton(title: "Show \(count(matching, "result"))", wide: true) { model.close() }
        PillButton(title: "Clear filters", primary: false, wide: true) {
            model.fileView = FileView(directory: model.fileView.directory,
                                      sort: model.fileView.sort)
        }
    }

    private func chip(_ title: String, _ filter: DeviceFilter) -> ToolChip {
        let on = model.fileView.device == filter
        return ToolChip(title: title, selected: on) {
            model.fileView.device = on ? nil : filter
        }
    }
}
