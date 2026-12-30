import SwiftUI
import SyncFlowEngine

/// Moves a sheet as one piece. With SwiftUI's own `.move`, a picture that loads
/// during the slide jumps ahead to where the sheet will end.
struct SlideDown: GeometryEffect {
    /// 0 in place, 1 below the window.
    var by: CGFloat

    var animatableData: CGFloat {
        get { by }
        set { by = newValue }
    }

    func effectValue(size: CGSize) -> ProjectionTransform {
        ProjectionTransform(CGAffineTransform(translationX: 0, y: by * size.height))
    }
}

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
                .transition(.modifier(active: SlideDown(by: 1), identity: SlideDown(by: 0)))
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
        // A sheet on its way out must not catch clicks meant for what is behind it.
        .allowsHitTesting(model.sheet != nil)
        .animation(model.sheet == nil ? .easeOut(duration: 0.2) : Motion.spring(0.5),
                   value: model.sheet)
    }

    private func isPreview(_ sheet: Sheet) -> Bool {
        switch sheet {
        case .preview, .deletedPreview, .conflicts: return true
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
        case .mode(let device): return "Sync mode for \(device.name)"
        case .approve(let approval):
            return "\(count(approval.pending.count, "deletion")) to approve"
        case .deleted(_, let replaced, _):
            return (replaced ? "Earlier versions" : "Recently deleted") + " on this Mac"
        case .conflicts: return "Choose a version"
        case let .failed(files, name):
            return "\(count(files.count, "file")) not synced with \(name)"
        case .notice(let title, _, _): return title
        case .pairing: return "Pairing…"
        case .reset: return "Reset settings?"
        case .preview(let path, _): return (path as NSString).lastPathComponent
        case .deletedPreview(let file, _, _): return (file.path as NSString).lastPathComponent
        case .filter: return "Filter"
        case .sort: return "Sort by"
        case .deleteCopies: return "Delete old copies on this Mac?"
        case .limitCopies(let limit, _): return "Limit old copies to \(limitName(limit))?"
        case .checked: return "Updates"
        }
    }
}

/// Deletes the file in the preview for good, at the second click.
private struct DeleteForGood: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette
    let file: TrashedFile
    let replaced: Bool
    @State private var sure = false

    var body: some View {
        if sure { Note("This deletes the copy on this Mac. You can’t undo this.") }
        PillButton(title: sure ? "Yes, delete it for good" : "Delete for good",
                   primary: false, wide: true, color: palette.bad) {
            if sure { model.deleteForGood(file, replaced: replaced) } else { sure = true }
        }
    }
}

private struct DeleteCopiesView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette
    @State private var deleted = true
    @State private var replaced = true

    var body: some View {
        if let copies = model.copies {
            let frees = (deleted ? copies.deleted : 0) + (replaced ? copies.replaced : 0)
            Note("They can’t be restored after this. Your current files stay."
                + (model.hasDrives ? " Copies on your drives stay too." : ""))
            if copies.deleted > 0 {
                SwitchRow(title: "Deleted files", help: formatBytes(copies.deleted),
                          isOn: $deleted)
            }
            if copies.replaced > 0 {
                SwitchRow(title: "Earlier versions", help: formatBytes(copies.replaced),
                          isOn: $replaced)
            }
            PillButton(title: "Delete \(formatBytes(frees)) for good", primary: false, wide: true,
                       color: palette.bad) {
                model.deleteCopies(deleted: deleted, replaced: replaced)
            }
            .disabled(frees == 0)
        }
    }
}

private struct SheetContent: View {
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var updates: UpdateChecker
    @Environment(\.palette) private var palette
    let sheet: Sheet

    var body: some View {
        switch sheet {
        case let .preview(path, duplicate):
            FilePreview(url: model.location(of: path))
                .id(path)
            if let duplicate {
                Note(path)
                if duplicate.mayChange {
                    PillButton(title: duplicate.removing ? "Keep this copy" : "Remove this copy",
                               primary: false, wide: true,
                               color: duplicate.removing ? palette.ok : palette.bad) {
                        model.duplicateChoices[path] = !duplicate.removing
                        model.close()
                    }
                }
            }
        case let .deletedPreview(file, files, replaced):
            FilePreview(url: URL(fileURLWithPath: file.location))
                .id(file.id)
            PillButton(title: "Restore", wide: true) { model.restore(file, replaced: replaced) }
            DeleteForGood(file: file, replaced: replaced)
                .id(file.id)
            PillButton(title: "Back to the list", primary: false, wide: true) {
                model.sheet = .deleted(files, replaced: replaced)
            }
        case .conflicts:
            ConflictsView()
        case let .failed(files, name):
            Note("The other files were synced. "
                + "These are tried again at the next sync with \(name).")
            scrolling(files.count) {
                ForEach(files.prefix(200), id: \.path) { file in
                    ItemRow {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(file.path).lineLimit(2)
                            Note(failureText(file, here: "this Mac", there: name))
                        }
                        Spacer()
                    }
                }
            }
        case .pairing:
            InfinitySpinner(width: 56).padding(20).frame(maxWidth: .infinity)
        case let .notice(_, text, conflicts):
            Note(text)
            if conflicts {
                PillButton(title: "Choose a version", primary: false, wide: true) {
                    model.sheet = .conflicts
                }
            }
            PillButton(title: "OK", wide: true) { model.close() }
        case .reset:
            Note("Only on this Mac. Your files, sync folder and paired devices stay. "
                + "The name of this Mac is reset too.")
            PillButton(title: "Reset settings", primary: false, wide: true, color: palette.bad) {
                model.resetSettings(updates)
            }
        case .filter:
            FilterSheet()
        case .sort:
            ForEach(SortBy.all, id: \.self) { sort in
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
        case let .limitCopies(limit, frees):
            if frees > 0 {
                Note("This deletes \(formatBytes(frees)) of deleted and replaced files for good, "
                    + "on this Mac and on drives plugged into it, the oldest first. "
                    + "Your current files stay.")
            }
            if model.hasDrives {
                Note("Drives that are not plugged in follow at their next sync with this Mac.")
            }
            PillButton(title: frees > 0 ? "Delete old copies" : "Set the limit",
                       primary: false, wide: true, color: palette.bad) {
                model.applyLimit(limit)
            }
        case .deleteCopies:
            DeleteCopiesView()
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
            if !model.usbPhones {
                Note("For a phone on a USB cable, first turn on “Phones over USB” in Settings.")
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
            Note("\(device.name) and this Mac stop syncing. "
                + "No files are deleted on either of them.")
            PillButton(title: "Remove \(kind)", primary: false, wide: true, color: palette.bad) {
                model.forget(device)
            }
        case .mode(let device):
            ModeView(device: device)
        case .approve(let approval):
            ApproveView(approval: approval)
        case let .deleted(files, replaced, restored):
            let nothing = replaced ? "replaced" : "deleted"
            if !restored.isEmpty { Note("✓ Restored \(restored)", color: palette.ok) }
            if files.isEmpty { Note("SyncFlow \(nothing) no files on this Mac in the last 30 days.") }
            if !files.isEmpty { Note("Files a sync or you \(nothing) on this Mac. Click one to preview it.") }
            scrolling(files.count) {
                ForEach(files.prefix(200)) { file in
                    ItemRow {
                        RowOpener(action: {
                            model.sheet = .deletedPreview(file, files, replaced: replaced)
                        }) {
                            Text(file.path).lineLimit(2)
                            Note("\(formatBytes(file.size)) · \(nothing) \(day(file.since))")
                        }
                        PillButton(title: "Restore", primary: false) {
                            model.restore(file, replaced: replaced)
                        }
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

private struct ModeView: View {
    @EnvironmentObject private var model: AppModel
    let device: DeviceSummary
    @State private var mode: SyncMode
    @State private var source: Side

    private let modes: [SyncMode] = [.twoWay, .mirror, .backup]

    init(device: DeviceSummary) {
        self.device = device
        _mode = State(initialValue: device.mode)
        _source = State(initialValue: device.source)
    }

    var body: some View {
        DragSegments(titles: ["Both ways", "Mirror", "Backup"],
                     selected: modes.firstIndex(of: mode) ?? 0) { mode = modes[$0] }
        if mode != .twoWay {
            Note("Files come from")
            DragSegments(titles: ["This Mac", device.name],
                         selected: source == .thisDevice ? 0 : 1) {
                source = $0 == 0 ? .thisDevice : .otherDevice
            }
        }
        Note(modeHelp(mode, from: source, here: "this Mac", there: device.name))
        Note("Deleted and replaced files can be restored for 30 days, within the space for old "
            + "copies. The mode applies from the next sync, on both devices.")
        PillButton(title: "Use this mode", wide: true) {
            model.setMode(device, mode, from: source)
        }
    }
}

private struct ApproveView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette
    let approval: Approval
    @State private var kept: Set<String> = []

    /// Only what was shown is answered.
    private var shown: [PendingDeletion] { Array(approval.pending.prefix(200)) }

    private func whereItIs(_ item: PendingDeletion) -> String {
        let here = item.deletedOn == .otherDevice
        if approval.mode == .mirror { return "Only on \(here ? "this Mac" : approval.deviceName)" }
        return here ? "Deleted on \(approval.deviceName), still on this Mac"
            : "Deleted on this Mac, still on \(approval.deviceName)"
    }

    var body: some View {
        Note(deletionQuestion(approval.pending, here: "this Mac", there: approval.deviceName,
                              mode: approval.mode)
            + (approval.mode == .mirror
                ? " Choose Keep to leave a file there; the next sync asks again. "
                : " Choose Keep to put a file back where it was deleted. ")
            + "Nothing is deleted until you confirm.")
        scrolling(shown.count) {
            ForEach(shown, id: \.path) { item in
                let keep = kept.contains(item.path)
                ItemRow(action: {
                    if keep { kept.remove(item.path) } else { kept.insert(item.path) }
                }) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(item.path).lineLimit(2)
                        Note(whereItIs(item))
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
        PillButton(title: "Decide later", primary: false, wide: true) { model.close() }
    }
}

/// Both versions of each file in conflict. The one not kept stays 30 days.
private struct ConflictsView: View {
    @EnvironmentObject private var model: AppModel
    /// The version previewed under its file.
    @State private var shown: String?

    var body: some View {
        let conflicts = model.overview?.conflicts ?? []
        if conflicts.isEmpty { Note("Every file has one version.") }
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                ForEach(conflicts.prefix(20), id: \.copy.path) { versions in
                    let newerIsFile = versions.file.mtime >= versions.copy.mtime
                    Text(versions.file.path).lineLimit(2)
                    row(versions, versions.file, newer: newerIsFile, keep: .file)
                    row(versions, versions.copy, newer: !newerIsFile, keep: .copy)
                    PillButton(title: "Keep both", primary: false, wide: true) {
                        model.settle(versions, keep: .both)
                    }
                }
                if conflicts.count > 20 {
                    Note("The other \(conflicts.count - 20) are shown after these.")
                }
            }
        }
        .frame(height: conflicts.count > 1 || shown != nil ? 440 : 220)
    }

    @ViewBuilder
    private func row(_ versions: TwoVersions, _ version: VersionFile, newer: Bool,
                     keep: KeepVersion) -> some View {
        ItemRow {
            RowOpener(action: { shown = shown == version.path ? nil : version.path }) {
                Text(newer ? "Newer version" : "Older version")
                Note("\(day(version.mtime)) · \(formatBytes(version.size)) · click to preview")
            }
            PillButton(title: "Keep", primary: false) { model.settle(versions, keep: keep) }
        }
        if shown == version.path {
            FilePreview(url: model.location(of: version.path)).id(version.path)
        }
    }
}

private struct FilterSheet: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        let files = model.overview?.files
        let devices = model.overview?.devices ?? []
        let matching = files?.list(view: model.fileView).entries.count ?? 0

        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                Note("File type")
                FlowLayout {
                    ForEach(Array((files?.extensions() ?? []).prefix(30)), id: \.self) { name in
                        let on = model.fileView.extension == name
                        ToolChip(title: ".\(name)", selected: on) {
                            model.fileView.extension = on ? "" : name
                        }
                    }
                }
                if !devices.isEmpty {
                    Note("Synced devices")
                    FlowLayout {
                        ForEach(devices) { device in
                            chip("On \(device.name)", .on(id: device.id))
                            chip("Not on \(device.name)", .notOn(id: device.id))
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
