import SwiftUI
import SyncFlowEngine

struct CleanView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette
    /// What the user changed from the suggestion, by path.
    @State private var choices: [String: Bool] = [:]
    @State private var everywhere = false

    var body: some View {
        let groups = duplicateGroups(model.overview?.files ?? [])
        let suggested = Set(groups.flatMap { $0.dropFirst().map(\.path) })
        let removing = { (path: String) -> Bool in choices[path] ?? suggested.contains(path) }
        let selected = groups.flatMap { $0 }.filter { removing($0.path) }
        let noun = selected.count == 1 ? "copy" : "copies"

        ScreenScroll {
            GlassCard {
                Note("You can free up")
                Text(formatBytes(selected.reduce(0) { $0 + $1.size }))
                    .font(.system(size: 34, weight: .bold))
                Note(groups.isEmpty
                    ? "No duplicates found."
                    : "\(selected.count) extra \(noun) selected. Click a copy to keep or remove it.")
            }
            LazyVGrid(columns: cardColumns, spacing: 16) {
                ForEach(Array(groups.prefix(60).enumerated()), id: \.element.first?.path) {
                    group($0.element, index: $0.offset + 1, removing: removing)
                }
            }
            if !groups.isEmpty {
                if model.overview?.devices.isEmpty == false {
                    GlassCard {
                        SwitchRow(title: "Also remove on my other devices",
                                  help: "Each one follows the next time you sync it.",
                                  isOn: $everywhere)
                    }
                }
                PillButton(title: "Move \(selected.count) \(noun) to trash", wide: true) {
                    model.removeDuplicates(selected.map(\.path), everywhere: everywhere)
                    choices = [:]
                }
                .disabled(selected.isEmpty || model.running != nil)
            }
        }
        // A new scan makes old choices meaningless.
        .onChange(of: model.overview) { _ in choices = [:] }
    }

    private func group(_ files: [OverviewFile], index: Int,
                       removing: @escaping (String) -> Bool) -> some View {
        GlassCard(index: index) {
            HStack {
                Heading((files[0].path as NSString).lastPathComponent)
                Spacer()
                Note("\(formatBytes(files[0].size)) each")
            }
            ForEach(files, id: \.path) { file in
                let remove = removing(file.path)
                ItemRow(action: {
                    // One copy always stays.
                    let kept = files.filter { !removing($0.path) }.count
                    if remove || kept > 1 { choices[file.path] = !remove }
                }) {
                    Note(file.path)
                    Spacer()
                    Chip(remove ? "Remove" : "Keep", color: remove ? palette.bad : palette.ok)
                }
            }
        }
    }
}
