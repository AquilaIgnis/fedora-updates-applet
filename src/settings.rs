use std::{
    env,
    ffi::OsString,
    fs, io,
    os::unix::fs::DirBuilderExt,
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
    /// `None` follows the desktop's color scheme preference.
    pub theme: Option<Theme>,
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

    /// Creates the applet's config directory if it is missing. The XDG base directory
    /// specification asks for mode 0700, and existing directories are left as they are.
    pub fn create_directory(path: &Path) -> io::Result<()> {
        match path.parent() {
            Some(directory) => fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(directory),
            None => Ok(()),
        }
    }

    pub fn save(self, path: &Path) -> io::Result<()> {
        Self::create_directory(path)?;
        // Rename into place so an interrupted write cannot truncate the file.
        let partial = path.with_extension("tmp");
        fs::write(&partial, self.serialize())?;
        fs::rename(partial, path)
    }

    fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        for line in text.lines() {
            match line.split_once('=').map(|(k, v)| (k.trim(), v.trim())) {
                Some(("theme", "dark")) => settings.theme = Some(Theme::Dark),
                Some(("theme", "light")) => settings.theme = Some(Theme::Light),
                Some(("theme", "system")) => settings.theme = None,
                _ => {}
            }
        }
        settings
    }

    fn serialize(self) -> &'static str {
        match self.theme {
            None => "theme=system\n",
            Some(Theme::Light) => "theme=light\n",
            Some(Theme::Dark) => "theme=dark\n",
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

    fn scratch(name: &str) -> PathBuf {
        env::temp_dir().join(format!("applet-{name}-{}", std::process::id()))
    }

    #[test]
    fn saved_theme_is_loaded_again_and_can_be_overwritten() {
        let root = scratch("settings");
        let path = root.join("nested/settings");
        assert_eq!(Settings::load(&path), Settings::default());
        for theme in [Some(Theme::Dark), Some(Theme::Light), None] {
            Settings { theme }.save(&path).unwrap();
            assert_eq!(Settings::load(&path).theme, theme);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_config_directory_is_private_and_an_existing_one_is_untouched() {
        use std::os::unix::fs::PermissionsExt;
        let root = scratch("directory");
        let path = root.join("app/settings");
        let mode = || fs::metadata(root.join("app")).unwrap().permissions().mode() & 0o777;
        Settings::create_directory(&path).unwrap();
        assert_eq!(mode(), 0o700);
        // Only the directory is created. Defaults stay unwritten until the user chooses.
        assert!(!path.exists());

        fs::set_permissions(root.join("app"), fs::Permissions::from_mode(0o750)).unwrap();
        Settings::create_directory(&path).unwrap();
        assert_eq!(mode(), 0o750);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unknown_or_damaged_content_follows_the_system_theme() {
        for text in ["", "theme", "theme=purple\n", "\u{0}\u{1}", "size=2\n"] {
            assert_eq!(Settings::parse(text).theme, None, "{text:?}");
        }
        assert_eq!(
            Settings::parse("x=1\n theme = dark \n").theme,
            Some(Theme::Dark)
        );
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
