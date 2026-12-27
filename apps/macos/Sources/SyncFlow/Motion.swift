import SwiftUI

/// How things move; the Android app uses the same curves.
enum MotionEasing: String, CaseIterable, Identifiable {
    case spring, inOut, out, easeIn, linear

    var id: String { rawValue }
    var title: String {
        switch self {
        case .spring: return "Spring"
        case .inOut: return "Ease in-out"
        case .out: return "Ease out"
        case .easeIn: return "Ease in"
        case .linear: return "Linear"
        }
    }
}

/// The animation settings: `speed` in percent, `shrink` in percent when pressed.
struct Motion: Equatable {
    var on = true
    var speed = 100
    var shrink = 6
    var easing = MotionEasing.spring

    var rate: Double { Double(speed) / 100 }
    var pressScale: CGFloat { on ? 1 - CGFloat(shrink) / 100 : 1 }
    /// Cards are large, so they give much less than buttons.
    var cardScale: CGFloat { on ? 1 - CGFloat(shrink) / 400 : 1 }

    /// `base` seconds at this speed.
    func seconds(_ base: Double) -> Double { base / rate }

    /// Nil when animations are off, so that changes simply happen.
    func animation(_ base: Double = 0.45) -> Animation? {
        guard on else { return nil }
        let time = seconds(base)
        switch easing {
        case .spring: return .spring(response: time * 0.8, dampingFraction: 0.6)
        case .inOut: return .timingCurve(0.45, 0, 0.55, 1, duration: time)
        case .out: return .timingCurve(0.2, 0.8, 0.2, 1, duration: time)
        case .easeIn: return .timingCurve(0.55, 0, 0.9, 0.6, duration: time)
        case .linear: return .linear(duration: time)
        }
    }
}

private struct MotionKey: EnvironmentKey {
    static let defaultValue = Motion()
}

extension EnvironmentValues {
    var motion: Motion {
        get { self[MotionKey.self] }
        set { self[MotionKey.self] = newValue }
    }
}

/// A brand-coloured ring around what is pressed, faint under the pointer.
struct Glow: View {
    let corner: CGFloat
    let strength: Double
    let hovering: Bool

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: corner, style: .continuous)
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
    @Environment(\.motion) var motion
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
                    DispatchQueue.main.asyncAfter(deadline: .now() + (motion.on ? 0.05 : 0.18)) {
                        guard press == presses else { return }
                        withAnimation(motion.on ? .easeOut(duration: motion.seconds(0.55)) : nil) {
                            glow = 0
                        }
                        withAnimation(motion.animation(0.3)) { size = 1 }
                    }
                }
            }
    }
}

/// The same feedback for surfaces that are clicked but do nothing.
struct Touchable: ViewModifier {
    @Environment(\.motion) var motion
    let corner: CGFloat
    @GestureState var pressed = false

    func body(content: Content) -> some View {
        content
            .modifier(PressFlash(pressed: pressed, corner: corner,
                                 scale: motion.cardScale, strength: 0.7))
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
    @Environment(\.motion) var motion
    var width: CGFloat = 30

    var body: some View {
        // It keeps turning with animations off: it says that work is going on.
        TimelineView(.animation) { timeline in
            let turn = motion.on ? motion.seconds(1.3) : 1.3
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

/// One choice of a few; click one, or drag the highlight to it.
struct DragSegments: View {
    @Environment(\.palette) var palette
    @Environment(\.motion) var motion
    let titles: [String]
    let selected: Int
    let select: (Int) -> Void
    @State var dragged: CGFloat?

    var body: some View {
        GeometryReader { area in
            let slot = area.size.width / CGFloat(titles.count)
            ZStack(alignment: .leading) {
                Capsule()
                    .fill(Brand.bright)
                    .opacity(dragged == nil ? 0.34 : 0.5)
                    .frame(width: slot, height: 34)
                    .scaleEffect(dragged == nil ? 1 : 1.08)
                    .offset(x: slot * (dragged ?? CGFloat(selected)))
                    .animation(dragged == nil ? motion.animation(0.42) : nil, value: selected)
                HStack(spacing: 0) {
                    ForEach(titles.indices, id: \.self) { index in
                        Button { select(index) } label: {
                            Text(titles[index])
                                .font(.system(size: 13, weight: .semibold))
                                .foregroundColor(index == selected ? palette.text : palette.mute)
                                .frame(width: slot, height: 34)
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
                    withAnimation(motion.animation(0.42)) {
                        if let dragged { select(Int(dragged.rounded())) }
                        dragged = nil
                    }
                })
        }
        .frame(height: 34)
        .padding(4)
        .glass(21)
    }
}
