import Foundation
import SyncFlowEngine

// Words and colours for what the engine lists.

extension DeviceSummary: Identifiable {}
extension RuleSummary: Identifiable {
    /// The other device asks something about it.
    var needsAnswer: Bool { state == .asked || change?.askHere == true }
}
extension TrashedFile: Identifiable {}
extension Entry: Identifiable {
    public var id: String { path }
}

extension RuleSummary: Equatable {
    public static func == (left: RuleSummary, right: RuleSummary) -> Bool {
        left.id == right.id && left.name == right.name && left.device == right.device
            && left.deviceName == right.deviceName && left.kind == right.kind
            && left.folder == right.folder && left.otherFolder == right.otherFolder
            && left.mode == right.mode && left.source == right.source
            && left.automatic == right.automatic && left.state == right.state
            && left.change == right.change && left.syncedAt == right.syncedAt
            && left.waiting == right.waiting && left.changeId == right.changeId
            && left.syncDue == right.syncDue && left.usage == right.usage
            && left.conflicts == right.conflicts && left.problem == right.problem
            && left.files == right.files
    }
}

extension Overview: Equatable {
    public static func == (left: Overview, right: Overview) -> Bool {
        left.rules == right.rules && left.usage == right.usage && left.devices == right.devices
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

extension SyncMode {
    static let all: [SyncMode] = [.twoWay, .mirror, .backup]

    var label: String {
        switch self {
        case .twoWay: return "Both ways"
        case .mirror: return "Mirror"
        case .backup: return "Backup"
        }
    }

    var summary: String {
        switch self {
        case .twoWay: return "changes and deletions go both ways"
        case .mirror: return "exact copy of the source"
        case .backup: return "keeps what the source deletes"
        }
    }
}

func modeHelp(_ mode: SyncMode, from source: Side, here: String, there: String) -> String {
    let (from, target) = source == .thisDevice ? (here, there) : (there, here)
    switch mode {
    case .twoWay:
        return "What you add, edit or delete in either folder is done in the other too."
    case .mirror:
        return "The folder on \(target) becomes an exact copy of the one on \(from). Files edited "
            + "there are replaced, and files only it has are deleted, after you approve."
    case .backup:
        return "The folder on \(target) gets what you add or edit on \(from), and keeps what you "
            + "delete there. Backed-up files edited on \(target) are replaced."
    }
}

/// A folder as people know it: "~/Pictures" on a Mac, "DCIM/Camera" on a phone.
func shownPath(_ path: String) -> String {
    let phone = "/storage/emulated/0/"
    if path.hasPrefix(phone) { return String(path.dropFirst(phone.count)) }
    let parts = path.split(separator: "/", omittingEmptySubsequences: false)
    if parts.count > 3, parts[1] == "Users" {
        return "~/" + parts.dropFirst(3).joined(separator: "/")
    }
    return path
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
            + "were kept; choose one under Rules."
    }
    let mine = first.keptFrom == .thisDevice
    return "\(name) changed on \(here) and on \(there). "
        + "It is now the version from \(mine ? here : there); "
        + "the one from \(mine ? there : here) is kept too; choose one under Rules."
}
