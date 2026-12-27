import SwiftUI

/// Four ribbons of silk, each a sheaf of fine lines between two curves that
/// fold into each other. Every group of lines has its own shape and pace, so it
/// never moves as one block. Drawn in a square 1200 across.
enum Waves {
    static let ribbons = 4
    static let groups = 12
    static let xs: [Double] = (0..<49).map { -40 + Double($0) * 26.7 }

    static func curve(_ x: Double, _ r: Double, _ edge: Double, _ t: Double,
                      _ lag: Double) -> Double {
        let base: Double = 120 + r * 215 + edge * (215 - r * 12)
        let amp: Double = (80 + 28 * edge) * (1 + 0.45 * sin(t + r * 1.7 + edge + lag))
        let wobble: Double = sin(t + r * 2.3 + edge * 1.1 + lag * 1.4)
        let phase: Double = r * 1.9 + edge * 1.35 + 0.95 * wobble
        let swell: Double = amp * sin(x / (175 + r * 18) + phase)
        let ripple: Double = 34 * sin(x / 82 + phase * 2 + lag)
        return base + swell + ripple
    }

    /// The heights of one line, `u` of the way across the ribbon.
    static func line(_ r: Double, _ u: Double, _ t: Double, _ lag: Double) -> [Double] {
        let e: Double = u * u * (3 - 2 * u)
        return xs.map { (x: Double) -> Double in
            let near: Double = curve(x, r, 0, t, lag) * (1 - e)
            let far: Double = curve(x, r, 1, t, lag) * e
            let shiver: Double = 14 * sin(x / 140 + t + lag * 3 + u * 5)
            return near + far + shiver
        }
    }

    /// The tumble of the whole sheet: tilt up, tilt across, turn and zoom.
    static let tumble: [[Double]] = [
        [0, 0, -12, 1],
        [28, -14, 78, 1.35],
        [-10, 26, 168, 0.95],
        [-24, -10, 258, 1.5],
        [0, 0, 348, 1]
    ]
}

extension MovingBackground {
    func drawWaves(_ context: GraphicsContext, _ size: CGSize, _ time: Double,
                   still: Bool, dark: Bool) {
        let turns = (time / 150).truncatingRemainder(dividingBy: 1) * 4
        let leg = min(Int(turns), 3)
        let t = turns - Double(leg)
        let eased = t * t * (3 - 2 * t)
        func pose(_ k: Int) -> Double {
            Waves.tumble[leg][k] + (Waves.tumble[leg + 1][k] - Waves.tumble[leg][k]) * eased
        }
        let turn: Double = (still ? -12 : pose(2)) * .pi / 180
        let zoom: Double = still ? 1.1 : pose(3)
        let tall: Double = cos((still ? 0 : pose(0)) * .pi / 180)
        let wide: Double = cos((still ? 0 : pose(1)) * .pi / 180)
        // The design is 1900 units of a 1280 wide window for 1200 of drawing.
        let unit: Double = Double(max(size.width, size.height)) * (1900.0 / 1280) / 1200 * zoom
        let c = cos(turn)
        let s = sin(turn)
        let ink = dark ? Color.white : Color(hex: 0x2C3148)

        func project(_ x: Double, _ y: Double) -> CGPoint {
            let dx = x - 600
            let dy = y - 600
            let px: Double = Double(size.width) / 2 + (dx * c - dy * s) * wide * unit
            let py: Double = Double(size.height) / 2 + (dx * s + dy * c) * tall * unit
            return CGPoint(x: px, y: py)
        }
        func points(_ ys: [Double]) -> [CGPoint] {
            zip(Waves.xs, ys).map { project($0, $1) }
        }

        let shade = Gradient(stops: [
            .init(color: ink.opacity(0.02), location: 0),
            .init(color: ink.opacity(0.34), location: 0.3),
            .init(color: ink.opacity(0.05), location: 0.55),
            .init(color: ink.opacity(0.26), location: 0.8),
            .init(color: ink.opacity(0.02), location: 1)
        ])
        for ribbon in 0..<Waves.ribbons {
            let r = Double(ribbon)
            let slow: Double = time / (34 + r * 6) * 2 * .pi
            let upper = Waves.line(r, 0, slow, 0)
            let lower = Waves.xs.map { Waves.curve($0, r, 1, slow, 0.5) }
            var body = Path()
            body.addLines(points(upper) + points(lower).reversed())
            body.closeSubpath()
            context.fill(body, with: .linearGradient(
                shade, startPoint: .zero, endPoint: CGPoint(x: size.width, y: size.height)))

            for group in 0..<Waves.groups {
                let n = Double(group)
                let period = Double(22 + (group * 7 + ribbon * 5) % 17)
                let phase: Double = time / period * 2 * .pi
                let lag: Double = n * 0.27 + r
                var lines = Path()
                for member in 0..<3 {
                    let m = Double(member)
                    let u: Double = (n + m / 3 + 0.1 * sin(n * 3 + m)) / Double(Waves.groups)
                    lines.addLines(points(Waves.line(r, u, phase, lag)))
                }
                let swing: Double = sin(n / 11 * .pi * 2.5 + r)
                let alpha: Double = (0.12 + 0.5 * swing * swing) * 0.82
                let width: Double = [1.6, 1.2, 2.4][group % 3] * unit
                context.stroke(lines, with: .color(ink.opacity(alpha)),
                               style: StrokeStyle(lineWidth: width, lineCap: .round))
            }
        }
    }
}
