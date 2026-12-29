import XCTest
@testable import SyncFlow

// Reading GitHub's answer, without the network.

final class UpdateCheckerTests: XCTestCase {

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
}
