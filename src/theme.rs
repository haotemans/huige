//! Apple-native translucent frosted glass theme (Lavender #6858DC accent).

use gpui::{App, BoxShadow, SharedString, hsla, point, px, rgb, rgba};
use gpui_component::{Theme, ThemeMode};

// Backward-compatible core palette tokens (kept in sync with the lavender glass theme).
pub const SURFACE: u32 = 0xffffff;
pub const TOOLBAR: u32 = 0xf6f6fb;
pub const CANVAS: u32 = 0xf0f1f7;
pub const TEXT: u32 = 0x1c1c22;
pub const MUTED: u32 = 0x636370;
pub const BORDER: u32 = 0xe2e3ee;
pub const SELECTED: u32 = 0xefebfd;
pub const ACCENT: u32 = 0x6858dc;

// Extended Apple-native frosted glass & Lavender accent tokens.
pub const ACCENT_HOVER: u32 = 0x5747c8;
pub const ACCENT_ACTIVE: u32 = 0x4b3cb8;
pub const ACCENT_TEXT: u32 = 0x5443c6;

// Translucent RGBA surfaces (work with WindowBackgroundAppearance::Blurred).
pub const GLASS_WINDOW: u32 = 0xf5f6fab8;
pub const GLASS_BAR: u32 = 0xffffffc2;
pub const GLASS_SIDEBAR: u32 = 0xffffffb8;
pub const GLASS_CARD: u32 = 0xffffffd6;
pub const GLASS_PILL: u32 = 0xffffffe6;
pub const GLASS_TRACK: u32 = 0x0f172a12;
pub const GLASS_CANVAS: u32 = 0xf1f3f894;
pub const GLASS_HAIRLINE: u32 = 0x0f172a14;
pub const GLASS_SPECULAR: u32 = 0xffffffcc;

/// Preferred cross-platform sans-serif CJK UI fonts in priority order.
const UI_FONT_CANDIDATES: &[&str] = &[
    "HarmonyOS Sans SC",
    "MiSans",
    "PingFang SC",
    "Noto Sans SC",
    "Noto Sans CJK SC",
    "Microsoft YaHei UI",
    "Microsoft YaHei",
    "WenQuanYi Zen Hei",
];

/// Resolves the best installed cross-platform CJK sans-serif font on the host OS.
pub fn resolve_ui_font(cx: &App) -> SharedString {
    SharedString::from(preferred_ui_font(&cx.text_system().all_font_names()))
}

fn preferred_ui_font(available: &[String]) -> &'static str {
    UI_FONT_CANDIDATES
        .iter()
        .copied()
        .find(|candidate| {
            available
                .iter()
                .any(|name| name.eq_ignore_ascii_case(candidate))
        })
        .unwrap_or(".SystemUIFont")
}

/// Applies the Apple-native translucent glass + Lavender theme to `gpui-component` globally.
pub fn apply_apple_glass_theme(cx: &mut App) -> SharedString {
    Theme::change(ThemeMode::Light, None, cx);
    let font_family = resolve_ui_font(cx);
    let theme = Theme::global_mut(cx);
    theme.font_family = font_family.clone();
    theme.font_size = px(13.5);
    theme.radius = px(8.);
    theme.radius_lg = px(14.);
    theme.shadow = true;

    // Lavender primary & soft glass borders across gpui-component controls.
    theme.colors.primary = rgb(ACCENT).into();
    theme.colors.primary_hover = rgb(ACCENT_HOVER).into();
    theme.colors.primary_active = rgb(ACCENT_ACTIVE).into();
    theme.colors.primary_foreground = rgb(0xffffff).into();
    theme.colors.accent = rgb(SELECTED).into();
    theme.colors.accent_foreground = rgb(ACCENT_TEXT).into();
    theme.colors.ring = rgba(0x6858dc48).into();
    theme.colors.border = rgba(GLASS_HAIRLINE).into();
    theme.colors.background = rgba(GLASS_CARD).into();

    font_family
}

/// Subtle ambient elevation for grouped glass cards and segmented active pills.
pub fn card_shadow() -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: hsla(230. / 360., 0.35, 0.12, 0.06),
        offset: point(px(0.), px(2.)),
        blur_radius: px(8.),
        spread_radius: px(0.),
    }]
}

/// Soft Liquid Glass floating pill shadow for the bottom canvas toolbar.
pub fn pill_shadow() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: hsla(230. / 360., 0.35, 0.10, 0.12),
            offset: point(px(0.), px(8.)),
            blur_radius: px(24.),
            spread_radius: px(0.),
        },
        BoxShadow {
            color: hsla(230. / 360., 0.35, 0.10, 0.05),
            offset: point(px(0.), px(2.)),
            blur_radius: px(6.),
            spread_radius: px(0.),
        },
    ]
}

/// Paper-like elevation shadow for artwork floating above the studio canvas.
pub fn artwork_shadow() -> Vec<BoxShadow> {
    vec![
        BoxShadow {
            color: hsla(230. / 360., 0.30, 0.10, 0.18),
            offset: point(px(0.), px(16.)),
            blur_radius: px(36.),
            spread_radius: px(0.),
        },
        BoxShadow {
            color: hsla(230. / 360., 0.30, 0.10, 0.08),
            offset: point(px(0.), px(4.)),
            blur_radius: px(12.),
            spread_radius: px(0.),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::preferred_ui_font;

    #[test]
    fn ui_font_resolution_respects_priority_and_falls_back_to_system() {
        let names = [
            "Microsoft YaHei UI",
            "Noto Sans SC",
            "MiSans",
            "harmonyos sans sc",
        ]
        .map(String::from);
        assert_eq!(preferred_ui_font(&names), "HarmonyOS Sans SC");
        assert_eq!(preferred_ui_font(&names[..3]), "MiSans");
        assert_eq!(preferred_ui_font(&names[..2]), "Noto Sans SC");
        assert_eq!(preferred_ui_font(&names[..1]), "Microsoft YaHei UI");
        assert_eq!(preferred_ui_font(&["Unrelated".into()]), ".SystemUIFont");
    }
}
