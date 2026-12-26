import Foundation

func formatBytes(_ bytes: UInt64) -> String {
    let formatter = ByteCountFormatter()
    formatter.countStyle = .file
    return formatter.string(fromByteCount: Int64(clamping: bytes))
}

func count(_ number: Int, _ noun: String) -> String {
    "\(number.formatted()) \(noun)\(number == 1 ? "" : "s")"
}

/// "just now", "5 min ago", "today, 09:14" or a date, from an engine timestamp.
func ago(_ timestamp: String, now: Date = Date()) -> String {
    if timestamp.isEmpty { return "never" }
    guard let moment = ISO8601DateFormatter().date(from: timestamp) else { return timestamp }
    let minutes = Int(now.timeIntervalSince(moment) / 60)
    if minutes < 1 { return "just now" }
    if minutes < 60 { return "\(minutes) min ago" }
    let formatter = DateFormatter()
    if Calendar.current.isDate(moment, inSameDayAs: now) {
        formatter.dateFormat = "'today,' HH:mm"
    } else {
        formatter.dateFormat = "d MMM, HH:mm"
    }
    return formatter.string(from: moment)
}

/// "12 Mar 2026", from a file's modification time.
func day(_ seconds: Double) -> String {
    let formatter = DateFormatter()
    formatter.dateFormat = "d MMM yyyy"
    return formatter.string(from: Date(timeIntervalSince1970: seconds))
}

enum Category: String, CaseIterable {
    case videos = "Videos"
    case photos = "Photos"
    case music = "Music"
    case documents = "Documents"
    case other = "Other"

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

    private static let extensions: [Category: Set<String>] = [
        .videos: ["mp4", "mov", "mkv", "avi", "webm", "m4v", "3gp"],
        .photos: ["jpg", "jpeg", "png", "heic", "heif", "gif", "webp", "raw", "dng"],
        .music: ["mp3", "m4a", "aac", "flac", "wav", "ogg", "opus"],
        .documents: ["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "md",
                     "csv", "pages", "key", "numbers"]
    ]

    static func of(_ path: String) -> Category {
        let name = extensionOf(path)
        return extensions.first { $0.value.contains(name) }?.key ?? .other
    }
}
