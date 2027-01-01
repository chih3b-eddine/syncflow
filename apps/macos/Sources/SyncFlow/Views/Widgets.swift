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

/// The shrink, glow and trackpad tap used by every control.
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
                .modifier(PressFlash(pressed: configuration.isPressed, corner: corner,
                                     scale: Motion.pressScale, hovering: hovering && isEnabled))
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
            .font(.system(size: 12))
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
            .font(.system(size: 14, weight: .semibold))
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
        VStack(alignment: .leading, spacing: 8, content: content)
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .frame(maxWidth: .infinity, alignment: .leading)
            .glass(28)
            .modifier(PressFlash(pressed: pressed, corner: 28, scale: Motion.cardScale,
                                 strength: 0.6, hovering: hovering))
            .opacity(arrived ? 1 : 0)
            .offset(y: arrived ? 0 : 24)
            .scaleEffect(arrived ? 1 : 0.96)
            .onHover { hovering = $0 }
            .simultaneousGesture(DragGesture(minimumDistance: 0)
                .updating($pressed) { _, held, _ in held = true })
            .onAppear {
                let delay = 0.07 * Double(min(index, 6))
                withAnimation(Motion.spring(0.55).delay(delay)) {
                    arrived = true
                }
            }
    }
}

struct IconTile: View {
    @Environment(\.palette) var palette
    let symbol: String
    var size: CGFloat = 30

    var body: some View {
        Image(systemName: symbol)
            .font(.system(size: size * 0.45))
            .foregroundColor(palette.text)
            .frame(width: size, height: size)
            .glass(size * 0.35)
    }
}

struct RoundButton: View {
    @Environment(\.palette) var palette
    let symbol: String
    let label: String
    var filled = true
    var size: CGFloat = 30
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 13))
                .foregroundColor(filled ? palette.text : palette.mute)
                .frame(width: size, height: size)
                .modifier(Ground(plain: !filled))
        }
        .buttonStyle(Bounce())
        .help(label)
        .accessibilityLabel(label)
    }
}

/// A button's ground, or none for a sign that stands alone.
private struct Ground: ViewModifier {
    let plain: Bool

    func body(content: Content) -> some View {
        if plain { content } else { content.glass() }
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
            .font(.system(size: 11, weight: .semibold))
            .foregroundColor(color ?? palette.mute)
            .lineLimit(1)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .overlay(Corner.smallShape.strokeBorder(palette.line))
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
            HStack(spacing: 6) {
                if spinning {
                    InfinitySpinner()
                } else if let symbol {
                    Image(systemName: symbol)
                }
                Text(title).lineLimit(1)
            }
            .font(.system(size: 12.5, weight: .semibold))
            .foregroundColor(color ?? (primary ? Color.white : palette.text))
            .padding(.horizontal, 12)
            .frame(minHeight: 30)
            .frame(maxWidth: wide ? .infinity : nil)
            .background(primary ? Brand.button : Brand.none, in: Corner.shape)
            .glass(fill: primary ? Color.clear : nil)
            .opacity(isEnabled ? 1 : 0.5)
        }
        .buttonStyle(Bounce())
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
            row.modifier(Touchable(corner: 20))
        }
    }

    private var row: some View {
        HStack(spacing: 10, content: content)
            .padding(.horizontal, 12)
            .padding(.vertical, 4)
            .frame(maxWidth: .infinity, minHeight: 40, alignment: .leading)
            .glass(fill: folder ? palette.accent.opacity(0.22) : nil)
    }
}

/// The part of a row that opens something, beside the row's own buttons.
struct RowOpener<Content: View>: View {
    let action: () -> Void
    @ViewBuilder let content: () -> Content

    var body: some View {
        Button(action: action) {
            VStack(alignment: .leading, spacing: 2, content: content)
                .frame(maxWidth: .infinity, minHeight: 30, alignment: .leading)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

/// A small choice: a filter, a sort order, a rule.
struct ToolChip: View {
    @Environment(\.palette) var palette
    let title: String
    var selected = false
    var symbol: String?
    var spinning = false
    var color: Color?
    var width: CGFloat?
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 6) {
                if spinning {
                    InfinitySpinner()
                } else if let symbol {
                    Image(systemName: symbol)
                }
                Text(title).lineLimit(1)
            }
            .font(.system(size: 12, weight: .semibold))
            .foregroundColor(color ?? (selected ? Color.white : palette.text))
            .padding(.horizontal, 11)
            .frame(minWidth: width)
            .frame(height: 28)
            .background(selected ? Brand.button : Brand.none, in: Corner.shape)
            .glass(fill: selected ? Color.clear : nil)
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

/// Cards of one width, each in the highest place where it fits, so a tall one leaves no hole
/// beside it.
struct CompactGrid: Layout {
    var minimum: CGFloat = 340
    var spacing: CGFloat = 10

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews,
                      cache: inout ()) -> CGSize {
        // SwiftUI also asks how wide it could get.
        let width = min(proposal.width ?? minimum, 10_000)
        return CGSize(width: width, height: arrange(width, subviews).height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews,
                       cache: inout ()) {
        let places = arrange(bounds.width, subviews)
        for (subview, origin) in zip(subviews, places.origins) {
            subview.place(at: CGPoint(x: bounds.minX + origin.x, y: bounds.minY + origin.y),
                          anchor: .topLeading,
                          proposal: ProposedViewSize(width: places.width, height: nil))
        }
    }

    private struct Places {
        let origins: [CGPoint]
        let width: CGFloat
        let height: CGFloat
    }

    private func arrange(_ width: CGFloat, _ subviews: Subviews) -> Places {
        let columns = max(Int((width + spacing) / (minimum + spacing)), 1)
        let card = max((width - spacing * CGFloat(columns - 1)) / CGFloat(columns), 0)
        var ends = [CGFloat](repeating: 0, count: columns)
        let origins = subviews.map { subview -> CGPoint in
            let column = ends.indices.min { ends[$0] < ends[$1] } ?? 0
            let origin = CGPoint(x: CGFloat(column) * (card + spacing), y: ends[column])
            let height = subview.sizeThatFits(ProposedViewSize(width: card, height: nil)).height
            ends[column] += height + spacing
            return origin
        }
        return Places(origins: origins, width: card,
                      height: max((ends.max() ?? 0) - spacing, 0))
    }
}

struct Bar: View {
    @Environment(\.palette) var palette
    let fraction: Double

    var body: some View {
        GeometryReader { area in
            ZStack(alignment: .leading) {
                RoundedRectangle(cornerRadius: 2).fill(palette.line)
                RoundedRectangle(cornerRadius: 2).fill(Brand.bright)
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
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 1) {
                Text(title).foregroundColor(palette.text)
                Note(help)
            }
            Spacer()
            Toggle(title, isOn: $isOn)
                .labelsHidden()
                .toggleStyle(SquareSwitch())
        }
        .padding(.top, 6)
        .overlay(alignment: .top) { palette.line.frame(height: 1) }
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
            .font(.system(size: 13))
            .padding(.horizontal, 10)
            .frame(height: 30)
            .glass()
    }
}

/// A switch with corners like everything else.
struct SquareSwitch: ToggleStyle {
    @Environment(\.palette) private var palette

    func makeBody(configuration: Configuration) -> some View {
        Button { configuration.isOn.toggle() } label: {
            RoundedRectangle(cornerRadius: 3, style: .continuous)
                .fill(configuration.isOn ? Color.white : palette.mute)
                .frame(width: 14, height: 14)
                .padding(3)
                .frame(width: 38, alignment: configuration.isOn ? .trailing : .leading)
                .background(configuration.isOn ? Brand.button : Brand.none,
                            in: RoundedRectangle(cornerRadius: 5, style: .continuous))
                .glass(5, fill: configuration.isOn ? Color.clear : nil)
                .animation(Motion.spring(0.3), value: configuration.isOn)
        }
        .buttonStyle(Bounce(corner: 5))
        .accessibilityAddTraits(configuration.isOn ? .isSelected : [])
    }
}

/// A line between the rows of a card.
struct RowLine: View {
    @Environment(\.palette) private var palette

    var body: some View { palette.line.frame(height: 1) }
}

/// Rows that run from edge to edge on one surface, with a line under each.
struct FlatList<Content: View>: View {
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(spacing: 0, content: content)
            .clipShape(Corner.shape)
            .glass()
    }
}

/// A row of a `FlatList`; a button when it has an action.
struct FlatRow<Content: View>: View {
    @Environment(\.palette) var palette
    var action: (() -> Void)?
    /// Folders are tinted to stand apart from files.
    var folder = false
    var height: CGFloat = 36
    @ViewBuilder let content: () -> Content

    var body: some View {
        if let action {
            Button(action: action) { row }.buttonStyle(Bounce(corner: 0))
        } else {
            row
        }
    }

    private var row: some View {
        HStack(spacing: 10, content: content)
            .padding(.horizontal, 12)
            .frame(maxWidth: .infinity, minHeight: height, alignment: .leading)
            .background(folder ? palette.accent.opacity(0.16) : Color.clear)
            .overlay(alignment: .bottom) { palette.line.frame(height: 1) }
            .contentShape(Rectangle())
    }
}

/// The names of a table's columns.
struct ColumnTitle: View {
    @Environment(\.palette) var palette
    let text: String

    init(_ text: String) { self.text = text }

    var body: some View {
        Text(text.uppercased())
            .font(.system(size: 10.5, weight: .semibold))
            .kerning(0.4)
            .foregroundColor(palette.mute)
            .lineLimit(1)
    }
}
