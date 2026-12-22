import SwiftUI

// Sync (plan §13): create/edit folder relationships, choose source and
// destination, pick Backup / Two-Way / Mirror with plain-language
// descriptions (and a mirror warning), preview the plan, run now with
// progress + cancel.

struct PlanPreview: Identifiable {
    var id = UUID()
    var relationshipName: String
    var plan: SyncPlan
}

struct SyncView: View {
    @EnvironmentObject private var appState: AppState

    @State private var showingCreate = false
    @State private var relationshipToDelete: Relationship?
    @State private var preview: PlanPreview?
    @State private var previewingID: UUID?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                if let job = appState.activeJob {
                    ActiveJobView(job: job) {
                        appState.cancelActiveJob()
                    }
                    .syncCard()
                }

                HStack {
                    SectionHeader(
                        title: "Folder Relationships",
                        systemImage: "arrow.triangle.2.circlepath")
                    Button {
                        showingCreate = true
                    } label: {
                        Label("New Relationship", systemImage: "plus.circle")
                    }
                }

                if appState.relationships.isEmpty {
                    EmptyStateView(
                        systemImage: "arrow.triangle.2.circlepath",
                        title: "No relationships yet",
                        message: "A relationship syncs one source folder "
                            + "with one destination — for example, Pictures "
                            + "on this Mac backed up to the SSD library.")
                        .syncCard()
                } else {
                    ForEach(appState.relationships) { relationship in
                        relationshipCard(relationship)
                    }
                }

                modeGuideCard
            }
            .padding(20)
        }
        .navigationTitle("Sync")
        .sheet(isPresented: $showingCreate) {
            CreateRelationshipView(
                initialSource: appState.pendingSourcePath,
                initialDestination: appState.pendingDestinationPath)
                .environmentObject(appState)
        }
        .sheet(item: $preview) { preview in
            PlanPreviewView(preview: preview)
        }
        .confirmationDialog(
            "Delete this relationship?",
            isPresented: Binding(
                get: { relationshipToDelete != nil },
                set: { if !$0 { relationshipToDelete = nil } }),
            presenting: relationshipToDelete) { relationship in
            Button("Delete Relationship", role: .destructive) {
                appState.deleteRelationship(id: relationship.id)
                relationshipToDelete = nil
            }
            Button("Cancel", role: .cancel) {
                relationshipToDelete = nil
            }
        } message: { relationship in
            Text("“\(relationship.name)” will stop syncing. Files on both "
                + "sides, plus versions/trash/history in the destination, "
                + "are kept.")
        }
        .onAppear {
            // Arriving from Files with a handed-off folder: open the
            // create form prefilled.
            if !appState.pendingSourcePath.isEmpty
                || !appState.pendingDestinationPath.isEmpty {
                showingCreate = true
            }
        }
    }

    private func relationshipCard(_ relationship: Relationship) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                Image(systemName: relationship.mode.systemImage)
                    .foregroundColor(Theme.color(for: relationship.mode))
                Text(relationship.name)
                    .font(.headline)
                    .foregroundColor(Theme.textPrimary)
                ModeBadge(mode: relationship.mode)
                Spacer()
                if let lastRunAt = relationship.lastRunAt {
                    Text("\(relationship.lastStatus ?? "Ran") · "
                        + Format.relative(lastRunAt))
                        .font(.caption)
                        .foregroundColor(Theme.textSecondary)
                } else {
                    Text("Never run")
                        .font(.caption)
                        .foregroundColor(Theme.textSecondary)
                }
            }

            VStack(alignment: .leading, spacing: 4) {
                Label(relationship.sourcePath, systemImage: "folder")
                    .font(.caption)
                    .foregroundColor(Theme.textSecondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                HStack(spacing: 6) {
                    Image(systemName: relationship.mode == .twoWay
                        ? "arrow.up.arrow.down" : "arrow.down")
                        .font(.caption)
                        .foregroundColor(Theme.accentSoft)
                    Text(relationship.mode.deletionDescription)
                        .font(.caption)
                        .foregroundColor(Theme.textSecondary)
                }
                Label(relationship.destinationPath,
                      systemImage: "externaldrive")
                    .font(.caption)
                    .foregroundColor(Theme.textSecondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }

            HStack(spacing: 10) {
                Button {
                    appState.runSync(relationship: relationship)
                } label: {
                    Label("Run Now", systemImage: "play.fill")
                }
                .disabled(appState.activeJob != nil)

                Button(previewingID == relationship.id
                    ? "Scanning…" : "Preview Plan") {
                    previewPlan(relationship)
                }
                .disabled(previewingID != nil)

                Spacer()

                Button(role: .destructive) {
                    relationshipToDelete = relationship
                } label: {
                    Label("Delete", systemImage: "trash")
                }
                .disabled(appState.activeJob?.relationshipID
                    == relationship.id)
            }
        }
        .syncCard()
    }

    private var modeGuideCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            SectionHeader(title: "Sync Modes", systemImage: "info.circle")
            ForEach(SyncMode.allCases) { mode in
                HStack(alignment: .top, spacing: 10) {
                    Image(systemName: mode.systemImage)
                        .foregroundColor(Theme.color(for: mode))
                    VStack(alignment: .leading, spacing: 2) {
                        Text(mode.displayName)
                            .fontWeight(.semibold)
                            .foregroundColor(Theme.textPrimary)
                        Text(mode.plainDescription)
                            .font(.subheadline)
                            .foregroundColor(Theme.textSecondary)
                    }
                }
            }
            Text("In every mode, overwritten files are preserved in "
                + "versions/, deletions go to trash/, and a file counts "
                + "as synced only after its content hash verifies.")
                .font(.caption)
                .foregroundColor(Theme.textSecondary)
        }
        .syncCard()
    }

    private func previewPlan(_ relationship: Relationship) {
        previewingID = relationship.id
        appState.previewPlan(relationship: relationship) { result in
            previewingID = nil
            switch result {
            case .success(let plan):
                preview = PlanPreview(
                    relationshipName: relationship.name, plan: plan)
            case .failure(let error):
                appState.lastError = "Could not preview plan: "
                    + error.localizedDescription
            }
        }
    }
}

// MARK: - Create relationship

struct CreateRelationshipView: View {
    @EnvironmentObject private var appState: AppState
    @Environment(\.dismiss) private var dismiss

    @State private var name: String = ""
    @State private var sourcePath: String
    @State private var destinationPath: String
    @State private var mode: SyncMode = .backup
    @State private var errorMessage: String?

    init(initialSource: String, initialDestination: String) {
        _sourcePath = State(initialValue: initialSource)
        _destinationPath = State(initialValue: initialDestination)
    }

    var body: some View {
        ScrollView {
        VStack(alignment: .leading, spacing: 16) {
            Text("New Sync Relationship")
                .font(.title3)
                .fontWeight(.bold)
                .foregroundColor(Theme.textPrimary)

            VStack(alignment: .leading, spacing: 6) {
                Text("Name (optional)")
                    .font(.caption)
                    .foregroundColor(Theme.textSecondary)
                TextField("e.g. Photos to SSD", text: $name)
                    .textFieldStyle(.roundedBorder)
            }

            folderField(title: "Source folder", path: $sourcePath,
                        message: "Choose the source folder.")
            folderField(title: "Destination folder", path: $destinationPath,
                        message: "Choose the destination folder — for "
                            + "example a folder on the SSD library.")

            VStack(alignment: .leading, spacing: 8) {
                Text("Mode")
                    .font(.caption)
                    .foregroundColor(Theme.textSecondary)
                ForEach(SyncMode.allCases) { candidate in
                    Button {
                        mode = candidate
                    } label: {
                        HStack(alignment: .top, spacing: 10) {
                            Image(systemName: mode == candidate
                                ? "largecircle.fill.circle" : "circle")
                                .foregroundColor(mode == candidate
                                    ? Theme.accent : Theme.textSecondary)
                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 6) {
                                    Image(systemName: candidate.systemImage)
                                        .foregroundColor(
                                            Theme.color(for: candidate))
                                    Text(candidate.displayName)
                                        .fontWeight(.semibold)
                                        .foregroundColor(Theme.textPrimary)
                                }
                                Text(candidate.plainDescription)
                                    .font(.caption)
                                    .foregroundColor(Theme.textSecondary)
                                    .multilineTextAlignment(.leading)
                            }
                            Spacer()
                        }
                        .padding(10)
                        .background(mode == candidate
                            ? Theme.surfaceMuted : Color.clear)
                        .cornerRadius(10)
                    }
                    .buttonStyle(.plain)
                }
            }

            if mode == .mirror {
                Label("Mirror warning: files that exist only in the "
                    + "destination will be removed from it (moved to "
                    + "SyncFlow trash, where they stay recoverable). "
                    + "Make sure the source is the side you trust.",
                      systemImage: "exclamationmark.triangle.fill")
                    .font(.subheadline)
                    .foregroundColor(Theme.warning)
            }

            if let errorMessage = errorMessage {
                Label(errorMessage, systemImage: "xmark.circle.fill")
                    .font(.subheadline)
                    .foregroundColor(Theme.danger)
            }

            HStack {
                Spacer()
                Button("Cancel", role: .cancel) {
                    clearPending()
                    dismiss()
                }
                Button("Create Relationship") {
                    if let error = appState.createRelationship(
                        name: name, sourcePath: sourcePath,
                        destinationPath: destinationPath, mode: mode) {
                        errorMessage = error
                    } else {
                        clearPending()
                        dismiss()
                    }
                }
                .keyboardShortcut(.defaultAction)
                .disabled(sourcePath.isEmpty || destinationPath.isEmpty)
            }
        }
        .padding(22)
        }
        .frame(width: 560, height: 640)
        .background(Theme.background)
        .preferredColorScheme(.dark)
    }

    private func clearPending() {
        appState.pendingSourcePath = ""
        appState.pendingDestinationPath = ""
    }

    private func folderField(title: String, path: Binding<String>,
                             message: String) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(title)
                .font(.caption)
                .foregroundColor(Theme.textSecondary)
            HStack(spacing: 8) {
                TextField("/path/to/folder", text: path)
                    .textFieldStyle(.roundedBorder)
                Button("Choose…") {
                    if let url = pickFolder(message: message) {
                        path.wrappedValue = url.path
                    }
                }
            }
        }
    }
}

// MARK: - Plan preview

struct PlanPreviewView: View {
    @Environment(\.dismiss) private var dismiss
    var preview: PlanPreview

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Plan Preview — \(preview.relationshipName)")
                .font(.title3)
                .fontWeight(.bold)
                .foregroundColor(Theme.textPrimary)
            Text("Dry run only: nothing has been changed. "
                + "\(preview.plan.count(of: .add)) to add, "
                + "\(preview.plan.count(of: .update)) to update, "
                + "\(preview.plan.count(of: .delete)) to delete (to trash), "
                + "\(preview.plan.count(of: .conflict)) conflict(s), "
                + "\(preview.plan.count(of: .unchanged)) unchanged · "
                + "\(Format.bytes(preview.plan.bytesToTransfer)) to transfer.")
                .font(.subheadline)
                .foregroundColor(Theme.textSecondary)

            if preview.plan.changes.isEmpty {
                EmptyStateView(
                    systemImage: "checkmark.circle.fill",
                    title: "Already in sync",
                    message: "No file would change if you ran this now.")
            } else {
                List(preview.plan.changes) { action in
                    HStack(alignment: .top, spacing: 10) {
                        StatusBadge(text: action.kind.rawValue,
                                    color: color(for: action.kind))
                        VStack(alignment: .leading, spacing: 2) {
                            Text(action.path)
                                .foregroundColor(Theme.textPrimary)
                            Text(action.reason)
                                .font(.caption)
                                .foregroundColor(Theme.textSecondary)
                        }
                    }
                    .listRowBackground(Color.clear)
                }
                .listStyle(.plain)
                .scrollContentBackground(.hidden)
                .frame(minHeight: 260)
            }

            HStack {
                Spacer()
                Button("Close") { dismiss() }
                    .keyboardShortcut(.defaultAction)
            }
        }
        .padding(22)
        .frame(width: 620, height: 520)
        .background(Theme.background)
        .preferredColorScheme(.dark)
    }

    private func color(for kind: PlanActionKind) -> Color {
        switch kind {
        case .add: return Theme.success
        case .update: return Theme.accent
        case .delete: return Theme.warning
        case .conflict: return Theme.danger
        case .unchanged: return Theme.textSecondary
        }
    }
}
