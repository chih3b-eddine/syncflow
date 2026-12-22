import CryptoKit
import Foundation

// Content hashing for integrity verification and duplicate detection.
//
// The product plan (§9, §18) names BLAKE3 as the candidate hash for the
// shared Rust engine. This Swift client uses SHA-256 via CryptoKit —
// available on every supported macOS, hardware-accelerated, and recorded
// as `hash_algorithm: "sha256"` in manifests so hashes are never compared
// across algorithms. A file is only ever marked synced after its
// transferred bytes pass this hash check (plan §9).

enum Hasher {
    static let algorithm = "sha256"
    static let readChunkSize = 1024 * 1024

    /// Hex SHA-256 of in-memory data.
    static func hash(data: Data) -> String {
        hex(SHA256.hash(data: data))
    }

    /// Hex SHA-256 of a UTF-8 string (used for checkpoint/staging keys).
    static func hash(string: String) -> String {
        hash(data: Data(string.utf8))
    }

    /// Hex SHA-256 of a file, read in chunks so large media files never
    /// need to fit in memory.
    static func hashFile(at url: URL) throws -> String {
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        var hasher = SHA256()
        while let chunk = try handle.read(upToCount: readChunkSize),
              !chunk.isEmpty {
            hasher.update(data: chunk)
        }
        return hex(hasher.finalize())
    }

    private static func hex<D: Sequence>(_ digest: D) -> String
        where D.Element == UInt8 {
        digest.map { String(format: "%02x", $0) }.joined()
    }
}
