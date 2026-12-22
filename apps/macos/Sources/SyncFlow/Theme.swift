import SwiftUI

// Visual direction (plan §13): dark-first, deep charcoal/navy surfaces,
// electric blue + soft cyan accents, rounded cards, restrained
// translucent surfaces, clear typography, minimal line icons. Visual
// effects must not obscure file information or block operations, so
// cards are near-opaque and text contrast stays high.

enum Theme {
    /// Deep navy page background.
    static let background = Color(red: 0.035, green: 0.055, blue: 0.11)
    /// Slightly lighter navy for cards.
    static let surface = Color(red: 0.075, green: 0.11, blue: 0.19)
    /// Lower-emphasis surface (rows, fields).
    static let surfaceMuted = Color(red: 0.11, green: 0.15, blue: 0.24)
    /// Electric blue primary accent.
    static let accent = Color(red: 0.16, green: 0.47, blue: 1.0)
    /// Soft cyan secondary accent.
    static let accentSoft = Color(red: 0.35, green: 0.85, blue: 0.95)
    static let textPrimary = Color.white
    static let textSecondary = Color.white.opacity(0.65)
    static let border = Color.white.opacity(0.09)
    static let success = Color(red: 0.30, green: 0.85, blue: 0.55)
    static let warning = Color(red: 1.0, green: 0.72, blue: 0.25)
    static let danger = Color(red: 1.0, green: 0.42, blue: 0.42)

    static let cardCornerRadius: CGFloat = 16

    static func color(for mode: SyncMode) -> Color {
        switch mode {
        case .backup: return accent
        case .mirror: return warning
        case .twoWay: return accentSoft
        }
    }

    static func color(forStatus status: String) -> Color {
        switch status {
        case "success": return success
        case "issues": return warning
        case "cancelled": return textSecondary
        case "failed": return danger
        default: return textSecondary
        }
    }

    static func icon(forStatus status: String) -> String {
        switch status {
        case "success": return "checkmark.circle.fill"
        case "issues": return "exclamationmark.triangle.fill"
        case "cancelled": return "stop.circle.fill"
        case "failed": return "xmark.circle.fill"
        default: return "circle"
        }
    }
}

/// Full-window background: deep navy with a restrained blue/cyan glow
/// toward the top, behind all content.
struct ThemeBackground: View {
    var body: some View {
        ZStack {
            Theme.background
            LinearGradient(
                colors: [Theme.accent.opacity(0.16),
                         Theme.accentSoft.opacity(0.05),
                         Color.clear],
                startPoint: .topLeading,
                endPoint: .center)
        }
        .ignoresSafeArea()
    }
}

/// Rounded card surface used across Home/Files/Sync/Activity/Devices.
struct CardModifier: ViewModifier {
    var padding: CGFloat = 16

    func body(content: Content) -> some View {
        content
            .padding(padding)
            .background(Theme.surface)
            .overlay(
                RoundedRectangle(cornerRadius: Theme.cardCornerRadius,
                                 style: .continuous)
                    .stroke(Theme.border, lineWidth: 1))
            .cornerRadius(Theme.cardCornerRadius)
            .shadow(color: Color.black.opacity(0.25), radius: 8, x: 0, y: 4)
    }
}

extension View {
    func syncCard(padding: CGFloat = 16) -> some View {
        modifier(CardModifier(padding: padding))
    }
}
