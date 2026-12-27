import SwiftUI

/// One drop: where it rests, and the two places it wanders to.
struct Drop {
    let x, y, r, seconds, delay: Double
    let ax, ay, asize, bx, by, bsize: Double

    init(_ x: Double, _ y: Double, _ r: Double, _ seconds: Double, _ delay: Double,
         _ a: (Double, Double, Double), _ b: (Double, Double, Double)) {
        self.x = x
        self.y = y
        self.r = r
        self.seconds = seconds
        self.delay = delay
        (ax, ay, asize) = a
        (bx, by, bsize) = b
    }

    /// Where it is and how big at `time`.
    func place(_ time: Double) -> (x: Double, y: Double, r: Double) {
        let turns = (time + delay) / seconds
        let phase = (turns - turns.rounded(.down)) * 3
        let leg = min(Int(phase), 2)
        let t = phase - Double(leg)
        let eased = t * t * (3 - 2 * t)
        let rest = (0.0, 0.0, 1.0)
        let stops: [(Double, Double, Double)] = [rest, (ax, ay, asize), (bx, by, bsize), rest]
        let from = stops[leg]
        let to = stops[leg + 1]
        // Slimmed, so the drops are apart often enough to be seen meeting.
        return (x + from.0 + (to.0 - from.0) * eased,
                y + from.1 + (to.1 - from.1) * eased,
                r * (from.2 + (to.2 - from.2) * eased) * 0.76)
    }
}

enum Liquid {
    /// The design is a wide screen, 1280 by 844.
    static let width = 1280.0
    static let height = 844.0

    /// The same drops as on the phone in the middle, more to the sides.
    static let drops: [Drop] = [
        Drop(505, 130, 92, 23, 0, (150, 120, 1.15), (40, 300, 0.8)),
        Drop(745, 210, 70, 31, 0, (-170, 90, 0.9), (-60, -150, 1.25)),
        Drop(575, 430, 108, 27, 0, (130, -150, 0.75), (-60, 170, 1.1)),
        Drop(775, 520, 86, 21, 0, (-200, -80, 1.2), (-40, 190, 0.7)),
        Drop(515, 690, 96, 35, 0, (190, -120, 0.8), (90, -330, 1.05)),
        Drop(725, 760, 118, 29, 0, (-150, -190, 0.85), (70, -90, 0.65)),
        Drop(645, 300, 46, 19, 0, (-130, 200, 1.5), (150, 120, 0.9)),
        Drop(665, 620, 54, 25, 0, (100, -250, 1.3), (-170, 30, 0.8)),
        Drop(465, 330, 60, 33, 0, (250, 40, 1.1), (60, 260, 1.4)),
        Drop(145, 200, 115, 27, 5, (-170, 90, 0.9), (-60, -150, 1.25)),
        Drop(245, 620, 95, 33, 15, (-200, -80, 1.2), (-40, 190, 0.7)),
        Drop(55, 520, 60, 42, 30, (-130, 200, 1.5), (150, 120, 0.9)),
        Drop(1135, 240, 100, 24, 0, (150, 120, 1.15), (40, 300, 0.8)),
        Drop(1035, 650, 125, 30, 10, (130, -150, 0.75), (-60, 170, 1.1)),
        Drop(1205, 480, 55, 45, 35, (100, -250, 1.3), (-170, 30, 0.8))
    ]

    /// A drop's pull reaches this many radii, which is how far two of them join.
    private static let reach = 1.4
    private static let surface = 0.2399 // the pull at exactly one radius
    /// Cells past each side, so drops leave the screen round, not cut flat.
    private static let margin = 10

    /// The outlines of the merged drops, found with marching squares.
    static func outlines(_ drops: [(x: Double, y: Double, r: Double)],
                         cell: Double) -> [[CGPoint]] {
        let columns = Int(width / cell) + 2 * margin + 2
        let rows = Int(height / cell) + 2 * margin + 2
        var field = [Double](repeating: 0, count: columns * rows)
        for drop in drops {
            let far = drop.r * reach
            // The border stays empty, so every outline closes.
            let left = max(1, Int((drop.x - far) / cell) + margin)
            let right = min(columns - 2, Int((drop.x + far) / cell) + margin + 1)
            let top = max(1, Int((drop.y - far) / cell) + margin)
            let bottom = min(rows - 2, Int((drop.y + far) / cell) + margin + 1)
            guard left <= right, top <= bottom else { continue }
            for row in top...bottom {
                for column in left...right {
                    let dx = Double(column - margin) * cell - drop.x
                    let dy = Double(row - margin) * cell - drop.y
                    let near = 1 - (dx * dx + dy * dy) / (far * far)
                    if near > 0 { field[row * columns + column] += near * near }
                }
            }
        }

        // Edges are numbered twice their first corner: even across, odd down.
        var next = [Int](repeating: -1, count: columns * rows * 2)
        for row in 0..<(rows - 1) {
            for column in 0..<(columns - 1) {
                let corner = row * columns + column
                var inside = 0
                if field[corner] > surface { inside += 1 }
                if field[corner + 1] > surface { inside += 2 }
                if field[corner + columns + 1] > surface { inside += 4 }
                if field[corner + columns] > surface { inside += 8 }
                let top = corner * 2
                let right = (corner + 1) * 2 + 1
                let bottom = (corner + columns) * 2
                let left = corner * 2 + 1
                switch inside {
                case 1: next[left] = top
                case 2: next[top] = right
                case 3: next[left] = right
                case 4: next[right] = bottom
                case 5: next[left] = top; next[right] = bottom
                case 6: next[top] = bottom
                case 7: next[left] = bottom
                case 8: next[bottom] = left
                case 9: next[bottom] = top
                case 10: next[top] = right; next[bottom] = left
                case 11: next[bottom] = right
                case 12: next[right] = left
                case 13: next[right] = top
                case 14: next[top] = left
                default: break
                }
            }
        }

        var loops: [[CGPoint]] = []
        for start in next.indices where next[start] >= 0 {
            var edge = start
            var points: [CGPoint] = []
            while next[edge] >= 0 {
                let corner = edge / 2
                let across = edge % 2 == 0
                let other = across ? corner + 1 : corner + columns
                let part = (surface - field[corner]) / (field[other] - field[corner])
                let along = min(max(part, 0), 1)
                let x = (Double(corner % columns - margin) + (across ? along : 0)) * cell
                let y = (Double(corner / columns - margin) + (across ? 0 : along)) * cell
                points.append(CGPoint(x: x, y: y))
                let following = next[edge]
                next[edge] = -1
                edge = following
            }
            if points.count >= 3 { loops.append(points) }
        }
        return loops
    }
}

extension MovingBackground {
    func drawLiquid(_ context: GraphicsContext, _ size: CGSize, _ time: Double, dark: Bool) {
        // Fill the window with the design, centred.
        let width = Double(size.width)
        let height = Double(size.height)
        let scale = max(width / Liquid.width, height / Liquid.height)
        let left = (width - Liquid.width * scale) / 2
        let drops = Liquid.drops.map { $0.place(time) }

        var path = Path()
        for loop in Liquid.outlines(drops, cell: 11) {
            let points = loop.map { CGPoint(x: $0.x * scale + left, y: $0.y * scale) }
            let middle = { (i: Int) -> CGPoint in
                let a = points[i % points.count]
                let b = points[(i + 1) % points.count]
                return CGPoint(x: (a.x + b.x) / 2, y: (a.y + b.y) / 2)
            }
            path.move(to: middle(0))
            for i in 1...points.count {
                path.addQuadCurve(to: middle(i), control: points[i % points.count])
            }
            path.closeSubpath()
        }

        context.fill(path, with: .color(Color(hex: dark ? 0x6E727B : 0x9AA1B4).opacity(0.29)))
        // Light from the upper left: a shine inside each drop and a bright rim.
        context.drawLayer { layer in
            layer.clip(to: path)
            for drop in drops {
                let radius = drop.r * scale * 0.6
                let center = CGPoint(x: (drop.x - drop.r * 0.34) * scale + left,
                                     y: (drop.y - drop.r * 0.38) * scale)
                let circle = Path(ellipseIn: CGRect(x: center.x - radius, y: center.y - radius,
                                                    width: radius * 2, height: radius * 2))
                layer.fill(circle, with: .radialGradient(
                    Gradient(colors: [Color.white.opacity(dark ? 0.22 : 0.55),
                                      Color.white.opacity(0)]),
                    center: center, startRadius: 0, endRadius: radius))
            }
        }
        context.stroke(path, with: .linearGradient(
            Gradient(colors: [Color.white.opacity(dark ? 0.34 : 0.9), Color.white.opacity(0.04)]),
            startPoint: .zero, endPoint: CGPoint(x: size.width, y: size.height)), lineWidth: 2)
    }
}
