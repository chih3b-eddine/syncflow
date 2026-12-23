import Foundation
import SyncFlowEngine
import XCTest

@testable import SyncFlow

/// Mapping-layer tests (no native calls) plus engine-backed tests
/// that exercise the real Rust engine through UniFFI. The latter run
/// in macOS CI, where scripts/build-macos-engine.sh has built the
/// XCFramework before `swift test`.
final class RustSyncEngineTests: XCTestCase {

    // MARK: - Mapping

    func testModeMappingRoundTrips() {
        for mode in SyncMode.allCases {
            XCTAssertEqual(
                RustSyncEngine.mapMode(RustSyncEngine.mapMode(mode)), mode)
        }
    }

    func testChoiceMapping() {
        XCTAssertEqual(RustSyncEngine.mapChoice(.keepBoth), "keep-both")
        XCTAssertEqual(RustSyncEngine.mapChoice(.keepSource), "keep-source")
        XCTAssertEqual(
            RustSyncEngine.mapChoice(.keepDestination), "keep-destination")
    }

    func testProgressMapping() {
        let mapped = RustSyncEngine.mapProgress(
            SyncFlowEngine.SyncProgress(
                filesDone: 3, filesTotal: 10,
                bytesDone: 300, bytesTotal: 1000,
                currentPath: "a/b.txt"))
        XCTAssertEqual(mapped.completedActions, 3)
        XCTAssertEqual(mapped.totalActions, 10)
        XCTAssertEqual(mapped.bytesTransferred, 300)
        XCTAssertEqual(mapped.totalBytes, 1000)
        XCTAssertEqual(mapped.currentPath, "a/b.txt")
        XCTAssertEqual(mapped.fraction, 0.3, accuracy: 0.0001)
    }

    func testRelativePathStripsRoot() {
        XCTAssertEqual(
            RustSyncEngine.relativePath(
                of: "/Volumes/SSD/docs/a.syncflow-conflict-x.txt",
                under: "/Volumes/SSD"),
            "docs/a.syncflow-conflict-x.txt")
        XCTAssertEqual(
            RustSyncEngine.relativePath(
                of: "docs/a.syncflow-conflict-x.txt",
                under: "/Volumes/SSD"),
            "docs/a.syncflow-conflict-x.txt")
    }

    // MARK: - Engine-backed (Rust via UniFFI)

    private func makeTempDir() throws -> URL {
        let url = FileManager.default.temporaryDirectory
            .appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(
            at: url, withIntermediateDirectories: true)
        addTeardownBlock {
            try? FileManager.default.removeItem(at: url)
        }
        return url
    }

    func testPlanAndSyncThroughRustEngine() throws {
        let source = try makeTempDir()
        let destination = try makeTempDir()
        try "hello".write(
            to: source.appendingPathComponent("note.txt"),
            atomically: true, encoding: .utf8)

        let engine = RustSyncEngine()
        let plan = try engine.plan(
            source: source, destination: destination, mode: .backup)
        XCTAssertEqual(plan.count(of: .add), 1)

        let progressCounter = ProgressCounter()
        let result = try engine.sync(
            source: source, destination: destination, mode: .backup,
            progress: { _ in progressCounter.increment() },
            cancellation: CancellationToken())
        XCTAssertTrue(result.success)
        XCTAssertFalse(result.cancelled)
        XCTAssertGreaterThan(progressCounter.value, 0)
        XCTAssertEqual(
            try String(
                contentsOf: destination.appendingPathComponent("note.txt"),
                encoding: .utf8),
            "hello")

        // Second run: everything unchanged.
        let again = try engine.sync(
            source: source, destination: destination, mode: .backup)
        XCTAssertTrue(again.success)
        XCTAssertEqual(again.count(of: .unchanged), 1)
    }

    func testScanDuplicatesThroughRustEngine() throws {
        let folder = try makeTempDir()
        for name in ["a.txt", "b.txt"] {
            try "same".write(
                to: folder.appendingPathComponent(name),
                atomically: true, encoding: .utf8)
        }
        try "different".write(
            to: folder.appendingPathComponent("c.txt"),
            atomically: true, encoding: .utf8)

        let scan = try RustSyncEngine().scanDuplicates(folder: folder)
        XCTAssertEqual(scan.fileCount, 3)
        XCTAssertEqual(scan.duplicates.count, 1)
        XCTAssertEqual(scan.duplicates.first?.paths, ["a.txt", "b.txt"])
    }

    func testRecognizeLibraryNilForPlainFolder() throws {
        let folder = try makeTempDir()
        XCTAssertNil(RustSyncEngine().recognizeLibrary(at: folder))
    }
}


/// Thread-safe counter for progress callbacks in tests.
final class ProgressCounter: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    func increment() {
        lock.lock()
        count += 1
        lock.unlock()
    }
    var value: Int {
        lock.lock()
        defer { lock.unlock() }
        return count
    }
}
