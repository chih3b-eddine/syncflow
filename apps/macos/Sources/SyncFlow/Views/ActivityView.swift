import SwiftUI

// Activity (plan §13): run history and conflict review. Conflicts are
// resolved here — keep both, keep source, or keep destination — and the
// choice is recorded in the history store. Whichever version loses is
// preserved in versions/ or trash/, never hard-deleted.

struct ActivityView: View {
    @EnvironmentObject private var appState: AppState
    @State private var showingClearConfirmation = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                conflictsCard
                historyCard
            }
            .padding(20)
        }
        .navigationTitle("Activity")
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button("Clear History") {
                    showingClearConfirmation = true
                }
                .disabled(appState.history.isEmpty
                    || !appState.unresolvedConflicts.isEmpty)
                .help(appState.unresolvedConflicts.isEmpty
                    ? "Remove local run history"
                    : "Resolve all conflicts before clearing history")
            }
        }
        .confirmationDialog(
            "Clear local run history?",
            isPresented: $showingClearConfirmation) {
            Button("Clear History", role: .destructive) {
                appState.clearHistory()
            }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("This removes this Mac's activity list. Portable history "
                + "records in each destination's SyncFlow/ or .syncflow/ "
                + "folder, and all synced files, are kept.")
        }
    }

    private var conflictsCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            SectionHeader(title: "Conflicts",
                          systemImage: "exclamationmark.triangle.fill")
            if appState.unresolvedConflicts.isEmpty {
                EmptyStateView(
                    systemImage: "checkmark.circle.fill",
                    title: "No unresolved conflicts",
                    message: "When the same file changes on both sides, "
                        + "both versions are preserved and listed here "
                        + "for your decision.")
            } else {
                Text("Both versions are preserved. Resolving keeps the "
                    + "version you choose in place and moves the other "
                    + "to versions/ or trash/ — nothing is hard-deleted.")
                    .font(.subheadline)
                    .foregroundColor(Theme.textSecondary)
                ForEach(appState.unresolvedConflicts) { ref in
                    conflictRow(ref)
                    if ref.id != appState.unresolvedConflicts.last?.id {
                        Divider().background(Theme.border)
                    }
                }
            }
        }
        .syncCard()
    }

    private func conflictRow(_ ref: ConflictRef) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Image(systemName: "doc.on.doc")
                    .foregroundColor(Theme.warning)
                Text(ref.conflict.path)
                    .fontWeight(.semibold)
                    .foregroundColor(Theme.textPrimary)
                Spacer()
                Text(ref.relationshipName)
                    .font(.caption)
                    .foregroundColor(Theme.textSecondary)
            }
            Text(ref.conflict.detail)
                .font(.subheadline)
                .foregroundColor(Theme.textSecondary)
            VStack(alignment: .leading, spacing: 2) {
                Text("Source: \(ref.conflict.sourceRoot)")
                Text("Destination: \(ref.conflict.destinationRoot)")
                if let copy = ref.conflict.conflictCopyPath {
                    Text("Preserved copy: \(copy)")
                }
            }
            .font(.caption)
            .foregroundColor(Theme.textSecondary)
            .lineLimit(1)
            .truncationMode(.middle)

            HStack(spacing: 10) {
                ForEach(ConflictChoice.allCases, id: \.self) { choice in
                    Button(choice.displayName) {
                        appState.resolveConflict(
                            historyID: ref.historyID,
                            conflictID: ref.conflict.id,
                            choice: choice)
                    }
                }
            }
        }
    }

    private var historyCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            SectionHeader(title: "Run History",
                          systemImage: "clock.arrow.circlepath")
            if appState.sortedHistory.isEmpty {
                EmptyStateView(
                    systemImage: "clock",
                    title: "No runs recorded",
                    message: "Every run — successful, failed or "
                        + "cancelled — is recorded here.")
            } else {
                ForEach(appState.sortedHistory) { record in
                    DisclosureGroup {
                        VStack(alignment: .leading, spacing: 6) {
                            Text("\(record.sourcePath) → "
                                + record.destinationPath)
                                .font(.caption)
                                .foregroundColor(Theme.textSecondary)
                                .lineLimit(2)
                                .truncationMode(.middle)
                            if record.detailLines.isEmpty {
                                Text("No file changes.")
                                    .font(.caption)
                                    .foregroundColor(Theme.textSecondary)
                            } else {
                                ForEach(record.detailLines, id: \.self) {
                                    line in
                                    Text(line)
                                        .font(.caption)
                                        .foregroundColor(Theme.textPrimary)
                                }
                            }
                            ForEach(record.conflicts) { conflict in
                                if let resolution = conflict.resolution {
                                    Label(
                                        "\(conflict.path): resolved — "
                                            + resolution.displayName,
                                        systemImage: "checkmark.circle")
                                        .font(.caption)
                                        .foregroundColor(Theme.success)
                                }
                            }
                        }
                        .padding(.top, 6)
                    } label: {
                        HistoryRow(record: record)
                    }
                    if record.id != appState.sortedHistory.last?.id {
                        Divider().background(Theme.border)
                    }
                }
            }
        }
        .syncCard()
    }
}
