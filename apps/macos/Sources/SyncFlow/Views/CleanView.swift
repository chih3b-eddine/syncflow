import SwiftUI
import SyncFlowEngine

/// Cards beyond this many are summed up, not listed.
private let shownGroups = 60

struct CleanView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette
    @State private var rule = KeepRule.newest
    @State private var everywhere = false

    var body: some View {
        let duplicates = model.overview?.files.duplicates(rule: rule)
        let groups = duplicates?.groups ?? []
        let choices = model.duplicateChoices
        let removing = { (copy: DuplicateCopy) -> Bool in choices[copy.path] ?? copy.remove }
        let selected = groups.flatMap(\.copies).filter(removing)
        let freed = groups.reduce(UInt64(0)) {
            $0 + $1.size * UInt64($1.copies.filter(removing).count)
        }
        let noun = selected.count == 1 ? "copy" : "copies"

        ScreenScroll {
            GlassCard {
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        Note("You can free up")
                        Text(formatBytes(freed))
                            .font(.system(size: 34, weight: .bold))
                    }
                    Spacer()
                    ToolChip(title: model.scanning ? "Scanning" : "Scan again",
                             symbol: "arrow.triangle.2.circlepath",
                             spinning: model.scanning) { model.rescan() }
                }
                if !groups.isEmpty { Note("Click a file to preview it, its button to keep or remove.") }
                Note(groups.isEmpty
                    ? "No duplicates found."
                    : "\(selected.count) extra \(noun) selected in "
                        + "\(count(groups.count, "group")).")
            }
            if !groups.isEmpty {
                rules(groups.count, folders: duplicates?.folders ?? [])
                LazyVGrid(columns: cardColumns, spacing: 16) {
                    ForEach(Array(groups.prefix(shownGroups).enumerated()),
                            id: \.element.copies.first?.path) {
                        group($0.element, index: $0.offset + 2, removing: removing)
                    }
                }
                if model.overview?.devices.isEmpty == false {
                    GlassCard {
                        SwitchRow(title: "Also remove on "
                                      + names(model.overview?.devices.map(\.name) ?? []),
                                  help: "At the next sync with this Mac.",
                                  isOn: $everywhere)
                    }
                }
                PillButton(title: "Move \(selected.count) \(noun) to trash on this Mac", wide: true) {
                    model.removeDuplicates(selected.map(\.path), everywhere: everywhere)
                    model.duplicateChoices = [:]
                }
                .disabled(selected.isEmpty || model.running != nil)
            }
        }
        // A new scan makes old choices meaningless.
        .onChange(of: model.overview?.files) { _ in model.duplicateChoices = [:] }
    }

    private func rules(_ groups: Int, folders: [String]) -> some View {
        var offered: [(KeepRule, String)] = [
            (.newest, "Newest"), (.shortest, "Shortest path"), (.oldest, "Oldest")
        ]
        offered += folders.map { (KeepRule.outside(folder: $0), "Not in \($0)") }
        offered.append((.everything, "Keep everything"))

        return GlassCard(index: 1) {
            Heading("Choose for all groups")
            Note("Keep one copy of each:")
            FlowLayout {
                ForEach(offered, id: \.0) { choice, title in
                    ToolChip(title: title, selected: rule == choice) {
                        rule = choice
                        model.duplicateChoices = [:]
                    }
                }
            }
            if groups > shownGroups {
                Note("The \(shownGroups) largest groups are listed below; "
                    + "your choice applies to all of them.")
            }
        }
    }

    private func group(_ group: DuplicateGroup, index: Int,
                       removing: @escaping (DuplicateCopy) -> Bool) -> some View {
        GlassCard(index: index) {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Heading(((group.copies.first?.path ?? "") as NSString).lastPathComponent)
                    Note("\(formatBytes(group.size)) each")
                }
                Spacer()
                ToolChip(title: "Keep all") {
                    for copy in group.copies { model.duplicateChoices[copy.path] = false }
                }
            }
            ForEach(group.copies, id: \.path) { copy in
                let remove = removing(copy)
                // One copy always stays.
                let mayChange = remove || group.copies.filter { !removing($0) }.count > 1
                ItemRow {
                    RowOpener(action: {
                        let duplicate = Duplicate(removing: remove, mayChange: mayChange)
                        model.sheet = .preview(path: copy.path, duplicate: duplicate)
                    }) {
                        Note(copy.path)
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
