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
        case .preview, .deletedPreview, .conflicts, .retiredFolder: return true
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
        case .rule(let draft): return draft.id == nil ? "New rule"
            : model.overview?.rules.first { $0.id == draft.id }?.name ?? "Rule"
        case .answer(let rule), .change(let rule): return "\(rule.deviceName) wants to sync"
        case .approve(let approval):
            return "\(count(approval.pending.count, "deletion")) to approve"
        case .retired: return "From removed rules"
        case .retiredFolder(let folder): return (folder as NSString).lastPathComponent
        case .conflicts: return "Choose a version"
        case let .failed(files, name):
            return "\(count(files.count, "file")) not synced with \(name)"
        case .notice(let title, _, _): return title
        case .pairing: return "Pairing…"
        case .reset: return "Reset settings?"
        case .preview(let path, _, _): return (path as NSString).lastPathComponent
        case .deletedPreview(let file, _, _, _): return (file.path as NSString).lastPathComponent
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
    let folder: String
    let replaced: Bool
    let done: () -> Void
    @State private var sure = false

    var body: some View {
        if sure { Note("This deletes the copy on this Mac. You can’t undo this.") }
        PillButton(title: sure ? "Yes, delete it for good" : "Delete for good",
                   primary: false, wide: true, color: palette.bad) {
            if sure {
                model.deleteForGood(file, in: folder, replaced: replaced)
                done()
            } else {
                sure = true
            }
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
        case let .preview(path, folder, duplicate):
            FilePreview(url: URL(fileURLWithPath: folder).appendingPathComponent(path))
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
        case let .deletedPreview(file, folder, replaced, retired):
            let back = { retired ? model.sheet = .retiredFolder(folder) : model.close() }
            FilePreview(url: URL(fileURLWithPath: file.location))
                .id(file.id)
            PillButton(title: "Restore", wide: true) {
                model.restore(file, in: folder, replaced: replaced)
                back()
            }
            DeleteForGood(file: file, folder: folder, replaced: replaced, done: back)
                .id(file.id)
        case .retired(let folders):
            Note("No rule uses these folders any more. Their old copies are listed until they expire.")
            ForEach(folders, id: \.folder) { retired in
                choice(shownPath(retired.folder),
                       formatBytes(retired.deleted + retired.replaced)) {
                    model.sheet = .retiredFolder(retired.folder)
                }
            }
        case .retiredFolder(let folder):
            DeletedList(folder: folder, retired: true).frame(height: 420)
        case .conflicts(let rule):
            ConflictsView(ruleId: rule)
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
        case let .notice(_, text, offer):
            Note(text)
            switch offer {
            case .versions(let rule):
                PillButton(title: "Choose a version", primary: false, wide: true) {
                    model.sheet = .conflicts(rule: rule)
                }
                PillButton(title: "OK", wide: true) { model.close() }
            case .rule(let device):
                PillButton(title: "Add a rule", wide: true) { model.newRule(with: device) }
                PillButton(title: "Later", primary: false, wide: true) { model.close() }
            case nil:
                PillButton(title: "OK", wide: true) { model.close() }
            }
        case .reset:
            Note("Only on this Mac. Your files, rules and paired devices stay. "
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
            choice("SSD or USB drive", "Plug it in first") {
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
                choice(volume.lastPathComponent, "Plugged in") {
                    model.addDrive(volume)
                }
            }
        case .remove(let device):
            let kind = device.kind == .drive ? "drive" : "device"
            Note("\(device.name) and this Mac stop syncing, and their rules are removed. "
                + "No files are deleted on either of them.")
            PillButton(title: "Remove \(kind)", primary: false, wide: true, color: palette.bad) {
                model.forget(device)
            }
        case .rule(let draft):
            RuleEditor(draft: draft).id(draft.id ?? "new")
        case .answer(let rule):
            AnswerView(rule: rule).id(rule.id)
        case .change(let rule):
            ChangeView(rule: rule)
        case .approve(let approval):
            ApproveView(approval: approval)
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
    let ruleId: String
    /// The version previewed under its file.
    @State private var shown: String?

    var body: some View {
        let rule = model.overview?.rules.first { $0.id == ruleId }
        let conflicts = rule?.conflicts ?? []
        if conflicts.isEmpty { Note("Every file has one version.") }
        ScrollView {
            VStack(alignment: .leading, spacing: 10) {
                ForEach(conflicts.prefix(20), id: \.copy.path) { versions in
                    let newerIsFile = versions.file.mtime >= versions.copy.mtime
                    Text(versions.file.path).lineLimit(2)
                    row(versions, versions.file, newer: newerIsFile, keep: .file)
                    row(versions, versions.copy, newer: !newerIsFile, keep: .copy)
                    PillButton(title: "Keep both", primary: false, wide: true) {
                        settle(versions, .both)
                    }
                }
                if conflicts.count > 20 {
                    Note("The other \(conflicts.count - 20) are shown after these.")
                }
            }
        }
        .frame(height: conflicts.count > 1 || shown != nil ? 440 : 220)
    }

    private var folder: String {
        model.overview?.rules.first { $0.id == ruleId }?.folder ?? ""
    }

    private func settle(_ versions: TwoVersions, _ keep: KeepVersion) {
        guard let rule = model.overview?.rules.first(where: { $0.id == ruleId }) else { return }
        model.settle(versions, of: rule, keep: keep)
    }

    @ViewBuilder
    private func row(_ versions: TwoVersions, _ version: VersionFile, newer: Bool,
                     keep: KeepVersion) -> some View {
        ItemRow {
            RowOpener(action: { shown = shown == version.path ? nil : version.path }) {
                Text(newer ? "Newer version" : "Older version")
                Note("\(day(version.mtime)) · \(formatBytes(version.size)) · click to preview")
            }
            PillButton(title: "Keep", primary: false) { settle(versions, keep) }
        }
        if shown == version.path {
            FilePreview(url: URL(fileURLWithPath: folder).appendingPathComponent(version.path))
                .id(version.path)
        }
    }
}

private struct FilterSheet: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        let files = model.browsed?.files
        let sharing = Set(model.rules(at: model.browsed?.folder ?? "").map(\.device))
        let devices = (model.overview?.devices ?? []).filter { sharing.contains($0.id) }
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
