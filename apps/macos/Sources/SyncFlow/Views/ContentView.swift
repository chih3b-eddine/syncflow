import SwiftUI

// Root layout: sidebar navigation (Home / Files / Sync / Activity /
// Devices, plan §13) over the dark theme, with app-wide error alerts.

struct ContentView: View {
    @EnvironmentObject private var appState: AppState
    @EnvironmentObject private var updateChecker: UpdateChecker

    var body: some View {
        NavigationSplitView {
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 10) {
                    Image(systemName: "arrow.triangle.2.circlepath.circle.fill")
                        .font(.title2)
                        .foregroundColor(Theme.accentSoft)
                    VStack(alignment: .leading, spacing: 1) {
                        Text("SyncFlow")
                            .font(.headline)
                            .foregroundColor(Theme.textPrimary)
                        Text(appState.activeJob == nil
                            ? "Idle" : "Syncing…")
                            .font(.caption)
                            .foregroundColor(Theme.textSecondary)
                    }
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 14)

                List(AppTab.allCases, selection: $appState.selectedTab) { tab in
                    Label(tab.title, systemImage: tab.systemImage)
                        .tag(tab as AppTab?)
                }
                .listStyle(.sidebar)
                .scrollContentBackground(.hidden)

                if !appState.unresolvedConflicts.isEmpty {
                    HStack(spacing: 8) {
                        Image(systemName: "exclamationmark.triangle.fill")
                            .foregroundColor(Theme.warning)
                        Text("\(appState.unresolvedConflicts.count) "
                            + "conflict(s) to resolve")
                            .font(.caption)
                            .foregroundColor(Theme.textPrimary)
                    }
                    .padding(12)
                }
            }
            .background(Theme.background)
            .navigationSplitViewColumnWidth(min: 190, ideal: 210, max: 260)
        } detail: {
            VStack(spacing: 0) {
                if let update = updateChecker.availableUpdate {
                    UpdateBannerView(checker: updateChecker, update: update)
                }
                ZStack {
                    ThemeBackground()
                    detailView
                }
            }
        }
        .task {
            await updateChecker.checkIfNeeded()
        }
        .frame(minWidth: 980, minHeight: 640)
        .preferredColorScheme(.dark)
        .alert("SyncFlow",
               isPresented: Binding(
                get: { appState.lastError != nil },
                set: { if !$0 { appState.lastError = nil } })) {
            Button("OK", role: .cancel) { appState.lastError = nil }
        } message: {
            Text(appState.lastError ?? "")
        }
    }

    @ViewBuilder
    private var detailView: some View {
        switch appState.selectedTab ?? .home {
        case .home:
            HomeView()
        case .files:
            FilesView()
        case .sync:
            SyncView()
        case .activity:
            ActivityView()
        case .devices:
            DevicesView()
        }
    }
}
