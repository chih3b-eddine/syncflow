import SwiftUI
import SyncFlowEngine

struct SettingsView: View {
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var updates: UpdateChecker
    @Environment(\.palette) private var palette
    /// Folders of removed rules that still have old copies.
    @State private var retired: [RetiredFolder] = []

    var body: some View {
        ScreenScroll {
            CompactGrid {
                appearance
                syncing
                storage
            }
        }
        .task(id: "\(model.copiesChanged) \(model.overview?.rules.count ?? 0)") {
            retired = await model.retired()
        }
    }

    private var appearance: some View {
        GlassCard {
            Heading("Appearance")
            DragSegments(titles: ThemeChoice.allCases.map(\.title),
                         selected: ThemeChoice.allCases.firstIndex(of: model.theme) ?? 0) {
                model.theme = ThemeChoice.allCases[$0]
            }
            Note("Click, or drag the highlight.")
            Note("Device name")
            Field(placeholder: "Name other devices see", text: $model.deviceName)
            SwitchRow(title: "Vibrate on tap", help: "Felt on a Force Touch trackpad",
                      isOn: $model.vibrate)
        }
    }

    private var syncing: some View {
        let automatic = model.overview?.rules.filter { $0.automatic && $0.state == .ready }.count ?? 0
        return GlassCard(index: 1) {
            Heading("Syncing")
            ItemRow(action: { model.show(.rules) }) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Automatic sync")
                    Note("Set on each rule")
                }
                Spacer()
                Note("On for \(count(automatic, "rule"))", color: palette.accentText)
            }
            SwitchRow(title: "Reachable while open", help: "Paired devices can start a sync with this Mac",
                      isOn: $model.reachable)
            SwitchRow(title: "Delete in mirrors without asking",
                      help: "Except the first time, and when many files are gone",
                      isOn: $model.mirrorDeletes)
            SwitchRow(title: "Phones over USB",
                      help: "Switches any Android phone you plug in; stops file transfer to it",
                      isOn: $model.usbPhones)
            SwitchRow(title: "Check for updates", help: "Once a day", isOn: $updates.checkEnabled)
            RowLine()
            VStack(alignment: .leading, spacing: 1) {
                Text("Look for missed changes")
                Note("Changes are sent when they happen. This is a check in case one was missed.")
            }
            DragSegments(titles: SafetyCheck.titles,
                         selected: SafetyCheck.minutes.firstIndex(of: model.safetyMinutes) ?? 1) {
                model.safetyMinutes = SafetyCheck.minutes[$0]
            }
            fact("Encryption", "Set up by the pairing code", "Always on")
            fact("Deletions", "You approve them at each sync",
                 model.mirrorDeletes ? "Ask, except in mirrors" : "Always ask")
        }
    }

    private var storage: some View {
        GlassCard(index: 2) {
            Heading("Storage and app")
            Note("Ignored files in all rules, for example *.tmp, *.part")
            Field(placeholder: "Nothing is ignored", text: $model.ignored)
            oldCopies
            if !retired.isEmpty {
                ItemRow(action: { model.sheet = .retired(retired) }) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text("From removed rules")
                        Note("Old copies you can still restore")
                    }
                    Spacer()
                    Note(count(retired.count, "folder"), color: palette.accentText)
                }
            }
            ItemRow(action: { model.lookForUpdate(updates) }) {
                Text("Check for updates now")
                Spacer()
                if model.checkingUpdate {
                    InfinitySpinner(width: 26)
                } else {
                    Note("v\(SyncFlowVersion.current)")
                }
            }
            ItemRow(action: { model.sheet = .reset }) {
                Text("Reset settings to default")
                Spacer()
            }
            if let update = updates.availableUpdate {
                Link("Get version \(update.version)", destination: update.releaseURL)
                    .foregroundColor(palette.accentText)
            }
        }
    }

    @ViewBuilder
    private var oldCopies: some View {
        RowLine()
        Text("Space for old copies")
        Note("Deleted and replaced files of each sync folder, on this Mac and on drives it "
            + "syncs. The oldest go first.")
        FlowLayout {
            ForEach(copyLimits, id: \.self) { limit in
                ToolChip(title: limitName(limit),
                         selected: model.copies.map { $0.limit == limit } ?? false) {
                    model.chooseLimit(limit)
                }
            }
        }
        if let copies = model.copies {
            Note("They use \(formatBytes(copies.deleted + copies.replaced)) on this Mac.")
            if let limit = copies.limit {
                Note("A deleted file larger than \(limitName(limit)) cannot be restored.")
            }
            if copies.deleted + copies.replaced > 0 {
                PillButton(title: "Delete old copies now", primary: false, wide: true,
                           color: palette.bad) {
                    model.sheet = .deleteCopies
                }
            }
        }
    }

    private func fact(_ title: String, _ help: String, _ value: String) -> some View {
        HStack {
            VStack(alignment: .leading, spacing: 1) {
                Text(title)
                Note(help)
            }
            Spacer()
            Chip(value)
        }
        .padding(.top, 6)
        .overlay(alignment: .top) { RowLine() }
    }
}
