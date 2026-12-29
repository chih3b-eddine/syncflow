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
            SwitchRow(title: "Reachable while open", help: "Other devices can start a sync",
                      isOn: $model.reachable)
            SwitchRow(title: "Sync automatically",
                      help: "Soon after a file changes; deletions still ask",
                      isOn: $model.autoSync)
            SwitchRow(title: "Phones over USB", help: "Switches any Android phone you plug in; stops file transfer to it",
                      isOn: $model.usbPhones)
            SwitchRow(title: "Daily SSD sync", help: "While SyncFlow runs, if plugged in",
                      isOn: $model.dailyDriveSync)
            SwitchRow(title: "Check for updates", help: "Once a day", isOn: $updates.checkEnabled)
            fact("Encryption", "Set up by the pairing code", "Always on")
            fact("Deletions", "You approve them at each sync", "Always ask")
        }
    }

    private var storage: some View {
        GlassCard(index: 2) {
            Heading("Storage and app")
            Note("Ignored files, for example *.tmp, *.part")
            Field(placeholder: "Nothing is ignored", text: $model.ignored)
            ItemRow(action: { model.showDeleted(replaced: false) }) {
                Text("Recently deleted")
                Spacer()
                Note("Kept 30 days", color: palette.accentText)
            }
            ItemRow(action: { model.showDeleted(replaced: true) }) {
                Text("Earlier versions")
                Spacer()
                Note("Kept 30 days", color: palette.accentText)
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
            if let update = updates.availableUpdate {
                Link("Get version \(update.version)", destination: update.releaseURL)
                    .foregroundColor(palette.accentText)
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
