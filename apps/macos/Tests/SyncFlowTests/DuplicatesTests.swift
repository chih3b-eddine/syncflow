import XCTest
@testable import SyncFlow

// Duplicate / name-collision detection (plan §10): exact duplicates are
// safe to review for cleanup; same-name-different-content files are not
// duplicates and must never be treated as such.

final class DuplicatesTests: XCTestCase {

    private func manifest(_ entries: [(path: String, hash: String,
                                       size: Int64)]) -> Manifest {
        var dict: [String: FileEntry] = [:]
        for item in entries {
            dict[item.path] = FileEntry(path: item.path, size: item.size,
                                        mtime: 0, hash: item.hash)
        }
        return Manifest(root: "/root", scannedAt: "2026-12-22T00:00:00Z",
                        entries: dict)
    }

    func testExactDuplicatesGroupedByHash() {
        let groups = Duplicates.findExactDuplicates(manifest: manifest([
            ("Photos/cat.jpg", "aaa", 1000),
            ("Backup/cat-copy.jpg", "aaa", 1000),
            ("Photos/dog.jpg", "bbb", 2000)
        ]))
        XCTAssertEqual(groups.count, 1)
        XCTAssertEqual(groups.first?.hash, "aaa")
        XCTAssertEqual(groups.first?.paths,
                       ["Backup/cat-copy.jpg", "Photos/cat.jpg"])
        XCTAssertEqual(groups.first?.reclaimableBytes, 1000)
    }

    func testNoDuplicatesWhenHashesDiffer() {
        let groups = Duplicates.findExactDuplicates(manifest: manifest([
            ("a.txt", "aaa", 10),
            ("b.txt", "bbb", 10)
        ]))
        XCTAssertTrue(groups.isEmpty)
    }

    func testNameCollisionDifferentContent() {
        let collisions = Duplicates.findNameCollisions(manifest: manifest([
            ("Photos/report.pdf", "aaa", 100),
            ("Documents/report.pdf", "bbb", 200),
            ("Documents/notes.txt", "ccc", 50)
        ]))
        XCTAssertEqual(collisions.count, 1)
        XCTAssertEqual(collisions.first?.name, "report.pdf")
        XCTAssertEqual(collisions.first?.paths,
                       ["Documents/report.pdf", "Photos/report.pdf"])
        XCTAssertEqual(collisions.first?.hashes, ["aaa", "bbb"])
    }

    func testSameNameSameContentIsDuplicateNotCollision() {
        let m = manifest([
            ("Photos/report.pdf", "aaa", 100),
            ("Documents/report.pdf", "aaa", 100)
        ])
        XCTAssertTrue(Duplicates.findNameCollisions(manifest: m).isEmpty)
        XCTAssertEqual(Duplicates.findExactDuplicates(manifest: m).count, 1)
    }

    func testEmptyManifest() {
        let m = manifest([])
        XCTAssertTrue(Duplicates.findExactDuplicates(manifest: m).isEmpty)
        XCTAssertTrue(Duplicates.findNameCollisions(manifest: m).isEmpty)
    }
}
