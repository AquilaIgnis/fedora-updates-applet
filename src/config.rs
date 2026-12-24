//! A plain `key=value` file that keeps whatever it does not understand.
//!
//! This layer knows nothing about particular keys. `settings` gives them meaning.

use std::{fs, io, os::unix::fs::DirBuilderExt, path::Path};

#[derive(Debug, Default)]
pub struct Config {
    lines: Vec<String>,
}

/// Splits a line into its key and value. Comments start a line with `#` or `;`, so a `#`
/// inside a value, as in a color, is part of it.
fn entry(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    if line.starts_with(['#', ';']) {
        return None;
    }
    let (key, value) = line.split_once('=')?;
    Some((key.trim(), value.trim()))
}

impl Config {
    pub fn parse(text: &str) -> Self {
        Self {
            lines: text.lines().map(str::to_owned).collect(),
        }
    }

    /// Each `key=value` with its line number, in file order, so later lines win.
    pub fn entries(&self) -> impl Iterator<Item = (usize, &str, &str)> {
        self.lines
            .iter()
            .enumerate()
            .filter_map(|(i, line)| entry(line).map(|(key, value)| (i + 1, key, value)))
    }

    /// Numbers of the lines that are not blank, a comment or `key=value`.
    pub fn malformed(&self) -> impl Iterator<Item = usize> {
        self.lines.iter().enumerate().filter_map(|(i, line)| {
            let text = line.trim();
            let ignored = text.is_empty() || text.starts_with(['#', ';']);
            (!ignored && entry(line).is_none()).then_some(i + 1)
        })
    }

    /// Replaces the line in effect for `key`, or appends one.
    pub fn set(&mut self, key: &str, value: &str) {
        let line = format!("{key}={value}");
        let current = self
            .lines
            .iter()
            .rposition(|line| entry(line).is_some_and(|(found, _)| found == key));
        match current {
            Some(i) => self.lines[i] = line,
            None => self.lines.push(line),
        }
    }

    fn text(&self) -> String {
        self.lines.iter().map(|line| format!("{line}\n")).collect()
    }

    /// A missing file is empty. Any other failure is an error, so it is never overwritten.
    pub fn read(path: &Path) -> io::Result<Self> {
        match fs::read_to_string(path) {
            Ok(text) => Ok(Self::parse(&text)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    pub fn write(&self, path: &Path) -> io::Result<()> {
        create_directory(path)?;
        // Write through a symlink, as dotfile managers make, instead of replacing it.
        let target = fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        // Rename into place so an interrupted write cannot truncate the file.
        let partial = target.with_extension("tmp");
        fs::write(&partial, self.text())?;
        if let Ok(metadata) = fs::metadata(&target) {
            fs::set_permissions(&partial, metadata.permissions())?;
        }
        fs::rename(partial, target)
    }
}

/// Creates the file's directory if it is missing. The XDG base directory specification asks
/// for mode 0700, and existing directories are left as they are.
pub fn create_directory(file: &Path) -> io::Result<()> {
    match file.parent() {
        Some(directory) => fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, os::unix::fs::PermissionsExt, path::PathBuf};

    fn scratch(name: &str) -> PathBuf {
        let path = env::temp_dir().join(format!("applet-config-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        path
    }

    #[test]
    fn entries_skip_comments_and_keep_hashes_inside_values() {
        let config = Config::parse("# a=1\n; b=2\n\n c = #fff \nnonsense\nd=x=y\n");
        assert_eq!(
            config.entries().collect::<Vec<_>>(),
            [(4, "c", "#fff"), (6, "d", "x=y")]
        );
        assert_eq!(config.malformed().collect::<Vec<_>>(), [5]);
    }

    #[test]
    fn setting_a_key_changes_only_the_line_in_effect() {
        let mut config = Config::parse("# mine\na=1\nunknown stays\na=2\n#a=3\n");
        config.set("a", "9");
        config.set("b", "new");
        assert_eq!(
            config.text(),
            "# mine\na=1\nunknown stays\na=9\n#a=3\nb=new\n"
        );
    }

    #[test]
    fn missing_config_directory_is_private_and_an_existing_one_is_untouched() {
        let root = scratch("directory");
        let path = root.join("app/settings");
        let mode = || fs::metadata(root.join("app")).unwrap().permissions().mode() & 0o777;
        create_directory(&path).unwrap();
        assert_eq!(mode(), 0o700);
        // Only the directory is created. Defaults stay unwritten until the user chooses.
        assert!(!path.exists());

        fs::set_permissions(root.join("app"), fs::Permissions::from_mode(0o750)).unwrap();
        create_directory(&path).unwrap();
        assert_eq!(mode(), 0o750);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn writing_follows_a_symlink_and_keeps_the_file_mode() {
        let root = scratch("symlink");
        let real = root.join("dotfiles/applet");
        let link = root.join("app/settings");
        Config::parse("a=1").write(&real).unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
        create_directory(&link).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();

        Config::parse("a=2").write(&link).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read_to_string(&real).unwrap(), "a=2\n");
        assert_eq!(
            fs::metadata(&real).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn only_a_missing_file_reads_as_empty() {
        let root = scratch("read");
        let path = root.join("settings");
        assert_eq!(Config::read(&path).unwrap().text(), "");
        create_directory(&path).unwrap();
        fs::write(&path, [0xff, 0xfe]).unwrap();
        assert!(Config::read(&path).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
