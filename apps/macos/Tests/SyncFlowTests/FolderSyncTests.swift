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

    private func file(_ path: String, _ hash: String, size: UInt64 = 1, mtime: Double = 0,
                      syncedTo: [String] = []) -> OverviewFile {
        OverviewFile(path: path, size: size, mtime: mtime, hash: hash, syncedTo: syncedTo)
    }

    func testListingGroupsFoldersFirst() {
        let files = [file("b.txt", "1"), file("docs/a.txt", "2"), file("docs/sub/c.txt", "3")]
        let top = entries(files, FileView())
        XCTAssertEqual(top.map(\.name), ["docs", "b.txt"])
        XCTAssertEqual(top.first?.files.count, 2)
        XCTAssertEqual(entries(files, FileView(directory: "docs")).map(\.name), ["sub", "a.txt"])
        XCTAssertEqual(entries(files, FileView(query: "C.T")).map(\.path), ["docs/sub/c.txt"])
    }

    func testListingFiltersAndSorts() {
        let files = [file("a.txt", "1", mtime: 1), file("b.mp3", "2", mtime: 2),
                     file("c.txt", "3", mtime: 3, syncedTo: ["ssd"])]
        XCTAssertEqual(entries(files, FileView(fileExtension: "txt")).map(\.name),
                       ["a.txt", "c.txt"])
        XCTAssertEqual(entries(files, FileView(device: .on("ssd"))).map(\.name), ["c.txt"])
        XCTAssertEqual(entries(files, FileView(device: .notOn("ssd"))).map(\.name),
                       ["a.txt", "b.mp3"])
        XCTAssertEqual(entries(files, FileView(sort: .type)).map(\.name),
                       ["b.mp3", "a.txt", "c.txt"])
        XCTAssertEqual(entries(files, FileView(sort: .date)).map(\.name),
                       ["c.txt", "b.mp3", "a.txt"])
        XCTAssertEqual(extensions(files), ["txt", "mp3"])
    }

    func testDuplicatesSuggestTheShortestPath() {
        let files = [file("copies/a.txt", "same", size: 5), file("a.txt", "same", size: 5),
                     file("b.txt", "other")]
        let groups = duplicateGroups(files)
        XCTAssertEqual(groups.count, 1)
        XCTAssertEqual(groups.first?.map(\.path), ["a.txt", "copies/a.txt"])
    }

    func testKeepRulesAlwaysKeepOneCopy() {
        let groups = duplicateGroups([file("a.txt", "same", mtime: 1),
                                      file("copies/a.txt", "same", mtime: 2)])
        XCTAssertEqual(removals(groups, .shortest), ["copies/a.txt"])
        XCTAssertEqual(removals(groups, .newest), ["a.txt"])
        XCTAssertEqual(removals(groups, .oldest), ["copies/a.txt"])
        XCTAssertEqual(removals(groups, .outside("copies")), ["copies/a.txt"])
        XCTAssertEqual(removals(groups, .everything), [])
        XCTAssertEqual(duplicateFolders(groups), ["copies"])
    }

    func testConflictsSayWhichVersionIsWhich() {
        let copy = ConflictCopy(path: "docs/a.txt", keptFrom: .thisDevice,
                                copy: "docs/a.syncflow-conflict-1.txt")
        XCTAssertEqual(conflictMessage([copy], here: "this Mac", there: "Phone"),
                       "a.txt changed on both sides. It is now the version from this Mac; "
                           + "the one from Phone is kept too; choose one under Devices.")
        XCTAssertTrue(conflictMessage([copy, copy], here: "a", there: "b").hasPrefix("2 files"))
    }

    func testTheWatcherReportsUserFilesOnly() throws {
        let folder = try makeTempDir()
        let seen = expectation(description: "change seen")
        seen.assertForOverFulfill = false
        let watcher = FolderWatcher(path: folder.path) { seen.fulfill() }
        XCTAssertNotNil(watcher)
        try "x".write(to: folder.appendingPathComponent("a.txt"), atomically: true, encoding: .utf8)
        wait(for: [seen], timeout: 15)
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
        let overview = try folderOverview(root: folder.path, stateDir: state, exclusions: [])
        XCTAssertEqual(overview.files.first?.syncedTo, [added.id])
    }
}
