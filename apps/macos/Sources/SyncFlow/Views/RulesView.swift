import SwiftUI
import SyncFlowEngine

/// Where the rules' cards are in the window, so that one can grow out of its place.
struct CardFrames: PreferenceKey {
    static let space = "shell"
    static let defaultValue: [String: CGRect] = [:]

    static func reduce(value: inout [String: CGRect], nextValue: () -> [String: CGRect]) {
        value.merge(nextValue()) { $1 }
    }
}

struct RulesView: View {
    @EnvironmentObject private var model: AppModel

    var body: some View {
        let all = model.overview?.rules ?? []
        let shown = all.filter { model.deviceFilter == nil || $0.device == model.deviceFilter }
        // What waits for an answer comes first.
        let rules = shown.filter(\.needsAnswer) + shown.filter { !$0.needsAnswer }

        ScreenScroll {
            if !all.isEmpty { tools(all) }
            CompactGrid {
                ForEach(Array(rules.enumerated()), id: \.element.id) { index, rule in
                    RuleCard(rule: rule, index: index)
                        .background(GeometryReader { area in
                            Color.clear.preference(
                                key: CardFrames.self,
                                value: [rule.id: area.frame(in: .named(CardFrames.space))])
                        })
                }
                if let overview = model.overview, overview.rules.isEmpty { first(overview) }
            }
        }
    }

    private func first(_ overview: Overview) -> some View {
        GlassCard {
            if overview.devices.isEmpty {
                Heading("Add your first device")
                Note("Pair your phone or another computer, or add an SSD. "
                    + "Then choose which folders are kept in sync.")
                PillButton(title: "Add a device", wide: true) { model.sheet = .add }
            } else {
                Heading("Add your first rule")
                Note("Choose two folders to keep in sync.")
                PillButton(title: "New rule", wide: true) { model.newRule() }
            }
        }
    }

    private func tools(_ rules: [RuleSummary]) -> some View {
        let devices = (model.overview?.devices ?? []).filter { device in
            rules.contains { $0.device == device.id }
        }
        return HStack(alignment: .top) {
            FlowLayout(spacing: 6) {
                ToolChip(title: "All", selected: model.deviceFilter == nil) {
                    model.deviceFilter = nil
                }
                ForEach(devices) { device in
                    ToolChip(title: device.name, selected: model.deviceFilter == device.id) {
                        model.deviceFilter = device.id
                    }
                }
            }
            Spacer()
            if model.ready.count > 1 {
                ToolChip(title: "Sync all", symbol: "arrow.triangle.2.circlepath") {
                    model.syncAll()
                }
                .disabled(model.running != nil)
            }
        }
    }
}

/// What a rule is doing or waiting for, in words.
@MainActor
func ruleStatus(_ rule: RuleSummary, _ model: AppModel,
                _ palette: Palette) -> (text: String, color: Color) {
    if let running = model.running, running.ruleId == rule.id {
        return (running.progress == nil ? "Comparing folders" : "Copying files", palette.accentText)
    }
    switch rule.state {
    case .asked: return ("Wants your answer", palette.warn)
    case .waiting: return ("Waiting for you to accept on \(rule.deviceName)", palette.warn)
    case .declined: return ("Declined on \(rule.deviceName)", palette.bad)
    case .ready: break
    }
    if !rule.problem.isEmpty { return (rule.problem, palette.bad) }
    if let change = rule.change {
        return change.askHere ? ("Wants to become a mirror", palette.warn)
            : ("Becomes a mirror once you accept on \(rule.deviceName)", palette.warn)
    }
    if model.paused.contains(rule.id) { return ("Paused", palette.warn) }
    if let approval = model.approvals[rule.id] {
        return ("\(count(approval.pending.count, "deletion")) to approve", palette.warn)
    }
    if rule.syncedAt.isEmpty { return ("Never synced", palette.warn) }
    let waiting = model.waiting(rule)
    if waiting > 0 { return ("\(count(waiting, "change")) to sync", palette.warn) }
    return ("Synced", palette.ok)
}

/// Sync, Pause, Review, or why none is possible.
struct RuleAction: View {
    @EnvironmentObject private var model: AppModel
    let rule: RuleSummary

    private var asks: Bool { rule.needsAnswer || model.approvals[rule.id] != nil }

    var body: some View {
        if model.running?.ruleId == rule.id {
            PillButton(title: "Pause", primary: false,
                       symbol: "arrow.triangle.2.circlepath", spinning: true) { model.pauseSync() }
        } else if rule.state == .declined {
            PillButton(title: "Remove", primary: false) { model.removeRule(rule.id) }
        } else if asks {
            PillButton(title: "Review") { model.act(on: rule) }
                .disabled(model.running != nil)
        } else if rule.state == .ready {
            if !model.connected.contains(rule.device) {
                Chip(rule.kind == .drive ? "Plug in to sync" : "Not reachable")
            } else {
                PillButton(title: model.paused.contains(rule.id) ? "Resume" : "Sync",
                           symbol: "arrow.triangle.2.circlepath") { model.act(on: rule) }
                    .disabled(model.running != nil || !rule.problem.isEmpty)
            }
        }
    }
}

private struct RuleCard: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette
    let rule: RuleSummary
    let index: Int

    private var note: String {
        switch rule.state {
        case .asked: return "Added on \(rule.deviceName). Nothing is copied yet."
        case .waiting, .declined: return "Nothing is copied yet."
        case .ready: return "Last sync: \(ago(rule.syncedAt))"
        }
    }

    var body: some View {
        let status = ruleStatus(rule, model, palette)
        let running = model.running?.ruleId == rule.id ? model.running : nil
        // A short status sits in the title row; a long one gets the line below.
        let short = status.text.count <= 24
        GlassCard(index: index) {
            HStack(spacing: 8) {
                Heading(rule.name).lineLimit(1)
                if rule.automatic { Chip("Automatic") }
                Spacer(minLength: 0)
                if short { Chip(status.text, color: status.color) }
                if rule.state == .ready || rule.state == .waiting {
                    RoundButton(symbol: "ellipsis", label: "Edit \(rule.name)", filled: false,
                                size: 26) {
                        model.edit(rule)
                    }
                    .disabled(running != nil)
                }
            }
            .frame(minHeight: 26)
            RouteView(route: Route(rule, platform: platform), compact: true, moving: running != nil)
            if let progress = running?.progress { Bar(fraction: progress) }
            RowLine()
            HStack(spacing: 8) {
                VStack(alignment: .leading, spacing: 1) {
                    if !short { Note(status.text, color: status.color) }
                    Note(note).lineLimit(1)
                }
                Spacer(minLength: 0)
                if rule.state != .waiting {
                    if rule.state == .ready && rule.problem.isEmpty {
                        PillButton(title: "Browse", primary: false, symbol: "folder") {
                            model.browse(rule)
                        }
                        .accessibilityLabel("Browse \(rule.name)")
                    }
                    RuleAction(rule: rule)
                }
            }
            .frame(minHeight: 30)
            if !rule.conflicts.isEmpty {
                ItemRow(action: { model.sheet = .conflicts(rule: rule.id) }) {
                    Text(rule.conflicts.count == 1 ? "1 file has two versions"
                        : "\(count(rule.conflicts.count, "file")) have two versions")
                    Spacer()
                    Note("Choose", color: palette.accentText)
                }
            }
        }
        .overlay {
            if rule.needsAnswer {
                Corner.shape
                    .strokeBorder(palette.warn, lineWidth: 1)
                    .allowsHitTesting(false)
            }
        }
    }

    private var platform: String {
        model.overview?.devices.first { $0.id == rule.device }?.platform ?? ""
    }
}

/// The two ends of a rule, and how files go between them.
struct Route {
    let mode: SyncMode
    let source: Side
    let here: String
    let there: String
    let otherName: String
    let otherSymbol: String

    init(_ rule: RuleSummary, platform: String) {
        self.init(mode: rule.mode, source: rule.source, folder: rule.folder,
                  otherFolder: rule.otherFolder, name: rule.deviceName, kind: rule.kind,
                  platform: platform)
    }

    init(mode: SyncMode, source: Side, folder: String, otherFolder: String, name: String,
         kind: DeviceKind, platform: String) {
        self.mode = mode
        self.source = source
        here = folder.isEmpty ? "No folder chosen yet" : shownPath(folder)
        there = otherFolder.isEmpty
            ? (kind == .drive ? "No folder chosen yet" : "Chosen when it accepts")
            : shownPath(otherFolder)
        otherName = name
        otherSymbol = kind == .drive ? "externaldrive"
            : platform == "android" ? "iphone" : "laptopcomputer"
    }
}

/// The source above the target; both ways, this Mac comes first.
struct RouteView: View {
    @Environment(\.palette) private var palette
    let route: Route
    /// Smaller, with each folder on one line.
    var compact = false
    var moving = false
    var swap: (() -> Void)?

    var body: some View {
        let fromHere = route.mode == .twoWay || route.source == .thisDevice
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 3) {
                place(here: fromHere)
                HStack(spacing: 8) {
                    Wire(mode: route.mode, moving: moving)
                        .scaleEffect(0.42)
                        .frame(width: 22, height: 18)
                    (Text(route.mode.label).foregroundColor(palette.accentText).fontWeight(.semibold)
                        + Text(" · \(route.mode.summary)").foregroundColor(palette.mute))
                        .font(.system(size: 12))
                        .lineLimit(compact ? 1 : nil)
                        .fixedSize(horizontal: false, vertical: true)
                }
                place(here: !fromHere)
            }
            Spacer(minLength: 0)
            if let swap, route.mode != .twoWay {
                RoundButton(symbol: "arrow.up.arrow.down", label: "Swap direction", action: swap)
            }
        }
    }

    private func place(here: Bool) -> some View {
        let folder = here ? route.here : route.there
        return HStack(alignment: .firstTextBaseline, spacing: 8) {
            Image(systemName: here ? "laptopcomputer" : route.otherSymbol)
                .font(.system(size: 12))
                .foregroundColor(palette.mute)
                .frame(width: 22)
            Text(here ? "This Mac" : route.otherName)
                .font(.system(size: 13, weight: .semibold))
                .lineLimit(1)
                .frame(width: 88, alignment: .leading)
            // Paths line up in a fixed-width font.
            Text(folder)
                .font(.system(size: 12, design: .monospaced))
                .foregroundColor(palette.mute)
                .lineLimit(compact ? 1 : 3)
                .truncationMode(.middle)
                .help(folder)
        }
    }
}

/// The arrow between the two ends. Dots run along it while files are copied.
private struct Wire: View {
    @Environment(\.palette) private var palette
    @Environment(\.accessibilityReduceMotion) private var still
    let mode: SyncMode
    let moving: Bool

    var body: some View {
        ZStack {
            Path { path in
                path.move(to: CGPoint(x: 9, y: 5))
                path.addLine(to: CGPoint(x: 9, y: 41))
                path.move(to: CGPoint(x: 4, y: 36))
                path.addLine(to: CGPoint(x: 9, y: 41))
                path.addLine(to: CGPoint(x: 14, y: 36))
                if mode == .twoWay {
                    path.move(to: CGPoint(x: 4, y: 10))
                    path.addLine(to: CGPoint(x: 9, y: 5))
                    path.addLine(to: CGPoint(x: 14, y: 10))
                }
                if mode == .backup {
                    path.move(to: CGPoint(x: 3, y: 45))
                    path.addLine(to: CGPoint(x: 15, y: 45))
                }
            }
            .stroke(style: StrokeStyle(lineWidth: 2, lineCap: .round, lineJoin: .round))
            if moving && !still { dots }
        }
        .foregroundColor(palette.accentText)
        .frame(width: 18, height: 46)
        .accessibilityHidden(true)
    }

    private var dots: some View {
        TimelineView(.animation) { timeline in
            let time = timeline.date.timeIntervalSinceReferenceDate / 1.1
            ForEach(0..<2, id: \.self) { dot in
                let at = (time + Double(dot) / 2).truncatingRemainder(dividingBy: 1)
                let along = mode == .twoWay && dot == 1 ? 1 - at : at
                RoundedRectangle(cornerRadius: 2)
                    .frame(width: 7, height: 7)
                    .position(x: 9, y: 6 + 34 * along)
                    .opacity(min(at, 1 - at) * 6)
            }
        }
    }
}
