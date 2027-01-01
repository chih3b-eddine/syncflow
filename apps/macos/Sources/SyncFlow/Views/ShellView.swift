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
            VStack(spacing: 0) {
                Spacer()
                // A bar from one edge of the window to the other, over the lists.
                VStack(spacing: 2) {
                    palette.line.frame(height: 1)
                    Dock().padding(.top, 6)
                    Text("SyncFlow · v\(SyncFlowVersion.current)")
                        .font(.system(size: 10))
                        .foregroundColor(palette.mute)
                        .padding(.bottom, 4)
                }
                .frame(maxWidth: .infinity)
                .background(palette.background)
            }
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
        HStack(spacing: 8) {
            VStack(alignment: .leading, spacing: 1) {
                Text(model.screen.rawValue)
                    .font(.system(size: 20, weight: .bold))
                Note(subtitle)
            }
            Spacer()
            if model.screen != .settings { refresh }
            if model.screen == .devices || model.screen == .rules {
                let adds = model.screen == .rules ? "New rule" : "Add a device"
                Button {
                    if model.screen == .rules { model.newRule() } else { model.sheet = .add }
                } label: {
                    HStack(spacing: 6) {
                        Image(systemName: "plus")
                        Text(adds)
                    }
                    .font(.system(size: 12.5, weight: .semibold))
                    .foregroundColor(.white)
                    .padding(.horizontal, 12)
                    .frame(height: 30)
                    .background(Brand.button, in: Corner.shape)
                }
                .buttonStyle(Bounce())
                .help(adds)
            }
        }
        .padding(.horizontal, 16)
        .padding(.top, 6)
        .padding(.bottom, 10)
    }

    private var refresh: some View {
        Button { model.refreshNow() } label: {
            ZStack {
                if model.refreshing {
                    InfinitySpinner(width: 20)
                } else {
                    Image(systemName: "arrow.clockwise")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundColor(palette.text)
                }
            }
            .frame(width: 30, height: 30)
            .glass()
        }
        .buttonStyle(Bounce())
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
    private let tabWidth: CGFloat = 74
    private let gap: CGFloat = 4
    private let edge: CGFloat = 4

    var body: some View {
        let selected = Dock.tabs.firstIndex { $0.screen == model.screen } ?? 0
        let count = Dock.tabs.count
        let width = 2 * edge + CGFloat(count) * tabWidth + CGFloat(count - 1) * gap
        ZStack(alignment: .leading) {
            LiquidPill(position: dragged ?? CGFloat(selected), count: count,
                       slot: tabWidth + gap, inset: edge, lifted: dragged != nil) {
                RoundedRectangle(cornerRadius: 6, style: .continuous)
                    .fill(Brand.bright)
                    .opacity(dragged == nil ? 0.34 : 0.55)
            }
            .frame(width: width, height: 40)
            HStack(spacing: gap) {
                ForEach(Dock.tabs, id: \.screen) { tab($0.screen, $0.name, $0.symbol) }
            }
            .padding(.horizontal, edge)
        }
        .frame(height: 48)
        // The bounce must not leave the dock.
        .clipShape(Corner.shape)
        .glass(fill: palette.sheet)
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
            VStack(spacing: 1) {
                Image(systemName: symbol).font(.system(size: 14))
                Text(name).font(.system(size: 10, weight: .semibold))
            }
            .foregroundColor(selected ? palette.text : palette.mute)
            .frame(width: tabWidth, height: 40)
            .overlay(alignment: .top) {
                if screen == .rules && asking > 0 {
                    Text("\(asking)")
                        .font(.system(size: 9, weight: .bold))
                        .foregroundColor(.white)
                        .frame(minWidth: 13, minHeight: 13)
                        .background(Color(hex: 0xC41D5F), in: RoundedRectangle(cornerRadius: 3))
                        .offset(x: 14, y: 2)
                        .accessibilityLabel("\(asking) waiting for your answer")
                }
            }
        }
        .buttonStyle(Bounce(corner: 26))
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}
