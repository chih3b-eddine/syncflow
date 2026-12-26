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
        .task {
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
            VStack {
                Spacer()
                Dock()
            }
            SheetHost()
        }
    }

    private var header: some View {
        HStack {
            VStack(alignment: .leading, spacing: 2) {
                Text(model.screen.rawValue)
                    .font(.system(size: 30, weight: .bold))
                Note(subtitle)
            }
            Spacer()
            RoundButton(symbol: "slider.horizontal.3", label: "Settings") {
                model.screen = .settings
            }
        }
        .padding(.horizontal, 24)
        .padding(.top, 18)
        .padding(.bottom, 10)
    }

    private var subtitle: String {
        switch model.screen {
        case .home:
            let devices = model.overview?.devices.count ?? 0
            return "\(count(devices + 1, "device")) · \(model.connected.count) connected"
        case .files: return "On this Mac, with where each item is synced"
        case .clean: return "Identical files in your sync folder"
        case .stats: return "Your sync folder"
        case .settings: return "This Mac"
        }
    }

    @ViewBuilder
    private var screen: some View {
        switch model.screen {
        case .home: HomeView()
        case .files: FilesView()
        case .clean: CleanView()
        case .stats: StatsView()
        case .settings: SettingsView()
        }
    }
}

private struct Dock: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.palette) private var palette

    var body: some View {
        HStack(spacing: 18) {
            tab(.home, "Home", "house")
            tab(.files, "Files", "folder")
            Button {
                model.sheet = .add
            } label: {
                Image(systemName: "plus")
                    .font(.system(size: 22, weight: .semibold))
                    .foregroundColor(.white)
                    .frame(width: 56, height: 56)
                    .background(palette.accent, in: Circle())
            }
            .buttonStyle(Bounce())
            .help("Add a device")
            .accessibilityLabel("Add a device")
            tab(.clean, "Clean", "square.on.square")
            tab(.stats, "Stats", "chart.bar")
        }
        .padding(.horizontal, 20)
        .frame(height: 72)
        .glass(36, fill: palette.sheet)
        .padding(.bottom, 16)
    }

    private func tab(_ screen: Screen, _ name: String, _ symbol: String) -> some View {
        let selected = model.screen == screen
        return Button {
            model.screen = screen
        } label: {
            VStack(spacing: 3) {
                Image(systemName: symbol).font(.system(size: 18))
                Text(name).font(.system(size: 11, weight: .semibold))
            }
            .foregroundColor(selected ? palette.text : palette.mute)
            .frame(width: 66, height: 52)
            .glass(26, fill: selected ? nil : Color.clear)
        }
        .buttonStyle(Bounce())
    }
}
