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

/// Which version kept its name, and what the other one is called now.
func conflictMessage(_ conflicts: [ConflictCopy], here: String, there: String) -> String {
    func fileName(_ path: String) -> String { String(path.split(separator: "/").last ?? "") }
    guard let first = conflicts.first else { return "" }
    let name = fileName(first.path)
    if conflicts.count > 1 {
        return "\(conflicts.count) files changed on both sides, such as \(name). Both versions "
            + "were kept; choose one under Devices."
    }
    let mine = first.keptFrom == .thisDevice
    return "\(name) changed on both sides. It is now the version from \(mine ? here : there); "
        + "the one from \(mine ? there : here) is kept too; choose one under Devices."
}
