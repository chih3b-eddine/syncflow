import Foundation

/// What the Settings screen and the folder picker store.
struct Preferences {
    let defaults: UserDefaults

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        defaults.register(defaults: ["reachable": true, "vibrate": true,
                                     "motionOn": true, "motionSpeed": 100, "motionShrink": 6,
                                     "theme": ThemeChoice.system.rawValue])
    }

    var folder: String {
        get {
            defaults.string(forKey: "syncFolder")
                ?? FileManager.default.homeDirectoryForCurrentUser
                    .appendingPathComponent("SyncFlow").path
        }
        nonmutating set { defaults.set(newValue, forKey: "syncFolder") }
    }

    var theme: ThemeChoice {
        get { ThemeChoice(rawValue: defaults.string(forKey: "theme") ?? "") ?? .system }
        nonmutating set { defaults.set(newValue.rawValue, forKey: "theme") }
    }

    var look: Look {
        get {
            var look = Look()
            look.style = BackgroundStyle(rawValue: defaults.string(forKey: "bgStyle") ?? "")
                ?? look.style
            look.shape = ShapeKind(rawValue: defaults.string(forKey: "bgShape") ?? "")
                ?? look.shape
            look.darkColor = defaults.integer(forKey: "bgDark")
            look.lightColor = defaults.integer(forKey: "bgLight")
            return look
        }
        nonmutating set {
            defaults.set(newValue.style.rawValue, forKey: "bgStyle")
            defaults.set(newValue.shape.rawValue, forKey: "bgShape")
            defaults.set(newValue.darkColor, forKey: "bgDark")
            defaults.set(newValue.lightColor, forKey: "bgLight")
        }
    }

    var motion: Motion {
        get {
            var motion = Motion()
            motion.on = defaults.bool(forKey: "motionOn")
            motion.speed = min(max(defaults.integer(forKey: "motionSpeed"), 50), 200)
            motion.shrink = min(max(defaults.integer(forKey: "motionShrink"), 0), 12)
            motion.easing = MotionEasing(rawValue: defaults.string(forKey: "motionEasing") ?? "")
                ?? motion.easing
            return motion
        }
        nonmutating set {
            defaults.set(newValue.on, forKey: "motionOn")
            defaults.set(newValue.speed, forKey: "motionSpeed")
            defaults.set(newValue.shrink, forKey: "motionShrink")
            defaults.set(newValue.easing.rawValue, forKey: "motionEasing")
        }
    }

    var deviceName: String {
        get { defaults.string(forKey: "deviceName") ?? Host.current().localizedName ?? "Mac" }
        nonmutating set { defaults.set(newValue, forKey: "deviceName") }
    }

    var reachable: Bool {
        get { defaults.bool(forKey: "reachable") }
        nonmutating set { defaults.set(newValue, forKey: "reachable") }
    }

    var dailyDriveSync: Bool {
        get { defaults.bool(forKey: "dailyDriveSync") }
        nonmutating set { defaults.set(newValue, forKey: "dailyDriveSync") }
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

    var exclusions: [String] {
        ignored.split(separator: ",")
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
    }
}
