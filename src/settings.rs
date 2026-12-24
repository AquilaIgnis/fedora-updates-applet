//! What the keys in the settings file mean.
//!
//! To add a setting: give `Settings` a field, parse its key in `apply`, and if the panel can
//! change it, add a `Change` variant.

use std::{
    env,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::config::Config;

pub const DEFAULT_INTERVAL: Duration = Duration::from_secs(30 * 60);
/// Checking more often would only load the mirrors.
const MIN_INTERVAL: Duration = Duration::from_secs(5 * 60);
const MAX_INTERVAL: Duration = Duration::from_secs(7 * 24 * 60 * 60);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    #[default]
    Light,
    Dark,
}

/// Declares the color keys once, for both the fields and the parser.
macro_rules! colors {
    ($($(#[$doc:meta])* $key:ident,)+) => {
        /// The user's replacements for one theme's colors, as 0xRRGGBB.
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
        pub struct Colors {
            $($(#[$doc])* pub $key: Option<u32>,)+
        }

        impl Colors {
            #[cfg(test)]
            pub const KEYS: &[&str] = &[$(stringify!($key)),+];

            fn field(&mut self, name: &str) -> Option<&mut Option<u32>> {
                match name {
                    $(stringify!($key) => Some(&mut self.$key),)+
                    _ => None,
                }
            }
        }
    };
}

// The first five are general. Each of the others overrides one thing they would color.
colors! {
    background,
    text,
    muted,
    accent,
    danger,
    button,
    button_text,
    button_hover,
    cancel_button,
    danger_text,
    switch_on,
    switch_off,
    switch_knob,
    header_text,
    version_text,
    warning_text,
    border,
    divider,
    section_background,
    row_hover,
    tooltip_background,
    warning_background,
    scrollbar,
    icon,
    control_background,
    control_active,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// `None` follows the desktop's color scheme preference.
    pub theme: Option<Theme>,
    pub check_interval: Duration,
    /// Also look for Flatpak updates. On until turned off.
    pub flatpak: bool,
    /// Ask the tray to hide the icon while there is nothing to report.
    pub hide_idle_icon: bool,
    pub light: Colors,
    pub dark: Colors,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: None,
            check_interval: DEFAULT_INTERVAL,
            flatpak: true,
            hide_idle_icon: false,
            light: Colors::default(),
            dark: Colors::default(),
        }
    }
}

impl Settings {
    /// Where the preferences live, following the XDG base directory rules.
    pub fn path() -> Option<PathBuf> {
        config_path(env::var_os("XDG_CONFIG_HOME"), env::var_os("HOME"))
    }

    pub fn colors(&self, theme: Theme) -> Colors {
        match theme {
            Theme::Light => self.light,
            Theme::Dark => self.dark,
        }
    }

    /// A missing file means defaults. Other failures are returned, so the caller can keep
    /// what it already has.
    pub fn load(path: &Path) -> io::Result<Self> {
        let (settings, problems) = Self::from_config(&Config::read(path)?);
        for problem in problems {
            eprintln!("Settings {problem}");
        }
        Ok(settings)
    }

    /// Bad lines are reported and skipped. They never stop the rest from loading.
    pub(crate) fn from_config(config: &Config) -> (Self, Vec<String>) {
        let mut settings = Self::default();
        let mut problems: Vec<_> = config
            .malformed()
            .map(|line| format!("line {line}: expected key=value"))
            .collect();
        for (line, key, value) in config.entries() {
            if let Err(reason) = settings.apply(key, value) {
                problems.push(format!("line {line}: {reason}"));
            }
        }
        (settings, problems)
    }

    fn apply(&mut self, key: &str, value: &str) -> Result<(), String> {
        match key {
            "theme" => {
                self.theme = match value {
                    "system" => None,
                    "light" => Some(Theme::Light),
                    "dark" => Some(Theme::Dark),
                    _ => return Err("theme must be system, light or dark".into()),
                }
            }
            "check_interval" => {
                let wanted = parse_interval(value)
                    .ok_or("check_interval needs minutes or hours, like 45m or 2h")?;
                self.check_interval = wanted.clamp(MIN_INTERVAL, MAX_INTERVAL);
                if self.check_interval != wanted {
                    return Err("check_interval was limited to between 5m and 168h".into());
                }
            }
            "flatpak" => {
                self.flatpak = match value {
                    "on" => true,
                    "off" => false,
                    _ => return Err("flatpak must be on or off".into()),
                }
            }
            "tray_icon" => {
                self.hide_idle_icon = match value {
                    "always" => false,
                    "updates" => true,
                    _ => return Err("tray_icon must be always or updates".into()),
                }
            }
            _ => {
                let color = key
                    .split_once('.')
                    .and_then(|(theme, name)| match theme {
                        "light" => self.light.field(name),
                        "dark" => self.dark.field(name),
                        _ => None,
                    })
                    .ok_or_else(|| format!("unknown key {key}"))?;
                *color = Some(
                    parse_color(value)
                        .ok_or_else(|| format!("{key} needs a color like #1e1e2e"))?,
                );
            }
        }
        Ok(())
    }
}

/// A choice made in the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Change {
    Theme(Option<Theme>),
    CheckInterval(Duration),
    Flatpak(bool),
    HideIdleIcon(bool),
}

impl Change {
    pub fn apply(self, settings: &mut Settings) {
        match self {
            Self::Theme(theme) => settings.theme = theme,
            Self::CheckInterval(interval) => settings.check_interval = interval,
            Self::Flatpak(on) => settings.flatpak = on,
            Self::HideIdleIcon(hide) => settings.hide_idle_icon = hide,
        }
    }

    fn entry(self) -> (&'static str, String) {
        match self {
            Self::Theme(None) => ("theme", "system".into()),
            Self::Theme(Some(Theme::Light)) => ("theme", "light".into()),
            Self::Theme(Some(Theme::Dark)) => ("theme", "dark".into()),
            Self::CheckInterval(interval) => ("check_interval", format_interval(interval)),
            Self::Flatpak(on) => ("flatpak", if on { "on" } else { "off" }.into()),
            Self::HideIdleIcon(hide) => {
                ("tray_icon", if hide { "updates" } else { "always" }.into())
            }
        }
    }

    /// Rereads the file first, so edits made by hand are not lost.
    pub fn save(self, path: &Path) -> io::Result<()> {
        let mut config = Config::read(path)?;
        let (key, value) = self.entry();
        config.set(key, &value);
        config.write(path)
    }
}

/// `45m` or `2h`.
fn parse_interval(text: &str) -> Option<Duration> {
    let (number, seconds) = match text.strip_suffix('h') {
        Some(number) => (number, 3600),
        None => (text.strip_suffix('m')?, 60),
    };
    let number: u64 = number.parse().ok()?;
    number.checked_mul(seconds).map(Duration::from_secs)
}

fn format_interval(interval: Duration) -> String {
    let minutes = interval.as_secs() / 60;
    if minutes.is_multiple_of(60) {
        format!("{}h", minutes / 60)
    } else {
        format!("{minutes}m")
    }
}

/// `#rrggbb`.
fn parse_color(text: &str) -> Option<u32> {
    let digits = text.strip_prefix('#')?;
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok()
}

fn config_path(xdg: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let absolute = |value: Option<OsString>| value.map(PathBuf::from).filter(|p| p.is_absolute());
    let base = absolute(xdg).or_else(|| absolute(home).map(|home| home.join(".config")))?;
    Some(base.join(env!("CARGO_PKG_NAME")).join("settings"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn read(text: &str) -> (Settings, Vec<String>) {
        Settings::from_config(&Config::parse(text))
    }

    #[test]
    fn every_color_key_is_documented() {
        let guide = include_str!("../docs/styling.md");
        for key in Colors::KEYS {
            assert!(guide.contains(&format!("| `{key}`")), "{key} is missing");
        }
    }

    #[test]
    fn every_key_is_read() {
        let (settings, problems) = read(
            "# Catppuccin\n\
             theme = dark\n\
             check_interval=2h\n\
             dark.background=#1e1e2e\n\
             dark.text=#CDD6F4\n\
             dark.muted=#a6adc8\n\
             dark.accent=#89b4fa\n\
             dark.danger=#f38ba8\n\
             light.accent=#1e66f5\n",
        );
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(settings.theme, Some(Theme::Dark));
        assert_eq!(settings.check_interval, Duration::from_secs(7200));
        assert_eq!(
            settings.colors(Theme::Dark),
            Colors {
                background: Some(0x1e1e2e),
                text: Some(0xcdd6f4),
                muted: Some(0xa6adc8),
                accent: Some(0x89b4fa),
                danger: Some(0xf38ba8),
                ..Default::default()
            }
        );
        assert_eq!(settings.colors(Theme::Light).accent, Some(0x1e66f5));
        assert_eq!(settings.colors(Theme::Light).background, None);
    }

    #[test]
    fn bad_lines_are_reported_and_the_rest_still_loads() {
        let (settings, problems) = read(
            "theme=purple\n\
             check_interval=soon\n\
             dark.background=red\n\
             dark.text=#12345\n\
             dark.accent=#+12345\n\
             dark.shadow=#000000\n\
             blue.accent=#000000\n\
             size=2\n\
             just words\n\
             light.text=#101010\n",
        );
        assert_eq!(problems.len(), 9, "{problems:#?}");
        assert!(
            problems
                .iter()
                .any(|p| p.starts_with("line 8: unknown key size"))
        );
        let expected = Settings {
            light: Colors {
                text: Some(0x101010),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(settings, expected);
    }

    #[test]
    fn flatpak_checks_are_on_until_turned_off() {
        assert!(Settings::default().flatpak);
        assert!(!read("flatpak=off").0.flatpak);
        assert!(read("flatpak=off\nflatpak=on").0.flatpak);
        let (settings, problems) = read("flatpak=yes");
        assert!(settings.flatpak, "A bad value keeps the default");
        assert_eq!(problems.len(), 1);

        let path = env::temp_dir().join(format!("applet-flatpak-{}", std::process::id()));
        for on in [true, false] {
            Change::Flatpak(on).save(&path).unwrap();
            assert_eq!(Settings::load(&path).unwrap().flatpak, on);
        }
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn the_tray_icon_is_always_shown_until_asked_otherwise() {
        assert!(!Settings::default().hide_idle_icon);
        assert!(read("tray_icon=updates").0.hide_idle_icon);
        assert!(!read("tray_icon=updates\ntray_icon=always").0.hide_idle_icon);
        assert_eq!(read("tray_icon=never").1.len(), 1);

        let path = env::temp_dir().join(format!("applet-tray-{}", std::process::id()));
        for hide in [true, false] {
            Change::HideIdleIcon(hide).save(&path).unwrap();
            assert_eq!(Settings::load(&path).unwrap().hide_idle_icon, hide);
        }
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn intervals_are_limited() {
        for (text, seconds) in [("1m", 300), ("0h", 300), ("9999h", 604_800)] {
            let (settings, problems) = read(&format!("check_interval={text}"));
            assert_eq!(settings.check_interval.as_secs(), seconds, "{text}");
            assert_eq!(problems.len(), 1);
        }
        for text in ["", "5", "m", "-5m", "1.5h", "99999999999999999999h"] {
            assert_eq!(parse_interval(text), None, "{text:?}");
        }
        for text in ["45m", "1h", "3h", "90m"] {
            let written = format_interval(parse_interval(text).unwrap());
            assert_eq!(parse_interval(&written), parse_interval(text));
        }
    }

    #[test]
    fn saving_a_choice_keeps_colors_comments_and_hand_edits() {
        let root = env::temp_dir().join(format!("applet-settings-{}", std::process::id()));
        let path = root.join("nested/settings");
        assert_eq!(Settings::load(&path).unwrap(), Settings::default());

        Change::Theme(Some(Theme::Dark)).save(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "theme=dark\n");

        // Edited by hand while the applet is running.
        fs::write(&path, "# mine\ntheme=dark\ndark.accent=#89b4fa\nfuture=1\n").unwrap();
        Change::Theme(None).save(&path).unwrap();
        Change::CheckInterval(Duration::from_secs(3600))
            .save(&path)
            .unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "# mine\ntheme=system\ndark.accent=#89b4fa\nfuture=1\ncheck_interval=1h\n"
        );
        let settings = Settings::load(&path).unwrap();
        assert_eq!(settings.theme, None);
        assert_eq!(settings.dark.accent, Some(0x89b4fa));
        assert_eq!(settings.check_interval, Duration::from_secs(3600));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn config_path_prefers_an_absolute_xdg_directory() {
        let path = |xdg: Option<&str>, home: Option<&str>| {
            config_path(xdg.map(Into::into), home.map(Into::into))
        };
        assert_eq!(
            path(Some("/xdg"), Some("/home/u")),
            Some("/xdg/fedora-updates-applet/settings".into())
        );
        for xdg in [None, Some(""), Some("relative")] {
            assert_eq!(
                path(xdg, Some("/home/u")),
                Some("/home/u/.config/fedora-updates-applet/settings".into())
            );
        }
        assert_eq!(path(None, None), None);
    }
}
