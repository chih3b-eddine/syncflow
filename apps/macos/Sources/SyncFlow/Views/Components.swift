import AppKit
import SwiftUI

// Shared view components and formatting helpers.

enum Format {
    static func bytes(_ count: Int64) -> String {
        ByteCountFormatter.string(fromByteCount: count, countStyle: .file)
    }

    static func date(_ date: Date) -> String {
        let formatter = DateFormatter()
        formatter.dateStyle = .medium
        formatter.timeStyle = .short
        return formatter.string(from: date)
    }

    static func relative(_ date: Date) -> String {
        let formatter = RelativeDateTimeFormatter()
        formatter.unitsStyle = .full
        return formatter.localizedString(for: date, relativeTo: Date())
    }
}

/// Present the system folder picker (NSOpenPanel). Returns the chosen
/// folder, or nil if the user cancelled. Picking through the panel is
/// what grants sandbox access + a security-scoped bookmark (plan §12.2).
func pickFolder(message: String) -> URL? {
    let panel = NSOpenPanel()
    panel.canChooseFiles = false
    panel.canChooseDirectories = true
    panel.allowsMultipleSelection = false
    panel.canCreateDirectories = true
    panel.prompt = "Choose"
    panel.message = message
    guard panel.runModal() == .OK else { return nil }
    return panel.url
}

struct SectionHeader: View {
    var title: String
    var systemImage: String?

    var body: some View {
        HStack(spacing: 8) {
            if let systemImage = systemImage {
                Image(systemName: systemImage)
                    .foregroundColor(Theme.accentSoft)
            }
            Text(title)
                .font(.headline)
                .foregroundColor(Theme.textPrimary)
            Spacer()
        }
    }
}

struct StatusBadge: View {
    var text: String
    var color: Color

    var body: some View {
        Text(text)
            .font(.caption)
            .fontWeight(.semibold)
            .foregroundColor(color)
            .padding(.horizontal, 8)
            .padding(.vertical, 3)
            .background(color.opacity(0.15))
            .cornerRadius(8)
    }
}

struct ModeBadge: View {
    var mode: SyncMode

    var body: some View {
        HStack(spacing: 4) {
            Image(systemName: mode.systemImage)
            Text(mode.shortName)
        }
        .font(.caption)
        .fontWeight(.semibold)
        .foregroundColor(Theme.color(for: mode))
        .padding(.horizontal, 8)
        .padding(.vertical, 3)
        .background(Theme.color(for: mode).opacity(0.15))
        .cornerRadius(8)
    }
}

struct EmptyStateView: View {
    var systemImage: String
    var title: String
    var message: String

    var body: some View {
        VStack(spacing: 8) {
            Image(systemName: systemImage)
                .font(.system(size: 28))
                .foregroundColor(Theme.textSecondary)
            Text(title)
                .font(.headline)
                .foregroundColor(Theme.textPrimary)
            Text(message)
                .font(.subheadline)
                .foregroundColor(Theme.textSecondary)
                .multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 12)
    }
}

/// One mounted volume, with library identity and capacity when known.
struct VolumeRow: View {
    var volume: VolumeInfo

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: volume.isLibrary
                    ? "externaldrive.fill" : "externaldrive")
                .font(.title3)
                .foregroundColor(volume.isLibrary
                    ? Theme.accentSoft : Theme.textSecondary)
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 8) {
                    Text(volume.library?.name ?? volume.name)
                        .fontWeight(.semibold)
                        .foregroundColor(Theme.textPrimary)
                    if volume.isLibrary {
                        StatusBadge(text: "SyncFlow Library",
                                    color: Theme.accentSoft)
                    } else if volume.isRemovable {
                        StatusBadge(text: "Removable",
                                    color: Theme.textSecondary)
                    }
                }
                Text(volume.path)
                    .font(.caption)
                    .foregroundColor(Theme.textSecondary)
                    .lineLimit(1)
                    .truncationMode(.middle)
                if let library = volume.library {
                    Text("Library ID \(library.libraryID.prefix(8))… · "
                        + "schema v\(library.schemaVersion)")
                        .font(.caption)
                        .foregroundColor(Theme.textSecondary)
                }
                if volume.totalBytes > 0 {
                    ProgressView(value: volume.usedFraction)
                        .tint(Theme.accent)
                    Text("\(Format.bytes(volume.freeBytes)) free of "
                        + "\(Format.bytes(volume.totalBytes))")
                        .font(.caption)
                        .foregroundColor(Theme.textSecondary)
                }
            }
            Spacer()
        }
    }
}

/// Active-job progress block shared by Home and Sync.
struct ActiveJobView: View {
    var job: ActiveJob
    var onCancel: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Image(systemName: "arrow.triangle.2.circlepath")
                    .foregroundColor(Theme.accentSoft)
                Text("Syncing \(job.relationshipName)")
                    .fontWeight(.semibold)
                    .foregroundColor(Theme.textPrimary)
                Spacer()
                Button("Cancel", role: .destructive, action: onCancel)
            }
            ProgressView(value: job.progress.fraction)
                .tint(Theme.accent)
            HStack {
                Text(job.progress.phase)
                    .font(.caption)
                    .foregroundColor(Theme.textSecondary)
                if let path = job.progress.currentPath {
                    Text(path)
                        .font(.caption)
                        .foregroundColor(Theme.textSecondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
                Spacer()
                Text("\(job.progress.completedActions)/"
                    + "\(job.progress.totalActions) files · "
                    + "\(Format.bytes(job.progress.bytesTransferred)) of "
                    + "\(Format.bytes(job.progress.totalBytes))")
                    .font(.caption)
                    .foregroundColor(Theme.textSecondary)
            }
        }
    }
}

/// Compact history row used on Home (recent) and Activity (full).
struct HistoryRow: View {
    var record: HistoryRecord

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: Theme.icon(forStatus: record.status))
                .foregroundColor(Theme.color(forStatus: record.status))
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 8) {
                    Text(record.relationshipName)
                        .fontWeight(.semibold)
                        .foregroundColor(Theme.textPrimary)
                    ModeBadge(mode: record.mode)
                }
                Text("\(Format.date(record.startedAt)) · "
                    + "\(record.appliedCount) applied, "
                    + "\(record.unchangedCount) unchanged, "
                    + "\(record.conflictCount) conflict(s), "
                    + "\(record.failedCount) failed")
                    .font(.caption)
                    .foregroundColor(Theme.textSecondary)
            }
            Spacer()
            StatusBadge(text: record.status.capitalized,
                        color: Theme.color(forStatus: record.status))
        }
    }
}
