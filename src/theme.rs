use gpui::WindowAppearance;

use crate::{
    settings::Theme,
    updates::{Phase, Updates},
};

/// Panel colors as 0xRRGGBB. The status badge and tray icon do not change with the theme.
pub struct Palette {
    pub background: u32,
    pub border: u32,
    pub ink: u32,
    pub muted: u32,
    pub line: u32,
    pub accent: u32,
    pub accent_hover: u32,
    pub control_hover: u32,
    pub control_active: u32,
    pub row_hover: u32,
    pub column_header: u32,
    pub warning_background: u32,
    pub warning_text: u32,
    pub version: u32,
    pub package_icon: u32,
    pub scroll_thumb: u32,
    pub switch_off: u32,
    /// Behind white text on destructive buttons.
    pub danger: u32,
    pub tip_background: u32,
}

const LIGHT: Palette = Palette {
    background: 0xffffff,
    border: 0xc4cedc,
    ink: 0x192338,
    muted: 0x596980,
    line: 0xe0e6ef,
    accent: 0x265ad7,
    accent_hover: 0x1c48ad,
    control_hover: 0xeef1f6,
    control_active: 0xe6efff,
    row_hover: 0xf3f7ff,
    column_header: 0xf1f5fb,
    warning_background: 0xfff2eb,
    warning_text: 0x963720,
    version: 0x344b6a,
    package_icon: 0x7586a1,
    scroll_thumb: 0xb3c2d9,
    switch_off: 0xb3c2d9,
    danger: 0xb3261e,
    tip_background: 0xffffff,
};

const DARK: Palette = Palette {
    background: 0x171c26,
    border: 0x333c4d,
    ink: 0xe7ecf5,
    muted: 0x9ba8bd,
    line: 0x2a3241,
    accent: 0x3567df,
    accent_hover: 0x4677ec,
    control_hover: 0x252d3b,
    control_active: 0x22345a,
    row_hover: 0x1f2735,
    column_header: 0x1e2532,
    warning_background: 0x3a251f,
    warning_text: 0xffb4a0,
    version: 0xbccbe3,
    package_icon: 0x8494b0,
    scroll_thumb: 0x48566e,
    switch_off: 0x48566e,
    danger: 0xc4392f,
    tip_background: 0x252d3b,
};

/// On Linux GPUI takes this from the XDG desktop portal's `color-scheme` setting, where
/// "no preference" counts as light.
impl From<WindowAppearance> for Theme {
    fn from(appearance: WindowAppearance) -> Self {
        match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Self::Dark,
            WindowAppearance::Light | WindowAppearance::VibrantLight => Self::Light,
        }
    }
}

impl Theme {
    pub fn palette(self) -> &'static Palette {
        match self {
            Self::Light => &LIGHT,
            Self::Dark => &DARK,
        }
    }

    /// The summary line reuses the badge color, lightened where needed to stay readable.
    pub fn status_text(self, updates: &Updates) -> u32 {
        match self {
            Self::Light => crate::icons::status(updates).1,
            Self::Dark => match updates.phase {
                Phase::Checking => 0x9fb2cf,
                Phase::Partial => 0xf0a35e,
                Phase::Failed => 0xf58d76,
                Phase::Ready if updates.packages.is_empty() => 0x4fd1a5,
                Phase::Ready => 0x86abff,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{dnf::Report, updates::package};

    fn contrast(a: u32, b: u32) -> f64 {
        let luminance = |color: u32| {
            [(16, 0.2126), (8, 0.7152), (0, 0.0722)]
                .into_iter()
                .map(|(shift, weight)| {
                    let c = f64::from((color >> shift) & 0xff) / 255.;
                    weight
                        * if c <= 0.04045 {
                            c / 12.92
                        } else {
                            ((c + 0.055) / 1.055).powf(2.4)
                        }
                })
                .sum::<f64>()
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn window_appearance_maps_to_a_theme() {
        for (appearance, theme) in [
            (WindowAppearance::Light, Theme::Light),
            (WindowAppearance::VibrantLight, Theme::Light),
            (WindowAppearance::Dark, Theme::Dark),
            (WindowAppearance::VibrantDark, Theme::Dark),
        ] {
            assert_eq!(Theme::from(appearance), theme);
        }
    }

    #[test]
    fn tooltips_match_the_theme() {
        for theme in [Theme::Light, Theme::Dark] {
            let p = theme.palette();
            let ratio = contrast(p.tip_background, p.background);
            assert!(ratio < 2., "{theme:?} tooltip is inverted ({ratio:.1})");
        }
    }

    #[test]
    fn text_is_readable_in_both_themes() {
        let mut states = vec![Updates::default()];
        for report in [
            Report::Complete(vec![]),
            Report::Complete(vec![package("rpm")]),
            Report::Partial(vec![], "Offline".into()),
            Report::Failed("Offline".into()),
        ] {
            let mut state = Updates::default();
            state.finish(report);
            states.push(state);
        }
        for theme in [Theme::Light, Theme::Dark] {
            let p = theme.palette();
            let pairs = [
                (p.ink, p.background),
                (p.muted, p.background),
                (p.muted, p.column_header),
                (p.muted, p.control_hover),
                (p.version, p.row_hover),
                (p.warning_text, p.warning_background),
                (0xffffff, p.accent),
                (0xffffff, p.danger),
                (p.warning_text, p.background),
                (p.ink, p.tip_background),
            ];
            for (text, background) in pairs {
                let ratio = contrast(text, background);
                assert!(
                    ratio >= 4.5,
                    "{theme:?} {text:06x}/{background:06x} {ratio}"
                );
            }
            for state in &states {
                let color = theme.status_text(state);
                let ratio = contrast(color, p.background);
                // The light badge colors predate the themes and keep their look.
                assert!(ratio >= 4., "{theme:?} {color:06x} {ratio}");
            }
        }
    }
}
