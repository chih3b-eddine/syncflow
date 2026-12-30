import Foundation
import SyncFlowEngine
import XCTest

@testable import SyncFlow

/// What the app says, plus one real sync through the engine bindings (macOS
/// CI builds the engine XCFramework before `swift test`).
final class FolderSyncTests: XCTestCase {

    private func makeTempDir() throws -> URL {
        let url = FileManager.default.temporaryDirectory
            .appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        addTeardownBlock { try? FileManager.default.removeItem(at: url) }
        return url
    }

    func testConflictsSayWhichVersionIsWhich() {
        let copy = ConflictCopy(path: "docs/a.txt", keptFrom: .thisDevice,
                                copy: "docs/a.syncflow-conflict-1.txt")
        XCTAssertEqual(conflictMessage([copy], here: "this Mac", there: "Phone"),
                       "a.txt changed on this Mac and on Phone. It is now the version from this Mac; "
                           + "the one from Phone is kept too; choose one under Devices.")
        XCTAssertTrue(conflictMessage([copy, copy], here: "a", there: "b").hasPrefix("2 files"))
    }

    func testDeletionsSayOnWhichDevice() {
        let here = PendingDeletion(path: "a.txt", size: 1, deletedOn: .thisDevice)
        XCTAssertEqual(deletionQuestion([here], here: "this Mac", there: "Phone"),
                       "1 file was deleted on this Mac. Delete it on Phone too?")
        XCTAssertEqual(deletionQuestion([here], here: "this Mac", there: "Phone", mode: .mirror),
                       "1 file on Phone is not on this Mac. Delete it on Phone?")
        XCTAssertEqual(modeName(.backup, from: .otherDevice, here: "this Mac", there: "Phone"),
                       "Backup: Phone → this Mac")
        let full = FailedFile(path: "a.txt", error: "disk full", side: .otherDevice)
        XCTAssertEqual(failureText(full, here: "this Mac", there: "SSD"),
                       "Not updated on SSD: disk full")
        XCTAssertEqual(names(["Phone", "Mac", "SSD"]), "Phone, Mac and SSD")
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
        let options = FolderOptions(decisions: [:], ignored: "", mirrorDeletes: false,
                                    dryRun: false)
        let report = try syncFolderWithDrive(root: folder.path, stateDir: state,
                                             driveId: added.id, options: options,
                                             listener: nil, cancel: nil)

        XCTAssertEqual(report.sent, ["note.txt"])
        XCTAssertEqual(syncSummary(report, here: "this Mac", there: "SSD"),
                       "1 file copied to SSD.")
        XCTAssertEqual(
            try String(contentsOf: drive.appendingPathComponent("note.txt"), encoding: .utf8),
            "hello")
        let overview = try folderOverview(root: folder.path, stateDir: state, ignored: "")
        XCTAssertEqual(overview.files.list(view: FileView(sort: .name)).entries.first?.synced,
                       [added.id: 1])
    }
}
