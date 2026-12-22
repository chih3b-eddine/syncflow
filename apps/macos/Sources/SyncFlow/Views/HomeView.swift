import SwiftUI

// Home (plan §13): this Mac, connected storage incl. recognized
// SyncFlow libraries, active job, recent activity, issues needing
// attention. Answers at a glance: what is connected, what is syncing,
// what failed, what needs a decision.

struct HomeView: View {
    @EnvironmentObject private var appState: AppState

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                header
                if let job = appState.activeJob {
                    ActiveJobView(job: job) {
                        appState.cancelActiveJob()
                    }
                    .syncCard()
                }
                issuesCard
                storageCard
                relationshipsCard
                recentActivityCard
            }
            .padding(20)
        }
        .navigationTitle("Home")
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button {
                    appState.refreshVolumes()
                } label: {
                    Label("Refresh Volumes", systemImage: "arrow.clockwise")
                }
            }
        }
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 14) {
                Image(systemName: "laptopcomputer")
                    .font(.system(size: 34))
                    .foregroundColor(Theme.accentSoft)
                VStack(alignment: .leading, spacing: 3) {
                    Text(appState.macName)
                        .font(.title2)
                        .fontWeight(.bold)
                        .foregroundColor(Theme.textPrimary)
                    Text("This Mac · \(appState.relationships.count) sync "
                        + "relationship(s) · "
                        + "\(appState.trustedDevices.count) trusted device(s)")
                        .font(.subheadline)
                        .foregroundColor(Theme.textSecondary)
                }
                Spacer()
                StatusBadge(
                    text: appState.activeJob == nil ? "Idle" : "Syncing",
                    color: appState.activeJob == nil
                        ? Theme.success : Theme.accentSoft)
            }
            HStack(spacing: 10) {
                Button {
                    appState.selectedTab = .sync
                } label: {
                    Label("Set Up Sync", systemImage: "plus.circle")
                }
                Button {
                    appState.selectedTab = .files
                } label: {
                    Label("Browse Files", systemImage: "folder")
                }
                Button {
                    appState.selectedTab = .devices
                } label: {
                    Label("Pair a Device", systemImage: "iphone")
                }
            }
        }
        .syncCard()
    }

    @ViewBuilder
    private var issuesCard: some View {
        let conflicts = appState.unresolvedConflicts
        let failedRuns = appState.recentHistory.filter {
            $0.status == "failed" || $0.status == "issues"
        }
        if !conflicts.isEmpty || !failedRuns.isEmpty {
            VStack(alignment: .leading, spacing: 10) {
                SectionHeader(title: "Needs Attention",
                              systemImage: "exclamationmark.triangle.fill")
                ForEach(conflicts) { ref in
                    HStack(spacing: 8) {
                        Image(systemName: "doc.on.doc")
                            .foregroundColor(Theme.warning)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(ref.conflict.path)
                                .foregroundColor(Theme.textPrimary)
                            Text("\(ref.relationshipName): "
                                + ref.conflict.reason)
                                .font(.caption)
                                .foregroundColor(Theme.textSecondary)
                        }
                        Spacer()
                        Button("Resolve") {
                            appState.selectedTab = .activity
                        }
                    }
                }
                ForEach(failedRuns) { record in
                    HStack(spacing: 8) {
                        Image(systemName: Theme.icon(forStatus: record.status))
                            .foregroundColor(
                                Theme.color(forStatus: record.status))
                        Text("\(record.relationshipName) — "
                            + "\(record.status) \(Format.relative(record.startedAt))")
                            .foregroundColor(Theme.textPrimary)
                        Spacer()
                        Button("Details") {
                            appState.selectedTab = .activity
                        }
                    }
                }
            }
            .syncCard()
        }
    }

    private var storageCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            SectionHeader(title: "Connected Storage",
                          systemImage: "externaldrive")
            if appState.volumes.isEmpty {
                EmptyStateView(
                    systemImage: "externaldrive",
                    title: "No volumes detected",
                    message: "Connect the portable SSD and it will appear "
                        + "here, recognized by its SyncFlow library ID.")
            } else {
                ForEach(appState.volumes) { volume in
                    VolumeRow(volume: volume)
                    if volume.id != appState.volumes.last?.id {
                        Divider().background(Theme.border)
                    }
                }
            }
            if appState.libraries.isEmpty {
                Text("No SyncFlow library found on the connected volumes. "
                    + "A library is a folder containing "
                    + "SyncFlow/library.json.")
                    .font(.caption)
                    .foregroundColor(Theme.textSecondary)
            }
        }
        .syncCard()
    }

    private var relationshipsCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            SectionHeader(title: "Sync Relationships",
                          systemImage: "arrow.triangle.2.circlepath")
            if appState.relationships.isEmpty {
                EmptyStateView(
                    systemImage: "arrow.triangle.2.circlepath",
                    title: "Nothing syncing yet",
                    message: "Create a relationship between a folder on "
                        + "this Mac and the SSD library to get started.")
            } else {
                ForEach(appState.relationships) { relationship in
                    HStack(spacing: 10) {
                        Image(systemName: relationship.mode.systemImage)
                            .foregroundColor(
                                Theme.color(for: relationship.mode))
                        VStack(alignment: .leading, spacing: 2) {
                            Text(relationship.name)
                                .fontWeight(.semibold)
                                .foregroundColor(Theme.textPrimary)
                            Text(relationship.lastStatus.map {
                                    "Last run: \($0)"
                                } ?? "Never run")
                                .font(.caption)
                                .foregroundColor(Theme.textSecondary)
                        }
                        Spacer()
                        ModeBadge(mode: relationship.mode)
                        Button("Run Now") {
                            appState.runSync(relationship: relationship)
                        }
                        .disabled(appState.activeJob != nil)
                    }
                }
            }
        }
        .syncCard()
    }

    private var recentActivityCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            SectionHeader(title: "Recent Activity",
                          systemImage: "clock.arrow.circlepath")
            if appState.recentHistory.isEmpty {
                EmptyStateView(
                    systemImage: "clock",
                    title: "No sync runs yet",
                    message: "Completed, failed and cancelled runs will "
                        + "be recorded here and in Activity.")
            } else {
                ForEach(appState.recentHistory) { record in
                    HistoryRow(record: record)
                }
            }
        }
        .syncCard()
    }
}
