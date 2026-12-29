import Foundation

func formatBytes(_ bytes: UInt64) -> String {
    let formatter = ByteCountFormatter()
    formatter.countStyle = .file
    return formatter.string(fromByteCount: Int64(clamping: bytes))
}

func count(_ number: Int, _ noun: String) -> String {
    "\(number.formatted()) \(noun)\(number == 1 ? "" : "s")"
}

/// "A", "A and B" or "A, B and C".
func names(_ all: [String]) -> String {
    guard let last = all.last, all.count > 1 else { return all.first ?? "" }
    return all.dropLast().joined(separator: ", ") + " and " + last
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

/// The choices for the space old copies may take, in bytes; nil for no limit.
let copyLimits: [UInt64?] = [nil] + [1, 5, 10, 50].map { $0 * 1_000_000_000 }

func limitName(_ limit: UInt64?) -> String {
    limit.map { "\($0 / 1_000_000_000) GB" } ?? "No limit"
}
