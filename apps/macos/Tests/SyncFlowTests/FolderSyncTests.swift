import Foundation
import SyncFlowEngine
import XCTest

@testable import SyncFlow

/// The screens' logic, plus one real sync through the engine bindings (macOS
/// CI builds the engine XCFramework before `swift test`).
final class FolderSyncTests: XCTestCase {

    private func makeTempDir() throws -> URL {
        let url = FileManager.default.temporaryDirectory
            .appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: url) }
        return url
    }

    private func file(_ path: String, _ hash: String, size: UInt64 = 1) -> OverviewFile {
        OverviewFile(path: path, size: size, mtime: 0, hash: hash, syncedTo: [])
    }

    func testListingGroupsFoldersFirst() {
        let files = [file("b.txt", "1"), file("docs/a.txt", "2"), file("docs/sub/c.txt", "3")]
        let top = entries(files, in: "", matching: "")
        XCTAssertEqual(top.map(\.name), ["docs", "b.txt"])
        XCTAssertEqual(top.first?.files.count, 2)
        XCTAssertEqual(entries(files, in: "docs", matching: "").map(\.name), ["sub", "a.txt"])
        XCTAssertEqual(entries(files, in: "", matching: "C.T").map(\.path), ["docs/sub/c.txt"])
    }

    func testDuplicatesSuggestTheShortestPath() {
        let files = [file("copies/a.txt", "same", size: 5), file("a.txt", "same", size: 5),
                     file("b.txt", "other")]
        let groups = duplicateGroups(files)
        XCTAssertEqual(groups.count, 1)
        XCTAssertEqual(groups.first?.map(\.path), ["a.txt", "copies/a.txt"])
    }

    func testSyncWithDriveThroughTheEngine() throws {
        let folder = try makeTempDir()
        let drive = try makeTempDir()
        let state = try makeTempDir().path
        try "hello".write(to: folder.appendingPathComponent("note.txt"),
                          atomically: true, encoding: .utf8)

        let added = try addSyncDrive(stateDir: state, name: "SSD", path: drive.path)
        let options = FolderOptions(decisions: [:], exclusions: [], dryRun: false)
        let report = try syncFolderWithDrive(root: folder.path, stateDir: state,
                                             driveId: added.id, options: options,
                                             listener: nil, cancel: nil)

        XCTAssertEqual(report.sent, ["note.txt"])
        XCTAssertEqual(
            try String(contentsOf: drive.appendingPathComponent("note.txt"), encoding: .utf8),
            "hello")
        let overview = try folderOverview(root: folder.path, stateDir: state)
        XCTAssertEqual(overview.files.first?.syncedTo, [added.id])
    }
}
