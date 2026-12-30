import SwiftUI
import SyncFlowEngine

/// A row that shows a chosen folder and changes it.
private struct FolderRow: View {
    @Environment(\.palette) private var palette
    let path: String
    let place: String
    var pick: (() -> Void)?

    var body: some View {
        ItemRow(action: pick) {
            Image(systemName: "folder")
            VStack(alignment: .leading, spacing: 2) {
                Text(path.isEmpty ? "Choose a folder" : shownPath(path))
                    .font(.system(size: 14))
                    .fixedSize(horizontal: false, vertical: true)
                Note(place)
            }
            Spacer()
            if pick != nil { Note(path.isEmpty ? "Choose" : "Change", color: palette.accentText) }
        }
    }
}

/// Why something is not possible.
private struct Problem: View {
    @Environment(\.palette) private var palette
    let text: String

    var body: some View {
        if !text.isEmpty {
            Note(text.prefix(1).uppercased() + text.dropFirst(), color: palette.bad)
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .overlay(RoundedRectangle(cornerRadius: 18, style: .continuous)
                    .strokeBorder(palette.bad))
        }
    }
}

/// Adds a rule, or changes one.
struct RuleEditor: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette
    @State var draft: RuleDraft
    @State private var problem = ""
    @State private var known: [DriveRule] = []
    @State private var sure = false

    private var devices: [DeviceSummary] { model.overview?.devices ?? [] }
    private var device: DeviceSummary? { devices.first { $0.id == draft.choices.device } }
    private var rule: RuleSummary? { model.overview?.rules.first { $0.id == draft.id } }
    private var isDrive: Bool { device?.kind == .drive }
    private var name: String { device?.name ?? "" }
    private var isNew: Bool { draft.id == nil }

    /// The folder there, as it is shown.
    private var otherFolder: String {
        let chosen = draft.choices.otherFolder
        guard isDrive, !chosen.isEmpty else { return chosen.isEmpty ? rule?.otherFolder ?? "" : chosen }
        guard let top = model.location(of: draft.choices.device), chosen.hasPrefix(top + "/") else {
            return chosen
        }
        return String(chosen.dropFirst(top.count + 1))
    }

    private var complete: Bool {
        !draft.choices.folder.isEmpty && !(isDrive && otherFolder.isEmpty)
    }

    /// A new mirror can delete files on the other device, so it has to accept.
    private var asksAgain: Bool {
        guard let rule, !isDrive, rule.state == .ready, draft.choices.mode == .mirror else {
            return false
        }
        return rule.mode != .mirror || rule.source != draft.choices.source
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            ScrollView(showsIndicators: false) {
                VStack(alignment: .leading, spacing: 12) { fields }
            }
            .frame(maxHeight: 440)
            buttons
        }
        .fixedSize(horizontal: false, vertical: true)
        .task(id: draft) {
            problem = complete ? await model.problem(with: draft) : ""
        }
        .task(id: draft.choices.device) {
            known = isNew && isDrive ? await model.known(on: draft.choices.device) : []
        }
    }

    @ViewBuilder
    private var fields: some View {
        if isNew {
            Note("Sync with")
            FlowLayout {
                ForEach(devices) { device in
                    ToolChip(title: device.name, selected: device.id == draft.choices.device) {
                        draft.choices.device = device.id
                        draft.choices.otherFolder = ""
                    }
                }
            }
        }
        Note("Folders")
        FolderRow(path: draft.choices.folder, place: "This Mac") {
            if let folder = model.pickFolder(from: draft.choices.folder) {
                draft.choices.folder = folder
            }
        }
        if isDrive {
            FolderRow(path: otherFolder, place: model.connected.contains(draft.choices.device)
                ? name : "\(name), not plugged in", pick: pickOnDrive)
            ForEach(known, id: \.id) { suggestion in
                ItemRow(action: { use(suggestion) }) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(suggestion.folder).font(.system(size: 14))
                        Note("Synced with \(suggestion.deviceName)")
                    }
                    Spacer()
                    Note("Use", color: palette.accentText)
                }
            }
        } else {
            FolderRow(path: otherFolder.isEmpty ? "On \(name)" : otherFolder,
                      place: otherFolder.isEmpty
                          ? "You choose the folder there, when you accept the rule."
                          : "Changed on \(name)")
        }
        Problem(text: problem)
        Note("Mode")
        DragSegments(titles: SyncMode.all.map(\.label),
                     selected: SyncMode.all.firstIndex(of: draft.choices.mode) ?? 0) {
            draft.choices.mode = SyncMode.all[$0]
        }
        RouteView(route: Route(mode: draft.choices.mode, source: draft.choices.source,
                               folder: draft.choices.folder, otherFolder: otherFolder,
                               name: name, kind: device?.kind ?? .device,
                               platform: device?.platform ?? ""),
                  swap: {
                      draft.choices.source = draft.choices.source == .thisDevice
                          ? .otherDevice : .thisDevice
                  })
            .padding(14)
            .glass(22)
        Note(modeHelp(draft.choices.mode, from: draft.choices.source, here: "this Mac", there: name))
        SwitchRow(title: "Sync automatically",
                  help: (isDrive ? "Once a day, if plugged in" : "Soon after a file changes")
                      + (draft.choices.mode == .backup ? "" : "; deletions still ask"),
                  isOn: $draft.choices.automatic)
        if asksAgain {
            Note("A mirror can delete files, so it starts once you accept it on \(name). "
                + "Until then, the rule goes on as before.")
        }
    }

    /// Always in view, below what scrolls.
    @ViewBuilder
    private var buttons: some View {
        PillButton(title: !isNew ? "Save changes"
            : isDrive ? "Add rule" : "Add, then accept on \(name)", wide: true) {
            model.save(draft)
        }
        .disabled(!complete || !problem.isEmpty)
        if let id = draft.id {
            if sure {
                Note("The two folders stop syncing, on both devices. No files are deleted.")
            }
            PillButton(title: sure ? "Yes, remove this rule" : "Remove rule", primary: false,
                       wide: true, color: palette.bad) {
                if sure { model.removeRule(id) } else { sure = true }
            }
        }
    }

    private func pickOnDrive() {
        if let folder = model.pickFolder(on: draft.choices.device) {
            draft.choices.otherFolder = folder
        } else if model.location(of: draft.choices.device) == nil {
            problem = "Plug in \(name) to choose its folder."
        }
    }

    private func use(_ suggestion: DriveRule) {
        guard let top = model.location(of: draft.choices.device) else { return }
        draft.choices.otherFolder = top + "/" + suggestion.folder
        draft.choices.mode = suggestion.mode
        draft.choices.source = suggestion.source
    }
}

@MainActor
private func route(_ rule: RuleSummary, _ model: AppModel, folder: String, mode: SyncMode,
                   source: Side) -> some View {
    let platform = model.overview?.devices.first { $0.id == rule.device }?.platform ?? ""
    return RouteView(route: Route(mode: mode, source: source, folder: folder,
                                  otherFolder: rule.otherFolder, name: rule.deviceName,
                                  kind: rule.kind, platform: platform))
        .padding(14)
        .glass(22)
}

/// Accepts a rule the other device added, with a folder here, or declines it.
struct AnswerView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette
    let rule: RuleSummary
    @State private var folder = ""
    @State private var problem = ""

    var body: some View {
        let name = rule.deviceName
        Note("“\(rule.name)” was added on \(name). Choose the folder on this Mac. "
            + "\(name) can use this folder only.")
        FolderRow(path: folder, place: "This Mac") {
            if let chosen = model.pickFolder(from: folder) { folder = chosen }
        }
        route(rule, model, folder: folder, mode: rule.mode, source: rule.source)
        Note(modeHelp(rule.mode, from: rule.source, here: "this Mac", there: name))
        Note(rule.automatic ? "Syncs automatically, soon after a file changes."
            : "Syncs when you press Sync.")
        Problem(text: problem)
        PillButton(title: "Accept", wide: true) { model.accept(rule, folder: folder) }
            .disabled(folder.isEmpty || !problem.isEmpty)
        PillButton(title: "Decline", primary: false, wide: true, color: palette.bad) {
            model.removeRule(rule.id)
        }
        .task(id: folder) {
            guard !folder.isEmpty else { return }
            problem = await model.problem(with: RuleDraft(id: rule.id, choices: RuleChoices(
                device: rule.device, folder: folder, otherFolder: "", mode: rule.mode,
                source: rule.source, automatic: rule.automatic)))
        }
    }
}

/// Says yes or no to a mirror the other device asks for.
struct ChangeView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette
    let rule: RuleSummary

    var body: some View {
        if let change = rule.change {
            Note("“\(rule.name)” was changed to a mirror on \(rule.deviceName). "
                + "Until you accept, it goes on as before.")
            route(rule, model, folder: rule.folder, mode: change.mode, source: change.source)
            Note(modeHelp(change.mode, from: change.source, here: "this Mac",
                          there: rule.deviceName))
            PillButton(title: "Accept", wide: true) { model.answer(rule, accept: true) }
            PillButton(title: "Decline", primary: false, wide: true, color: palette.bad) {
                model.answer(rule, accept: false)
            }
        }
    }
}
