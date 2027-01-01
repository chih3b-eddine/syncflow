import Foundation

/// What the Settings screen stores.
struct Preferences {
    let defaults: UserDefaults

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        Self.adoptOldSettings(into: defaults)
        defaults.register(defaults: ["reachable": true, "vibrate": true, "safetyMinutes": 60,
                                     "theme": ThemeChoice.system.rawValue])
    }

    /// Before there was an app bundle, settings were stored under the program's name.
    private static func adoptOldSettings(into defaults: UserDefaults) {
        guard defaults === UserDefaults.standard, Bundle.main.bundleIdentifier != nil,
              !defaults.bool(forKey: "adoptedOldSettings") else { return }
        for (key, value) in defaults.persistentDomain(forName: "SyncFlow") ?? [:]
        where defaults.object(forKey: key) == nil {
            defaults.set(value, forKey: key)
        }
        defaults.set(true, forKey: "adoptedOldSettings")
    }

    /// The one sync folder of versions before there were rules, and how it was synced.
    var oldFolder: String {
        defaults.string(forKey: "syncFolder")
            ?? FileManager.default.homeDirectoryForCurrentUser
                .appendingPathComponent("SyncFlow").path
    }
    var oldAutoSync: Bool { defaults.bool(forKey: "autoSync") }
    var oldDailyDriveSync: Bool { defaults.bool(forKey: "dailyDriveSync") }

    var theme: ThemeChoice {
        get { ThemeChoice(rawValue: defaults.string(forKey: "theme") ?? "") ?? .system }
        nonmutating set { defaults.set(newValue.rawValue, forKey: "theme") }
    }

    var deviceName: String {
        get { defaults.string(forKey: "deviceName") ?? Host.current().localizedName ?? "Mac" }
        nonmutating set { defaults.set(newValue, forKey: "deviceName") }
    }

    var reachable: Bool {
        get { defaults.bool(forKey: "reachable") }
        nonmutating set { defaults.set(newValue, forKey: "reachable") }
    }

    /// Whether a phone on a cable is switched over to talk to this Mac.
    var usbPhones: Bool {
        get { defaults.bool(forKey: "usbPhones") }
        nonmutating set { defaults.set(newValue, forKey: "usbPhones") }
    }

    /// Mirrors delete files without asking, except the first time or when there are many.
    var mirrorDeletes: Bool {
        get { defaults.bool(forKey: "mirrorDeletes") }
        nonmutating set { defaults.set(newValue, forKey: "mirrorDeletes") }
    }

    /// Minutes between looks for changes that went unnoticed; 0 for never.
    var safetyMinutes: Int {
        get { defaults.integer(forKey: "safetyMinutes") }
        nonmutating set { defaults.set(newValue, forKey: "safetyMinutes") }
    }

    /// Ids of rules whose sync was paused; they wait for "Resume".
    var paused: Set<String> {
        get { Set(defaults.stringArray(forKey: "paused") ?? []) }
        nonmutating set { defaults.set(newValue.sorted(), forKey: "paused") }
    }

    /// A tap on the trackpad when something is pressed.
    var vibrate: Bool {
        get { defaults.bool(forKey: "vibrate") }
        nonmutating set { defaults.set(newValue, forKey: "vibrate") }
    }

    /// Glob patterns separated by commas.
    var ignored: String {
        get { defaults.string(forKey: "exclusions") ?? "" }
        nonmutating set { defaults.set(newValue, forKey: "exclusions") }
    }

    /// Back to the defaults; paused rules are no setting.
    func reset() {
        for key in ["theme", "deviceName", "reachable", "usbPhones",
                    "mirrorDeletes", "vibrate", "exclusions", "safetyMinutes"] {
            defaults.removeObject(forKey: key)
        }
    }
}
