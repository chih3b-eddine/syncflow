import Foundation
import SyncFlowEngine

// Words and colours for what the engine lists.

extension DeviceSummary: Identifiable {}
extension TrashedFile: Identifiable {}
extension Entry: Identifiable {
    public var id: String { path }
}

extension Overview: Equatable {
    public static func == (left: Overview, right: Overview) -> Bool {
        left.files == right.files && left.usage == right.usage
            && left.devices == right.devices && left.conflicts == right.conflicts
    }
}

extension FileKind {
    var label: String {
        switch self {
        case .videos: return "Videos"
        case .photos: return "Photos"
        case .music: return "Music"
        case .documents: return "Documents"
        case .other: return "Other"
        }
    }

    /// Colour in the Dashboard's bars, as 0xRRGGBB.
    var hex: UInt32 {
        switch self {
        case .videos: return 0xF0307A
        case .photos: return 0x9B50B5
        case .music: return 0xFFC266
        case .documents: return 0x4FA8E0
        case .other: return 0x8B90A0
        }
    }
}

extension SortBy {
    static let all: [SortBy] = [.name, .type, .date]

    var label: String {
        switch self {
        case .name: return "Name"
        case .type: return "Type"
        case .date: return "Date"
        }
    }

    var help: String {
        switch self {
        case .name: return "Name"
        case .type: return "Type (extension)"
        case .date: return "Date modified, newest first"
        }
    }
}

/// What a finished sync with `there` did.
func syncSummary(_ report: FolderSyncReport, here: String, there: String) -> String {
    var lines: [String] = []
    if !report.sent.isEmpty { lines.append("\(count(report.sent.count, "file")) copied to \(there).") }
    if !report.received.isEmpty {
        lines.append("\(count(report.received.count, "file")) copied to \(here).")
    }
    if !report.deletedThere.isEmpty {
        lines.append("\(count(report.deletedThere.count, "file")) deleted on \(there).")
    }
    if !report.deletedHere.isEmpty {
        lines.append("\(count(report.deletedHere.count, "file")) deleted on \(here).")
    }
    if !report.conflictCopies.isEmpty {
        lines.append(conflictMessage(report.conflictCopies, here: here, there: there))
    }
    return lines.isEmpty ? "Both already had the same files." : lines.joined(separator: "\n")
}

/// "Both ways", or which way files go.
func modeName(_ mode: SyncMode, from source: Side, here: String, there: String) -> String {
    let way = source == .thisDevice ? "\(here) → \(there)" : "\(there) → \(here)"
    switch mode {
    case .twoWay: return "Both ways"
    case .mirror: return "Mirror: \(way)"
    case .backup: return "Backup: \(way)"
    }
}

func modeHelp(_ mode: SyncMode, from source: Side, here: String, there: String) -> String {
    let (from, target) = source == .thisDevice ? (here, there) : (there, here)
    let first = target.prefix(1).uppercased() + target.dropFirst()
    switch mode {
    case .twoWay:
        return "What you add, edit or delete on either one is done on the other too. "
            + "Files that only one of them has are copied to the other."
    case .mirror:
        return "\(first) becomes an exact copy of \(from). Files edited on \(target) are replaced, "
            + "and files that only \(target) has are deleted."
    case .backup:
        return "\(first) gets what you add or edit on \(from), and keeps what you delete there. "
            + "Backed-up files edited on \(target) are replaced."
    }
}

/// Asks about files gone from one side: where, and where they would go next. A mirror's target
/// can also have files that its source never had.
func deletionQuestion(_ pending: [PendingDeletion], here: String, there: String,
                      mode: SyncMode = .twoWay) -> String {
    if mode == .mirror, let first = pending.first {
        let (from, target) = first.deletedOn == .thisDevice ? (here, there) : (there, here)
        let (are, them) = pending.count == 1 ? ("is", "it") : ("are", "them")
        return "\(count(pending.count, "file")) on \(target) \(are) not on \(from). "
            + "Delete \(them) on \(target)?"
    }
    func ask(_ number: Int, gone: String, left: String) -> String {
        let (were, them) = number == 1 ? ("was", "it") : ("were", "them")
        return "\(count(number, "file")) \(were) deleted on \(gone). Delete \(them) on \(left) too?"
    }
    let onThis = pending.filter { $0.deletedOn == .thisDevice }.count
    if onThis == pending.count { return ask(onThis, gone: here, left: there) }
    if onThis == 0 { return ask(pending.count, gone: there, left: here) }
    return "Some files were deleted on \(here), others on \(there). "
        + "Delete each one on the other device too?"
}

/// Why a file was not synced, and on which device.
func failureText(_ file: FailedFile, here: String, there: String) -> String {
    switch file.side {
    case .thisDevice: return "Not updated on \(here): \(file.error)"
    case .otherDevice: return "Not updated on \(there): \(file.error)"
    case nil: return file.error.prefix(1).uppercased() + file.error.dropFirst()
    }
}

/// Which version kept its name, and what the other one is called now.
func conflictMessage(_ conflicts: [ConflictCopy], here: String, there: String) -> String {
    func fileName(_ path: String) -> String { String(path.split(separator: "/").last ?? "") }
    guard let first = conflicts.first else { return "" }
    let name = fileName(first.path)
    if conflicts.count > 1 {
        return "\(conflicts.count) files changed on \(here) and on \(there), such as \(name). Both versions "
            + "were kept; choose one under Devices."
    }
    let mine = first.keptFrom == .thisDevice
    return "\(name) changed on \(here) and on \(there). "
        + "It is now the version from \(mine ? here : there); "
        + "the one from \(mine ? there : here) is kept too; choose one under Devices."
}
