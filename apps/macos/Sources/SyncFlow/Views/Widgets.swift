import AppKit
import SwiftUI

private struct BuzzKey: EnvironmentKey {
    static let defaultValue = true
}

extension EnvironmentValues {
    /// Whether presses tap the trackpad.
    var buzz: Bool {
        get { self[BuzzKey.self] }
        set { self[BuzzKey.self] = newValue }
    }
}

/// A brand-coloured ring around what is pressed, faint under the pointer.
struct Glow: View {
    let corner: CGFloat
    let pressed: Bool
    let hovering: Bool

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: corner, style: .continuous)
        ZStack {
            shape.fill(Brand.bright).opacity(pressed ? 0.22 : 0)
            shape.strokeBorder(Brand.bright, lineWidth: 2)
                .opacity(pressed ? 0.9 : (hovering ? 0.45 : 0))
        }
        .allowsHitTesting(false)
        .animation(.easeOut(duration: 0.12), value: pressed)
        .animation(.easeOut(duration: 0.12), value: hovering)
    }
}

/// The springy shrink, glow and trackpad tap used by every control.
struct Bounce: ButtonStyle {
    var corner: CGFloat = 22

    func makeBody(configuration: Configuration) -> some View {
        Pressed(configuration: configuration, corner: corner)
    }

    private struct Pressed: View {
        @Environment(\.buzz) var buzz
        @Environment(\.isEnabled) var isEnabled
        let configuration: ButtonStyleConfiguration
        let corner: CGFloat
        @State var hovering = false

        var body: some View {
            configuration.label
                .contentShape(Rectangle())
                .overlay(Glow(corner: corner, pressed: configuration.isPressed,
                              hovering: hovering && isEnabled))
                .scaleEffect(configuration.isPressed ? 0.95 : 1)
                .animation(.spring(response: 0.25, dampingFraction: 0.45),
                           value: configuration.isPressed)
                .onHover { hovering = $0 }
                .onChange(of: configuration.isPressed) { pressed in
                    if pressed && buzz {
                        NSHapticFeedbackManager.defaultPerformer
                            .perform(.generic, performanceTime: .now)
                    }
                }
        }
    }
}

struct Note: View {
    @Environment(\.palette) var palette
    let text: String
    var color: Color?

    init(_ text: String, color: Color? = nil) {
        self.text = text
        self.color = color
    }

    var body: some View {
        Text(text)
            .font(.system(size: 13))
            .foregroundColor(color ?? palette.mute)
            .fixedSize(horizontal: false, vertical: true)
    }
}

struct Heading: View {
    @Environment(\.palette) var palette
    let text: String

    init(_ text: String) { self.text = text }

    var body: some View {
        Text(text)
            .font(.system(size: 17, weight: .semibold))
            .foregroundColor(palette.text)
    }
}

/// A card that rises into place, `index` staggering it after the ones before.
struct GlassCard<Content: View>: View {
    var index = 0
    @ViewBuilder let content: () -> Content
    @State var arrived = false
    @State var hovering = false
    @GestureState var pressed = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12, content: content)
            .padding(18)
            .frame(maxWidth: .infinity, alignment: .leading)
            .glass(28)
            .overlay(Glow(corner: 28, pressed: false, hovering: hovering || pressed))
            .opacity(arrived ? 1 : 0)
            .offset(y: arrived ? 0 : 24)
            .scaleEffect(arrived ? (pressed ? 0.99 : 1) : 0.96)
            .animation(.spring(response: 0.3, dampingFraction: 0.6), value: pressed)
            .onHover { hovering = $0 }
            .simultaneousGesture(DragGesture(minimumDistance: 0)
                .updating($pressed) { _, held, _ in held = true })
            .onAppear {
                withAnimation(.spring(response: 0.5, dampingFraction: 0.65)
                    .delay(0.07 * Double(min(index, 6)))) {
                    arrived = true
                }
            }
    }
}

struct IconTile: View {
    @Environment(\.palette) var palette
    let symbol: String

    var body: some View {
        Image(systemName: symbol)
            .font(.system(size: 19))
            .foregroundColor(palette.text)
            .frame(width: 46, height: 46)
            .glass(16)
    }
}

struct RoundButton: View {
    @Environment(\.palette) var palette
    let symbol: String
    let label: String
    var filled = true
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .foregroundColor(palette.text)
                .frame(width: 40, height: 40)
                .glass(20, fill: filled ? nil : Color.clear)
        }
        .buttonStyle(Bounce())
        .help(label)
        .accessibilityLabel(label)
    }
}

struct Chip: View {
    @Environment(\.palette) var palette
    let text: String
    var color: Color?

    init(_ text: String, color: Color? = nil) {
        self.text = text
        self.color = color
    }

    var body: some View {
        Text(text)
            .font(.system(size: 12, weight: .semibold))
            .foregroundColor(color ?? palette.mute)
            .lineLimit(1)
            .padding(.horizontal, 9)
            .padding(.vertical, 3)
            .overlay(Capsule().strokeBorder(palette.line))
    }
}

/// The main action, filled with the accent colour, or a quieter glass one.
struct PillButton: View {
    @Environment(\.palette) var palette
    @Environment(\.isEnabled) var isEnabled
    let title: String
    var primary = true
    var wide = false
    var color: Color?
    var symbol: String?
    var spinning = false
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                if let symbol {
                    Image(systemName: symbol).modifier(Spin(active: spinning))
                }
                Text(title).lineLimit(1)
            }
            .font(.system(size: 14, weight: .semibold))
            .foregroundColor(color ?? (primary ? Color.white : palette.text))
            .padding(.horizontal, 18)
            .frame(minHeight: 40)
            .frame(maxWidth: wide ? .infinity : nil)
            .background(primary ? Brand.button : Brand.none, in: Capsule())
            .glass(22, fill: primary ? Color.clear : nil)
            .opacity(isEnabled ? 1 : 0.5)
        }
        .buttonStyle(Bounce())
    }
}

struct Spin: ViewModifier {
    let active: Bool
    @State var turned = false

    func body(content: Content) -> some View {
        content
            .rotationEffect(.degrees(turned ? 360 : 0))
            .animation(turned ? .linear(duration: 1).repeatForever(autoreverses: false) : .default,
                       value: turned)
            .onAppear { turned = active }
            .onChange(of: active) { turned = $0 }
    }
}

/// A row inside a card or sheet; a button when it has an action.
struct ItemRow<Content: View>: View {
    @Environment(\.palette) var palette
    var action: (() -> Void)?
    /// Folders are tinted to stand apart from files.
    var folder = false
    @ViewBuilder let content: () -> Content

    var body: some View {
        if let action {
            Button(action: action) { row }.buttonStyle(Bounce(corner: 20))
        } else {
            row
        }
    }

    private var row: some View {
        HStack(spacing: 12, content: content)
            .padding(.horizontal, 14)
            .padding(.vertical, 8)
            .frame(maxWidth: .infinity, minHeight: 52, alignment: .leading)
            .glass(20, fill: folder ? palette.accent.opacity(0.22) : nil)
    }
}

/// A small choice: a filter, a sort order, a rule.
struct ToolChip: View {
    @Environment(\.palette) var palette
    let title: String
    var selected = false
    var symbol: String?
    var spinning = false
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 6) {
                if let symbol {
                    Image(systemName: symbol).modifier(Spin(active: spinning))
                }
                Text(title).lineLimit(1)
            }
            .font(.system(size: 13, weight: .semibold))
            .foregroundColor(selected ? Color.white : palette.text)
            .padding(.horizontal, 12)
            .frame(height: 32)
            .background(selected ? Brand.button : Brand.none, in: Capsule())
            .glass(16, fill: selected ? Color.clear : nil)
        }
        .buttonStyle(Bounce(corner: 16))
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// Lays children left to right, wrapping onto new lines.
struct FlowLayout: Layout {
    var spacing: CGFloat = 8

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews,
                      cache: inout ()) -> CGSize {
        arrange(proposal.width ?? .infinity, subviews).size
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews,
                       cache: inout ()) {
        let origins = arrange(bounds.width, subviews).origins
        for (subview, origin) in zip(subviews, origins) {
            subview.place(at: CGPoint(x: bounds.minX + origin.x, y: bounds.minY + origin.y),
                          anchor: .topLeading, proposal: .unspecified)
        }
    }

    private func arrange(_ width: CGFloat,
                         _ subviews: Subviews) -> (size: CGSize, origins: [CGPoint]) {
        var origins: [CGPoint] = []
        var x: CGFloat = 0
        var y: CGFloat = 0
        var line: CGFloat = 0
        var widest: CGFloat = 0
        for subview in subviews {
            let size = subview.sizeThatFits(.unspecified)
            if x > 0 && x + size.width > width {
                x = 0
                y += line + spacing
                line = 0
            }
            origins.append(CGPoint(x: x, y: y))
            widest = max(widest, x + size.width)
            x += size.width + spacing
            line = max(line, size.height)
        }
        return (CGSize(width: widest, height: y + line), origins)
    }
}

struct Bar: View {
    @Environment(\.palette) var palette
    let fraction: Double

    var body: some View {
        GeometryReader { area in
            ZStack(alignment: .leading) {
                Capsule().fill(palette.line)
                Capsule().fill(Brand.bright)
                    .frame(width: area.size.width * min(max(fraction, 0), 1))
            }
        }
        .frame(height: 6)
    }
}

struct SwitchRow: View {
    @Environment(\.palette) var palette
    let title: String
    let help: String
    @Binding var isOn: Bool

    var body: some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).foregroundColor(palette.text)
                Note(help)
            }
            Spacer()
            Toggle(title, isOn: $isOn)
                .labelsHidden()
                .toggleStyle(.switch)
                .tint(palette.accent)
        }
    }
}

struct Field: View {
    @Environment(\.palette) var palette
    let placeholder: String
    @Binding var text: String

    var body: some View {
        TextField(placeholder, text: $text)
            .textFieldStyle(.plain)
            .foregroundColor(palette.text)
            .padding(.horizontal, 18)
            .frame(height: 42)
            .glass(21)
    }
}
