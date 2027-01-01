import SwiftUI

// The same colours as the Android app: glass surfaces on a plain
// background, with accents taken from the app icon.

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

    static let dark = Palette(
        background: Color(hex: 0x000000),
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
        bad: Color(hex: 0xFF8F8F))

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
        bad: Color(hex: 0xB3242C))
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

/// How round things are: nearly square.
enum Corner {
    /// Cards, buttons, fields and sheets.
    static let card: CGFloat = 8
    /// Chips, badges and other small things.
    static let small: CGFloat = 4

    static var shape: RoundedRectangle { RoundedRectangle(cornerRadius: card, style: .continuous) }
    static var smallShape: RoundedRectangle {
        RoundedRectangle(cornerRadius: small, style: .continuous)
    }
}

extension View {
    /// `radius` is the most: nothing is rounder than `Corner.card`.
    func glass(_ radius: CGFloat = Corner.card, fill: Color? = nil) -> some View {
        modifier(Glass(shape: RoundedRectangle(cornerRadius: min(radius, Corner.card),
                                               style: .continuous),
                       fill: fill))
    }
}
