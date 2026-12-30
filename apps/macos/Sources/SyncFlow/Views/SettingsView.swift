import SwiftUI

struct SettingsView: View {
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var updates: UpdateChecker
    @Environment(\.palette) private var palette

    var body: some View {
        ScreenScroll {
            LazyVGrid(columns: cardColumns, spacing: 16) {
                appearance
                syncing
                storage
            }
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
        GlassCard(index: 1) {
            Heading("Syncing")
            SwitchRow(title: "Reachable while open", help: "Paired devices can start a sync with this Mac",
                      isOn: $model.reachable)
            SwitchRow(title: "Sync automatically",
                      help: "Soon after a file changes on this Mac; deletions still ask",
                      isOn: $model.autoSync)
            SwitchRow(title: "Delete in mirrors without asking",
                      help: "Except the first time, and when many files are gone",
                      isOn: $model.mirrorDeletes)
            SwitchRow(title: "Phones over USB",
                      help: "Switches any Android phone you plug in; stops file transfer to it",
                      isOn: $model.usbPhones)
            SwitchRow(title: "Daily SSD sync", help: "While SyncFlow runs, if plugged in",
                      isOn: $model.dailyDriveSync)
            SwitchRow(title: "Check for updates", help: "Once a day", isOn: $updates.checkEnabled)
            fact("Encryption", "Set up by the pairing code", "Always on")
            fact("Deletions", "You approve them at each sync",
                 model.mirrorDeletes ? "Ask, except in mirrors" : "Always ask")
        }
    }

    private var storage: some View {
        GlassCard(index: 2) {
            Heading("Storage and app")
            Note("Ignored files, for example *.tmp, *.part")
            Field(placeholder: "Nothing is ignored", text: $model.ignored)
            oldCopies
            ItemRow(action: { model.showDeleted(replaced: false) }) {
                Text("Recently deleted")
                Spacer()
                Note("Kept up to 30 days", color: palette.accentText)
            }
            ItemRow(action: { model.showDeleted(replaced: true) }) {
                Text("Earlier versions")
                Spacer()
                Note("Kept up to 30 days", color: palette.accentText)
            }
            ItemRow(action: { model.lookForUpdate(updates) }) {
                Text("Check for updates now")
                Spacer()
                if model.checkingUpdate {
                    InfinitySpinner(width: 36)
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
        Text("Space for old copies")
        Note("Deleted and replaced files, on this Mac and on drives it syncs. "
            + "The oldest go first.")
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
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                Note(help)
            }
            Spacer()
            Chip(value)
        }
    }
}
