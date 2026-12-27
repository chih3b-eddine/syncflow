import AppKit
import SwiftUI

enum BackgroundStyle: String, CaseIterable, Identifiable {
    case simple, still, dynamic

    var id: String { rawValue }
    var title: String { self == .still ? "Static" : rawValue.capitalized }
    var help: String {
        switch self {
        case .simple: return "One plain colour, no shapes."
        case .still: return "Your colour with shapes that stay still."
        case .dynamic: return "Your colour with shapes that drift."
        }
    }
}

enum ShapeKind: String, CaseIterable, Identifiable {
    case circles, liquid, waves

    var id: String { rawValue }
    var title: String { rawValue.capitalized }
}

/// The chosen background. Light and dark each remember their own colour.
struct Look: Equatable {
    var style = BackgroundStyle.dynamic
    var shape = ShapeKind.circles
    var darkColor = 0
    var lightColor = 0

    static let darkColors: [(name: String, hex: UInt32)] = [
        ("Graphite", 0x0A0A0C), ("Midnight", 0x0A1128), ("Plum", 0x1B0C24),
        ("Forest", 0x07170F), ("Black", 0x000000)
    ]
    static let lightColors: [(name: String, hex: UInt32)] = [
        ("Mist", 0xEEEFF2), ("Paper", 0xF7F4EC), ("Sky", 0xE4F0FB),
        ("Blush", 0xF9E9F1), ("Lilac", 0xEFEAFB)
    ]

    static func colors(dark: Bool) -> [(name: String, hex: UInt32)] {
        dark ? darkColors : lightColors
    }

    func colorIndex(dark: Bool) -> Int {
        let index = dark ? darkColor : lightColor
        return Look.colors(dark: dark).indices.contains(index) ? index : 0
    }

    /// The theme's palette on this background.
    func palette(dark: Bool) -> Palette {
        var palette = dark ? Palette.dark : Palette.light
        palette.background = Color(hex: Look.colors(dark: dark)[colorIndex(dark: dark)].hex)
        // Fine lines behind the glass would fight with the text, so it gets denser.
        if style != .simple && shape == .waves {
            palette.glass = dark ? Color(hex: 0x121318).opacity(0.56) : Color.white.opacity(0.66)
        }
        return palette
    }
}

/// Seconds of movement so far, at the chosen speed.
final class BackgroundClock {
    private(set) var seconds = 0.0
    private var last: Date?

    func advance(to date: Date, rate: Double) -> Double {
        // A long gap (a hidden window) is not caught up in one jump.
        if let last { seconds += min(max(date.timeIntervalSince(last), 0), 0.1) * rate }
        last = date
        return seconds
    }
}

/// The shapes behind the glass, as chosen in Settings.
struct MovingBackground: View {
    @Environment(\.palette) var palette
    @Environment(\.motion) var motion
    @Environment(\.colorScheme) var scheme
    @Environment(\.accessibilityReduceMotion) var reduceMotion
    let look: Look
    @State var visible = true
    @State var clock = BackgroundClock()

    var body: some View {
        ZStack {
            palette.background
            if look.style == .still {
                shapes(time: 0, still: true)
            } else if look.style == .dynamic {
                TimelineView(.animation(minimumInterval: 1.0 / 30,
                                        paused: !(visible && motion.on && !reduceMotion))) {
                    shapes(time: clock.advance(to: $0.date, rate: motion.rate), still: false)
                }
            }
        }
        .ignoresSafeArea()
        .onReceive(NotificationCenter.default.publisher(
            for: NSApplication.didChangeOcclusionStateNotification)) { _ in
            visible = NSApp.occlusionState.contains(.visible)
        }
    }

    @ViewBuilder
    private func shapes(time: Double, still: Bool) -> some View {
        let dark = scheme == .dark
        switch look.shape {
        case .circles:
            Canvas { context, size in drawCircles(context, size, time) }
        case .liquid:
            Canvas { context, size in drawLiquid(context, size, time, dark: dark) }
        case .waves:
            Canvas { context, size in drawWaves(context, size, time, still: still, dark: dark) }
                .blur(radius: 2.6)
        }
    }

    private func drawCircles(_ context: GraphicsContext, _ size: CGSize, _ time: Double) {
        // There and back in 28 seconds, slowing at both ends.
        let drift = (1 - cos(time / 14 * .pi)) / 2
        let width = Double(size.width)
        let height = Double(size.height)
        let centers = [
            CGPoint(x: width * (0.08 + 0.20 * drift), y: height * (0.28 - 0.12 * drift)),
            CGPoint(x: width * (0.95 - 0.25 * drift), y: height * (0.45 + 0.20 * drift)),
            CGPoint(x: width * (0.40 + 0.22 * drift), y: height * (1.02 - 0.16 * drift))
        ]
        let radii = [0.34, 0.30, 0.36]
        for (index, center) in centers.enumerated() {
            let radius = width * radii[index] * (1 + 0.15 * drift)
            let color = palette.shapes[index]
            let circle = Path(ellipseIn: CGRect(x: center.x - radius, y: center.y - radius,
                                                width: radius * 2, height: radius * 2))
            context.fill(circle, with: .radialGradient(
                Gradient(colors: [color.opacity(0.65), color.opacity(0)]),
                center: center, startRadius: 0, endRadius: radius))
        }
    }
}
