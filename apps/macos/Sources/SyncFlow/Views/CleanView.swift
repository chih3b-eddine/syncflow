import SwiftUI
import SyncFlowEngine

/// Cards beyond this many are summed up, not listed.
private let shownGroups = 60

struct CleanView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette
    @State private var rule = KeepRule.shortest
    @State private var everywhere = false

    var body: some View {
        let groups = duplicateGroups(model.overview?.files ?? [])
        let suggested = removals(groups, rule)
        let choices = model.duplicateChoices
        let removing = { (path: String) -> Bool in choices[path] ?? suggested.contains(path) }
        let selected = groups.flatMap { $0 }.filter { removing($0.path) }
        let noun = selected.count == 1 ? "copy" : "copies"

        ScreenScroll {
            GlassCard {
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        Note("You can free up")
                        Text(formatBytes(selected.reduce(0) { $0 + $1.size }))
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
                rules(groups)
                LazyVGrid(columns: cardColumns, spacing: 16) {
                    ForEach(Array(groups.prefix(shownGroups).enumerated()),
                            id: \.element.first?.path) {
                        group($0.element, index: $0.offset + 2, removing: removing)
                    }
                }
                if model.overview?.devices.isEmpty == false {
                    GlassCard {
                        SwitchRow(title: "Also remove on my other devices",
                                  help: "Each one follows the next time you sync it.",
                                  isOn: $everywhere)
                    }
                }
                PillButton(title: "Move \(selected.count) \(noun) to trash", wide: true) {
                    model.removeDuplicates(selected.map(\.path), everywhere: everywhere)
                    model.duplicateChoices = [:]
                }
                .disabled(selected.isEmpty || model.running != nil)
            }
        }
        // A new scan makes old choices meaningless.
        .onChange(of: model.overview?.files) { _ in model.duplicateChoices = [:] }
    }

    private func rules(_ groups: [[OverviewFile]]) -> some View {
        var offered: [(KeepRule, String)] = [
            (.shortest, "Shortest path"), (.newest, "Newest"), (.oldest, "Oldest")
        ]
        offered += duplicateFolders(groups).map { (KeepRule.outside($0), "Not in \($0)") }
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
            if groups.count > shownGroups {
                Note("The \(shownGroups) largest groups are listed below; "
                    + "your choice applies to all of them.")
            }
        }
    }

    private func group(_ files: [OverviewFile], index: Int,
                       removing: @escaping (String) -> Bool) -> some View {
        GlassCard(index: index) {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Heading((files[0].path as NSString).lastPathComponent)
                    Note("\(formatBytes(files[0].size)) each")
                }
                Spacer()
                ToolChip(title: "Keep all") {
                    for file in files { model.duplicateChoices[file.path] = false }
                }
            }
            ForEach(files, id: \.path) { file in
                let remove = removing(file.path)
                // One copy always stays.
                let mayChange = remove || files.filter { !removing($0.path) }.count > 1
                ItemRow {
                    RowOpener(action: {
                        let duplicate = Duplicate(removing: remove, mayChange: mayChange)
                        model.sheet = .preview(file, duplicate: duplicate)
                    }) {
                        Note(file.path)
                        Note("Modified \(day(file.mtime))")
                    }
                    ToolChip(title: remove ? "Remove" : "Keep",
                             color: remove ? palette.bad : palette.ok, width: 62) {
                        if mayChange { model.duplicateChoices[file.path] = !remove }
                    }
                }
            }
        }
    }
}
