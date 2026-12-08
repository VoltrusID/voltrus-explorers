use gpui::{BoxShadow, Hsla, Rgba, hsla, point, px, rgb};

use super::scheme::{ColorScheme, luminance};

/// Every colour the UI uses, derived from one colour scheme. Views never
/// hard-code colours: they read these tokens.
#[derive(Debug, Clone)]
pub struct Theme {
    pub name: String,
    pub dark: bool,
    /// Window background, behind content.
    pub bg: Hsla,
    /// Sidebar and inspector: a step away from the content area.
    pub chrome: Hsla,
    /// Behind the tab strip: a shade darker than `bg`, so the active tab,
    /// drawn in `bg`, reads as the top of the page below it.
    pub tab_strip: Hsla,
    /// Laid over the panes of a split tab that do not have focus: the
    /// strip's shade, translucent, so they recede and their values stay
    /// readable.
    pub pane_dim: Hsla,
    /// Cards, inputs and table headers.
    pub surface: Hsla,
    /// Menus, popovers and dialogs.
    pub elevated: Hsla,
    pub fg: Hsla,
    pub fg_muted: Hsla,
    pub fg_dim: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    pub accent: Hsla,
    pub accent_soft: Hsla,
    pub accent_fg: Hsla,
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub info: Hsla,
    /// Distinct line colours for charts and connection badges.
    pub series: [Hsla; 6],
}

/// How strongly `pane_dim` covers an unfocused pane.
pub const PANE_DIM: f32 = 0.3;

const FALLBACK_BACKGROUND: u32 = 0x11_11_13;
const FALLBACK_FOREGROUND: u32 = 0xe4_e4_e7;
const FALLBACK_ACCENT: u32 = 0x22_c5_5e;

impl Theme {
    pub fn from_scheme(name: impl Into<String>, scheme: &ColorScheme) -> Self {
        let bg = scheme.background.unwrap_or(rgb(FALLBACK_BACKGROUND));
        let fg = scheme.foreground.unwrap_or(rgb(FALLBACK_FOREGROUND));
        let dark = luminance(bg) < 0.5;
        let accent = scheme.color(4).unwrap_or(rgb(FALLBACK_ACCENT));
        let color = |index: usize, fallback: u32| scheme.color(index).unwrap_or(rgb(fallback));
        let on_bg = |alpha: f32| -> Hsla { blend(with_alpha(fg, alpha), bg) };

        let chrome = if dark { on_bg(0.03) } else { on_bg(0.025) };
        let tab_strip = darker(bg.into(), if dark { 0.035 } else { 0.04 });
        Self {
            name: name.into(),
            dark,
            bg: bg.into(),
            chrome,
            tab_strip,
            pane_dim: Hsla {
                a: PANE_DIM,
                ..tab_strip
            },
            surface: on_bg(if dark { 0.05 } else { 0.035 }),
            elevated: if dark {
                on_bg(0.07)
            } else {
                rgb(0xff_ff_ff).into()
            },
            fg: fg.into(),
            fg_muted: with_alpha(fg, 0.68).into(),
            fg_dim: with_alpha(fg, 0.42).into(),
            border: on_bg(if dark { 0.10 } else { 0.11 }),
            border_strong: on_bg(if dark { 0.18 } else { 0.2 }),
            hover: with_alpha(fg, 0.06).into(),
            selected: with_alpha(accent, if dark { 0.16 } else { 0.12 }).into(),
            accent: accent.into(),
            accent_soft: with_alpha(accent, 0.12).into(),
            accent_fg: if luminance(accent) > 0.6 {
                rgb(0x00_00_00).into()
            } else {
                rgb(0xff_ff_ff).into()
            },
            success: color(2, 0x22_c5_5e).into(),
            warning: color(3, 0xf5_9e_0b).into(),
            danger: color(1, 0xef_44_44).into(),
            info: color(6, 0x38_bd_f8).into(),
            series: [
                accent.into(),
                color(6, 0x38_bd_f8).into(),
                color(3, 0xf5_9e_0b).into(),
                color(5, 0xa7_8b_fa).into(),
                color(1, 0xf8_71_71).into(),
                color(12, 0x60_a5_fa).into(),
            ],
        }
    }

    pub fn series(&self, index: usize) -> Hsla {
        self.series[index % self.series.len()]
    }

    /// Shadow for things that float above the page.
    pub fn shadow(&self, elevation: Elevation) -> Vec<BoxShadow> {
        let strength = if self.dark { 1.0 } else { 0.55 };
        let layer = |offset: f32, blur: f32, opacity: f32| BoxShadow {
            color: hsla(0.0, 0.0, 0.0, opacity * strength),
            offset: point(px(0.0), px(offset)),
            blur_radius: px(blur),
            spread_radius: px(0.0),
        };
        match elevation {
            Elevation::Raised => vec![layer(1.0, 2.0, 0.18)],
            Elevation::Popover => vec![layer(2.0, 6.0, 0.22), layer(8.0, 24.0, 0.18)],
            Elevation::Modal => vec![layer(4.0, 12.0, 0.25), layer(16.0, 48.0, 0.3)],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Elevation {
    Raised,
    Popover,
    Modal,
}

fn with_alpha(color: Rgba, alpha: f32) -> Rgba {
    Rgba { a: alpha, ..color }
}

/// `color` with its lightness lowered by `amount` (0–1), hue kept.
fn darker(color: Hsla, amount: f32) -> Hsla {
    Hsla {
        l: (color.l - amount).max(0.0),
        ..color
    }
}

/// Composite a translucent colour over an opaque one.
fn blend(top: Rgba, bottom: Rgba) -> Hsla {
    let mix = |top_channel: f32, bottom_channel: f32| {
        top_channel * top.a + bottom_channel * (1.0 - top.a)
    };
    Rgba {
        r: mix(top.r, bottom.r),
        g: mix(top.g, bottom.g),
        b: mix(top.b, bottom.b),
        a: 1.0,
    }
    .into()
}

#[cfg(test)]
mod tests {
    use gpui::{Hsla, Rgba};

    use super::blend;
    use crate::theme::{DEFAULT_DARK, DEFAULT_LIGHT, ThemeCatalog};

    /// WCAG contrast ratio between two opaque colours.
    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let relative = |color: Hsla| {
            let color = Rgba::from(color);
            let linear = |channel: f32| {
                if channel <= 0.039_28 {
                    channel / 12.92
                } else {
                    ((channel + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
        };
        let (light, dark) = {
            let (a, b) = (relative(a), relative(b));
            if a > b { (a, b) } else { (b, a) }
        };
        (light + 0.05) / (dark + 0.05)
    }

    /// An unfocused pane is dimmed with `pane_dim`: it must recede, yet its
    /// values (drawn in `fg`) must keep WCAG AA contrast for body text (4.5:1).
    /// At 0.3 the house themes keep 7.6:1 (dark) and 6.3:1 (light).
    #[test]
    fn a_dimmed_pane_stays_readable() {
        let catalog = ThemeCatalog::bundled();
        for name in [DEFAULT_DARK, DEFAULT_LIGHT] {
            let theme = catalog.get(name).expect("a house theme");
            assert_eq!(theme.pane_dim.h, theme.tab_strip.h, "{name}");
            assert!((0.2..=0.5).contains(&theme.pane_dim.a), "{name}");
            let dim = Rgba::from(theme.pane_dim);
            let page = blend(dim, theme.bg.into());
            let value = blend(dim, theme.fg.into());
            let dimmed = contrast(value, page);
            let plain = contrast(theme.fg, theme.bg);
            assert!(dimmed < plain, "{name}: dimming lowers the contrast");
            assert!(
                dimmed >= 4.5,
                "{name}: dimmed values keep a 4.5:1 contrast, got {dimmed:.1}"
            );
        }
    }

    /// The active tab is drawn in `bg` on the strip: the strip must be a
    /// shade darker in both house themes, with the same hue.
    #[test]
    fn the_tab_strip_is_a_shade_darker_than_the_page() {
        let catalog = ThemeCatalog::bundled();
        for name in [DEFAULT_DARK, DEFAULT_LIGHT] {
            let theme = catalog.get(name).expect("a house theme");
            let step = theme.bg.l - theme.tab_strip.l;
            assert!(
                (0.02..0.06).contains(&step),
                "{name}: strip {:?} vs page {:?}",
                theme.tab_strip,
                theme.bg
            );
            assert_eq!(theme.tab_strip.h, theme.bg.h, "{name}");
        }
    }
}
