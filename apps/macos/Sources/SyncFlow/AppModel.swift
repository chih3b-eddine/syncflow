import AppKit
import CoreImage.CIFilterBuiltins
import SwiftUI
import SyncFlowEngine
import UserNotifications

/// Where this Mac listens for paired devices.
let serverPort: UInt16 = 49320
private let discoveryPort: UInt16 = 49321

enum Screen: String, CaseIterable {
    case devices = "Devices"
    case files = "Files"
    case clean = "Duplicates"
    case stats = "Dashboard"
    case settings = "Settings"
}

/// A sync that finished with deletions waiting for an answer.
struct Approval: Equatable {
    let deviceId: String
    let deviceName: String
    let mode: SyncMode
    let pending: [PendingDeletion]
}

enum Sheet: Equatable {
    case add
    case addComputer
    case showCode(link: String, address: String, code: String)
    case typeCode
    case addDrive
    case remove(DeviceSummary)
    case mode(DeviceSummary)
    case approve(Approval)
    /// Deleted files, or earlier versions of replaced ones; `restored` was just put back.
    case deleted([TrashedFile], replaced: Bool, restored: String = "")
    /// Files with two versions; read from the overview, so it follows each choice.
    case conflicts
    case failed([FailedFile], name: String)
    /// Something to tell; with `conflicts`, files wait for a choice between two versions.
    case notice(title: String, text: String, conflicts: Bool = false)
    case pairing
    /// Asks before the settings go back to their defaults.
    case reset
    /// A file of the sync folder; `duplicate` when opened from Duplicates.
    case preview(path: String, duplicate: Duplicate?)
    /// A deleted or replaced file, and the list to go back to.
    case deletedPreview(TrashedFile, [TrashedFile], replaced: Bool)
    case filter
    case sort
    /// Asks before a limit deletes `frees` bytes of old copies.
    case limitCopies(UInt64?, frees: UInt64)
    case deleteCopies
    case checked(AvailableUpdate?, failed: Bool)
}

/// A copy marked to be removed or kept, and whether that may change.
struct Duplicate: Equatable {
    let removing: Bool
    let mayChange: Bool
}

/// The sync running right now. `progress` is nil while folders are compared.
struct RunState: Equatable {
    let deviceId: String
    var progress: Double?
}

private final class ProgressRelay: SyncProgressListener, @unchecked Sendable {
    private let report: @Sendable (Double) -> Void

    init(_ report: @escaping @Sendable (Double) -> Void) { self.report = report }

    func onProgress(progress: SyncFlowEngine.SyncProgress) {
        guard progress.bytesTotal > 0 else { return }
        report(Double(progress.bytesDone) / Double(progress.bytesTotal))
    }
}

/// Runs a blocking engine call off the main thread.
private func background<T>(_ work: @escaping () throws -> T) async throws -> T {
    try await Task.detached(priority: .userInitiated) { try work() }.value
}

private func describe(_ error: Error) -> String {
    if let error = error as? PeerSyncError {
        switch error {
        case .Io(let detail), .Json(let detail), .Integrity(let detail),
             .InvalidInput(let detail), .Authentication(let detail), .Pairing(let detail),
             .Protocol(let detail), .Tls(let detail), .Cancelled(let detail),
             .LeaseHeld(let detail), .Unreachable(let detail), .NoSpace(let detail):
            return detail.prefix(1).uppercased() + detail.dropFirst()
        }
    }
    return error.localizedDescription
}

/// For an error met while working with the device called `name`.
private func describe(_ error: Error, name: String) -> String {
    describe(error).replacingOccurrences(of: "the other device", with: name,
                                         options: .caseInsensitive)
}

@MainActor
final class AppModel: ObservableObject {
    private let preferences: Preferences
    private var stateDirectory: String

    @Published var screen = Screen.devices
    @Published var sheet: Sheet?
    /// Popups that came while another was open.
    private var waiting: [Sheet] = []
    /// The last notice for each problem that is found again and again, such as a missing folder.
    private var told: [String: Sheet] = [:]
    @Published private(set) var overview: Overview?
    /// Space taken by deleted and replaced files.
    @Published private(set) var copies: OldCopies?
    /// Ids of devices that answered, and drives that are plugged in.
    @Published private(set) var connected: Set<String> = []
    @Published private(set) var running: RunState?
    @Published var fileView = FileView(sort: .name)
    /// What the user changed on the Duplicates screen after the rule, by path.
    @Published var duplicateChoices: [String: Bool] = [:]
    @Published private(set) var scanning = false
    @Published private(set) var checkingUpdate = false

    @Published private(set) var folder: String
    @Published var theme: ThemeChoice {
        didSet { preferences.theme = theme }
    }
    @Published var deviceName: String {
        didSet {
            preferences.deviceName = deviceName
            // Other devices see the new name once typing has stopped.
            renaming?.cancel()
            renaming = Task { [weak self] in
                try? await Task.sleep(nanoseconds: 1_500_000_000)
                guard !Task.isCancelled, let self, self.running == nil else { return }
                self.restartServer()
            }
        }
    }
    private var renaming: Task<Void, Never>?
    @Published var reachable: Bool {
        didSet {
            preferences.reachable = reachable
            restartServer()
        }
    }
    @Published var usbPhones: Bool {
        didSet { preferences.usbPhones = usbPhones }
    }
    /// What is at the other end of the USB cables.
    @Published private(set) var usbPhone = UsbPhone.none
    /// Those of `connected` that are reached through a cable.
    @Published private(set) var onUsb: Set<String> = []
    private var cableTimer: Timer?
    private var checkingCable = false
    @Published var autoSync: Bool {
        didSet {
            preferences.autoSync = autoSync
            guard autoSync else { return }
            if canNotify {
                UNUserNotificationCenter.current()
                    .requestAuthorization(options: [.alert]) { _, _ in }
            }
            refresh()
        }
    }
    @Published var mirrorDeletes: Bool {
        didSet { preferences.mirrorDeletes = mirrorDeletes }
    }
    @Published private(set) var paused: Set<String> {
        didSet { preferences.paused = paused }
    }
    private var autoTask: Task<Void, Never>?
    /// Notifications need an app bundle, which `swift run` does not have.
    private let canNotify = Bundle.main.bundleIdentifier != nil
    @Published var dailyDriveSync: Bool {
        didSet { preferences.dailyDriveSync = dailyDriveSync }
    }
    @Published var vibrate: Bool {
        didSet { preferences.vibrate = vibrate }
    }
    @Published var ignored: String {
        didSet { preferences.ignored = ignored }
    }

    private var server: PeerServerHandle?
    private var discovery: DiscoveryResponderHandle?
    private var cancel: SyncCancelHandle?
    private var timer: Timer?
    private var watcher: FolderWatcher?
    private var checking = false
    private var ticks = 0

    init(preferences: Preferences = Preferences()) {
        self.preferences = preferences
        folder = preferences.folder
        stateDirectory = AppModel.prepareData(for: preferences.folder)
        theme = preferences.theme
        deviceName = preferences.deviceName
        reachable = preferences.reachable
        dailyDriveSync = preferences.dailyDriveSync
        autoSync = preferences.autoSync
        mirrorDeletes = preferences.mirrorDeletes
        paused = preferences.paused
        usbPhones = preferences.usbPhones
        ignored = preferences.ignored
        vibrate = preferences.vibrate
    }

    /// Keeps SyncFlow's own files in `~/.syncflow`, and returns where its records are.
    private static func prepareData(for folder: String) -> String {
        let files = FileManager.default
        let data = files.homeDirectoryForCurrentUser.appendingPathComponent(".syncflow")
        let state = data.appendingPathComponent("state").path
        // Where older versions kept them.
        let old = files.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("SyncFlow/state").path
        do {
            try prepareStorage(root: folder, stateDir: state, dataDir: data.path, oldStateDir: old)
        } catch {
            // Paired devices must not seem gone because they could not be moved.
            if !files.fileExists(atPath: state), files.fileExists(atPath: old) { return old }
        }
        return state
    }

    /// Called once the window appears.
    func start() {
        guard timer == nil else { return }
        // Only the default folder is created; a missing chosen folder (say on
        // an unplugged disk) must stay missing, not come back empty.
        if preferences.defaults.string(forKey: "syncFolder") == nil {
            try? FileManager.default.createDirectory(atPath: folder,
                                                     withIntermediateDirectories: true)
        }
        restartServer()
        refresh()
        watchFolder()
        timer = Timer.scheduledTimer(withTimeInterval: 60, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.tick() }
        }
        // Catch up at once when the window comes back to the front.
        NotificationCenter.default.addObserver(
            forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main
        ) { [weak self] _ in
            Task { @MainActor in self?.refresh() }
        }
        cableTimer = Timer.scheduledTimer(withTimeInterval: 3, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.checkCable() }
        }
    }

    /// Shows changes to the folder as they happen.
    private func watchFolder() {
        watcher = FolderWatcher(path: folder) { [weak self] in
            Task { @MainActor in
                guard let self, NSApp.isActive || self.autoSync, self.running == nil else { return }
                self.refresh(probe: false)
            }
        }
    }

    private func checkCable() {
        guard usbPhones, !checkingCable else { return }
        checkingCable = true
        Task {
            let found = await Task.detached { pollUsbPhone(serverPort: serverPort) }.value
            checkingCable = false
            if found != usbPhone {
                usbPhone = found
                refresh()
            }
        }
    }

    private func tick() {
        ticks += 1
        // Nothing is shown while another app is in front.
        if NSApp.isActive || autoSync { refresh() }
        // Every half hour, sync plugged-in drives that are a day behind.
        if dailyDriveSync && ticks % 30 == 1 { syncStaleDrives() }
    }

    private func syncStaleDrives() {
        let dayAgo = Date().addingTimeInterval(-24 * 60 * 60)
        let stale = overview?.devices.first { device in
            guard device.kind == .drive, connected.contains(device.id),
                  !paused.contains(device.id) else { return false }
            guard let last = ISO8601DateFormatter().date(from: device.syncedAt) else { return true }
            return last < dayAgo
        }
        if let stale { sync(stale, asked: false) }
    }

    private func restartServer() {
        server?.stop()
        server = nil
        discovery?.stop()
        discovery = nil
        guard reachable else { return }
        do {
            try FileManager.default.createDirectory(atPath: stateDirectory,
                                                    withIntermediateDirectories: true)
            server = try startDeviceServer(root: folder, stateDir: stateDirectory,
                                           port: serverPort, name: deviceName,
                                           pairingCode: nil)
            // Being found again after an address change is a convenience only.
            discovery = try? startDiscoveryResponder(name: deviceName, tcpPort: serverPort,
                                                     host: "0.0.0.0", udpPort: discoveryPort)
            told["server"] = nil
        } catch {
            tellOnce("server", "Mac not reachable",
                     "Other devices cannot reach this Mac. \(describe(error))")
        }
    }

    private var connection: PeerConnectionConfig {
        connectionTo(host: "", port: 0)
    }

    private func connectionTo(host: String, port: UInt16) -> PeerConnectionConfig {
        PeerConnectionConfig(host: host, port: port, deviceName: deviceName,
                             platform: "macos")
    }

    func refresh(probe: Bool = true) {
        let (root, state, ignoring) = (folder, stateDirectory, preferences.ignored)
        Task {
            do {
                let seen = try await background {
                    try folderOverview(root: root, stateDir: state, ignored: ignoring)
                }
                told["folder"] = nil
                if seen != overview { overview = seen }
                let kept = try? await background { try oldCopies(root: root, stateDir: state) }
                if kept != copies { copies = kept }
                syncWhenQuiet()
                if probe { checkConnections(seen.devices) }
            } catch {
                overview = nil
                tellOnce("folder", "Cannot read the sync folder on this Mac", describe(error))
            }
        }
    }

    /// Syncs what is due once nothing has changed for ten seconds, so that files
    /// still being written are left alone.
    private func syncWhenQuiet() {
        autoTask?.cancel()
        guard autoSync, overview?.devices.contains(where: \.syncDue) == true else { return }
        autoTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 10_000_000_000)
            guard !Task.isCancelled, let self, self.autoSync, self.running == nil else { return }
            let due = self.overview?.devices.first {
                $0.syncDue && self.connected.contains($0.id) && !self.paused.contains($0.id)
            }
            if let due { self.sync(due, auto: true) }
        }
    }

    private func checkConnections(_ devices: [DeviceSummary]) {
        guard !checking else { return }
        checking = true
        let (state, config) = (stateDirectory, connection)
        Task {
            let online = await Task.detached { () -> Set<String> in
                var found: Set<String> = []
                for device in devices {
                    let answers: Bool
                    if device.kind == .drive {
                        answers = FileManager.default.fileExists(atPath: device.folder)
                    } else {
                        answers = isDeviceReachable(stateDir: state, deviceId: device.id,
                                                    connection: config)
                    }
                    if answers { found.insert(device.id) }
                }
                return found
            }.value
            connected = online
            onUsb = online.filter { isDeviceOnUsb(deviceId: $0) }
            checking = false
        }
    }

    func show(_ next: Screen) {
        screen = next
    }

    /// Reads the folder again, to look for duplicates anew.
    func rescan() {
        guard !scanning else { return }
        scanning = true
        Task {
            refresh()
            // Long enough for the spinner to be seen.
            try? await Task.sleep(nanoseconds: 900_000_000)
            scanning = false
        }
    }

    /// The "check now" button: the answer comes as a popup.
    func lookForUpdate(_ updates: UpdateChecker) {
        guard !checkingUpdate else { return }
        checkingUpdate = true
        Task {
            try? await Task.sleep(nanoseconds: 700_000_000)
            let reached = await updates.checkIfNeeded(force: true)
            checkingUpdate = false
            if sheet == nil {
                sheet = .checked(updates.availableUpdate, failed: !reached)
            }
        }
    }

    /// Where a file of the sync folder is on disk.
    func location(of path: String) -> URL {
        URL(fileURLWithPath: folder).appendingPathComponent(path)
    }

    func close() {
        if case .showCode = sheet { server?.setPairingCode(pairingCode: nil) }
        sheet = waiting.isEmpty ? nil : waiting.removeFirst()
    }

    /// Answers something the user did, in place of the popup they did it in.
    private func tell(_ title: String, _ text: String) {
        let notice = Sheet.notice(title: title, text: text)
        switch sheet {
        case .notice, .approve, .failed, .showCode: showLater(notice)
        default: sheet = notice
        }
    }

    private func tell(_ error: Error) { tell("Something went wrong", describe(error)) }

    /// Shows what nobody is waiting for, once no other popup is open.
    private func showLater(_ next: Sheet) {
        if sheet == nil {
            sheet = next
        } else if next != sheet && !waiting.contains(next) {
            waiting.append(next)
        }
    }

    /// Says it again only when it changed, or went away in between.
    private func tellOnce(_ problem: String, _ title: String, _ text: String) {
        let notice = Sheet.notice(title: title, text: text)
        guard told[problem] != notice else { return }
        told[problem] = notice
        showLater(notice)
    }

    // MARK: Syncing

    /// `auto` syncs do not interrupt; one that was `asked` for says how it went.
    func sync(_ device: DeviceSummary, decisions: [String: Decision] = [:], auto: Bool = false,
              asked: Bool = true) {
        guard running == nil else { return }
        if !auto { paused.remove(device.id) }
        running = RunState(deviceId: device.id)
        let handle = SyncCancelHandle()
        cancel = handle
        let (root, state, config) = (folder, stateDirectory, connection)
        let options = FolderOptions(decisions: decisions, ignored: preferences.ignored,
                                    mirrorDeletes: preferences.mirrorDeletes, dryRun: false)
        let relay = ProgressRelay { [weak self] fraction in
            Task { @MainActor in
                if self?.running?.deviceId == device.id { self?.running?.progress = fraction }
            }
        }
        // Keeps the Mac awake until the copy is done.
        let activity = ProcessInfo.processInfo.beginActivity(
            options: [.userInitiated, .idleSystemSleepDisabled], reason: "Syncing files")
        // So that the same changes are not tried again at once.
        func note(finished: Bool) {
            guard auto else { return }
            try? noteAutoSync(stateDir: state, deviceId: device.id, changeId: device.changeId,
                              finished: finished)
        }
        Task {
            defer {
                ProcessInfo.processInfo.endActivity(activity)
                running = nil
                cancel = nil
                refresh()
            }
            do {
                let report = try await background {
                    device.kind == .drive
                        ? try syncFolderWithDrive(root: root, stateDir: state, driveId: device.id,
                                                  options: options, listener: relay,
                                                  cancel: handle)
                        : try syncFolderWithDevice(root: root, stateDir: state,
                                                   deviceId: device.id, connection: config,
                                                   options: options, listener: relay,
                                                   cancel: handle)
                }
                note(finished: !report.cancelled)
                finished(report, with: device, auto: auto, asked: asked)
            } catch {
                note(finished: false)
                // An automatic sync tries again by itself.
                if !auto { showLater(.notice(title: "Could not sync with \(device.name)",
                                             text: describe(error, name: device.name))) }
            }
        }
    }

    private func finished(_ report: FolderSyncReport, with device: DeviceSummary, auto: Bool,
                          asked: Bool) {
        let pending = report.pendingDeletions
        if auto {
            if !pending.isEmpty {
                let title = "\(count(pending.count, "deletion")) to approve"
                let text = deletionQuestion(pending, here: "this Mac", there: device.name,
                                            mode: report.mode)
                    + "\nTo answer, press Sync next to \(device.name) under Devices."
                tellOnce(device.id, title, text)
                notify(title, text)
            } else if let failure = report.failed.first {
                tellOnce(device.id, "\(count(report.failed.count, "file")) not synced with \(device.name)",
                         "\(failure.path)\n"
                             + failureText(failure, here: "this Mac", there: device.name))
            } else {
                told[device.id] = nil
            }
        } else if !pending.isEmpty {
            sheet = .approve(Approval(deviceId: device.id, deviceName: device.name,
                                      mode: report.mode, pending: pending))
        } else if !report.failed.isEmpty {
            sheet = .failed(report.failed, name: device.name)
        } else if asked && !report.cancelled {
            // A paused device says so on its card.
            let text = syncSummary(report, here: "this Mac", there: device.name)
            told[device.id] = nil
            showLater(.notice(title: "In sync with \(device.name)", text: text,
                              conflicts: !report.conflicts.isEmpty))
        }
    }

    private func notify(_ title: String, _ text: String) {
        guard canNotify, !NSApp.isActive else { return }
        let content = UNMutableNotificationContent()
        content.title = title
        content.body = text
        UNUserNotificationCenter.current().add(
            UNNotificationRequest(identifier: "sync", content: content, trigger: nil))
    }

    /// Stops now; "Resume" goes on where it stopped, even after a restart.
    func pauseSync() {
        if let running { paused.insert(running.deviceId) }
        cancel?.cancel()
    }

    func confirm(_ approval: Approval, decisions: [String: Decision]) {
        close()
        if let device = overview?.devices.first(where: { $0.id == approval.deviceId }) {
            sync(device, decisions: decisions)
        }
    }

    // MARK: Devices

    func showCode() {
        guard let server else {
            tell("Cannot show this Mac’s code", "Turn on “Reachable while open” in Settings first.")
            return
        }
        // With only a cable, the address is a placeholder: the cable is tried first.
        guard let address = localAddress() ?? (isUsbConnected() ? "127.0.0.1" : nil) else {
            tell("Cannot show this Mac’s code", "Connect this Mac to a network first.")
            return
        }
        do {
            let code = try generatePairingCode()
            server.setPairingCode(pairingCode: code)
            var link = URLComponents()
            link.scheme = "syncflow"
            link.host = "pair"
            link.queryItems = [
                URLQueryItem(name: "host", value: address),
                URLQueryItem(name: "port", value: String(serverPort)),
                URLQueryItem(name: "code", value: code),
                URLQueryItem(name: "fp",
                             value: try pairingFingerprint(stateDir: stateDirectory))
            ]
            sheet = .showCode(link: link.string ?? "", address: "\(address):\(serverPort)",
                              code: code)
            waitForPairing(before: Set(overview?.devices.map(\.id) ?? []))
        } catch {
            tell(error)
        }
    }

    private func waitForPairing(before: Set<String>) {
        Task {
            while case .showCode = sheet {
                try? await Task.sleep(nanoseconds: 2_000_000_000)
                let (root, state, ignoring) = (folder, stateDirectory, preferences.ignored)
                let seen = try? await background {
                    try folderOverview(root: root, stateDir: state, ignored: ignoring)
                }
                if let seen, let added = seen.devices.first(where: { !before.contains($0.id) }) {
                    overview = seen
                    close()
                    tellPaired(added.name)
                    refresh()
                }
            }
        }
    }

    private func localAddress() -> String? {
        let usable = Host.current().addresses.filter {
            $0.contains(".") && !$0.hasPrefix("127.") && !$0.hasPrefix("169.254.")
        }
        return usable.first { $0.hasPrefix("192.168.") || $0.hasPrefix("10.") } ?? usable.first
    }

    func pair(address: String, code: String) {
        let parts = address.trimmingCharacters(in: .whitespaces).split(separator: ":")
        guard let host = parts.first else { return }
        sheet = .pairing
        let port = parts.count > 1 ? UInt16(parts[1]) ?? serverPort : serverPort
        let config = connectionTo(host: String(host), port: port)
        let state = stateDirectory
        let code = code.trimmingCharacters(in: .whitespaces)
        let root = folder
        Task {
            do {
                let name = try await background {
                    let id = try pairDevice(connection: config, code: code, listenPort: serverPort,
                                            stateDir: state, fingerprint: nil)
                    let seen = try? folderOverview(root: root, stateDir: state, ignored: "")
                    return seen?.devices.first { $0.id == id }?.name
                }
                tellPaired(name ?? "the other device")
                refresh()
            } catch {
                tell(error)
            }
        }
    }

    private func tellPaired(_ name: String) {
        tell("Paired with \(name)", "To start, press Sync next to \(name) under Devices.")
    }

    /// Mounted removable volumes.
    func volumes() -> [URL] {
        let keys: [URLResourceKey] = [.volumeIsInternalKey, .volumeIsRemovableKey,
                                      .volumeIsEjectableKey]
        let urls = FileManager.default.mountedVolumeURLs(includingResourceValuesForKeys: keys,
                                                         options: [.skipHiddenVolumes]) ?? []
        return urls.filter { url in
            guard let values = try? url.resourceValues(forKeys: Set(keys)) else { return false }
            return values.volumeIsInternal == false || values.volumeIsRemovable == true
                || values.volumeIsEjectable == true
        }
    }

    /// The system folder browser, which can also create folders.
    private func chooseFolder(startingAt directory: URL, prompt: String) -> URL? {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.directoryURL = directory
        panel.prompt = prompt
        panel.message = "Everything inside the folder you choose is synced, subfolders included."
        return panel.runModal() == .OK ? panel.url : nil
    }

    func addDrive(_ volume: URL) {
        close()
        guard let chosen = chooseFolder(startingAt: volume, prompt: "Use this folder") else { return }
        guard chosen.path.hasPrefix(volume.path), chosen.path != volume.path else {
            tell("Choose another folder",
                 "Choose or create a folder on the drive, not the whole drive.")
            return
        }
        let (state, name) = (stateDirectory, volume.lastPathComponent)
        perform { _ = try addSyncDrive(stateDir: state, name: name, path: chosen.path) }
    }

    /// Used from the next sync on, by the other device too.
    func setMode(_ device: DeviceSummary, _ mode: SyncMode, from source: Side) {
        close()
        let state = stateDirectory
        perform {
            try setSyncMode(stateDir: state, deviceId: device.id, mode: mode, source: source)
        }
    }

    func forget(_ device: DeviceSummary) {
        close()
        paused.remove(device.id)
        let state = stateDirectory
        perform {
            try forgetDevice(stateDir: state, id: device.id)
        } then: {
            self.tell("Removed \(device.name)", "It no longer syncs with this Mac. No files were deleted.")
        }
    }

    private func perform(_ work: @escaping () throws -> Void, then: @escaping () -> Void = {}) {
        Task {
            do {
                try await background(work)
                then()
                refresh()
            } catch {
                tell(error)
            }
        }
    }

    // MARK: Files and duplicates

    func changeFolder() {
        let home = FileManager.default.homeDirectoryForCurrentUser
        guard let chosen = chooseFolder(startingAt: URL(fileURLWithPath: folder),
                                        prompt: "Sync this folder") else { return }
        // The whole disk or home folder is never a sync folder.
        guard chosen.path != "/", chosen.standardizedFileURL != home.standardizedFileURL else {
            tell("Choose another folder",
                 "Choose or create a folder to sync, not your whole home folder.")
            return
        }
        folder = chosen.path
        preferences.folder = chosen.path
        stateDirectory = AppModel.prepareData(for: chosen.path)
        overview = nil
        fileView = FileView(sort: fileView.sort)
        restartServer()
        watchFolder()
        refresh()
    }

    func removeDuplicates(_ paths: [String], everywhere: Bool) {
        let others = everywhere ? (overview?.devices.map(\.id) ?? []) : []
        let (root, state) = (folder, stateDirectory)
        perform {
            _ = try removeDuplicateFiles(root: root, stateDir: state, paths: paths, alsoOn: others)
        } then: {
            let noun = paths.count == 1 ? "copy" : "copies"
            self.tell("Moved \(paths.count) \(noun) to SyncFlow’s trash on this Mac",
                      "Get them back in Settings, under Recently deleted."
                          + (everywhere ? " They leave your other devices at their next sync." : ""))
        }
    }

    /// Deleted files, or earlier versions of replaced ones.
    func showDeleted(replaced: Bool, restored: String = "") {
        let (root, state) = (folder, stateDirectory)
        Task {
            do {
                let files = try await background {
                    replaced ? try replacedFiles(root: root, stateDir: state)
                        : try recentlyDeleted(root: root, stateDir: state)
                }
                sheet = .deleted(files, replaced: replaced, restored: restored)
            } catch {
                tell(error)
            }
        }
    }

    func restore(_ file: TrashedFile, replaced: Bool) {
        let (root, state) = (folder, stateDirectory)
        perform {
            _ = replaced ? try restoreVersion(root: root, stateDir: state, id: file.id)
                : try restoreDeleted(root: root, stateDir: state, id: file.id)
        } then: {
            self.showDeleted(replaced: replaced, restored: file.path)
        }
    }

    func deleteForGood(_ file: TrashedFile, replaced: Bool) {
        let (root, state) = (folder, stateDirectory)
        perform {
            try deleteOldCopy(root: root, stateDir: state, id: file.id, replaced: replaced)
        } then: {
            self.showDeleted(replaced: replaced)
        }
    }

    func deleteCopies(deleted: Bool, replaced: Bool) {
        close()
        let (root, state) = (folder, stateDirectory)
        Task {
            do {
                let freed = try await background {
                    try deleteOldCopies(root: root, stateDir: state, deleted: deleted,
                                        replaced: replaced)
                }
                tell("Old copies deleted", "\(formatBytes(freed)) freed on this Mac.")
                refresh()
            } catch {
                tell(error)
            }
        }
    }

    var hasDrives: Bool { overview?.devices.contains { $0.kind == .drive } ?? false }

    /// Limits the space of old copies, asking first if that deletes some.
    func chooseLimit(_ limit: UInt64?) {
        let current = copies?.limit
        guard limit != current else { return }
        let lower = (limit ?? .max) < (current ?? .max)
        let (root, state) = (folder, stateDirectory)
        Task {
            do {
                let frees = try await background {
                    try limitWouldFree(root: root, stateDir: state, limit: limit)
                }
                if frees > 0 || (lower && hasDrives) {
                    sheet = .limitCopies(limit, frees: frees)
                } else {
                    applyLimit(limit)
                }
            } catch {
                tell(error)
            }
        }
    }

    /// The folder, the devices and all files stay as they are.
    func resetSettings(_ updates: UpdateChecker) {
        close()
        preferences.reset()
        theme = preferences.theme
        vibrate = preferences.vibrate
        usbPhones = preferences.usbPhones
        autoSync = preferences.autoSync
        mirrorDeletes = preferences.mirrorDeletes
        dailyDriveSync = preferences.dailyDriveSync
        ignored = preferences.ignored
        deviceName = preferences.deviceName
        // Turning it on restarts the server, which would cut off a device that is syncing.
        if !reachable { reachable = preferences.reachable }
        updates.checkEnabled = true
        if copies?.limit != nil { applyLimit(nil) }
    }

    func applyLimit(_ limit: UInt64?) {
        close()
        let (root, state) = (folder, stateDirectory)
        perform { try limitOldCopies(root: root, stateDir: state, limit: limit) }
    }

    /// Settles a file with two versions; the other devices follow at the next sync.
    func settle(_ versions: TwoVersions, keep: KeepVersion) {
        let (root, state, ignoring) = (folder, stateDirectory, preferences.ignored)
        Task {
            do {
                let seen = try await background {
                    _ = try settleVersions(root: root, stateDir: state,
                                           copy: versions.copy.path, keep: keep)
                    return try folderOverview(root: root, stateDir: state, ignored: ignoring)
                }
                overview = seen
                if seen.conflicts.isEmpty { close() }
                syncWhenQuiet()
            } catch {
                tell(error)
            }
        }
    }
}

func qrImage(_ text: String) -> NSImage? {
    let filter = CIFilter.qrCodeGenerator()
    filter.message = Data(text.utf8)
    guard let output = filter.outputImage?
        .transformed(by: CGAffineTransform(scaleX: 8, y: 8)) else { return nil }
    let representation = NSCIImageRep(ciImage: output)
    let image = NSImage(size: representation.size)
    image.addRepresentation(representation)
    return image
}
