import XCTest
@testable import SyncFlow

// Pure-logic tests for the update checker: semver precedence and the
// defensive GitHub release decoding. No network access.

final class UpdateCheckerTests: XCTestCase {

    func testIsNewer() {
        XCTAssertTrue(UpdateChecker.isNewer("v0.3.0", than: "0.2.0"))
        XCTAssertTrue(UpdateChecker.isNewer("0.2.1", than: "0.2.0"))
        XCTAssertTrue(UpdateChecker.isNewer("0.10.0", than: "0.2.0"))
        XCTAssertFalse(UpdateChecker.isNewer("v0.2.0", than: "0.2.0"))
        XCTAssertFalse(UpdateChecker.isNewer("0.1.9", than: "0.2.0"))
        XCTAssertFalse(UpdateChecker.isNewer("not-a-version", than: "0.2.0"))
    }

    func testPrereleasePrecedence() {
        XCTAssertTrue(UpdateChecker.isNewer("1.0.0", than: "1.0.0-rc.1"))
        XCTAssertFalse(UpdateChecker.isNewer("1.0.0-rc.1", than: "1.0.0"))
        XCTAssertTrue(UpdateChecker.isNewer("1.0.0-rc.10", than: "1.0.0-rc.2"))
    }

    func testAvailableUpdateFromFixture() throws {
        let json = """
        {
          "tag_name": "v9.9.9",
          "html_url": "https://github.com/chih3b-eddine/syncflow/releases/tag/v9.9.9",
          "name": "SyncFlow 9.9.9",
          "prerelease": false,
          "assets": []
        }
        """
        let release = try JSONDecoder().decode(
            GitHubRelease.self, from: Data(json.utf8))
        let update = UpdateChecker.availableUpdate(
            from: release, currentVersion: "0.2.0")
        XCTAssertEqual(update?.version, "9.9.9")
        XCTAssertNotNil(update?.releaseURL)
    }

    func testNoUpdateWhenCurrentOrPrereleaseOrMalformed() throws {
        func release(_ json: String) throws -> GitHubRelease {
            try JSONDecoder().decode(GitHubRelease.self, from: Data(json.utf8))
        }
        let current = try release(
            #"{"tag_name": "v0.2.0", "html_url": "https://example.com"}"#)
        XCTAssertNil(UpdateChecker.availableUpdate(
            from: current, currentVersion: "0.2.0"))

        let prerelease = try release(
            #"{"tag_name": "v9.0.0", "html_url": "https://example.com", "prerelease": true}"#)
        XCTAssertNil(UpdateChecker.availableUpdate(
            from: prerelease, currentVersion: "0.2.0"))

        let empty = try release("{}")
        XCTAssertNil(UpdateChecker.availableUpdate(
            from: empty, currentVersion: "0.2.0"))
    }

    func testVersionConstantIsSemver() {
        XCTAssertTrue(UpdateChecker.isNewer("999.0.0",
                                            than: SyncFlowVersion.current))
        XCTAssertFalse(UpdateChecker.isNewer(SyncFlowVersion.current,
                                             than: SyncFlowVersion.current))
    }
}
