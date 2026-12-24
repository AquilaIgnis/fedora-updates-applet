use std::{
    env,
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    pub theme: Theme,
}

impl Settings {
    /// Where the preferences live, following the XDG base directory rules.
    pub fn path() -> Option<PathBuf> {
        config_path(env::var_os("XDG_CONFIG_HOME"), env::var_os("HOME"))
    }

    /// A missing or unreadable file must not stop the applet from starting.
    pub fn load(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(error) => {
                if error.kind() != io::ErrorKind::NotFound {
                    eprintln!("Could not read settings ({error}).");
                }
                Self::default()
            }
        }
    }

    pub fn save(self, path: &Path) -> io::Result<()> {
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory)?;
        }
        // Rename into place so an interrupted write cannot truncate the file.
        let partial = path.with_extension("tmp");
        fs::write(&partial, self.serialize())?;
        fs::rename(partial, path)
    }

    fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        for line in text.lines() {
            match line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) {
                Some(("theme", "dark")) => settings.theme = Theme::Dark,
                Some(("theme", "light")) => settings.theme = Theme::Light,
                _ => {}
            }
        }
        settings
    }

    fn serialize(self) -> &'static str {
        match self.theme {
            Theme::Light => "theme=light\n",
            Theme::Dark => "theme=dark\n",
        }
    }
}

fn config_path(xdg: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let absolute = |value: Option<OsString>| value.map(PathBuf::from).filter(|p| p.is_absolute());
    let base = absolute(xdg).or_else(|| absolute(home).map(|home| home.join(".config")))?;
    Some(base.join(env!("CARGO_PKG_NAME")).join("settings"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_theme_is_loaded_again_and_can_be_overwritten() {
        let root = env::temp_dir().join(format!("applet-settings-{}", std::process::id()));
        let path = root.join("nested/settings");
        assert_eq!(Settings::load(&path), Settings::default());
        for theme in [Theme::Dark, Theme::Light] {
            Settings { theme }.save(&path).unwrap();
            assert_eq!(Settings::load(&path).theme, theme);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unknown_or_damaged_content_falls_back_to_the_light_theme() {
        for text in ["", "theme", "theme=purple\n", "\u{0}\u{1}", "size=2\n"] {
            assert_eq!(Settings::parse(text).theme, Theme::Light, "{text:?}");
        }
        assert_eq!(Settings::parse("x=1\n theme = dark \n").theme, Theme::Dark);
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
