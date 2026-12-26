import SwiftUI

// The same colours as the Android app: glass surfaces over slowly drifting
// grey shapes, with accents taken from the app icon.

/// The blue, purple and pink of the logo.
enum Brand {
    /// For bars, glows and highlights.
    static let bright = LinearGradient(
        colors: [Color(hex: 0x4FA8E0), Color(hex: 0x9B50B5), Color(hex: 0xF0307A)],
        startPoint: .leading, endPoint: .trailing)
    /// Darker, so white text on it stays readable.
    static let button = LinearGradient(
        colors: [Color(hex: 0x1F6FA8), Color(hex: 0x8A3FA6), Color(hex: 0xC41D5F)],
        startPoint: .leading, endPoint: .trailing)
    /// The same kind of style, for "no fill".
    static let none = LinearGradient(colors: [.clear], startPoint: .leading, endPoint: .trailing)
}

struct Palette {
    let background: Color
    let text: Color
    let mute: Color
    let glass: Color
    let sheet: Color
    let line: Color
    let shine: Color
    let accent: Color
    let accentText: Color
    let ok: Color
    let warn: Color
    let bad: Color
    let shapes: [Color]

    static let dark = Palette(
        background: Color(hex: 0x0A0A0C),
        text: Color(hex: 0xF4F6FF),
        mute: Color(hex: 0xA9B2CC),
        glass: Color.white.opacity(0.075),
        sheet: Color(hex: 0x1E1F24).opacity(0.94),
        line: Color.white.opacity(0.16),
        shine: Color.white.opacity(0.22),
        accent: Color(hex: 0x8A3FA6),
        accentText: Color(hex: 0xCFA9FF),
        ok: Color(hex: 0x4BE0A8),
        warn: Color(hex: 0xFFC266),
        bad: Color(hex: 0xFF8F8F),
        shapes: [Color(hex: 0x5B606B), Color(hex: 0x444A55), Color(hex: 0x6E727B)])

    static let light = Palette(
        background: Color(hex: 0xEEEFF2),
        text: Color(hex: 0x10142A),
        mute: Color(hex: 0x4C5573),
        glass: Color.white.opacity(0.55),
        sheet: Color.white.opacity(0.96),
        line: Color(hex: 0x141E46).opacity(0.12),
        shine: Color.white.opacity(0.95),
        accent: Color(hex: 0x8A3FA6),
        accentText: Color(hex: 0x76298F),
        ok: Color(hex: 0x08734F),
        warn: Color(hex: 0x8A5200),
        bad: Color(hex: 0xB3242C),
        shapes: [Color(hex: 0xC4C8D1), Color(hex: 0xD3D6DC), Color(hex: 0xB9BDC7)])
}

extension Color {
    init(hex: UInt32) {
        self.init(red: Double((hex >> 16) & 0xFF) / 255,
                  green: Double((hex >> 8) & 0xFF) / 255,
                  blue: Double(hex & 0xFF) / 255)
    }
}

enum ThemeChoice: String, CaseIterable, Identifiable {
    case light, dark, system

    var id: String { rawValue }
    var title: String { rawValue.capitalized }

    var colorScheme: ColorScheme? {
        switch self {
        case .light: return .light
        case .dark: return .dark
        case .system: return nil
        }
    }
}

private struct PaletteKey: EnvironmentKey {
    static let defaultValue = Palette.dark
}

extension EnvironmentValues {
    var palette: Palette {
        get { self[PaletteKey.self] }
        set { self[PaletteKey.self] = newValue }
    }
}

/// Three soft shapes that drift slowly behind everything.
struct MovingBackground: View {
    @Environment(\.palette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var drifted = false

    var body: some View {
        GeometryReader { area in
            let width = area.size.width
            let height = area.size.height
            ZStack {
                palette.background
                shape(0, size: width * 0.45,
                      x: width * (drifted ? 0.28 : 0.08), y: height * (drifted ? 0.16 : 0.28))
                shape(1, size: width * 0.40,
                      x: width * (drifted ? 0.70 : 0.95), y: height * (drifted ? 0.65 : 0.45))
                shape(2, size: width * 0.48,
                      x: width * (drifted ? 0.62 : 0.40), y: height * (drifted ? 0.86 : 1.02))
            }
        }
        .ignoresSafeArea()
        .onAppear {
            guard !reduceMotion else { return }
            withAnimation(.easeInOut(duration: 14).repeatForever(autoreverses: true)) {
                drifted = true
            }
        }
    }

    private func shape(_ index: Int, size: CGFloat, x: CGFloat, y: CGFloat) -> some View {
        Circle()
            .fill(palette.shapes[index])
            .frame(width: size, height: size)
            .scaleEffect(drifted ? 1.15 : 1)
            .blur(radius: 90)
            .opacity(0.55)
            .position(x: x, y: y)
    }
}

/// Translucent surface with a bright top edge.
private struct Glass<S: InsettableShape>: ViewModifier {
    @Environment(\.palette) private var palette
    let shape: S
    let fill: Color?

    func body(content: Content) -> some View {
        content
            .background(fill ?? palette.glass, in: shape)
            .background(.ultraThinMaterial, in: shape)
            .overlay(shape.strokeBorder(
                LinearGradient(colors: [palette.shine, palette.line],
                               startPoint: .top, endPoint: .bottom),
                lineWidth: 1))
    }
}

extension View {
    func glass(_ radius: CGFloat, fill: Color? = nil) -> some View {
        modifier(Glass(shape: RoundedRectangle(cornerRadius: radius, style: .continuous),
                       fill: fill))
    }
}
