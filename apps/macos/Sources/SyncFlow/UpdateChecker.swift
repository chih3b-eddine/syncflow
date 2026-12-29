import Foundation
import SyncFlowEngine
import SwiftUI

// Asks GitHub for the latest release at most once a day; never downloads anything.

/// A newer release worth telling the user about.
struct AvailableUpdate: Equatable {
    let version: String
    let releaseURL: URL
}

/// GitHub `/releases/latest` payload. Every field is optional so a
/// payload change degrades to "no update shown", never a crash.
struct GitHubRelease: Decodable {
    let tagName: String?
    let htmlURL: String?
    let name: String?
    let prerelease: Bool?

    enum CodingKeys: String, CodingKey {
        case tagName = "tag_name"
        case htmlURL = "html_url"
        case name
        case prerelease
    }
}

@MainActor
final class UpdateChecker: ObservableObject {
    @Published private(set) var availableUpdate: AvailableUpdate?

    /// Opt-out setting (Settings screen). Default: checks enabled.
    @Published var checkEnabled: Bool {
        didSet { defaults.set(checkEnabled, forKey: Keys.enabled) }
    }

    private let defaults: UserDefaults
    private let session: URLSession
    private let currentVersion: String

    private enum Keys {
        static let enabled = "updateCheckEnabled"
        static let lastCheck = "lastUpdateCheckDate"
    }

    private static let latestReleaseURL
        = "https://api.github.com/repos/chih3b-eddine/syncflow/releases/latest"
    private static let throttleInterval: TimeInterval = 24 * 60 * 60

    init(defaults: UserDefaults = .standard,
         session: URLSession = .shared,
         currentVersion: String = SyncFlowVersion.current) {
        self.defaults = defaults
        self.session = session
        self.currentVersion = currentVersion
        if defaults.object(forKey: Keys.enabled) == nil {
            defaults.set(true, forKey: Keys.enabled)
        }
        self.checkEnabled = defaults.bool(forKey: Keys.enabled)
    }

    /// `force` ignores the opt-out and the daily limit. Returns false if GitHub could not be
    /// asked.
    @discardableResult
    func checkIfNeeded(now: Date = Date(), force: Bool = false) async -> Bool {
        if !force {
            guard checkEnabled else { return true }
            if let last = defaults.object(forKey: Keys.lastCheck) as? Date,
               now.timeIntervalSince(last) < Self.throttleInterval {
                return true
            }
        }
        defaults.set(now, forKey: Keys.lastCheck)

        guard let url = URL(string: Self.latestReleaseURL) else { return false }
        var request = URLRequest(url: url)
        request.timeoutInterval = 10
        request.setValue("application/vnd.github+json",
                         forHTTPHeaderField: "Accept")
        request.setValue("SyncFlow/\(currentVersion) (macOS)",
                         forHTTPHeaderField: "User-Agent")

        guard let (data, response) = try? await session.data(for: request),
              let status = (response as? HTTPURLResponse)?.statusCode
        else { return false }
        // No release has been published yet.
        if status == 404 { return true }
        guard status == 200,
              let release = try? JSONDecoder().decode(GitHubRelease.self, from: data)
        else { return false }
        if let update = Self.availableUpdate(from: release, currentVersion: currentVersion) {
            availableUpdate = update
        }
        return true
    }

    /// Pure decision logic, unit-tested without the network.
    nonisolated static func availableUpdate(from release: GitHubRelease,
                                            currentVersion: String) -> AvailableUpdate? {
        guard release.prerelease != true,
              let tag = release.tagName,
              let urlText = release.htmlURL,
              let url = URL(string: urlText),
              isNewer(candidate: tag, installed: currentVersion)
        else { return nil }
        let version = tag.hasPrefix("v") ? String(tag.dropFirst()) : tag
        return AvailableUpdate(version: version, releaseURL: url)
    }
}
