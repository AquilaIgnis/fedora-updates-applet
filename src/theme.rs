use gpui::WindowAppearance;

use crate::{
    settings::{Colors, Theme},
    updates::{Phase, Updates},
};

/// Panel colors as 0xRRGGBB. The status badge and tray icon do not change with the theme.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    pub background: u32,
    pub border: u32,
    pub ink: u32,
    pub muted: u32,
    pub line: u32,
    pub accent: u32,
    pub accent_hover: u32,
    /// Text on an accent background.
    pub on_accent: u32,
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
    /// Behind the text of destructive buttons.
    pub danger: u32,
    pub on_danger: u32,
    pub tip_background: u32,
    /// The refresh button and the selected segment.
    pub button: u32,
    pub on_button: u32,
    pub button_hover: u32,
    pub cancel_button: u32,
    pub switch_on: u32,
    pub knob_on: u32,
    pub knob_off: u32,
    /// Section and column headers.
    pub header_text: u32,
    /// Gear, close, clock and trash. Package icons have their own shade.
    pub icon: u32,
}

const WHITE: u32 = 0xffffff;
const BLACK: u32 = 0x000000;

/// Blends `amount` of `b` into `a`.
fn mix(a: u32, b: u32, amount: f64) -> u32 {
    [16, 8, 0].into_iter().fold(0, |color, shift| {
        let channel = |value: u32| f64::from((value >> shift) & 0xff);
        let mixed = channel(a) + (channel(b) - channel(a)) * amount;
        color | ((mixed.round() as u32) << shift)
    })
}

/// The WCAG contrast ratio, from 1 to 21.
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

/// Text for a colored button. The panel's own color is preferred over black where it reads
/// well, as dark palettes such as Catppuccin intend.
fn readable_on(background: u32, panel: u32) -> u32 {
    let panel_contrast = contrast(panel, background);
    if panel_contrast >= 4.5 && panel_contrast > contrast(WHITE, background) {
        panel
    } else if contrast(WHITE, background) >= contrast(BLACK, background) {
        WHITE
    } else {
        BLACK
    }
}

impl Palette {
    /// Applies the user's colors. General colors come first and shade their relatives,
    /// then each specific key overrides one thing.
    fn customize(mut self, colors: Colors) -> Self {
        self.general(colors);
        self.specific(colors);
        self
    }

    fn general(&mut self, colors: Colors) {
        if colors.background.is_some() || colors.text.is_some() {
            let background = colors.background.unwrap_or(self.background);
            let ink = colors.text.unwrap_or(self.ink);
            let shade = |amount| mix(background, ink, amount);
            self.background = background;
            self.ink = ink;
            self.muted = shade(0.7);
            self.version = shade(0.85);
            self.package_icon = shade(0.6);
            self.column_header = shade(0.05);
            self.row_hover = shade(0.06);
            self.tip_background = shade(0.08);
            self.control_hover = shade(0.09);
            self.line = shade(0.12);
            self.border = shade(0.22);
            self.scroll_thumb = shade(0.28);
            self.switch_off = shade(0.28);
            self.warning_background = mix(background, self.warning_text, 0.15);
        }
        if let Some(muted) = colors.muted {
            self.muted = muted;
            self.package_icon = muted;
        }
        if let Some(accent) = colors.accent {
            self.accent = accent;
            self.on_accent = readable_on(accent, self.background);
            self.accent_hover = mix(accent, self.ink, 0.15);
        }
        if colors.accent.is_some() || colors.background.is_some() {
            self.control_active = mix(self.background, self.accent, 0.2);
        }
        if let Some(danger) = colors.danger {
            self.danger = danger;
            self.on_danger = readable_on(danger, self.background);
        }
        // These start out matching the colors above.
        self.button = self.accent;
        self.on_button = self.on_accent;
        self.button_hover = self.accent_hover;
        self.switch_on = self.accent;
        self.knob_on = self.on_accent;
        self.cancel_button = self.control_hover;
        self.header_text = self.muted;
        self.icon = self.muted;
    }

    fn specific(&mut self, colors: Colors) {
        if let Some(button) = colors.button {
            self.button = button;
            self.on_button = readable_on(button, self.background);
            self.button_hover = mix(button, self.ink, 0.15);
        }
        if let Some(switch) = colors.switch_on {
            self.switch_on = switch;
            self.knob_on = readable_on(switch, self.background);
        }
        if let Some(knob) = colors.switch_knob {
            (self.knob_on, self.knob_off) = (knob, knob);
        }
        if let Some(icon) = colors.icon {
            (self.icon, self.package_icon) = (icon, icon);
        }
        for (slot, color) in [
            (&mut self.on_button, colors.button_text),
            (&mut self.button_hover, colors.button_hover),
            (&mut self.cancel_button, colors.cancel_button),
            (&mut self.on_danger, colors.danger_text),
            (&mut self.switch_off, colors.switch_off),
            (&mut self.header_text, colors.header_text),
            (&mut self.version, colors.version_text),
            (&mut self.warning_text, colors.warning_text),
            (&mut self.border, colors.border),
            (&mut self.line, colors.divider),
            (&mut self.column_header, colors.section_background),
            (&mut self.row_hover, colors.row_hover),
            (&mut self.tip_background, colors.tooltip_background),
            (&mut self.warning_background, colors.warning_background),
            (&mut self.scroll_thumb, colors.scrollbar),
            (&mut self.control_hover, colors.control_background),
            (&mut self.control_active, colors.control_active),
        ] {
            if let Some(color) = color {
                *slot = color;
            }
        }
        // The cancel button sits on the control color unless it has its own.
        if colors.cancel_button.is_none() {
            self.cancel_button = self.control_hover;
        }
    }
}

const LIGHT: Palette = Palette {
    background: 0xffffff,
    border: 0xc4cedc,
    ink: 0x192338,
    muted: 0x596980,
    line: 0xe0e6ef,
    accent: 0x265ad7,
    accent_hover: 0x1c48ad,
    on_accent: WHITE,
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
    on_danger: WHITE,
    tip_background: 0xffffff,
    button: 0x265ad7,
    on_button: WHITE,
    button_hover: 0x1c48ad,
    cancel_button: 0xeef1f6,
    switch_on: 0x265ad7,
    knob_on: WHITE,
    knob_off: WHITE,
    header_text: 0x596980,
    icon: 0x596980,
};

const DARK: Palette = Palette {
    background: 0x171c26,
    border: 0x333c4d,
    ink: 0xe7ecf5,
    muted: 0x9ba8bd,
    line: 0x2a3241,
    accent: 0x3567df,
    accent_hover: 0x4677ec,
    on_accent: WHITE,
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
    on_danger: WHITE,
    tip_background: 0x252d3b,
    button: 0x3567df,
    on_button: WHITE,
    button_hover: 0x4677ec,
    cancel_button: 0x252d3b,
    switch_on: 0x3567df,
    knob_on: WHITE,
    knob_off: WHITE,
    header_text: 0x9ba8bd,
    icon: 0x9ba8bd,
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
    pub fn palette(self, colors: Colors) -> Palette {
        match self {
            Self::Light => LIGHT,
            Self::Dark => DARK,
        }
        .customize(colors)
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
    use crate::{config::Config, settings::Settings};
    use crate::{dnf::Report, updates::package};

    #[test]
    fn colors_change_only_what_the_user_set() {
        for theme in [Theme::Light, Theme::Dark] {
            let builtin = theme.palette(Colors::default());
            let accent_only = theme.palette(Colors {
                accent: Some(0x89b4fa),
                ..Default::default()
            });
            assert_eq!(accent_only.accent, 0x89b4fa);
            assert!(contrast(accent_only.on_accent, accent_only.accent) >= 4.5);
            assert_eq!(accent_only.background, builtin.background);
            assert_eq!(accent_only.line, builtin.line);
            assert_eq!(accent_only.danger, builtin.danger);
        }
    }

    #[test]
    fn a_custom_background_and_text_carry_through_to_readable_shades() {
        // Catppuccin Mocha and Latte.
        for (theme, background, text, accent, on_accent) in [
            (Theme::Dark, 0x1e1e2e, 0xcdd6f4, 0x89b4fa, 0x1e1e2e),
            (Theme::Light, 0xeff1f5, 0x4c4f69, 0x1e66f5, WHITE),
        ] {
            let p = theme.palette(Colors {
                background: Some(background),
                text: Some(text),
                accent: Some(accent),
                ..Default::default()
            });
            assert_eq!(
                (p.background, p.ink, p.on_accent),
                (background, text, on_accent)
            );
            for surface in [p.column_header, p.row_hover, p.tip_background, p.line] {
                assert!(surface != background && contrast(surface, background) < 2.);
            }
            assert!(contrast(p.muted, p.background) >= 3.);
            assert!(contrast(p.ink, p.tip_background) >= 4.5);
        }
    }

    /// Where each color key must show up.
    type Field = fn(&Palette) -> u32;
    const FIELDS: &[(&str, Field)] = &[
        ("background", |p| p.background),
        ("text", |p| p.ink),
        ("muted", |p| p.muted),
        ("accent", |p| p.accent),
        ("danger", |p| p.danger),
        ("button", |p| p.button),
        ("button_text", |p| p.on_button),
        ("button_hover", |p| p.button_hover),
        ("cancel_button", |p| p.cancel_button),
        ("danger_text", |p| p.on_danger),
        ("switch_on", |p| p.switch_on),
        ("switch_off", |p| p.switch_off),
        ("switch_knob", |p| p.knob_off),
        ("header_text", |p| p.header_text),
        ("version_text", |p| p.version),
        ("warning_text", |p| p.warning_text),
        ("border", |p| p.border),
        ("divider", |p| p.line),
        ("section_background", |p| p.column_header),
        ("row_hover", |p| p.row_hover),
        ("tooltip_background", |p| p.tip_background),
        ("warning_background", |p| p.warning_background),
        ("scrollbar", |p| p.scroll_thumb),
        ("icon", |p| p.icon),
        ("control_background", |p| p.control_hover),
        ("control_active", |p| p.control_active),
    ];

    /// Reads keys the way the settings file would.
    fn colors(lines: &str) -> Colors {
        Settings::from_config(&Config::parse(lines)).0.dark
    }

    #[test]
    fn every_color_key_reaches_the_palette() {
        let keys: Vec<_> = FIELDS.iter().map(|(key, _)| *key).collect();
        assert_eq!(keys, Colors::KEYS);
        for (key, field) in FIELDS {
            let palette = Theme::Dark.palette(colors(&format!("dark.{key}=#123456")));
            assert_eq!(field(&palette), 0x123456, "{key}");
        }
    }

    #[test]
    fn a_specific_color_wins_over_the_general_one() {
        let palette = Theme::Dark.palette(colors(
            "dark.accent=#89b4fa\ndark.button=#a6e3a1\ndark.switch_on=#f9e2af\n\
             dark.control_background=#313244",
        ));
        assert_eq!(palette.accent, 0x89b4fa);
        assert_eq!(palette.button, 0xa6e3a1);
        assert_eq!(palette.switch_on, 0xf9e2af);
        assert_eq!(palette.cancel_button, 0x313244);
    }

    #[test]
    fn without_colors_the_builtin_palettes_are_unchanged() {
        assert_eq!(Theme::Light.palette(Colors::default()), LIGHT);
        assert_eq!(Theme::Dark.palette(Colors::default()), DARK);
    }

    #[test]
    fn mixing_blends_each_channel() {
        assert_eq!(mix(0x000000, 0xff8040, 0.), 0x000000);
        assert_eq!(mix(0x000000, 0xff8040, 0.5), 0x804020);
        assert_eq!(mix(0x102030, 0xff8040, 1.), 0xff8040);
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
            let p = theme.palette(Colors::default());
            let ratio = contrast(p.tip_background, p.background);
            assert!(ratio < 2., "{theme:?} tooltip is inverted ({ratio:.1})");
        }
    }

    #[test]
    fn text_is_readable_in_both_themes() {
        let mut states = vec![Updates::default()];
        for report in [
            Report::Complete(vec![].into()),
            Report::Complete(vec![package("rpm")].into()),
            Report::Partial(vec![].into(), "Offline".into()),
            Report::Failed("Offline".into()),
        ] {
            let mut state = Updates::default();
            state.finish(report);
            states.push(state);
        }
        for theme in [Theme::Light, Theme::Dark] {
            let p = theme.palette(Colors::default());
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
