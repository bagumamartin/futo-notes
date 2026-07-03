//! App-wide theme. The color tokens are the exact table from
//! `docs/spec/settings-visual.md` (§Color tokens) — the shared design tokens
//! all shells map into their own theming. No component outside this module
//! hardcodes a color.

use gpui::{hsla, rgb, App, Global, Hsla, SharedString, Window, WindowAppearance};
use serde::{Deserialize, Serialize};

/// The persisted appearance preference (`preferences.theme` in
/// `.app-state.json`): Auto tracks the system setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Auto,
    Dark,
    Light,
}

impl ThemeMode {
    pub fn label(&self) -> SharedString {
        match self {
            ThemeMode::Auto => "Auto".into(),
            ThemeMode::Dark => "Dark".into(),
            ThemeMode::Light => "Light".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeColors {
    pub primary: Hsla,
    pub primary_hover: Hsla,
    pub text: Hsla,
    pub border: Hsla,
    pub surface: Hsla,
    pub muted: Hsla,
    pub bg: Hsla,
    pub danger: Hsla,
    /// Overlay base (`--ink-rgb`); use [`Theme::overlay`] for the standard
    /// 0.35-alpha scrim.
    pub ink: Hsla,
}

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// Light palette — settings-visual.md token table, Light column.
pub fn light_colors() -> ThemeColors {
    ThemeColors {
        primary: c(0xF26B1F),
        primary_hover: c(0xD9550F),
        text: c(0x0F0F0F),
        border: c(0xE5E5E5),
        surface: c(0xF2F2F2),
        muted: c(0x737373),
        bg: c(0xFCFCFC),
        danger: c(0xDC2626),
        ink: c(0x0F0F0F),
    }
}

/// Dark palette — settings-visual.md token table, Dark column.
pub fn dark_colors() -> ThemeColors {
    ThemeColors {
        primary: c(0xFF7A33),
        primary_hover: c(0xFF9559),
        text: c(0xFAFAFA),
        border: c(0x262626),
        surface: c(0x171717),
        muted: c(0xA3A3A3),
        bg: c(0x0A0A0A),
        danger: c(0xEF4444),
        ink: c(0xFAFAFA),
    }
}

#[derive(Debug, Clone)]
pub struct Theme {
    pub mode: ThemeMode,
    pub dark: bool,
    pub colors: ThemeColors,
}

impl Global for Theme {}

impl Theme {
    pub fn resolve(mode: ThemeMode, appearance: WindowAppearance) -> Theme {
        let dark = match mode {
            ThemeMode::Dark => true,
            ThemeMode::Light => false,
            ThemeMode::Auto => matches!(
                appearance,
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        };
        Theme {
            mode,
            dark,
            colors: if dark { dark_colors() } else { light_colors() },
        }
    }

    /// The standard modal scrim: `rgba(--ink-rgb, 0.35)`.
    pub fn overlay(&self) -> Hsla {
        let ink = self.colors.ink;
        hsla(ink.h, ink.s, ink.l, 0.35)
    }
}

/// Convenience accessor used by every render fn.
pub fn theme(cx: &App) -> &Theme {
    cx.global::<Theme>()
}

/// Re-resolve the global theme (mode change or system appearance change) and
/// repaint. Persisting the mode is the caller's job.
pub fn apply_theme_mode(mode: ThemeMode, window: &Window, cx: &mut App) {
    let next = Theme::resolve(mode, window.appearance());
    cx.set_global(next);
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_resolution_matrix() {
        for (mode, appearance, want_dark) in [
            (ThemeMode::Light, WindowAppearance::Dark, false),
            (ThemeMode::Dark, WindowAppearance::Light, true),
            (ThemeMode::Auto, WindowAppearance::Dark, true),
            (ThemeMode::Auto, WindowAppearance::VibrantDark, true),
            (ThemeMode::Auto, WindowAppearance::Light, false),
            (ThemeMode::Auto, WindowAppearance::VibrantLight, false),
        ] {
            let t = Theme::resolve(mode, appearance);
            assert_eq!(t.dark, want_dark, "{mode:?} {appearance:?}");
        }
    }

    #[test]
    fn theme_mode_serde_matches_app_state_strings() {
        // `.app-state.json` stores "auto" | "dark" | "light".
        assert_eq!(serde_json::to_string(&ThemeMode::Auto).unwrap(), "\"auto\"");
        assert_eq!(
            serde_json::from_str::<ThemeMode>("\"dark\"").unwrap(),
            ThemeMode::Dark
        );
    }
}
