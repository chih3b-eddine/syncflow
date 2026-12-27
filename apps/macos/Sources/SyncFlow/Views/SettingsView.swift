import SwiftUI

struct SettingsView: View {
    @EnvironmentObject private var model: AppModel
    @EnvironmentObject private var updates: UpdateChecker
    @Environment(\.palette) private var palette
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        ScreenScroll {
            LazyVGrid(columns: cardColumns, spacing: 16) {
                appearance
                backgroundCard
                animationCard
                syncing
                storage
            }
        }
    }

    private var appearance: some View {
        GlassCard {
            Heading("Appearance")
            DragSegments(titles: ThemeChoice.allCases.map(\.title),
                         selected: ThemeChoice.allCases.firstIndex(of: model.theme) ?? 0) {
                model.theme = ThemeChoice.allCases[$0]
            }
            Note("Click, or drag the highlight.")
            Note("Device name")
            Field(placeholder: "Name other devices see", text: $model.deviceName)
            SwitchRow(title: "Vibrate on tap", help: "Felt on a Force Touch trackpad",
                      isOn: $model.vibrate)
        }
    }

    private var backgroundCard: some View {
        GlassCard(index: 1) {
            let dark = scheme == .dark
            let colors = Look.colors(dark: dark)
            let chosen = model.look.colorIndex(dark: dark)
            Heading("Background")
            FlowLayout {
                ForEach(BackgroundStyle.allCases) { style in
                    ToolChip(title: style.title, selected: model.look.style == style) {
                        model.look.style = style
                    }
                }
            }
            Note(model.look.style.help)
            Note("Colour: \(colors[chosen].name) (saved separately for light and dark)")
            FlowLayout {
                ForEach(colors.indices, id: \.self) { index in
                    Button {
                        if dark {
                            model.look.darkColor = index
                        } else {
                            model.look.lightColor = index
                        }
                    } label: {
                        Circle()
                            .fill(Color(hex: colors[index].hex))
                            .frame(width: 30, height: 30)
                            .padding(3)
                            .overlay(Circle().strokeBorder(
                                index == chosen ? palette.accentText : palette.line,
                                lineWidth: index == chosen ? 2 : 1))
                    }
                    .buttonStyle(Bounce(corner: 18))
                    .help(colors[index].name)
                    .accessibilityLabel(colors[index].name)
                }
            }
            if model.look.style != .simple {
                Note("Shapes")
                FlowLayout {
                    ForEach(ShapeKind.allCases) { shape in
                        ToolChip(title: shape.title, selected: model.look.shape == shape) {
                            model.look.shape = shape
                        }
                    }
                }
            }
        }
    }

    private var animationCard: some View {
        GlassCard(index: 2) {
            Heading("Animation")
            SwitchRow(title: "Animations", help: "Off also stops the background",
                      isOn: $model.motion.on)
            Note("Speed: \(String(format: "%g", model.motion.rate))×")
            Slider(value: whole(\.speed), in: 50...200, step: 25)
                .tint(palette.accent)
                .accessibilityLabel("Animation speed")
            Note("Press scaling: "
                + (model.motion.shrink == 0 ? "Off" : "\(model.motion.shrink)% smaller"))
            Slider(value: whole(\.shrink), in: 0...12, step: 2)
                .tint(palette.accent)
                .accessibilityLabel("Press scaling")
            Note("Easing")
            FlowLayout {
                ForEach(MotionEasing.allCases) { easing in
                    ToolChip(title: easing.title, selected: model.motion.easing == easing) {
                        model.motion.easing = easing
                    }
                }
            }
            MotionPreview()
        }
    }

    private func whole(_ setting: WritableKeyPath<Motion, Int>) -> Binding<Double> {
        Binding(get: { Double(model.motion[keyPath: setting]) },
                set: { model.motion[keyPath: setting] = Int($0.rounded()) })
    }

    private var syncing: some View {
        GlassCard(index: 3) {
            Heading("Syncing")
            SwitchRow(title: "Reachable while open", help: "Other devices can start a sync",
                      isOn: $model.reachable)
            SwitchRow(title: "Daily SSD sync", help: "While SyncFlow runs, if plugged in",
                      isOn: $model.dailyDriveSync)
            SwitchRow(title: "Check for updates", help: "Once a day", isOn: $updates.checkEnabled)
            fact("Encryption", "Set up by the pairing code", "Always on")
            fact("Deletions", "You approve them at each sync", "Always ask")
        }
    }

    private var storage: some View {
        GlassCard(index: 4) {
            Heading("Storage and app")
            Note("Ignored files, for example *.tmp, *.part")
            Field(placeholder: "Nothing is ignored", text: $model.ignored)
            ItemRow(action: { model.showDeleted() }) {
                Text("Recently deleted")
                Spacer()
                Note("Kept 30 days", color: palette.accentText)
            }
            ItemRow(action: { model.lookForUpdate(updates) }) {
                Text("Check for updates now")
                Spacer()
                if model.checkingUpdate {
                    InfinitySpinner(width: 36)
                } else {
                    Note("v\(SyncFlowVersion.current)")
                }
            }
            if let update = updates.availableUpdate {
                Link("Get version \(update.version)", destination: update.releaseURL)
                    .foregroundColor(palette.accentText)
            }
        }
    }

    private func fact(_ title: String, _ help: String, _ value: String) -> some View {
        HStack {
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                Note(help)
            }
            Spacer()
            Chip(value)
        }
    }
}

/// Cards flying in, a pop-up and a bounce, so the settings can be felt.
private struct MotionPreview: View {
    @EnvironmentObject private var model: AppModel
    @Environment(\.motion) private var motion
    @State private var runs = 0
    @State private var taps = 0
    @State private var bouncing = false

    var body: some View {
        Note("Preview with your settings")
        ForEach(0..<3, id: \.self) { index in
            MiniCard(index: index).id("\(runs)-\(index)")
        }
        FlowLayout {
            ToolChip(title: "Card flow") { runs += 1 }
            ToolChip(title: "Pop-up") { model.sheet = .demo }
            ToolChip(title: "Bounce") { bounce() }
        }
        PillButton(title: "Press me", wide: true) { bounce() }
            .modifier(PressFlash(pressed: bouncing, corner: 22, scale: motion.pressScale))
        PillButton(title: "Reset to default", primary: false, wide: true) {
            model.motion = Motion()
        }
    }

    private func bounce() {
        taps += 1
        let tap = taps
        bouncing = true
        DispatchQueue.main.asyncAfter(deadline: .now() + motion.seconds(0.16)) {
            if tap == taps { bouncing = false }
        }
    }
}

private struct MiniCard: View {
    @Environment(\.palette) var palette
    @Environment(\.motion) var motion
    let index: Int
    @State var arrived = false

    var body: some View {
        HStack(spacing: 10) {
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .fill(Brand.button)
                .frame(width: 30, height: 30)
            VStack(alignment: .leading, spacing: 6) {
                Capsule().fill(palette.line).frame(width: 150, height: 7)
                Capsule().fill(palette.line).frame(width: 90, height: 7)
            }
            Spacer()
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .glass(18)
        .opacity(arrived ? 1 : 0)
        .offset(y: arrived ? 0 : 34)
        .scaleEffect(arrived ? 1 : 0.9)
        .onAppear {
            let delay = motion.seconds(0.09 * Double(index))
            withAnimation(motion.animation(0.55)?.delay(delay)) { arrived = true }
        }
    }
}
