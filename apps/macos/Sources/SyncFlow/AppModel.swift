import AppKit
import CoreImage.CIFilterBuiltins
import Network
import SwiftUI
import SyncFlowEngine
import UserNotifications

/// Where this Mac listens for paired devices.
let serverPort: UInt16 = 49320
private let discoveryPort: UInt16 = 49321

enum Screen: String, CaseIterable {
    case rules = "Sync rules"
    case devices = "Devices"
    case stats = "Dashboard"
    case settings = "Settings"
}

/// The parts of a rule's folder that its open card shows.
enum BrowseTab: CaseIterable {
    case files, duplicates, deleted
}

/// A sync that finished with deletions waiting for an answer.
struct Approval: Equatable {
    let ruleId: String
    let deviceName: String
    let mode: SyncMode
    let pending: [PendingDeletion]
}

/// A rule while it is being added or changed.
struct RuleDraft: Equatable {
    /// None for a new one.
    var id: String?
    var choices: RuleChoices
}

/// What a notice offers besides OK.
enum Offer: Equatable {
    /// Files of this rule wait for a choice between two versions.
    case versions(rule: String)
    /// A first rule with this device.
    case rule(device: String)
}

enum Sheet: Equatable {
    case add
    case addComputer
    case showCode(link: String, address: String, code: String)
    case typeCode
    case addDrive
    case remove(DeviceSummary)
    case rule(RuleDraft)
    /// A rule the other device added.
    case answer(RuleSummary)
    /// A mirror the other device wants to turn a rule into.
    case change(RuleSummary)
    case approve(Approval)
    /// Folders that rules used before, with what can still be restored from them.
    case retired([RetiredFolder])
    case retiredFolder(String)
    /// Files of a rule with two versions; read from the overview, so it follows each choice.
    case conflicts(rule: String)
    case failed([FailedFile], name: String)
    /// Something to tell.
    case notice(title: String, text: String, offer: Offer? = nil)
    case pairing
    /// Asks before the settings go back to their defaults.
    case reset
    /// A file of a sync folder; `duplicate` when opened from Duplicates.
    case preview(path: String, folder: String, duplicate: Duplicate?)
    /// A deleted or replaced file of a folder; no rule uses that any more if `retired`.
    case deletedPreview(TrashedFile, folder: String, replaced: Bool, retired: Bool)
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

/// How often to look for changes that went unnoticed.
enum SafetyCheck {
    static let minutes = [15, 60, 360, 0]
    static let titles = ["15 min", "1 hour", "6 hours", "Never"]
}

/// Has the app told when a paired device did something.
private final class NewsRelay: ServerListener, @unchecked Sendable {
    private let tell: @Sendable () -> Void

    init(_ tell: @escaping @Sendable () -> Void) { self.tell = tell }

    func onNews() { tell() }
}

/// The sync running right now. `progress` is nil while folders are compared.
struct RunState: Equatable {
    let ruleId: String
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
    private let stateDirectory: String

    @Published var screen = Screen.rules
    /// The rule whose card is open.
    @Published var browsing: String?
    @Published var browseTab = BrowseTab.files
    /// Only the rules with this device are shown.
    @Published var deviceFilter: String?
    /// Deletions that wait for an answer, by rule.
    @Published private(set) var approvals: [String: Approval] = [:]
    /// Grows when old copies were restored or deleted, so that lists of them follow.
    @Published private(set) var copiesChanged = 0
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
    @Published private(set) var checkingUpdate = false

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
        didSet {
            preferences.usbPhones = usbPhones
            if started { checkCable() }
        }
    }
    /// What is at the other end of the USB cables.
    @Published private(set) var usbPhone = UsbPhone.none
    /// Those of `connected` that are reached through a cable.
    @Published private(set) var onUsb: Set<String> = []
    /// What changed on other devices, by rule. Not all of them can start a sync themselves.
    @Published private(set) var changedThere: [String: OtherChanges] = [:]
    private var cableTimer: Timer?
    private var checkingCable = false
    private var usbWatcher: UsbWatcher?
    private var network: NWPathMonitor?
    private var networkTask: Task<Void, Never>?
    @Published var safetyMinutes: Int {
        didSet {
            preferences.safetyMinutes = safetyMinutes
            scheduleSafetyCheck()
        }
    }
    /// Folders with changes that have not been listed yet.
    private var changedFolders: Set<String> = []
    private var lookTask: Task<Void, Never>?
    private var lastLook = Date.distantPast
    private var tellTask: Task<Void, Never>?
    /// The changes here that each device has heard of: their ids, by rule.
    private var toldThere: [String: [String: String]] = [:]
    /// Devices that did not answer: how often in a row, and when changes are worth another try.
    private var silent: [String: (times: Int, until: Date)] = [:]
    @Published var mirrorDeletes: Bool {
        didSet { preferences.mirrorDeletes = mirrorDeletes }
    }
    @Published private(set) var paused: Set<String> {
        didSet { preferences.paused = paused }
    }
    private var autoTask: Task<Void, Never>?
    /// Notifications need an app bundle, which `swift run` does not have.
    private let canNotify = Bundle.main.bundleIdentifier != nil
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
    private var watched: Set<String> = []
    /// Rules still to run after "Sync all".
    private var queue: [String] = []
    private var news: UInt64 = 0
    /// The user asked for a fresh look, and some device has not answered yet.
    @Published private(set) var refreshing = false
    /// Devices being asked whether they are there.
    private var checking: Set<String> = []
    /// Those that got in touch while they seemed gone.
    private var heard: Set<String> = []

    init(preferences: Preferences = Preferences()) {
        self.preferences = preferences
        stateDirectory = AppModel.prepareData(preferences)
        theme = preferences.theme
        deviceName = preferences.deviceName
        reachable = preferences.reachable
        mirrorDeletes = preferences.mirrorDeletes
        paused = preferences.paused
        usbPhones = preferences.usbPhones
        ignored = preferences.ignored
        vibrate = preferences.vibrate
        safetyMinutes = preferences.safetyMinutes
    }

    /// Keeps SyncFlow's own files in `~/.syncflow`, and returns where its records are. The one
    /// folder of older versions becomes a rule with each device.
    private static func prepareData(_ preferences: Preferences) -> String {
        let files = FileManager.default
        let data = files.homeDirectoryForCurrentUser.appendingPathComponent(".syncflow")
        let state = data.appendingPathComponent("state").path
        // Where older versions kept them.
        let old = files.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("SyncFlow/state").path
        do {
            try prepareStorage(stateDir: state, dataDir: data.path,
                               old: OldSetup(stateDir: old, folder: preferences.oldFolder,
                                             automatic: preferences.oldAutoSync,
                                             automaticDrives: preferences.oldDailyDriveSync))
        } catch {
            // Paired devices must not seem gone because they could not be moved.
            if !files.fileExists(atPath: state), files.fileExists(atPath: old) { return old }
        }
        return state
    }

    /// Called once the window appears.
    func start() {
        guard !started else { return }
        restartServer()
        refresh()
        started = true
        scheduleSafetyCheck()
        // Whether devices are there matters when the window comes back to the front; the
        // watcher has kept up with the folders.
        NotificationCenter.default.addObserver(
            forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main
        ) { [weak self] _ in
            Task { @MainActor in self?.refresh(full: false) }
        }
        // Back from sleep: say so to the other devices, and catch up.
        NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didWakeNotification, object: nil, queue: .main
        ) { [weak self] _ in
            Task { @MainActor in self?.refresh() }
        }
        watchNetwork()
        usbWatcher = UsbWatcher { [weak self] in
            Task { @MainActor in
                self?.checkCable()
                // A phone needs a moment before it can be asked.
                try? await Task.sleep(nanoseconds: 2_000_000_000)
                self?.checkCable()
            }
        }
        checkCable()
    }

    private var started = false

    /// Now and then, everything is listed and every device asked, in case a change went
    /// unnoticed.
    private func scheduleSafetyCheck() {
        timer?.invalidate()
        timer = nil
        guard started, safetyMinutes > 0 else { return }
        let interval = TimeInterval(safetyMinutes * 60)
        let next = Timer.scheduledTimer(withTimeInterval: interval, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.refresh() }
        }
        // The system may do it together with other work.
        next.tolerance = interval / 10
        timer = next
    }

    /// On another network, or back on one: devices may be there again, and hear what they
    /// missed.
    private func watchNetwork() {
        let monitor = NWPathMonitor()
        var first = true
        monitor.pathUpdateHandler = { [weak self] path in
            Task { @MainActor in
                guard let self else { return }
                if first {
                    first = false
                    return
                }
                guard path.status == .satisfied else { return }
                self.networkTask?.cancel()
                self.networkTask = Task {
                    // Several updates come while a network is joined.
                    try? await Task.sleep(nanoseconds: 3_000_000_000)
                    guard !Task.isCancelled else { return }
                    self.checkConnections(self.overview?.devices ?? [])
                }
            }
        }
        monitor.start(queue: .main)
        network = monitor
    }

    private var hasAutomaticRules: Bool { overview?.rules.contains(where: \.automatic) ?? false }

    /// Shows changes to the rules' folders as they happen.
    private func watchFolders(of rules: [RuleSummary]) {
        let folders = Set(rules.map(\.folder).filter { !$0.isEmpty })
        guard folders != watched else { return }
        watched = folders
        watcher = FolderWatcher(paths: folders.sorted()) { [weak self] paths in
            Task { @MainActor in self?.foldersChanged(paths) }
        }
    }

    /// Lists the folders that changed again, at most every ten seconds while changes keep
    /// coming.
    private func foldersChanged(_ paths: [String]) {
        let hit = watched.filter { folder in
            paths.contains { $0 == folder || $0.hasPrefix(folder + "/") }
        }
        // A folder can be known to the system by another path.
        changedFolders.formUnion(hit.isEmpty ? watched : hit)
        guard lookTask == nil else { return }
        let wait = max(0, 10 - Date().timeIntervalSince(lastLook))
        lookTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: UInt64(wait * 1_000_000_000))
            guard let self else { return }
            self.lookTask = nil
            // A sync looks when it is done.
            guard self.running == nil else { return }
            self.lastLook = Date()
            self.refresh(probe: false, full: false)
        }
    }

    /// The ids of the changes here that `device` should know of, by rule.
    private func changesHere(for device: String) -> [String: String] {
        let rules = (overview?.rules ?? []).filter {
            $0.device == device && $0.state == .ready && $0.waiting > 0
        }
        return Dictionary(rules.map { ($0.id, $0.changeId) }) { first, _ in first }
    }

    /// Tells the devices that have not heard of what changed here, once nothing has changed
    /// for ten seconds. One that does not answer gets in touch when it is back.
    private func tellChanges() {
        tellTask?.cancel()
        let due = (overview?.devices ?? []).filter { device in
            guard device.kind == .device else { return false }
            var here = changesHere(for: device.id)
            var told = toldThere[device.id] ?? [:]
            // An automatic sync is about to carry these over.
            if connected.contains(device.id) {
                for rule in overview?.rules ?? [] where rule.syncDue && !paused.contains(rule.id) {
                    here[rule.id] = nil
                    told[rule.id] = nil
                }
            }
            return here != told
        }
        guard !due.isEmpty else { return }
        tellTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 10_000_000_000)
            guard !Task.isCancelled, let self, self.running == nil else { return }
            let now = Date()
            self.checkConnections(due.filter { (self.silent[$0.id]?.until ?? now) <= now },
                                  all: false)
        }
    }

    /// Another device got in touch: it paired, changed the rules, synced, or says what
    /// changed there.
    private func checkNews() {
        guard let server else { return }
        for told in server.toldChanges() {
            connected.insert(told.device)
            silent[told.device] = nil
            // Its answer said what changed here.
            toldThere[told.device] = changesHere(for: told.device)
            note(told.rules, from: told.device)
        }
        // Someone opened the app there, for example.
        heard.formUnion(server.heardFrom())
        heard.subtract(connected)
        let back = (overview?.devices ?? []).filter {
            heard.contains($0.id) && !checking.contains($0.id)
        }
        heard.subtract(back.map(\.id))
        if !back.isEmpty { checkConnections(back, all: false) }
        let now = server.news()
        guard now != news else { return }
        news = now
        refresh(probe: false)
    }

    private func checkCable() {
        guard usbPhones, !checkingCable else { return }
        checkingCable = true
        Task {
            let found = await Task.detached { pollUsbPhone(serverPort: serverPort) }.value
            checkingCable = false
            if found != usbPhone {
                usbPhone = found
                refresh(full: false)
            }
            // Whether the app on the phone has answered is not told: ask again while one is
            // there. Plugging one in is told.
            cableTimer?.invalidate()
            cableTimer = nil
            guard found != .none, usbPhones else { return }
            let wait: TimeInterval = found == .waiting ? 3 : 30
            let next = Timer.scheduledTimer(withTimeInterval: wait, repeats: false) { _ in
                Task { @MainActor in self.checkCable() }
            }
            next.tolerance = wait / 5
            cableTimer = next
        }
    }

    private func restartServer() {
        server?.stop()
        server = nil
        news = 0
        discovery?.stop()
        discovery = nil
        guard reachable else { return }
        do {
            try FileManager.default.createDirectory(atPath: stateDirectory,
                                                    withIntermediateDirectories: true)
            server = try startDeviceServer(stateDir: stateDirectory, port: serverPort,
                                           name: deviceName, pairingCode: nil)
            server?.setListener(listener: NewsRelay { [weak self] in
                Task { @MainActor in self?.checkNews() }
            })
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

    /// The refresh button.
    func refreshNow() {
        guard !refreshing else { return }
        refreshing = true
        var looked = false
        checkCable()
        Task {
            // Long enough to be seen, and until every device has answered, but not for ever: what
            // a slow one says later is still shown.
            let end = Date().addingTimeInterval(10)
            let look = refresh()
            Task {
                await look.value
                looked = true
            }
            repeat {
                try? await Task.sleep(nanoseconds: 600_000_000)
            } while (!looked || !checking.isEmpty) && Date() < end
            refreshing = false
        }
    }

    /// Unless `full`, only the folders that changed since the last look are listed again.
    @discardableResult
    func refresh(probe: Bool = true, full: Bool = true) -> Task<Void, Never> {
        let (state, ignoring) = (stateDirectory, preferences.ignored)
        let changed = full ? nil : Array(changedFolders)
        changedFolders = []
        return Task {
            do {
                let seen = try await background {
                    try rulesOverviewAfter(stateDir: state, ignored: ignoring,
                                           changedFolders: changed)
                }
                told["rules"] = nil
                if seen != overview { overview = seen }
                follow(seen)
                let kept = try? await background { try oldCopies(stateDir: state) }
                if kept != copies { copies = kept }
                syncWhenQuiet()
                if probe { checkConnections(seen.devices) } else { tellChanges() }
            } catch {
                overview = nil
                tellOnce("rules", "Cannot read the sync rules on this Mac", describe(error))
            }
        }
    }

    /// Keeps up with rules that came or went.
    private func follow(_ seen: Overview) {
        let ids = Set(seen.rules.map(\.id))
        if let browsing, !ids.contains(browsing) { self.browsing = nil }
        if !seen.rules.contains(where: { $0.device == deviceFilter }) { deviceFilter = nil }
        approvals = approvals.filter { ids.contains($0.key) }
        // Versions before there were rules paused whole devices.
        for rule in seen.rules where paused.contains(rule.device) { paused.insert(rule.id) }
        changedThere = changedThere.filter { ids.contains($0.key) }
        if !paused.isSubset(of: ids) { paused.formIntersection(ids) }
        watchFolders(of: seen.rules)
        for rule in seen.rules {
            let key = "answer \(rule.id)"
            if !rule.needsAnswer {
                told[key] = nil
            } else if told[key] == nil {
                let title = "\(rule.deviceName) wants to sync"
                let text = "Answer for “\(rule.name)” under Rules."
                told[key] = .notice(title: title, text: text)
                notify(title, text)
            }
        }
    }

    /// Runs what is due once nothing has changed for ten seconds, so that files
    /// still being written are left alone.
    private func syncWhenQuiet() {
        autoTask?.cancel()
        guard overview?.rules.contains(where: \.syncDue) == true
            || changedThere.values.contains(where: \.syncDue) else { return }
        autoTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 10_000_000_000)
            guard !Task.isCancelled, let self, self.running == nil else { return }
            let able = (self.overview?.rules ?? []).filter {
                self.connected.contains($0.device) && !self.paused.contains($0.id)
            }
            if let due = able.first(where: \.syncDue) {
                self.sync(due, auto: due.changeId)
            } else if let due = able.first(where: { self.changedThere[$0.id]?.syncDue == true }) {
                // Files may still be written there too.
                let before = self.changedThere[due.id]
                let now = await self.changes(on: due.device).first { $0.rule == due.id }
                guard !Task.isCancelled, self.running == nil else { return }
                guard self.connected.contains(due.device) else { return }
                self.changedThere[due.id] = now.flatMap { $0.changeId.isEmpty ? nil : $0 }
                if let now, now.syncDue, now == before {
                    self.sync(due, auto: now.changeId)
                } else {
                    self.syncWhenQuiet()
                }
            }
        }
    }

    /// Reaches every device at once: one that is asleep takes seconds to give up on. Each
    /// hears what changed here and says what changed there.
    /// `all` unless these are only some of them.
    private func checkConnections(_ devices: [DeviceSummary], all: Bool = true) {
        let ids = Set(devices.map(\.id))
        if all, !connected.isSubset(of: ids) { connected.formIntersection(ids) }
        let (state, config) = (stateDirectory, connection)
        let ignoring = preferences.ignored
        for device in devices where checking.insert(device.id).inserted {
            let here = changesHere(for: device.id)
            Task {
                let (online, met) = await Task.detached { () -> (Bool, Meeting?) in
                    if device.kind == .drive {
                        return (driveLocation(stateDir: state, id: device.id) != nil, nil)
                    }
                    let met = meetDevice(stateDir: state, deviceId: device.id,
                                         connection: config, ignored: ignoring)
                    return (met != nil, met)
                }.value
                checking.remove(device.id)
                let changed = met?.rulesChanged ?? false
                if device.kind == .device { noteAnswer(of: device.id, online, heard: here) }
                show(device.id, online: online)
                if changed { refresh(probe: false) } else if online { syncWhenQuiet() }
                if let met { note(met.changes, from: device.id) }
            }
        }
    }

    private func show(_ device: String, online: Bool) {
        if online != connected.contains(device) {
            if online { connected.insert(device) } else { connected.remove(device) }
        }
        let cable = online && isDeviceOnUsb(deviceId: device)
        if cable != onUsb.contains(device) {
            if cable { onUsb.insert(device) } else { onUsb.remove(device) }
        }
    }

    /// Whether `device` answered; if so, it has `heard` of these changes here.
    private func noteAnswer(of device: String, _ answered: Bool, heard: [String: String]) {
        if answered {
            silent[device] = nil
            toldThere[device] = heard
        } else {
            // Tried less and less often: it gets in touch when it is back.
            let times = (silent[device]?.times ?? 0) + 1
            let wait = min(60 * pow(2, Double(times - 1)), 3600)
            silent[device] = (times, Date().addingTimeInterval(wait))
        }
    }

    /// What `device` said has changed there.
    private func note(_ found: [OtherChanges], from device: String) {
        let rules = Set((overview?.rules ?? []).filter { $0.device == device && $0.state == .ready }
            .map(\.id))
        // A sync settles them, and could be running by now.
        guard !rules.isEmpty, running == nil else { return }
        var next = changedThere.filter { !rules.contains($0.key) }
        for told in found where !told.changeId.isEmpty { next[told.rule] = told }
        guard next != changedThere else { return }
        changedThere = next
        syncWhenQuiet()
    }

    private func changes(on device: String) async -> [OtherChanges] {
        let (state, config, ignoring) = (stateDirectory, connection, preferences.ignored)
        let met = await Task.detached {
            meetDevice(stateDir: state, deviceId: device, connection: config, ignored: ignoring)
        }.value
        if met == nil { connected.remove(device) }
        return met?.changes ?? []
    }

    /// Changes on both sides that a sync would settle.
    func waiting(_ rule: RuleSummary) -> Int { Int(rule.waiting + (changedThere[rule.id]?.count ?? 0)) }

    func show(_ next: Screen) {
        screen = next
    }

    // MARK: Browsing

    var browsed: RuleSummary? { overview?.rules.first { $0.id == browsing } }

    func browse(_ rule: RuleSummary, _ tab: BrowseTab = .files) {
        fileView = FileView(sort: fileView.sort)
        duplicateChoices = [:]
        browseTab = tab
        browsing = rule.id
    }

    /// The rules that keep this folder in sync.
    func rules(at folder: String) -> [RuleSummary] {
        overview?.rules.filter { $0.folder == folder && $0.state == .ready } ?? []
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

    /// Syncs started by the changes `auto` do not interrupt; one that was `asked` for says how it
    /// went.
    func sync(_ rule: RuleSummary, decisions: [String: Decision] = [:], auto: String? = nil,
              asked: Bool = true) {
        guard running == nil else { return }
        if auto == nil { paused.remove(rule.id) }
        running = RunState(ruleId: rule.id)
        let handle = SyncCancelHandle()
        cancel = handle
        let (state, config) = (stateDirectory, connection)
        let options = FolderOptions(decisions: decisions, ignored: preferences.ignored,
                                    mirrorDeletes: preferences.mirrorDeletes, dryRun: false)
        let relay = ProgressRelay { [weak self] fraction in
            Task { @MainActor in
                if self?.running?.ruleId == rule.id { self?.running?.progress = fraction }
            }
        }
        // Keeps the Mac awake until the copy is done.
        let activity = ProcessInfo.processInfo.beginActivity(
            options: [.userInitiated, .idleSystemSleepDisabled], reason: "Syncing files")
        // So that the same changes are not tried again at once.
        func note(finished: Bool) {
            guard let auto else { return }
            try? noteAutoSync(stateDir: state, ruleId: rule.id, changeId: auto,
                              finished: finished)
        }
        Task {
            defer {
                ProcessInfo.processInfo.endActivity(activity)
                running = nil
                cancel = nil
                refresh()
                syncNext()
            }
            do {
                let report = try await background {
                    try syncRule(stateDir: state, ruleId: rule.id, connection: config,
                                 options: options, listener: relay, cancel: handle)
                }
                note(finished: !report.cancelled)
                if !report.cancelled {
                    changedThere[rule.id] = nil
                    toldThere[rule.device]?[rule.id] = nil
                }
                finished(report, of: rule, auto: auto != nil, asked: asked)
            } catch {
                note(finished: false)
                if case PeerSyncError.Unreachable = error { connected.remove(rule.device) }
                // An automatic sync tries again by itself.
                if auto == nil { showLater(.notice(title: "Could not sync “\(rule.name)”",
                                             text: describe(error, name: rule.deviceName))) }
            }
        }
    }

    private func finished(_ report: FolderSyncReport, of rule: RuleSummary, auto: Bool,
                          asked: Bool) {
        let pending = report.pendingDeletions
        let there = rule.deviceName
        let approval = Approval(ruleId: rule.id, deviceName: there, mode: report.mode,
                                pending: pending)
        approvals[rule.id] = pending.isEmpty ? nil : approval
        if auto {
            if !pending.isEmpty {
                let title = "\(rule.name): \(count(pending.count, "deletion")) to approve"
                let text = deletionQuestion(pending, here: "this Mac", there: there,
                                            mode: report.mode)
                    + "\nTo answer, press Review on “\(rule.name)” under Rules."
                tellOnce(rule.id, title, text)
                notify(title, text)
            } else if let failure = report.failed.first {
                tellOnce(rule.id, "\(rule.name): \(count(report.failed.count, "file")) not synced",
                         "\(failure.path)\n"
                             + failureText(failure, here: "this Mac", there: there))
            } else {
                told[rule.id] = nil
            }
        } else if !pending.isEmpty {
            showLater(.approve(approval))
        } else if !report.failed.isEmpty {
            showLater(.failed(report.failed, name: there))
        } else if asked && !report.cancelled {
            // A paused rule says so on its card.
            told[rule.id] = nil
            showLater(.notice(title: "“\(rule.name)” is in sync",
                              text: syncSummary(report, here: "this Mac", there: there),
                              offer: report.conflicts.isEmpty ? nil : .versions(rule: rule.id)))
        }
    }

    /// The rules that "Sync all" runs.
    var ready: [RuleSummary] {
        overview?.rules.filter {
            $0.state == .ready && $0.problem.isEmpty && connected.contains($0.device)
                && !paused.contains($0.id) && (waiting($0) > 0 || $0.syncedAt.isEmpty)
        } ?? []
    }

    func syncAll() {
        queue = ready.map(\.id)
        syncNext()
    }

    private func syncNext() {
        guard running == nil, !queue.isEmpty else { return }
        let id = queue.removeFirst()
        if let rule = overview?.rules.first(where: { $0.id == id }) {
            sync(rule, asked: false)
        } else {
            syncNext()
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
        if let running { paused.insert(running.ruleId) }
        queue = []
        cancel?.cancel()
    }

    func confirm(_ approval: Approval, decisions: [String: Decision]) {
        close()
        if let rule = overview?.rules.first(where: { $0.id == approval.ruleId }) {
            sync(rule, decisions: decisions)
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
                let (state, ignoring) = (stateDirectory, preferences.ignored)
                let seen = try? await background {
                    try rulesOverview(stateDir: state, ignored: ignoring)
                }
                if let seen, let added = seen.devices.first(where: { !before.contains($0.id) }) {
                    overview = seen
                    close()
                    tellPaired(added.id, added.name)
                    refresh()
                }
            }
        }
    }

    private func localAddress() -> String? {
        let usable = networkAddresses().filter {
            !$0.hasPrefix("127.") && !$0.hasPrefix("169.254.")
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
        Task {
            do {
                let (id, name) = try await background { () -> (String, String?) in
                    let id = try pairDevice(connection: config, code: code, listenPort: serverPort,
                                            stateDir: state, fingerprint: nil)
                    let seen = try? rulesOverview(stateDir: state, ignored: "")
                    return (id, seen?.devices.first { $0.id == id }?.name)
                }
                tellPaired(id, name ?? "the other device")
                refresh()
            } catch {
                tell(error)
            }
        }
    }

    private func tellPaired(_ id: String, _ name: String) {
        sheet = .notice(title: "Paired with \(name)",
                        text: "Nothing is synced yet. Add a rule to choose what is.",
                        offer: .rule(device: id))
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
        let (state, name) = (stateDirectory, volume.lastPathComponent)
        Task {
            do {
                let id = try await background {
                    try addSyncDrive(stateDir: state, name: name, path: volume.path)
                }
                connected.insert(id)
                tellPaired(id, name)
                refresh()
            } catch {
                tell(error)
            }
        }
    }

    // MARK: Rules

    func newRule(with device: String? = nil) {
        guard let device = device ?? deviceFilter ?? overview?.devices.first?.id else {
            sheet = .add
            return
        }
        sheet = .rule(RuleDraft(choices: RuleChoices(device: device, folder: "", otherFolder: "",
                                                     mode: .twoWay, source: .thisDevice,
                                                     automatic: false)))
    }

    func edit(_ rule: RuleSummary) {
        sheet = .rule(RuleDraft(id: rule.id, choices: RuleChoices(
            device: rule.device, folder: rule.folder, otherFolder: "", mode: rule.mode,
            source: rule.source, automatic: rule.automatic)))
    }

    /// What needs an answer opens a popup about it; anything else syncs.
    func act(on rule: RuleSummary) {
        if rule.state == .asked {
            sheet = .answer(rule)
        } else if rule.change?.askHere == true {
            sheet = .change(rule)
        } else if let approval = approvals[rule.id] {
            sheet = .approve(approval)
        } else {
            sync(rule)
        }
    }

    /// Why a rule cannot be like this; empty if it can.
    func problem(with draft: RuleDraft) async -> String {
        let state = stateDirectory
        let found = try? await background {
            try ruleProblem(stateDir: state, id: draft.id, choices: draft.choices)
        }
        return found ?? ""
    }

    func save(_ draft: RuleDraft) {
        let state = stateDirectory
        if draft.choices.automatic, canNotify {
            UNUserNotificationCenter.current().requestAuthorization(options: [.alert]) { _, _ in }
        }
        perform {
            if let id = draft.id {
                try editRule(stateDir: state, id: id, choices: draft.choices)
            } else {
                _ = try addRule(stateDir: state, choices: draft.choices)
            }
        } then: {
            self.close()
            self.show(.rules)
        }
    }

    func accept(_ rule: RuleSummary, folder: String) {
        let state = stateDirectory
        perform {
            try acceptRule(stateDir: state, id: rule.id, folder: folder)
        } then: {
            self.close()
        }
    }

    func answer(_ rule: RuleSummary, accept: Bool) {
        close()
        let state = stateDirectory
        perform { try answerRuleChange(stateDir: state, id: rule.id, accept: accept) }
    }

    /// Removes or declines it, on the other device too.
    func removeRule(_ id: String) {
        close()
        if running?.ruleId == id { cancel?.cancel() }
        let state = stateDirectory
        perform { try SyncFlowEngine.removeRule(stateDir: state, id: id) }
    }

    /// Folders of a drive that other devices sync with it.
    func known(on drive: String) async -> [DriveRule] {
        let state = stateDirectory
        return await Task.detached {
            (try? rulesOnDrive(stateDir: state, id: drive)) ?? []
        }.value
    }

    func location(of drive: String) -> String? { driveLocation(stateDir: stateDirectory, id: drive) }

    /// Asks for the folder of a rule here, or on `drive`.
    func pickFolder(on drive: String? = nil, from current: String = "") -> String? {
        let home = FileManager.default.homeDirectoryForCurrentUser
        var start = current.isEmpty ? home : URL(fileURLWithPath: current)
        if let drive {
            guard let top = location(of: drive) else { return nil }
            start = URL(fileURLWithPath: top)
        }
        return chooseFolder(startingAt: start, prompt: "Sync this folder")?.path
    }

    func forget(_ device: DeviceSummary) {
        close()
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

    // MARK: Duplicates and old copies

    func removeDuplicates(_ paths: [String], in folder: String, alsoOn rules: [RuleSummary]) {
        let state = stateDirectory
        duplicateChoices = [:]
        perform {
            _ = try removeDuplicateFiles(root: folder, stateDir: state, paths: paths,
                                         alsoOn: rules.map(\.id))
        } then: {
            self.copiesChanged += 1
            let noun = paths.count == 1 ? "copy" : "copies"
            self.tell("Moved \(paths.count) \(noun) to SyncFlow’s trash on this Mac",
                      "Get them back in this folder, under Deleted."
                          + (rules.isEmpty ? "" : " They leave the other devices at the next sync."))
        }
    }

    func oldFiles(in folder: String, replaced: Bool) async -> [TrashedFile] {
        let state = stateDirectory
        return await Task.detached {
            (try? replaced ? replacedFiles(root: folder, stateDir: state)
                : recentlyDeleted(root: folder, stateDir: state)) ?? []
        }.value
    }

    func restore(_ file: TrashedFile, in folder: String, replaced: Bool) {
        let state = stateDirectory
        perform {
            _ = replaced ? try restoreVersion(root: folder, stateDir: state, id: file.id)
                : try restoreDeleted(root: folder, stateDir: state, id: file.id)
        } then: { self.copiesChanged += 1 }
    }

    func deleteForGood(_ file: TrashedFile, in folder: String, replaced: Bool) {
        let state = stateDirectory
        perform {
            try deleteOldCopy(root: folder, stateDir: state, id: file.id, replaced: replaced)
        } then: { self.copiesChanged += 1 }
    }

    func retired() async -> [RetiredFolder] {
        let state = stateDirectory
        return await Task.detached { (try? retiredFolders(stateDir: state)) ?? [] }.value
    }

    func deleteCopies(deleted: Bool, replaced: Bool) {
        close()
        let state = stateDirectory
        Task {
            do {
                let freed = try await background {
                    try deleteOldCopies(stateDir: state, deleted: deleted, replaced: replaced)
                }
                copiesChanged += 1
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
        let state = stateDirectory
        Task {
            do {
                let frees = try await background {
                    try limitWouldFree(stateDir: state, limit: limit)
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

    /// The rules, the devices and all files stay as they are.
    func resetSettings(_ updates: UpdateChecker) {
        close()
        preferences.reset()
        theme = preferences.theme
        vibrate = preferences.vibrate
        usbPhones = preferences.usbPhones
        mirrorDeletes = preferences.mirrorDeletes
        safetyMinutes = preferences.safetyMinutes
        ignored = preferences.ignored
        deviceName = preferences.deviceName
        // Turning it on restarts the server, which would cut off a device that is syncing.
        if !reachable { reachable = preferences.reachable }
        updates.checkEnabled = true
        if copies?.limit != nil { applyLimit(nil) }
    }

    func applyLimit(_ limit: UInt64?) {
        close()
        let state = stateDirectory
        perform { try limitOldCopies(stateDir: state, limit: limit) } then: { self.copiesChanged += 1 }
    }

    /// Settles a file with two versions; the other devices follow at the next sync.
    func settle(_ versions: TwoVersions, of rule: RuleSummary, keep: KeepVersion) {
        let (state, ignoring) = (stateDirectory, preferences.ignored)
        Task {
            do {
                let seen = try await background {
                    _ = try settleVersions(root: rule.folder, stateDir: state,
                                           copy: versions.copy.path, keep: keep)
                    return try rulesOverview(stateDir: state, ignored: ignoring)
                }
                overview = seen
                copiesChanged += 1
                if seen.rules.first(where: { $0.id == rule.id })?.conflicts.isEmpty ?? true { close() }
                syncWhenQuiet()
            } catch {
                tell(error)
            }
        }
    }
}

/// This Mac's IPv4 addresses, those of Wi-Fi and Ethernet first. Unlike `Host`, it does not ask
/// the network for their names, which can take seconds.
func networkAddresses() -> [String] {
    var first: UnsafeMutablePointer<ifaddrs>?
    guard getifaddrs(&first) == 0 else { return [] }
    defer { freeifaddrs(first) }
    var found: [(name: String, address: String)] = []
    for entry in sequence(first: first, next: { $0?.pointee.ifa_next }) {
        guard let entry = entry?.pointee, let address = entry.ifa_addr,
              address.pointee.sa_family == UInt8(AF_INET),
              entry.ifa_flags & UInt32(IFF_UP) != 0 else { continue }
        var text = [CChar](repeating: 0, count: Int(NI_MAXHOST))
        guard getnameinfo(address, socklen_t(address.pointee.sa_len), &text,
                          socklen_t(text.count), nil, 0, NI_NUMERICHOST) == 0 else { continue }
        found.append((String(cString: entry.ifa_name), String(cString: text)))
    }
    let wired = found.filter { $0.name.hasPrefix("en") }
    return (wired + found.filter { !$0.name.hasPrefix("en") }).map(\.address)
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
