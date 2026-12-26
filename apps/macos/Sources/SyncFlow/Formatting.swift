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

enum Category: String, CaseIterable {
    case videos = "Videos"
    case photos = "Photos"
    case documents = "Documents"
    case other = "Other"

    private static let extensions: [Category: Set<String>] = [
        .videos: ["mp4", "mov", "mkv", "avi", "webm", "m4v", "3gp"],
        .photos: ["jpg", "jpeg", "png", "heic", "heif", "gif", "webp", "raw", "dng"],
        .documents: ["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "md",
                     "csv", "pages", "key", "numbers"]
    ]

    static func of(_ path: String) -> Category {
        let name = (path as NSString).pathExtension.lowercased()
        return extensions.first { $0.value.contains(name) }?.key ?? .other
    }
}
