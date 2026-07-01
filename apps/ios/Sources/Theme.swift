import SwiftUI

/// Brand palette for FUTO Notes.
/// Primary orange, danger red, and light/dark backgrounds/surfaces.
enum Theme {
    /// Adaptive primary orange: light #F26B1F, dark #FF7A33.
    static let primary = Color.adaptive(
        light: Color(hex: 0xF26B1F),
        dark: Color(hex: 0xFF7A33)
    )

    /// Danger red #DC2626.
    static let danger = Color(hex: 0xDC2626)

    /// App background: light #FCFCFC, dark #1A1A1A.
    static let background = Color.adaptive(
        light: Color(hex: 0xFCFCFC),
        dark: Color(hex: 0x1A1A1A)
    )

    /// Surface (cards, grouped rows): light #F2F2F2, dark #171717.
    static let surface = Color.adaptive(
        light: Color(hex: 0xF2F2F2),
        dark: Color(hex: 0x171717)
    )

    // ── Floating tab bar / compose FAB (Figma "App Concepts" navbar) ──
    // The concept's accent + neutral tokens, each made adaptive so the floating
    // surface reads correctly in dark mode too.

    /// Active-tab accent (icon + label + indicator dot). Light: accent/600
    /// #B26400; dark: accent/400 #FAB862 for contrast on a dark pill.
    static let accent = Color.adaptive(
        light: Color(hex: 0xB26400),
        dark: Color(hex: 0xFAB862)
    )

    /// Fill of the active-tab pill behind the accent icon/label. Light:
    /// accent/50 #FBF2E9; dark: a dim warm tint.
    static let accentSoft = Color.adaptive(
        light: Color(hex: 0xFBF2E9),
        dark: Color(hex: 0x3A2C18)
    )

    /// Warm glow behind the compose FAB (accent/400 #FAB862).
    static let accentGlow = Color(hex: 0xFAB862)

    /// Inactive tab icon + label (neutral/700 #606060 light).
    static let tabInactive = Color.adaptive(
        light: Color(hex: 0x606060),
        dark: Color(hex: 0x9A9A9A)
    )

    /// Floating navbar / FAB surface (neutral/50 #F7F7F7 light).
    static let floatingSurface = Color.adaptive(
        light: Color(hex: 0xF7F7F7),
        dark: Color(hex: 0x1F1F1F)
    )

    /// Hairline border on the floating navbar / FAB (#E6E6E6 light).
    static let hairline = Color.adaptive(
        light: Color(hex: 0xE6E6E6),
        dark: Color(hex: 0x333333)
    )
}

extension Color {
    /// Build a Color from a 24-bit hex literal, e.g. 0xF26B1F.
    init(hex: UInt32, alpha: Double = 1.0) {
        let r = Double((hex >> 16) & 0xFF) / 255.0
        let g = Double((hex >> 8) & 0xFF) / 255.0
        let b = Double(hex & 0xFF) / 255.0
        self.init(.sRGB, red: r, green: g, blue: b, opacity: alpha)
    }

    /// A color that resolves differently for light and dark UI styles.
    static func adaptive(light: Color, dark: Color) -> Color {
        Color(uiColor: UIColor { traits in
            traits.userInterfaceStyle == .dark
                ? UIColor(dark)
                : UIColor(light)
        })
    }
}
