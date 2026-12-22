import XCTest
@testable import SyncFlow

// Pure-logic tests for plan classification and mode semantics (plan §4),
// mirroring the Python reference engine's planning rules. No filesystem
// access: manifests are built in memory.

final class PlanningTests: XCTestCase {

    private func entry(_ path: String, hash: String,
                       size: Int64 = 100) -> FileEntry {
        FileEntry(path: path, size: size, mtime: 1_700_000_000, hash: hash)
    }

    private func manifest(_ entries: [FileEntry]) -> Manifest {
        Manifest(root: "/root", scannedAt: "2026-12-22T00:00:00Z",
                 entries: Dictionary(uniqueKeysWithValues:
                    entries.map { ($0.path, $0) }))
    }

    private func action(_ plan: SyncPlan, _ path: String) -> PlanAction {
        guard let found = plan.actions.first(where: { $0.path == path }) else {
            XCTFail("no action planned for \(path)")
            return PlanAction(kind: .unchanged, path: path, direction: nil,
                              reason: "missing", sourceEntry: nil,
                              destEntry: nil)
        }
        return found
    }

    // MARK: - Backup (send-only): deletions never propagate

    func testBackupAddsNewSourceFile() {
        let plan = Planning.buildPlan(
            source: manifest([entry("a.txt", hash: "h1")]),
            destination: manifest([]), mode: .backup)
        let a = action(plan, "a.txt")
        XCTAssertEqual(a.kind, .add)
        XCTAssertEqual(a.direction, .sourceToDestination)
    }

    func testBackupUpdatesChangedFile() {
        let plan = Planning.buildPlan(
            source: manifest([entry("a.txt", hash: "new")]),
            destination: manifest([entry("a.txt", hash: "old")]),
            mode: .backup)
        XCTAssertEqual(action(plan, "a.txt").kind, .update)
    }

    func testBackupIdenticalIsUnchanged() {
        let plan = Planning.buildPlan(
            source: manifest([entry("a.txt", hash: "same")]),
            destination: manifest([entry("a.txt", hash: "same")]),
            mode: .backup)
        XCTAssertEqual(action(plan, "a.txt").kind, .unchanged)
    }

    func testBackupNeverDeletesDestinationOnlyFile() {
        // The defining backup rule: a file deleted from the source (or
        // only ever in the destination) is kept, never deleted.
        let plan = Planning.buildPlan(
            source: manifest([]),
            destination: manifest([entry("kept.txt", hash: "h1")]),
            mode: .backup)
        let a = action(plan, "kept.txt")
        XCTAssertEqual(a.kind, .unchanged)
        XCTAssertNil(a.direction)
        XCTAssertTrue(plan.deletions.isEmpty)
    }

    // MARK: - Mirror: destination reflects source

    func testMirrorDeletesDestinationOnlyFile() {
        let plan = Planning.buildPlan(
            source: manifest([]),
            destination: manifest([entry("extra.txt", hash: "h1")]),
            mode: .mirror)
        let a = action(plan, "extra.txt")
        XCTAssertEqual(a.kind, .delete)
        XCTAssertEqual(a.direction, .deleteDestination)
    }

    func testMirrorAddsAndUpdatesFromSource() {
        let plan = Planning.buildPlan(
            source: manifest([entry("new.txt", hash: "h1"),
                              entry("changed.txt", hash: "new")]),
            destination: manifest([entry("changed.txt", hash: "old")]),
            mode: .mirror)
        XCTAssertEqual(action(plan, "new.txt").kind, .add)
        XCTAssertEqual(action(plan, "changed.txt").kind, .update)
        XCTAssertEqual(action(plan, "changed.txt").direction,
                       .sourceToDestination)
    }

    // MARK: - Two-way without checkpoint

    func testTwoWayNewFilesFlowBothDirections() {
        let plan = Planning.buildPlan(
            source: manifest([entry("from-source.txt", hash: "h1")]),
            destination: manifest([entry("from-dest.txt", hash: "h2")]),
            mode: .twoWay)
        XCTAssertEqual(action(plan, "from-source.txt").direction,
                       .sourceToDestination)
        XCTAssertEqual(action(plan, "from-dest.txt").direction,
                       .destinationToSource)
        XCTAssertEqual(action(plan, "from-dest.txt").kind, .add)
    }

    func testTwoWayIndependentlyAddedDifferentContentConflicts() {
        let plan = Planning.buildPlan(
            source: manifest([entry("a.txt", hash: "source-version")]),
            destination: manifest([entry("a.txt", hash: "dest-version")]),
            mode: .twoWay)
        let a = action(plan, "a.txt")
        XCTAssertEqual(a.kind, .conflict)
        XCTAssertNil(a.direction)
    }

    // MARK: - Two-way with checkpoint

    func testTwoWaySourceOnlyChangeUpdatesDestination() {
        let checkpoint = ["a.txt": entry("a.txt", hash: "base")]
        let plan = Planning.buildPlan(
            source: manifest([entry("a.txt", hash: "edited")]),
            destination: manifest([entry("a.txt", hash: "base")]),
            mode: .twoWay, checkpoint: checkpoint)
        let a = action(plan, "a.txt")
        XCTAssertEqual(a.kind, .update)
        XCTAssertEqual(a.direction, .sourceToDestination)
    }

    func testTwoWayDestinationOnlyChangeUpdatesSource() {
        let checkpoint = ["a.txt": entry("a.txt", hash: "base")]
        let plan = Planning.buildPlan(
            source: manifest([entry("a.txt", hash: "base")]),
            destination: manifest([entry("a.txt", hash: "edited")]),
            mode: .twoWay, checkpoint: checkpoint)
        let a = action(plan, "a.txt")
        XCTAssertEqual(a.kind, .update)
        XCTAssertEqual(a.direction, .destinationToSource)
    }

    func testTwoWayBothChangedIsConflict() {
        let checkpoint = ["a.txt": entry("a.txt", hash: "base")]
        let plan = Planning.buildPlan(
            source: manifest([entry("a.txt", hash: "source-edit")]),
            destination: manifest([entry("a.txt", hash: "dest-edit")]),
            mode: .twoWay, checkpoint: checkpoint)
        XCTAssertEqual(action(plan, "a.txt").kind, .conflict)
    }

    func testTwoWayDeletionPropagatesFromSource() {
        let checkpoint = ["a.txt": entry("a.txt", hash: "base")]
        let plan = Planning.buildPlan(
            source: manifest([]),
            destination: manifest([entry("a.txt", hash: "base")]),
            mode: .twoWay, checkpoint: checkpoint)
        let a = action(plan, "a.txt")
        XCTAssertEqual(a.kind, .delete)
        XCTAssertEqual(a.direction, .deleteDestination)
    }

    func testTwoWayDeletionPropagatesFromDestination() {
        let checkpoint = ["a.txt": entry("a.txt", hash: "base")]
        let plan = Planning.buildPlan(
            source: manifest([entry("a.txt", hash: "base")]),
            destination: manifest([]),
            mode: .twoWay, checkpoint: checkpoint)
        let a = action(plan, "a.txt")
        XCTAssertEqual(a.kind, .delete)
        XCTAssertEqual(a.direction, .deleteSource)
    }

    func testTwoWayDeleteVersusModifyConflicts() {
        let checkpoint = ["a.txt": entry("a.txt", hash: "base")]
        // Deleted on source, modified on destination.
        let plan = Planning.buildPlan(
            source: manifest([]),
            destination: manifest([entry("a.txt", hash: "edited")]),
            mode: .twoWay, checkpoint: checkpoint)
        XCTAssertEqual(action(plan, "a.txt").kind, .conflict)

        // Modified on source, deleted on destination.
        let plan2 = Planning.buildPlan(
            source: manifest([entry("a.txt", hash: "edited")]),
            destination: manifest([]),
            mode: .twoWay, checkpoint: checkpoint)
        XCTAssertEqual(action(plan2, "a.txt").kind, .conflict)
    }

    func testTwoWayDeletedOnBothSidesIsUnchanged() {
        let checkpoint = ["a.txt": entry("a.txt", hash: "base")]
        let plan = Planning.buildPlan(
            source: manifest([]), destination: manifest([]),
            mode: .twoWay, checkpoint: checkpoint)
        let a = action(plan, "a.txt")
        XCTAssertEqual(a.kind, .unchanged)
        XCTAssertNil(a.direction)
    }

    // MARK: - Checkpoint entries

    func testCheckpointEntriesExcludeDeletionsAndDirectionless() {
        // Backup: destination-only kept file has no direction and must
        // not enter the agreed checkpoint state.
        let plan = Planning.buildPlan(
            source: manifest([entry("synced.txt", hash: "h1")]),
            destination: manifest([entry("kept.txt", hash: "h2")]),
            mode: .backup)
        let entries = Planning.checkpointEntries(plan: plan)
        XCTAssertEqual(Set(entries.keys), ["synced.txt"])
        XCTAssertEqual(entries["synced.txt"]?.hash, "h1")
    }

    func testCheckpointEntriesUseWinningSide() {
        let checkpoint = ["a.txt": entry("a.txt", hash: "base")]
        let plan = Planning.buildPlan(
            source: manifest([entry("a.txt", hash: "base")]),
            destination: manifest([entry("a.txt", hash: "dest-edit")]),
            mode: .twoWay, checkpoint: checkpoint)
        let entries = Planning.checkpointEntries(plan: plan)
        XCTAssertEqual(entries["a.txt"]?.hash, "dest-edit")
    }

    // MARK: - Plan aggregates

    func testPlanCountsAndBytes() {
        let plan = Planning.buildPlan(
            source: manifest([entry("add.txt", hash: "h1", size: 10),
                              entry("same.txt", hash: "h2", size: 20)]),
            destination: manifest([entry("same.txt", hash: "h2", size: 20),
                                   entry("extra.txt", hash: "h3", size: 30)]),
            mode: .mirror)
        XCTAssertEqual(plan.count(of: .add), 1)
        XCTAssertEqual(plan.count(of: .unchanged), 1)
        XCTAssertEqual(plan.count(of: .delete), 1)
        XCTAssertEqual(plan.bytesToTransfer, 10)
        XCTAssertEqual(plan.changes.count, 2)
    }

    // MARK: - Scanner noise rules (pure predicate)

    func testIgnoredNames() {
        XCTAssertTrue(Scanner.isIgnoredName(".DS_Store"))
        XCTAssertTrue(Scanner.isIgnoredName("._photo.jpg"))
        XCTAssertTrue(Scanner.isIgnoredName(".Spotlight-V100"))
        XCTAssertTrue(Scanner.isIgnoredName(".Trashes"))
        XCTAssertTrue(Scanner.isIgnoredName(".fseventsd"))
        XCTAssertFalse(Scanner.isIgnoredName("photo.jpg"))
        XCTAssertFalse(Scanner.isIgnoredName(".hidden-file"))
    }

    func testConflictCopyNaming() {
        XCTAssertEqual(
            LocalSyncEngine.conflictRelativePath(
                for: "Photos/cat.jpg", stamp: "20261222T000000Z-abcd1234"),
            "Photos/cat.syncflow-conflict-20261222T000000Z-abcd1234.jpg")
        XCTAssertEqual(
            LocalSyncEngine.conflictRelativePath(
                for: "notes", stamp: "s1"),
            "notes.syncflow-conflict-s1")
    }

    func testHashKnownVector() {
        // SHA-256("abc") — the standard FIPS 180-4 example.
        XCTAssertEqual(
            Hasher.hash(string: "abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        XCTAssertEqual(Hasher.algorithm, "sha256")
    }
}
