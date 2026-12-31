import AppKit
import SwiftUI

// One window, plus a menu-bar item that keeps the Mac reachable and syncing
// after the window is closed.

@main
struct SyncFlowApp: App {
    @NSApplicationDelegateAdaptor private var delegate: AppDelegate
    @StateObject private var model = AppModel()
    @StateObject private var updates = UpdateChecker()

    var body: some Scene {
        Window("SyncFlow", id: "main") {
            ShellView()
                .background(WindowOpener(delegate: delegate))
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

/// Brings the window back when the Dock icon is clicked. SwiftUI does not: it takes the
/// menu-bar item for an open window.
@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    var openWindow: (() -> Void)?

    func applicationShouldHandleReopen(_ sender: NSApplication,
                                       hasVisibleWindows: Bool) -> Bool {
        openWindow?()
        return false
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }
}

/// Hands the delegate SwiftUI's way to open the window, which works after it is closed too.
private struct WindowOpener: View {
    @Environment(\.openWindow) private var openWindow
    let delegate: AppDelegate

    var body: some View {
        Color.clear.onAppear {
            delegate.openWindow = { openWindow(id: "main") }
        }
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
