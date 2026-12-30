import AppKit
import SwiftUI

// One window, plus a menu-bar item that keeps the Mac reachable and syncing
// after the window is closed.

@main
struct SyncFlowApp: App {
    @StateObject private var model = AppModel()
    @StateObject private var updates = UpdateChecker()

    var body: some Scene {
        WindowGroup("SyncFlow", id: "main") {
            ShellView()
                .environmentObject(model)
                .environmentObject(updates)
        }
        .defaultSize(width: 1120, height: 760)

        MenuBarExtra {
            MenuBarView()
                .environmentObject(model)
        } label: {
            Image(systemName: model.running == nil
                ? "arrow.triangle.2.circlepath"
                : "arrow.triangle.2.circlepath.circle.fill")
        }
        .menuBarExtraStyle(.menu)
    }
}

struct MenuBarView: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        if let running = model.running {
            Text("Syncing… \(Int((running.progress ?? 0) * 100))%")
            Button("Pause Sync") { model.pauseSync() }
        }
        ForEach((model.overview?.rules ?? []).filter { $0.state == .ready }) { rule in
            Button("Sync \(rule.name) with \(rule.deviceName)") {
                show()
                model.sync(rule)
            }
            .disabled(model.running != nil || !model.connected.contains(rule.device))
        }
        Divider()
        Button("Open SyncFlow") { show() }
        Button("Quit SyncFlow") { NSApp.terminate(nil) }
    }

    /// The window also shows deletions waiting for approval.
    private func show() {
        openWindow(id: "main")
        NSApp.activate(ignoringOtherApps: true)
    }
}
