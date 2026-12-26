import SwiftUI

/// The springy shrink used by every control.
struct Bounce: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .contentShape(Rectangle())
            .scaleEffect(configuration.isPressed ? 0.95 : 1)
            .animation(.spring(response: 0.25, dampingFraction: 0.45), value: configuration.isPressed)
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

    var body: some View {
        VStack(alignment: .leading, spacing: 12, content: content)
            .padding(18)
            .frame(maxWidth: .infinity, alignment: .leading)
            .glass(28)
            .opacity(arrived ? 1 : 0)
            .offset(y: arrived ? 0 : 24)
            .scaleEffect(arrived ? 1 : 0.96)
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
            .glass(22, fill: primary ? palette.accent : nil)
            .opacity(isEnabled ? 1 : 0.5)
        }
        .buttonStyle(Bounce())
    }
}

private struct Spin: ViewModifier {
    let active: Bool
    @State var turned = false

    func body(content: Content) -> some View {
        content
            .rotationEffect(.degrees(turned ? 360 : 0))
            .onAppear {
                guard active else { return }
                withAnimation(.linear(duration: 1).repeatForever(autoreverses: false)) {
                    turned = true
                }
            }
    }
}

/// A row inside a card or sheet; a button when it has an action.
struct ItemRow<Content: View>: View {
    var action: (() -> Void)?
    @ViewBuilder let content: () -> Content

    var body: some View {
        if let action {
            Button(action: action) { row }.buttonStyle(Bounce())
        } else {
            row
        }
    }

    private var row: some View {
        HStack(spacing: 12, content: content)
            .padding(.horizontal, 14)
            .padding(.vertical, 8)
            .frame(maxWidth: .infinity, minHeight: 52, alignment: .leading)
            .glass(20)
    }
}

struct Bar: View {
    @Environment(\.palette) var palette
    let fraction: Double

    var body: some View {
        GeometryReader { area in
            ZStack(alignment: .leading) {
                Capsule().fill(palette.line)
                Capsule().fill(palette.accent)
                    .frame(width: area.size.width * min(max(fraction, 0), 1))
            }
        }
        .frame(height: 6)
    }
}

struct Meter: View {
    let label: String
    let detail: String
    let fraction: Double
    @State var shown = 0.0

    var body: some View {
        VStack(spacing: 4) {
            HStack {
                Note(label)
                Spacer()
                Note(detail)
            }
            Bar(fraction: shown)
        }
        .onAppear { grow() }
        .onChange(of: fraction) { _ in grow() }
    }

    private func grow() {
        withAnimation(.easeOut(duration: 1.1)) { shown = fraction }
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
