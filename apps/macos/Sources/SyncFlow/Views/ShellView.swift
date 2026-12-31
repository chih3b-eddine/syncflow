import AppKit
import SwiftUI

/// The header, the current screen, the floating dock and the sheets.
struct ShellView: View {
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var updates: UpdateChecker

    var body: some View {
        ThemedRoot {
            ShellContent()
        }
        .frame(minWidth: 900, minHeight: 640)
        .preferredColorScheme(model.theme.colorScheme)
        .environment(\.buzz, model.vibrate)
        .onDisappear {
            // A song must not keep playing in a closed window.
            switch model.sheet {
            case .preview, .deletedPreview: model.close()
            default: break
            }
        }
        .task {
            if !hasSystemIcon { NSApp.applicationIconImage = Logo.dockIcon }
            model.start()
            await updates.checkIfNeeded()
        }
    }
}

/// From macOS 26 on, the system draws the app's icon in the style the user chose.
/// An app built with an older Xcode can be told that macOS 26 is 16.
private var hasSystemIcon: Bool {
    guard #available(macOS 16, *) else { return false }
    return Bundle.main.bundleIdentifier != nil
}

/// Picks the palette matching the current colour scheme.
private struct ThemedRoot<Content: View>: View {
    @Environment(\.colorScheme) private var scheme
    @ViewBuilder let content: () -> Content

    var body: some View {
        let palette = scheme == .dark ? Palette.dark : Palette.light
        content()
            .environment(\.palette, palette)
            .background(TitleBarColor(color: NSColor(palette.background)))
            .foregroundColor(palette.text)
    }
}

/// Paints the title bar like the window below it; the system's own is grey.
private struct TitleBarColor: NSViewRepresentable {
    let color: NSColor

    func makeNSView(context: Context) -> NSView { NSView() }

    func updateNSView(_ view: NSView, context: Context) {
        // The view joins its window only after this update.
        DispatchQueue.main.async {
            view.window?.titlebarAppearsTransparent = true
            view.window?.backgroundColor = color
        }
    }
}

private struct ShellContent: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette
    /// Where each rule's card is, for opening one out of it.
    @State private var cards: [String: CGRect] = [:]

    var body: some View {
        ZStack {
            palette.background.ignoresSafeArea()
            VStack(spacing: 0) {
                header
                screen
                    .id(model.screen)
                    .transition(.asymmetric(
                        insertion: .opacity.combined(with: .offset(y: 16)),
                        removal: .opacity))
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            }
            .animation(Motion.spring(0.25), value: model.screen)
            VStack(spacing: 4) {
                Spacer()
                Dock()
                Text("SyncFlow · v\(SyncFlowVersion.current)")
                    .font(.system(size: 11))
                    .foregroundColor(palette.mute)
            }
            .padding(.bottom, 6)
            if let rule = model.browsed {
                BrowseView(rule: rule, card: cards[rule.id])
                    .id(rule.id)
            }
            SheetHost()
        }
        .coordinateSpace(name: CardFrames.space)
        .onPreferenceChange(CardFrames.self) { cards = $0 }
    }

    private var header: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(model.screen.rawValue)
                    .font(.system(size: 30, weight: .bold))
                Note(subtitle)
            }
            Spacer()
            if model.screen != .settings { refresh }
            if model.screen == .devices || model.screen == .rules {
                let adds = model.screen == .rules ? "New rule" : "Add a device"
                Button {
                    if model.screen == .rules { model.newRule() } else { model.sheet = .add }
                } label: {
                    Image(systemName: "plus")
                        .font(.system(size: 20, weight: .semibold))
                        .foregroundColor(.white)
                        .frame(width: 46, height: 46)
                        .background(Brand.button, in: Circle())
                }
                .buttonStyle(Bounce(corner: 23))
                .help(adds)
                .accessibilityLabel(adds)
            }
        }
        .padding(.horizontal, 24)
        .padding(.top, 18)
        .padding(.bottom, 10)
    }

    private var refresh: some View {
        Button { model.refreshNow() } label: {
            ZStack {
                if model.refreshing {
                    InfinitySpinner(width: 26)
                } else {
                    Image(systemName: "arrow.clockwise")
                        .font(.system(size: 17, weight: .semibold))
                        .foregroundColor(palette.text)
                }
            }
            .frame(width: 46, height: 46)
            .glass(23)
        }
        .buttonStyle(Bounce(corner: 23))
        .keyboardShortcut("r")
        .disabled(model.refreshing)
        .help("Look for changes on all devices now (⌘R)")
        .accessibilityLabel(model.refreshing ? "Refreshing" : "Refresh")
    }

    private var subtitle: String {
        switch model.screen {
        case .devices:
            let devices = model.overview?.devices.count ?? 0
            return "\(count(devices + 1, "device")) · \(model.connected.count) connected"
        case .rules: return "\(count(model.overview?.rules.count ?? 0, "rule")) on this Mac"
        case .stats: return "What the rules’ folders hold on each device"
        case .settings: return "This Mac"
        }
    }

    @ViewBuilder
    private var screen: some View {
        switch model.screen {
        case .rules: RulesView()
        case .devices: DevicesView()
        case .stats: StatsView()
        case .settings: SettingsView()
        }
    }
}

/// The tabs, with a highlight that slides to the selected one, or can be
/// dragged there.
private struct Dock: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette
    @State private var dragged: CGFloat?

    private struct Tab {
        let screen: Screen
        let name: String
        let symbol: String
    }

    private static let tabs = [
        Tab(screen: .rules, name: "Rules", symbol: "arrow.left.arrow.right"),
        Tab(screen: .devices, name: "Devices", symbol: "laptopcomputer.and.iphone"),
        Tab(screen: .stats, name: "Stats", symbol: "chart.bar"),
        Tab(screen: .settings, name: "Settings", symbol: "gearshape")
    ]
    private let tabWidth: CGFloat = 70
    private let gap: CGFloat = 12
    private let edge: CGFloat = 16

    var body: some View {
        let selected = Dock.tabs.firstIndex { $0.screen == model.screen } ?? 0
        let count = Dock.tabs.count
        let width = 2 * edge + CGFloat(count) * tabWidth + CGFloat(count - 1) * gap
        ZStack(alignment: .leading) {
            LiquidPill(position: dragged ?? CGFloat(selected), count: count,
                       slot: tabWidth + gap, inset: edge, lifted: dragged != nil) {
                RoundedRectangle(cornerRadius: 26, style: .continuous)
                    .fill(Brand.bright)
                    .opacity(dragged == nil ? 0.34 : 0.55)
            }
            .frame(width: width, height: 54)
            HStack(spacing: gap) {
                ForEach(Dock.tabs, id: \.screen) { tab($0.screen, $0.name, $0.symbol) }
            }
            .padding(.horizontal, edge)
        }
        .frame(height: 72)
        // The bounce must not leave the dock.
        .clipShape(RoundedRectangle(cornerRadius: 36, style: .continuous))
        .glass(36, fill: palette.sheet)
        .highPriorityGesture(DragGesture(minimumDistance: 6)
            .onChanged { value in
                let slot = (value.location.x - edge - tabWidth / 2) / (tabWidth + gap)
                dragged = min(max(slot, 0), CGFloat(Dock.tabs.count - 1))
            }
            .onEnded { _ in
                withAnimation(Motion.spring(0.42)) {
                    if let dragged { model.show(Dock.tabs[Int(dragged.rounded())].screen) }
                    dragged = nil
                }
            })
        .fixedSize()
    }

    /// Rules that wait for an answer.
    private var asking: Int {
        model.overview?.rules.filter { $0.needsAnswer || model.approvals[$0.id] != nil }.count ?? 0
    }

    private func tab(_ screen: Screen, _ name: String, _ symbol: String) -> some View {
        let selected = model.screen == screen
        return Button {
            model.show(screen)
        } label: {
            VStack(spacing: 3) {
                Image(systemName: symbol).font(.system(size: 18))
                Text(name).font(.system(size: 11, weight: .semibold))
            }
            .foregroundColor(selected ? palette.text : palette.mute)
            .frame(width: tabWidth, height: 54)
            .overlay(alignment: .top) {
                if screen == .rules && asking > 0 {
                    Text("\(asking)")
                        .font(.system(size: 10, weight: .bold))
                        .foregroundColor(.white)
                        .frame(minWidth: 16, minHeight: 16)
                        .background(Color(hex: 0xC41D5F), in: Capsule())
                        .offset(x: 14, y: 4)
                        .accessibilityLabel("\(asking) waiting for your answer")
                }
            }
        }
        .buttonStyle(Bounce(corner: 26))
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}
