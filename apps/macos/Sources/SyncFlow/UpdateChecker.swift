import Foundation
import SwiftUI

// Auto-update check against GitHub Releases (docs/releasing.md).
//
// Privacy: at most once a day, and only if the user has not opted out,
// the app sends one unauthenticated GET to the GitHub API for the latest
// release of chih3b-eddine/syncflow. No telemetry or identifiers are
// sent. Nothing is downloaded automatically: when a newer version
// exists the banner links to the release page and the user installs it
// manually. The opt-out toggle lives in the menu-bar extra.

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

    /// Opt-out setting (menu-bar toggle). Default: checks enabled.
    @Published var checkEnabled: Bool {
        didSet { defaults.set(checkEnabled, forKey: Keys.enabled) }
    }

    private let defaults: UserDefaults
    private let session: URLSession
    private let currentVersion: String

    private enum Keys {
        static let enabled = "updateCheckEnabled"
        static let lastCheck = "lastUpdateCheckDate"
        static let dismissedVersion = "dismissedUpdateVersion"
    }

    private static let latestReleaseURL = URL(
        string: "https://api.github.com/repos/chih3b-eddine/syncflow"
            + "/releases/latest")!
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

    /// Check if enabled and the last check was over a day ago.
    /// Failures (offline, rate-limited, malformed payload) are silent:
    /// the next launch simply tries again after the throttle window.
    func checkIfNeeded(now: Date = Date()) async {
        guard checkEnabled else { return }
        if let last = defaults.object(forKey: Keys.lastCheck) as? Date,
           now.timeIntervalSince(last) < Self.throttleInterval {
            return
        }
        defaults.set(now, forKey: Keys.lastCheck)

        var request = URLRequest(url: Self.latestReleaseURL)
        request.timeoutInterval = 10
        request.setValue("application/vnd.github+json",
                         forHTTPHeaderField: "Accept")
        request.setValue("SyncFlow/\(currentVersion) (macOS)",
                         forHTTPHeaderField: "User-Agent")

        guard let (data, response) = try? await session.data(for: request),
              (response as? HTTPURLResponse)?.statusCode == 200,
              let release = try? JSONDecoder().decode(
                GitHubRelease.self, from: data),
              let update = Self.availableUpdate(
                from: release, currentVersion: currentVersion),
              defaults.string(forKey: Keys.dismissedVersion)
                != update.version
        else { return }
        availableUpdate = update
    }

    func dismiss() {
        if let version = availableUpdate?.version {
            defaults.set(version, forKey: Keys.dismissedVersion)
        }
        availableUpdate = nil
    }

    /// Pure decision logic, unit-tested without the network.
    nonisolated static func availableUpdate(from release: GitHubRelease,
                                currentVersion: String) -> AvailableUpdate? {
        guard release.prerelease != true,
              let tag = release.tagName,
              let urlText = release.htmlURL,
              let url = URL(string: urlText),
              isNewer(tag, than: currentVersion)
        else { return nil }
        let version = tag.hasPrefix("v") ? String(tag.dropFirst()) : tag
        return AvailableUpdate(version: version, releaseURL: url)
    }

    /// Semver precedence: `candidate` strictly newer than `current`.
    /// Unparseable input is never newer.
    nonisolated static func isNewer(_ candidate: String, than current: String) -> Bool {
        guard let lhs = parseSemver(candidate),
              let rhs = parseSemver(current) else { return false }
        if lhs.core != rhs.core {
            return rhs.core.lexicographicallyPrecedes(lhs.core)
        }
        // Equal core: a release beats its prereleases; otherwise compare
        // prerelease identifiers (numeric < alphanumeric, numeric by value).
        switch (lhs.prerelease.isEmpty, rhs.prerelease.isEmpty) {
        case (true, true): return false
        case (true, false): return true
        case (false, true): return false
        case (false, false):
            for (a, b) in zip(lhs.prerelease, rhs.prerelease) where a != b {
                if let ai = Int(a), let bi = Int(b) { return ai > bi }
                if Int(a) != nil { return false }
                if Int(b) != nil { return true }
                return a > b
            }
            return lhs.prerelease.count > rhs.prerelease.count
        }
    }

    nonisolated private static func parseSemver(
        _ text: String
    ) -> (core: [Int], prerelease: [String])? {
        var value = text.trimmingCharacters(in: .whitespaces)
        if value.hasPrefix("v") { value = String(value.dropFirst()) }
        if let plus = value.firstIndex(of: "+") {
            value = String(value[..<plus])
        }
        let halves = value.split(separator: "-", maxSplits: 1)
        guard let coreText = halves.first else { return nil }
        let parts = coreText.split(separator: ".")
        guard parts.count == 3 else { return nil }
        var core: [Int] = []
        for part in parts {
            guard let number = Int(part), number >= 0 else { return nil }
            core.append(number)
        }
        let prerelease = halves.count > 1
            ? halves[1].split(separator: ".").map(String.init) : []
        return (core, prerelease)
    }
}

/// One-line banner shown above the detail view when an update exists.
struct UpdateBannerView: View {
    @ObservedObject var checker: UpdateChecker
    let update: AvailableUpdate

    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: "arrow.down.circle.fill")
                .foregroundColor(Theme.accentSoft)
            Text("SyncFlow \(update.version) is available "
                 + "(you have \(SyncFlowVersion.current)).")
                .font(.callout)
                .foregroundColor(Theme.textPrimary)
            Link("View release", destination: update.releaseURL)
                .font(.callout)
            Spacer()
            Button {
                checker.dismiss()
            } label: {
                Image(systemName: "xmark")
            }
            .buttonStyle(.plain)
            .foregroundColor(Theme.textSecondary)
            .help("Dismiss this update notice")
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 10)
        .background(Theme.surface)
    }
}
