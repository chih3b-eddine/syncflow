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
            if case .preview = model.sheet { model.close() }
        }
        .task {
            NSApp.applicationIconImage = Logo.dockIcon
            model.start()
            await updates.checkIfNeeded()
        }
    }
}

/// Picks the palette matching the current colour scheme.
private struct ThemedRoot<Content: View>: View {
    @Environment(\.colorScheme) private var scheme
    @ViewBuilder let content: () -> Content

    var body: some View {
        let palette = scheme == .dark ? Palette.dark : Palette.light
        content()
            .environment(\.palette, palette)
            .foregroundColor(palette.text)
    }
}

private struct ShellContent: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette

    var body: some View {
        ZStack {
            MovingBackground()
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
            .animation(.easeOut(duration: 0.22), value: model.screen)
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
            Image(nsImage: Logo.image)
                .resizable()
                .frame(width: 40, height: 40)
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                .accessibilityLabel("SyncFlow")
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

/// The tabs, with a highlight that slides to the selected one.
private struct Dock: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette
    @Namespace private var highlight

    var body: some View {
        HStack(spacing: 12) {
            tab(.devices, "Devices", "laptopcomputer.and.iphone")
            tab(.files, "Files", "folder")
            tab(.clean, "Clean", "square.on.square")
            tab(.stats, "Stats", "chart.bar")
            tab(.settings, "Settings", "gearshape")
        }
        .padding(.horizontal, 16)
        .frame(height: 72)
        .glass(36, fill: palette.sheet)
        .animation(.spring(response: 0.35, dampingFraction: 0.7), value: model.screen)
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
            .frame(width: 70, height: 54)
            .background {
                if selected {
                    RoundedRectangle(cornerRadius: 26, style: .continuous)
                        .fill(Brand.bright)
                        .opacity(0.34)
                        .matchedGeometryEffect(id: "tab", in: highlight)
                }
            }
        }
        .buttonStyle(Bounce(corner: 26))
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}
