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

    var body: some View {
        ZStack {
            palette.background.ignoresSafeArea()
            VStack(spacing: 0) {
                header
                if !model.message.isEmpty {
                    ItemRow(action: { model.message = "" }) {
                        Note(model.message, color: palette.text)
                    }
                    .padding(.horizontal, 24)
                }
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
            SheetHost()
        }
        .task(id: model.message) {
            guard !model.message.isEmpty else { return }
            try? await Task.sleep(nanoseconds: 6_000_000_000)
            if !Task.isCancelled { model.message = "" }
        }
    }

    private var header: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(model.screen.rawValue)
                    .font(.system(size: 30, weight: .bold))
                Note(subtitle)
            }
            Spacer()
            if model.screen == .devices {
                Button {
                    model.sheet = .add
                } label: {
                    Image(systemName: "plus")
                        .font(.system(size: 20, weight: .semibold))
                        .foregroundColor(.white)
                        .frame(width: 46, height: 46)
                        .background(Brand.button, in: Circle())
                }
                .buttonStyle(Bounce(corner: 23))
                .help("Add a device")
                .accessibilityLabel("Add a device")
            }
        }
        .padding(.horizontal, 24)
        .padding(.top, 18)
        .padding(.bottom, 10)
    }

    private var subtitle: String {
        switch model.screen {
        case .devices:
            let devices = model.overview?.devices.count ?? 0
            return "\(count(devices + 1, "device")) · \(model.connected.count) connected"
        case .files: return "On this Mac, with where each item is synced"
        case .clean: return "Identical files in your sync folder"
        case .stats: return "What each device holds"
        case .settings: return "This Mac"
        }
    }

    @ViewBuilder
    private var screen: some View {
        switch model.screen {
        case .devices: DevicesView()
        case .files: FilesView()
        case .clean: CleanView()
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
        Tab(screen: .devices, name: "Devices", symbol: "laptopcomputer.and.iphone"),
        Tab(screen: .files, name: "Files", symbol: "folder"),
        Tab(screen: .clean, name: "Duplicates", symbol: "square.on.square"),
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
        }
        .buttonStyle(Bounce(corner: 26))
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}
