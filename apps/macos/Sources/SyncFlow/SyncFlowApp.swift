import AppKit
import SwiftUI

// App entry: main window (Home / Files / Sync / Activity / Devices)
// plus a menu-bar extra for status and quick actions (plan §5.2, §13).
// The menu bar keeps working when the window is closed, which is how a
// sync app is expected to behave on macOS.

@main
struct SyncFlowApp: App {
    @StateObject private var appState = AppState()
    @StateObject private var updateChecker = UpdateChecker()

    var body: some Scene {
        WindowGroup("SyncFlow", id: "main") {
            ContentView()
                .environmentObject(appState)
                .environmentObject(updateChecker)
        }
        .defaultSize(width: 1120, height: 740)

        MenuBarExtra {
            MenuBarView()
                .environmentObject(appState)
                .environmentObject(updateChecker)
        } label: {
            Image(systemName: appState.activeJob == nil
                ? "arrow.triangle.2.circlepath"
                : "arrow.triangle.2.circlepath.circle.fill")
        }
        .menuBarExtraStyle(.menu)
    }
}

struct MenuBarView: View {
    @EnvironmentObject private var appState: AppState
    @EnvironmentObject private var updateChecker: UpdateChecker
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        if let job = appState.activeJob {
            Text("Syncing \(job.relationshipName) — "
                + "\(Int(job.progress.fraction * 100))%")
            Button("Cancel Sync") {
                appState.cancelActiveJob()
            }
        } else if appState.unresolvedConflicts.isEmpty {
            Text("SyncFlow: up to date")
        } else {
            Text("SyncFlow: \(appState.unresolvedConflicts.count) "
                + "conflict(s) need attention")
        }

        Divider()

        if appState.relationships.isEmpty {
            Text("No sync relationships yet")
        } else {
            ForEach(appState.relationships) { relationship in
                Button("Run “\(relationship.name)”") {
                    appState.runSync(relationship: relationship)
                }
                .disabled(appState.activeJob != nil)
            }
        }

        Divider()

        // Daily GitHub Releases check; opt out here (docs/releasing.md).
        Toggle("Check for Updates", isOn: $updateChecker.checkEnabled)

        Button("Open SyncFlow") {
            openWindow(id: "main")
            NSApp.activate(ignoringOtherApps: true)
        }
        Button("Quit SyncFlow") {
            NSApp.terminate(nil)
        }
    }
}
