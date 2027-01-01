import SwiftUI
import SyncFlowEngine

/// Cuts a view down to a card, and lets it grow from there to its full size.
private struct Growing: Shape {
    let card: CGRect
    /// 0 is the card, 1 all of it.
    var open: CGFloat

    var animatableData: CGFloat {
        get { open }
        set { open = newValue }
    }

    func path(in rect: CGRect) -> Path {
        func between(_ from: CGFloat, _ to: CGFloat) -> CGFloat { from + (to - from) * open }
        let area = CGRect(x: between(card.minX, rect.minX), y: between(card.minY, rect.minY),
                          width: max(between(card.width, rect.width), 0),
                          height: max(between(card.height, rect.height), 0))
        return Path(roundedRect: area, cornerRadius: max(Corner.card * (1 - open), 0), style: .continuous)
    }
}

/// A rule's card grown to the whole window: its files, duplicates and deleted files.
struct BrowseView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette
    @Environment(\.accessibilityReduceMotion) private var still
    let rule: RuleSummary
    /// Where the card is; none when opened from elsewhere.
    let card: CGRect?
    @State private var start: CGRect?
    @State private var open: CGFloat = 0

    var body: some View {
        GeometryReader { area in
            let middle = area.frame(in: .local).insetBy(dx: area.size.width / 4,
                                                        dy: area.size.height / 4)
            content
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
                .opacity(Double(open))
                .background(palette.glass)
                .background(palette.background)
                .clipShape(Growing(card: start ?? card ?? middle, open: open))
                .contentShape(Rectangle())
        }
        .onAppear {
            start = card
            move(to: 1)
        }
        .accessibilityAddTraits(.isModal)
    }

    private func move(to end: CGFloat) {
        guard !still else {
            open = end
            return
        }
        withAnimation(.timingCurve(0.2, 0.85, 0.25, 1, duration: end == 1 ? 0.4 : 0.26)) {
            open = end
        }
    }

    private func shrink() {
        // The list may have scrolled or changed since.
        start = card
        move(to: 0)
        let id = rule.id
        DispatchQueue.main.asyncAfter(deadline: .now() + (still ? 0 : 0.26)) {
            if model.browsing == id { model.browsing = nil }
        }
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: 10) {
            header
            if let running = model.running, running.ruleId == rule.id {
                Bar(fraction: running.progress ?? 0).padding(.horizontal, 16)
            }
            tabs.padding(.horizontal, 16)
            switch model.browseTab {
            case .files: FilesList(rule: rule)
            case .duplicates: DuplicatesList(rule: rule)
            case .deleted: DeletedList(folder: rule.folder).padding(.horizontal, 16)
            }
        }
        .padding(.top, 30)
    }

    private var header: some View {
        let status = ruleStatus(rule, model, palette)
        let way = rule.mode == .twoWay ? "Both ways with"
            : "\(rule.mode.label) \(rule.source == .thisDevice ? "to" : "of")"
        return HStack(spacing: 8) {
            VStack(alignment: .leading, spacing: 1) {
                Text(rule.name).font(.system(size: 20, weight: .bold)).lineLimit(1)
                (Text("\(way) \(rule.deviceName) · ").foregroundColor(palette.mute)
                    + Text(status.text).foregroundColor(status.color))
                    .font(.system(size: 12))
            }
            Spacer()
            RuleAction(rule: rule)
            RoundButton(symbol: "ellipsis", label: "Edit \(rule.name)") {
                model.edit(rule)
            }
            .disabled(model.running?.ruleId == rule.id)
            RoundButton(symbol: "xmark", label: "Close") { shrink() }
                .keyboardShortcut(model.sheet == nil ? .cancelAction : nil)
        }
        .padding(.horizontal, 16)
    }

    private var tabs: some View {
        let groups = model.cleanedElsewhere(rule) == nil
            ? rule.files.duplicates(rule: .newest).groups.count : 0
        let titles = ["Files", groups > 0 ? "Duplicates (\(groups))" : "Duplicates", "Deleted"]
        return DragSegments(titles: titles,
                            selected: BrowseTab.allCases.firstIndex(of: model.browseTab) ?? 0) {
            model.browseTab = BrowseTab.allCases[$0]
        }
        .frame(maxWidth: 360)
    }
}

extension AppModel {
    /// The rule that fills this folder from another device: copies removed here would come back.
    func cleanedElsewhere(_ rule: RuleSummary) -> RuleSummary? {
        rules(at: rule.folder).first { $0.mode != .twoWay && $0.source == .otherDevice }
    }
}

// MARK: Files

private struct FilesList: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette
    let rule: RuleSummary

    var body: some View {
        let view = model.fileView
        let listing = rule.files.list(view: view)
        let filters = (view.extension.isEmpty ? 0 : 1) + (view.device == nil ? 0 : 1)

        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Field(placeholder: "Search by name", text: $model.fileView.query)
                ToolChip(title: filters == 0 ? "Filter" : "Filtered (\(filters))",
                         selected: filters > 0,
                         symbol: "line.3.horizontal.decrease") { model.sheet = .filter }
                ToolChip(title: view.sort.label,
                         symbol: "arrow.up.arrow.down") { model.sheet = .sort }
            }
            PathBar(root: shownPath(rule.folder), directory: view.directory, open: open)
        }
        .padding(.horizontal, 16)
        ScrollView {
            Group {
            if listing.entries.isEmpty {
                Note(listing.filtered ? "Nothing matches." : "This folder is empty.")
                    .frame(maxWidth: .infinity, alignment: .leading)
            } else {
                FlatList {
                    FlatRow(height: 26) {
                        Color.clear.frame(width: 18, height: 1)
                        ColumnTitle("Name").frame(maxWidth: .infinity, alignment: .leading)
                        ColumnTitle("Size").frame(width: 84, alignment: .trailing)
                        ColumnTitle("Changed").frame(width: 100, alignment: .leading)
                        ColumnTitle("Also on").frame(minWidth: 90, alignment: .trailing)
                    }
                    LazyVStack(spacing: 0) {
                        ForEach(listing.entries) { row($0) }
                    }
                }
            }
            }
            .padding(.horizontal, 16)
            .padding(.top, 2)
            .padding(.bottom, 20)
        }
    }

    private func open(_ directory: String) {
        model.fileView = FileView(directory: directory, sort: model.fileView.sort)
    }

    private func row(_ entry: Entry) -> some View {
        FlatRow(action: {
            if entry.isFolder {
                open(entry.path)
            } else {
                model.sheet = .preview(path: entry.path, folder: rule.folder, duplicate: nil)
            }
        }, folder: entry.isFolder) {
            Image(systemName: entry.isFolder ? "folder" : symbol(entry.kind))
                .font(.system(size: 13))
                .foregroundColor(entry.isFolder ? palette.accentText : palette.mute)
                .frame(width: 18)
            (Text(entry.name).fontWeight(entry.isFolder ? .semibold : .regular)
                + Text(entry.isFolder ? " · \(count(Int(entry.files), "file"))" : "")
                    .foregroundColor(palette.mute))
                .font(.system(size: 13))
                .lineLimit(1)
                .frame(maxWidth: .infinity, alignment: .leading)
            Note(formatBytes(entry.size)).frame(width: 84, alignment: .trailing)
            Note(day(entry.mtime)).lineLimit(1).frame(width: 100, alignment: .leading)
            HStack(spacing: 6) {
                ForEach(sharing, id: \.device) { chip($0, entry) }
            }
            .frame(minWidth: 90, alignment: .trailing)
        }
    }

    /// One rule for each device that has this folder too.
    private var sharing: [RuleSummary] {
        var seen: Set<String> = []
        return model.rules(at: rule.folder).filter { seen.insert($0.device).inserted }
    }

    private func symbol(_ kind: FileKind) -> String {
        switch kind {
        case .photos: return "photo"
        case .music: return "music.note"
        case .videos: return "film"
        default: return "doc"
        }
    }

    private func chip(_ rule: RuleSummary, _ entry: Entry) -> Chip {
        let have = entry.synced[rule.device] ?? 0
        if have == entry.files { return Chip("✓ \(rule.deviceName)", color: palette.ok) }
        if have > 0 {
            return Chip("\(have) of \(entry.files) on \(rule.deviceName)", color: palette.warn)
        }
        return Chip("Not on \(rule.deviceName)", color: palette.warn)
    }
}

/// Where you are; every step can be clicked. No background, to set it apart.
private struct PathBar: View {
    @Environment(\.palette) var palette
    let root: String
    let directory: String
    let open: (String) -> Void

    var body: some View {
        let parts = directory.split(separator: "/").map(String.init)
        let names = [root] + parts
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 2) {
                ForEach(Array(names.enumerated()), id: \.offset) { index, name in
                    if index > 0 { Note("›") }
                    Button {
                        open(parts.prefix(index).joined(separator: "/"))
                    } label: {
                        Text(name)
                            .font(.system(size: 12, weight: .semibold, design: .monospaced))
                            .foregroundColor(index == parts.count
                                ? palette.text : palette.accentText)
                            .lineLimit(1)
                            .padding(.horizontal, 4)
                            .frame(minHeight: 22)
                    }
                    .buttonStyle(Bounce(corner: 4))
                }
            }
        }
    }
}

/// A plain message where a list would be.
private struct Nothing: View {
    let title: String
    let text: String

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Heading(title)
            Note(text)
            Spacer()
        }
        .padding(.top, 14)
        .frame(maxWidth: 520, alignment: .leading)
    }
}

// MARK: Duplicates

/// Groups beyond this many are summed up, not listed.
private let shownGroups = 60

/// Only the groups scroll; the choices above and the button below stay in place.
private struct DuplicatesList: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette
    let rule: RuleSummary
    @State private var keep = KeepRule.newest
    @State private var everywhere = false

    var body: some View {
        if let source = model.cleanedElsewhere(rule) {
            Nothing(title: "Clean duplicates on \(source.deviceName)",
                    text: "This folder is a \(source.mode.label.lowercased()) of \(source.deviceName). "
                        + "Copies removed only here would come back at the next sync.")
                .padding(.horizontal, 16)
        } else {
            let groups = rule.files.duplicates(rule: keep).groups
            if groups.isEmpty {
                Nothing(title: "No duplicates", text: "No two files in this folder are identical.")
                    .padding(.horizontal, 16)
            } else {
                list(groups)
            }
        }
    }

    private func removing(_ copy: DuplicateCopy) -> Bool {
        model.duplicateChoices[copy.path] ?? copy.remove
    }

    @ViewBuilder
    private func list(_ groups: [DuplicateGroup]) -> some View {
        let selected = groups.flatMap(\.copies).filter(removing)
        top(groups)
        ScrollView {
            CompactGrid {
                ForEach(Array(groups.prefix(shownGroups).enumerated()),
                        id: \.element.copies.first?.path) {
                    card($0.element, index: $0.offset)
                }
            }
            .padding(.horizontal, 16)
            .padding(.top, 2)
            .padding(.bottom, 20)
        }
        // A changed folder makes old choices meaningless.
        .onChange(of: rule.files) { _ in model.duplicateChoices = [:] }
        bottom(selected.map(\.path))
    }

    private func top(_ groups: [DuplicateGroup]) -> some View {
        let freed = groups.reduce(UInt64(0)) {
            $0 + $1.size * UInt64($1.copies.filter(removing).count)
        }
        let choices: [(KeepRule, String)] = [
            (.newest, "Newest"), (.oldest, "Oldest"), (.everything, "Everything")
        ]
        return VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .bottom) {
                VStack(alignment: .leading, spacing: 0) {
                    Note("You can free up")
                    Text(formatBytes(freed)).font(.system(size: 20, weight: .bold))
                }
                Spacer()
                HStack(spacing: 8) {
                    Note("In all groups, keep")
                    ForEach(choices, id: \.0) { choice, title in
                        ToolChip(title: title, selected: keep == choice) {
                            keep = choice
                            model.duplicateChoices = [:]
                        }
                    }
                }
            }
            if groups.count > shownGroups {
                Note("The \(shownGroups) largest of \(groups.count) groups are listed; "
                    + "your choice applies to all of them.")
            }
        }
        .padding(.horizontal, 16)
    }

    private func bottom(_ paths: [String]) -> some View {
        // A backup keeps what its source deletes.
        let others = model.rules(at: rule.folder).filter { $0.mode != .backup }
        let shared = model.rules(at: rule.folder).filter { $0.id != rule.id }.map(\.name)
        let noun = paths.count == 1 ? "copy" : "copies"
        return HStack(spacing: 16) {
            if !others.isEmpty {
                SwitchRow(title: "Also remove on \(names(Array(Set(others.map(\.deviceName))).sorted()))",
                          help: "At the next sync, without asking again"
                              + (shared.isEmpty ? "" : ". Also used by \(names(shared))"),
                          isOn: $everywhere)
            } else {
                Spacer()
            }
            PillButton(title: "Move \(paths.count) \(noun) to trash") {
                model.removeDuplicates(paths, in: rule.folder, alsoOn: everywhere ? others : [])
            }
            .disabled(paths.isEmpty || model.running != nil)
        }
        .padding(.horizontal, 16)
        .padding(.top, 10)
        .padding(.bottom, 12)
        .overlay(alignment: .top) { palette.line.frame(height: 1) }
    }

    private func card(_ group: DuplicateGroup, index: Int) -> some View {
        GlassCard(index: index) {
            VStack(alignment: .leading, spacing: 2) {
                Heading(((group.copies.first?.path ?? "") as NSString).lastPathComponent)
                Note("\(formatBytes(group.size)) each")
            }
            ForEach(group.copies, id: \.path) { copy in
                let remove = removing(copy)
                // One copy always stays.
                let mayChange = remove || group.copies.filter { !removing($0) }.count > 1
                ItemRow {
                    RowOpener(action: {
                        let duplicate = Duplicate(removing: remove, mayChange: mayChange)
                        model.sheet = .preview(path: copy.path, folder: rule.folder,
                                               duplicate: duplicate)
                    }) {
                        Text(copy.path).font(.system(size: 12, design: .monospaced)).lineLimit(2)
                        Note("Modified \(day(copy.mtime))")
                    }
                    ToolChip(title: remove ? "Remove" : "Keep",
                             color: remove ? palette.bad : palette.ok, width: 62) {
                        if mayChange { model.duplicateChoices[copy.path] = !remove }
                    }
                }
            }
        }
    }
}

// MARK: Deleted files

/// Deleted files and earlier versions of one folder.
struct DeletedList: View {
    @EnvironmentObject private var model: AppModel
    let folder: String
    /// No rule uses the folder any more; its files are shown in a popup.
    var retired = false
    @State private var deleted: [TrashedFile] = []
    @State private var replaced: [TrashedFile] = []
    @State private var showsReplaced = false
    @State private var loaded = false

    var body: some View {
        let files = showsReplaced ? replaced : deleted
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                ToolChip(title: "Deleted (\(deleted.count))", selected: !showsReplaced) {
                    showsReplaced = false
                }
                ToolChip(title: "Earlier versions (\(replaced.count))", selected: showsReplaced) {
                    showsReplaced = true
                }
                Spacer()
                Note("Kept on this Mac for up to 30 days")
            }
            if files.isEmpty && loaded {
                Nothing(title: showsReplaced ? "No earlier versions" : "No deleted files",
                        text: "Files a sync \(showsReplaced ? "replaces" : "deletes") here can be "
                            + "restored from this page.")
            } else {
                ScrollView {
                    LazyVStack(spacing: 6) {
                        ForEach(files) { row($0) }
                    }
                    .padding(.top, 2)
                    .padding(.bottom, 28)
                }
            }
        }
        // After a sync there may be more.
        .task(id: "\(model.copiesChanged) \(model.copies.map { $0.deleted + $0.replaced } ?? 0)") {
            deleted = await model.oldFiles(in: folder, replaced: false)
            replaced = await model.oldFiles(in: folder, replaced: true)
            loaded = true
        }
    }

    private func row(_ file: TrashedFile) -> some View {
        let isReplaced = showsReplaced
        return ItemRow {
            RowOpener(action: {
                model.sheet = .deletedPreview(file, folder: folder, replaced: isReplaced,
                                              retired: retired)
            }) {
                Text(file.path).lineLimit(2)
                Note("\(formatBytes(file.size)) · \(isReplaced ? "replaced" : "deleted") \(day(file.since))")
            }
            ToolChip(title: "Restore") { model.restore(file, in: folder, replaced: isReplaced) }
        }
    }
}
