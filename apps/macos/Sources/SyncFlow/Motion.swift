import SwiftUI

/// How things move; the Android app uses the same values.
enum Motion {
    /// How far a button shrinks when pressed.
    static let pressScale: CGFloat = 0.94
    /// Cards are large, so they give much less than buttons.
    static let cardScale: CGFloat = 0.985

    /// The one spring everything moves with; `duration` sets how quickly.
    static func spring(_ duration: Double = 0.45) -> Animation {
        .spring(response: duration * 0.8, dampingFraction: 0.6)
    }
}

/// A brand-coloured ring around what is pressed, faint under the pointer.
struct Glow: View {
    let corner: CGFloat
    let strength: Double
    let hovering: Bool

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: min(corner, Corner.card), style: .continuous)
        ZStack {
            shape.fill(Brand.bright).opacity(0.22 * strength)
            shape.strokeBorder(Brand.bright, lineWidth: 2)
                .opacity(max(0.9 * strength, hovering ? 0.45 : 0))
        }
        .allowsHitTesting(false)
    }
}

/// The glow and shrink of something being pressed: there at once and fading
/// slowly, so that even the quickest click is seen.
struct PressFlash: ViewModifier {
    let pressed: Bool
    let corner: CGFloat
    let scale: CGFloat
    var strength = 1.0
    var hovering = false
    @State var glow = 0.0
    @State var size: CGFloat = 1
    @State var presses = 0

    func body(content: Content) -> some View {
        content
            .overlay(Glow(corner: corner, strength: glow * strength, hovering: hovering))
            .scaleEffect(size)
            .onChange(of: pressed) { down in
                presses += 1
                if down {
                    glow = 1
                    size = scale
                } else {
                    let press = presses
                    // A moment later, so the pressed look is drawn at least once.
                    DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) {
                        guard press == presses else { return }
                        withAnimation(.easeOut(duration: 0.55)) {
                            glow = 0
                        }
                        withAnimation(Motion.spring(0.3)) { size = 1 }
                    }
                }
            }
    }
}

/// The same feedback for surfaces that are clicked but do nothing.
struct Touchable: ViewModifier {
    let corner: CGFloat
    @GestureState var pressed = false

    func body(content: Content) -> some View {
        content
            .modifier(PressFlash(pressed: pressed, corner: corner,
                                 scale: Motion.cardScale, strength: 0.7))
            .simultaneousGesture(DragGesture(minimumDistance: 0)
                .updating($pressed) { _, held, _ in held = true })
    }
}

/// A figure of eight lying on its side.
private struct InfinityShape: Shape {
    func path(in rect: CGRect) -> Path {
        // Drawn in a box 24 wide and 12 high.
        func at(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
            CGPoint(x: rect.minX + x * rect.width / 24, y: rect.minY + y * rect.height / 12)
        }
        var path = Path()
        path.move(to: at(12, 6))
        path.addCurve(to: at(6, 2), control1: at(10, 3.3), control2: at(8, 2))
        path.addCurve(to: at(2, 6), control1: at(3.8, 2), control2: at(2, 3.8))
        path.addCurve(to: at(6, 10), control1: at(2, 8.2), control2: at(3.8, 10))
        path.addCurve(to: at(12, 6), control1: at(8, 10), control2: at(10, 8.7))
        path.addCurve(to: at(18, 2), control1: at(14, 3.3), control2: at(16, 2))
        path.addCurve(to: at(22, 6), control1: at(20.2, 2), control2: at(22, 3.8))
        path.addCurve(to: at(18, 10), control1: at(22, 8.2), control2: at(20.2, 10))
        path.addCurve(to: at(12, 6), control1: at(16, 10), control2: at(14, 8.7))
        path.closeSubpath()
        return path
    }
}

/// The loading sign used everywhere: a stroke running round an infinity loop.
struct InfinitySpinner: View {
    var width: CGFloat = 30

    var body: some View {
        TimelineView(.animation) { timeline in
            let turn = 1.3
            let time = timeline.date.timeIntervalSinceReferenceDate
            let from = time.truncatingRemainder(dividingBy: turn) / turn
            let to = from + 0.38
            let colors = LinearGradient(
                colors: [Color(hex: 0x4FA8E0), Color(hex: 0x9B50B5), Color(hex: 0xF0307A)],
                startPoint: .leading, endPoint: .trailing)
            let style = StrokeStyle(lineWidth: width / 10, lineCap: .round, lineJoin: .round)
            ZStack {
                InfinityShape().stroke(colors, style: style).opacity(0.22)
                InfinityShape().trim(from: from, to: min(to, 1)).stroke(colors, style: style)
                if to > 1 {
                    InfinityShape().trim(from: 0, to: to - 1).stroke(colors, style: style)
                }
            }
        }
        .frame(width: width, height: width / 2)
        .accessibilityLabel("Loading")
    }
}

/// Space beside the highlight. SwiftUI redraws it at every step of an animation, so
/// each side can follow its own spring.
private struct Side: ViewModifier, Animatable {
    let edge: Edge.Set
    var space: CGFloat

    var animatableData: CGFloat {
        get { space }
        set { space = newValue }
    }

    func body(content: Content) -> some View { content.padding(edge, space) }
}

/// A sliding highlight that stretches like a drop of liquid and swells while dragged.
struct LiquidPill<Fill: View>: View {
    /// Where it should be, measured in choices.
    let position: CGFloat
    let count: Int
    /// The width of one choice, and how far the highlight sits inside it.
    let slot: CGFloat
    let inset: CGFloat
    let lifted: Bool
    @ViewBuilder let fill: () -> Fill

    @State private var shown: CGFloat?
    @State private var forward = true

    private let ahead = Animation.spring(response: 0.28, dampingFraction: 0.62)
    private let behind = Animation.spring(response: 0.46, dampingFraction: 0.72)

    var body: some View {
        let at = shown ?? position
        let left = slot * at + inset
        let right = slot * (CGFloat(count - 1) - at) + inset
        GeometryReader { area in
            // Longer than it rests, so thinner, as on Android.
            let stretch = (area.size.width + 2 * inset) / slot - 1
            fill().scaleEffect(x: 1, y: 1 - 0.14 * min(max(stretch, 0), 1))
        }
        .modifier(Side(edge: .leading, space: left))
        .animation(forward ? behind : ahead, value: left)
        .modifier(Side(edge: .trailing, space: right))
        .animation(forward ? ahead : behind, value: right)
        .scaleEffect(lifted ? 1.14 : 1)
        .animation(.spring(response: 0.3, dampingFraction: 0.5), value: lifted)
        .onChange(of: position) { next in
            forward = next > (shown ?? position)
            shown = next
        }
        .onAppear { shown = position }
    }
}

/// One choice of a few; click one, or drag the highlight to it.
struct DragSegments: View {
    @Environment(\.palette) var palette
    let titles: [String]
    let selected: Int
    let select: (Int) -> Void
    @State var dragged: CGFloat?

    var body: some View {
        GeometryReader { area in
            let slot = area.size.width / CGFloat(titles.count)
            ZStack(alignment: .leading) {
                LiquidPill(position: dragged ?? CGFloat(selected), count: titles.count,
                           slot: slot, inset: 0, lifted: dragged != nil) {
                    RoundedRectangle(cornerRadius: 6, style: .continuous)
                        .fill(Brand.bright)
                        .opacity(dragged == nil ? 0.34 : 0.5)
                }
                .frame(width: area.size.width, height: 26)
                HStack(spacing: 0) {
                    ForEach(titles.indices, id: \.self) { index in
                        Button { select(index) } label: {
                            Text(titles[index])
                                .font(.system(size: 12, weight: .semibold))
                                .foregroundColor(index == selected ? palette.text : palette.mute)
                                .lineLimit(1)
                                .frame(width: slot, height: 26)
                        }
                        .buttonStyle(Bounce(corner: 17))
                        .accessibilityAddTraits(index == selected ? .isSelected : [])
                    }
                }
            }
            .highPriorityGesture(DragGesture(minimumDistance: 6)
                .onChanged { value in
                    let at = value.location.x / slot - 0.5
                    dragged = min(max(at, 0), CGFloat(titles.count - 1))
                }
                .onEnded { _ in
                    withAnimation(Motion.spring(0.42)) {
                        if let dragged { select(Int(dragged.rounded())) }
                        dragged = nil
                    }
                })
        }
        .frame(height: 26)
        .padding(2)
        // The bounce must not leave the control.
        .clipShape(Corner.shape)
        .glass()
    }
}
