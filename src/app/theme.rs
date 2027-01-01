//! The four themes.

use crate::core::Theme;
use gpui_kit::{
    App, Window, WindowAppearance,
    component::{Theme as ActiveTheme, ThemeMode, ThemeRegistry},
};

const THEMES: &str = include_str!("../../assets/themes.json");
const LIGHT: &str = "rBittorrent Light";
const DARK: &str = "rBittorrent Dark";
const GREY: &str = "rBittorrent Grey";

/// Names a theme for the user.
pub fn name(theme: Theme) -> &'static str {
    match theme {
        Theme::System => "System",
        Theme::Light => "Light",
        Theme::Dark => "Dark",
        Theme::Grey => "Grey",
    }
}

/// Makes the themes available. Call this once, after `gpui_kit::init`.
pub fn load(cx: &mut App) {
    ThemeRegistry::global_mut(cx)
        .load_themes_from_str(THEMES)
        .expect("assets/themes.json is valid, which a test checks");
}

/// Switches every window to a theme. `System` looks like `system`.
pub fn apply(theme: Theme, system: WindowAppearance, window: &mut Window, cx: &mut App) {
    let themes = ThemeRegistry::global(cx).themes();
    let light = themes[LIGHT].clone();
    // Grey counts as a dark theme too, and the library has room for one at a time.
    let dark = themes[if theme == Theme::Grey { GREY } else { DARK }].clone();
    let active = ActiveTheme::global_mut(cx);
    active.light_theme = light;
    active.dark_theme = dark;
    let mode = match theme {
        Theme::System => system.into(),
        Theme::Light => ThemeMode::Light,
        Theme::Dark | Theme::Grey => ThemeMode::Dark,
    };
    ActiveTheme::change(mode, Some(window), cx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{Empty, Hsla, Rgba, TestAppContext, WindowOptions, prelude::*};

    /// How much light a colour gives off, as WCAG 2 defines it.
    fn luminance(color: Hsla) -> f32 {
        let linear = |channel: f32| {
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        };
        let color = Rgba::from(color);
        0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
    }

    fn contrast(one: Hsla, other: Hsla) -> f32 {
        let (one, other) = (luminance(one), luminance(other));
        (one.max(other) + 0.05) / (one.min(other) + 0.05)
    }

    #[gpui_kit::test]
    async fn text_is_readable_in_every_theme(cx: &mut TestAppContext) {
        let window = open(cx).await;
        for theme in Theme::ALL {
            let unreadable = window
                .update(cx, |_, window, cx| {
                    apply(theme, WindowAppearance::Light, window, cx);
                    let colors = ActiveTheme::global(cx).colors;
                    let page = colors.background;
                    // Some of these are see-through, so they are drawn on the page first.
                    let (head, main, button, danger) = (
                        page.blend(colors.table_head),
                        page.blend(colors.button_primary),
                        page.blend(colors.button),
                        page.blend(colors.button_danger),
                    );
                    [
                        ("text", colors.foreground, page),
                        ("quiet text", colors.muted_foreground, page),
                        ("errors", colors.danger, page),
                        ("popups", colors.popover_foreground, colors.popover),
                        ("quiet popups", colors.muted_foreground, colors.popover),
                        ("sidebar", colors.sidebar_foreground, colors.sidebar),
                        ("counts", colors.muted_foreground, colors.sidebar),
                        (
                            "filter",
                            colors.sidebar_accent_foreground,
                            colors.sidebar_accent,
                        ),
                        (
                            "filter count",
                            colors.muted_foreground,
                            colors.sidebar_accent,
                        ),
                        ("tabs", colors.tab_foreground, page),
                        ("open tab", colors.tab_active_foreground, page),
                        ("table head", colors.table_head_foreground, head),
                        ("main button", colors.button_primary_foreground, main),
                        ("button", colors.button_foreground, button),
                        ("danger button", colors.button_danger_foreground, danger),
                    ]
                    .into_iter()
                    .map(|(name, text, behind)| (name, contrast(behind.blend(text), behind)))
                    .filter(|&(_, contrast)| contrast < 4.5)
                    .collect::<Vec<_>>()
                })
                .unwrap();
            assert!(unreadable.is_empty(), "{theme:?}: {unreadable:?}");
        }
    }

    #[gpui_kit::test]
    async fn every_theme_looks_different(cx: &mut TestAppContext) {
        let window = open(cx).await;
        let mut background = |theme| {
            window
                .update(cx, |_, window, cx| {
                    apply(theme, WindowAppearance::Light, window, cx);
                    ActiveTheme::global(cx).background
                })
                .unwrap()
        };
        let light = background(Theme::Light);
        let dark = background(Theme::Dark);
        let grey = background(Theme::Grey);

        assert!(luminance(light) > luminance(grey));
        assert!(luminance(grey) > luminance(dark));
        assert_eq!(background(Theme::Dark), dark);
    }

    async fn open(cx: &mut TestAppContext) -> gpui_kit::WindowHandle<Empty> {
        cx.update(|cx| {
            gpui_kit::init(cx);
            load(cx);
            cx.open_window(WindowOptions::default(), |_, cx| cx.new(|_| Empty))
        })
        .await
        .unwrap()
    }
}
