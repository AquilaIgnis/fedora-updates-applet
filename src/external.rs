//! Third-party repositories other than COPR: what is installed, and how to switch one.
//!
//! Switching writes only to an override file of the applet's own, so repository files and the
//! user's `dnf config-manager` choices stay as they were.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs, io,
    os::unix::fs::{DirBuilderExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
};

/// Where DNF looks for repository files. A file name found earlier hides later ones, and only
/// the first directory holds files added by hand.
pub const DIRECTORIES: [&str; 3] = [
    "/etc/yum.repos.d",
    "/etc/distro.repos.d",
    "/usr/share/dnf5/repos.d",
];
/// DNF applies override files in name order, so this comes after `99-config_manager.repo`.
pub const OVERRIDES: &str = "/etc/dnf/repos.override.d/99-fedora-updates-applet.repo";
const NOTICE: &str = "\
# Written by fedora-updates-applet when a repository is switched in its settings.
# Delete this file to return those repositories to their own configuration.
";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    /// The file's name, or the release package's for repositories shipped as a set.
    pub name: String,
    /// Every DNF repository ID it declares.
    pub ids: Vec<String>,
    /// The IDs DNF currently uses.
    pub enabled: Vec<String>,
    /// The IDs its files ship switched on.
    defaults: Vec<String>,
    files: Vec<PathBuf>,
    /// Added by hand, so deleting the file does not fight a package.
    pub removable: bool,
}

pub fn header(line: &str) -> Option<&str> {
    line.trim().strip_prefix('[')?.strip_suffix(']')
}

pub fn setting(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once('=')?;
    Some((key.trim(), value.trim()))
}

pub fn is_off(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "0" | "false" | "no" | "off"
    )
}

/// Each section of a repository file, and whether it is on unless overridden.
fn sections(text: &str) -> Vec<(&str, bool)> {
    let mut sections: Vec<(&str, bool)> = Vec::new();
    for line in text.lines() {
        if let Some(id) = header(line) {
            sections.push((id, true));
        } else if let Some(("enabled", value)) = setting(line)
            && let Some(section) = sections.last_mut()
        {
            section.1 = !is_off(value);
        }
    }
    sections
}

/// Override sections accept globs, so an ID must be a plain name.
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('-')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.:".contains(c))
}

/// Reads `dnf repo list --all`: the ID comes first and the state last.
fn parse_list(output: &str) -> HashMap<&str, bool> {
    output
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let id = words.next()?;
            match words.next_back()? {
                "enabled" => Some((id, true)),
                "disabled" => Some((id, false)),
                _ => None,
            }
        })
        .collect()
}

fn list(dnf: &mut impl FnMut(&[&str]) -> Result<String, String>) -> Result<String, String> {
    dnf(&["repo", "list", "--all"])
}

/// Everything DNF knows about that is neither Fedora's own nor from COPR.
pub fn discover(
    directories: &[PathBuf],
    dnf: &mut impl FnMut(&[&str]) -> Result<String, String>,
    owner: &mut impl FnMut(&Path) -> Result<Option<String>, String>,
) -> Result<Vec<Repository>, String> {
    let output = list(dnf)?;
    let states = parse_list(&output);
    let mut seen = HashSet::new();
    let mut found: BTreeMap<String, Repository> = BTreeMap::new();
    for (place, directory) in directories.iter().enumerate() {
        let Ok(entries) = fs::read_dir(directory) else {
            continue;
        };
        let mut paths: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
        paths.sort();
        for path in paths {
            if path.extension().is_none_or(|e| e != "repo")
                || !seen.insert(path.file_name().unwrap_or_default().to_owned())
            {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let sections: Vec<_> = sections(&text)
                .into_iter()
                .filter(|(id, _)| valid_id(id) && states.contains_key(id))
                .collect();
            let copr = |id: &str| id.starts_with("copr:") || id.starts_with("coprdep:");
            if sections.is_empty() || sections.iter().any(|(id, _)| copr(id)) {
                continue;
            }
            let package = owner(&path)?;
            if package
                .as_ref()
                .is_some_and(|name| name.starts_with("fedora-repos"))
            {
                continue;
            }
            let name = package
                .as_deref()
                .and_then(|name| name.strip_suffix("-release"))
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    let stem = path.file_stem().unwrap_or_default();
                    stem.to_string_lossy().into_owned()
                });
            let removable = place == 0
                && package.is_none()
                && fs::symlink_metadata(&path).is_ok_and(|data| data.is_file());
            let repository = found.entry(name.clone()).or_insert_with(|| Repository {
                name,
                ids: Vec::new(),
                enabled: Vec::new(),
                defaults: Vec::new(),
                files: Vec::new(),
                removable: true,
            });
            for (id, on) in sections {
                repository.ids.push(id.into());
                if states[id] {
                    repository.enabled.push(id.into());
                }
                if on {
                    repository.defaults.push(id.into());
                }
            }
            repository.files.push(path);
            repository.removable &= removable;
        }
    }
    Ok(found.into_values().collect())
}

/// Asks RPM which package a file belongs to.
pub fn rpm_owner(path: &Path) -> Result<Option<String>, String> {
    let output = Command::new("/usr/bin/timeout")
        .env("LC_ALL", "C")
        .args(["--kill-after=5s", "60s", "/usr/bin/rpm"])
        .args(["-qf", "--qf", "%{NAME}\n"])
        .arg(path)
        .output()
        .map_err(|error| format!("Could not start RPM: {error}"))?;
    owner_from(
        output.status.success(),
        &String::from_utf8_lossy(&output.stdout),
    )
}

/// A failed query must not pass for a file nobody owns, which could then be deleted.
fn owner_from(success: bool, stdout: &str) -> Result<Option<String>, String> {
    match stdout.lines().next() {
        Some(name) if success => Ok(Some(name.into())),
        Some(line) if line.ends_with("is not owned by any package") => Ok(None),
        _ => Err("RPM could not say which package owns a repository file.".into()),
    }
}

/// The switches the applet has made: repository ID to enabled.
fn read_overrides(path: &Path) -> io::Result<BTreeMap<String, bool>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error),
    };
    Ok(sections(&text)
        .into_iter()
        .map(|(id, on)| (id.to_owned(), on))
        .collect())
}

/// Removes the file once nothing is left to override.
fn write_overrides(path: &Path, switches: &BTreeMap<String, bool>) -> io::Result<()> {
    if switches.is_empty() {
        return match fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
    }
    if let Some(directory) = path.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o755)
            .create(directory)?;
    }
    let mut text = NOTICE.to_owned();
    for (id, on) in switches {
        text.push_str(&format!("[{id}]\nenabled={}\n", u8::from(*on)));
    }
    let partial = path.with_extension("applet-tmp");
    fs::write(&partial, text)?;
    // Everyone runs DNF queries, whatever root's umask is.
    fs::set_permissions(&partial, fs::Permissions::from_mode(0o644))?;
    fs::rename(partial, path)
}

fn describe(error: io::Error) -> String {
    format!("Could not change the repository settings: {error}")
}

/// Disabling turns off what is on. Enabling takes that back, and if the repository is still
/// off, turns on what its files ship switched on, or else the first ID.
pub fn set_enabled(
    repository: &Repository,
    enable: bool,
    overrides: &Path,
    dnf: &mut impl FnMut(&[&str]) -> Result<String, String>,
) -> Result<(), String> {
    let original = read_overrides(overrides).map_err(describe)?;
    let mut switches = original.clone();
    let mut any_on = |switches: &BTreeMap<String, bool>| {
        write_overrides(overrides, switches).map_err(describe)?;
        let output = list(dnf)?;
        let states = parse_list(&output);
        Ok::<_, String>(
            repository
                .ids
                .iter()
                .any(|id| states.get(&**id) == Some(&true)),
        )
    };
    let result = (|| {
        if !enable {
            for id in &repository.enabled {
                switches.insert(id.clone(), false);
            }
            return any_on(&switches).map(|on| !on);
        }
        for id in &repository.ids {
            switches.remove(id);
        }
        if any_on(&switches)? {
            return Ok(true);
        }
        let chosen = match repository.defaults.is_empty() {
            true => &repository.ids[..1],
            false => &repository.defaults[..],
        };
        for id in chosen {
            switches.insert(id.clone(), true);
        }
        any_on(&switches)
    })();
    if result == Ok(true) {
        return Ok(());
    }
    write_overrides(overrides, &original).map_err(describe)?;
    result?;
    Err("Nothing changed. Check /etc/dnf/repos.override.d for an override.".into())
}

/// Deletes a hand-added repository. Installed packages stay.
pub fn remove(repository: &Repository, overrides: &Path) -> Result<(), String> {
    if !repository.removable {
        return Err("That repository comes from a package, so it can only be switched off.".into());
    }
    for file in &repository.files {
        fs::remove_file(file).map_err(describe)?;
    }
    let mut switches = read_overrides(overrides).map_err(describe)?;
    switches.retain(|id, _| !repository.ids.contains(id));
    write_overrides(overrides, &switches).map_err(describe)
}

/// A scratch system whose `dnf repo list` applies override files in name order, as DNF does.
#[cfg(test)]
pub mod fake {
    use super::*;

    pub const DOCKER: &str = "[docker-ce-stable]\nenabled=1\n\n[docker-ce-test]\nenabled=0\n";

    pub struct Tree {
        pub root: PathBuf,
    }

    impl Tree {
        pub fn new(name: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("applet-external-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            for directory in ["etc", "usr", "override"] {
                fs::create_dir_all(root.join(directory)).unwrap();
            }
            Self { root }
        }

        pub fn add(&self, path: &str, text: &str) -> &Self {
            fs::write(self.root.join(path), text).unwrap();
            self
        }

        pub fn directories(&self) -> Vec<PathBuf> {
            vec![self.root.join("etc"), self.root.join("usr")]
        }

        pub fn overrides(&self) -> PathBuf {
            self.root.join("override/99-fedora-updates-applet.repo")
        }

        fn files(&self, directory: &str) -> Vec<PathBuf> {
            let mut files: Vec<_> = fs::read_dir(self.root.join(directory))
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| path.extension().is_some_and(|e| e == "repo"))
                .collect();
            files.sort();
            files
        }

        pub fn dnf(&self, args: &[&str]) -> Result<String, String> {
            assert_eq!(args, ["repo", "list", "--all"]);
            let mut states = BTreeMap::new();
            for directory in ["usr", "etc", "override"] {
                for file in self.files(directory) {
                    let text = fs::read_to_string(file).unwrap();
                    for (id, on) in sections(&text) {
                        states.insert(id.to_owned(), on);
                    }
                }
            }
            let mut output = "repo id  repo name  status\n".to_owned();
            for (id, on) in states {
                let state = if on { "enabled" } else { "disabled" };
                output.push_str(&format!("{id}  A name with spaces  {state}\n"));
            }
            Ok(output)
        }

        /// Files named `owned-by-<package>.<anything>.repo` belong to that package.
        pub fn owner(path: &Path) -> Result<Option<String>, String> {
            let name = path.file_name().unwrap().to_string_lossy();
            Ok(name
                .strip_prefix("owned-by-")
                .and_then(|rest| rest.split_once('.'))
                .map(|(package, _)| package.to_owned()))
        }

        pub fn discover(&self) -> Vec<Repository> {
            super::discover(&self.directories(), &mut |a| self.dnf(a), &mut Self::owner).unwrap()
        }

        pub fn named(&self, name: &str) -> Repository {
            let found = self.discover();
            found.into_iter().find(|r| r.name == name).unwrap()
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{fake::DOCKER, fake::Tree, *};

    fn switch(tree: &Tree, name: &str, enable: bool) -> Result<(), String> {
        set_enabled(&tree.named(name), enable, &tree.overrides(), &mut |a| {
            tree.dnf(a)
        })
    }

    #[test]
    fn only_third_party_repositories_are_listed() {
        let tree = Tree::new("discover");
        tree.add("etc/docker-ce.repo", DOCKER)
            .add("etc/_copr:x.repo", "[copr:hub:owner:project]\n")
            .add("usr/owned-by-fedora-repos.fedora.repo", "[fedora]\n")
            .add("usr/owned-by-rpmfusion-free-release.a.repo", "[fusion]\n")
            .add(
                "usr/owned-by-rpmfusion-free-release.b.repo",
                "[fusion-testing]\nenabled=0\n",
            )
            .add("usr/owned-by-java.adoptium.repo", "[adoptium]\nenabled=0\n")
            // Hidden by the file of the same name in the first directory.
            .add("usr/docker-ce.repo", "[hidden]\n")
            .add("etc/leftover.repo.rpmsave", "[leftover]\n")
            .add("etc/empty.repo", "# nothing\n")
            .add("etc/glob.repo", "[*]\n");
        std::os::unix::fs::symlink(
            tree.root.join("usr/linked"),
            tree.root.join("etc/linked.repo"),
        )
        .unwrap();
        tree.add("usr/linked", "[linked]\n");

        let found: Vec<_> = tree
            .discover()
            .into_iter()
            .map(|r| (r.name, r.ids.len(), r.enabled.len(), r.removable))
            .collect();
        let row = |name: &str, ids, enabled, removable| (name.to_owned(), ids, enabled, removable);
        assert_eq!(
            found,
            [
                row("docker-ce", 2, 1, true),
                row("linked", 1, 1, false),
                row("owned-by-java.adoptium", 1, 0, false),
                row("rpmfusion-free", 2, 1, false),
            ]
        );
    }

    #[test]
    fn switching_off_and_on_restores_the_users_own_choices_exactly() {
        let tree = Tree::new("round-trip");
        // The user turned the test channel on with `dnf config-manager`.
        tree.add("etc/docker-ce.repo", DOCKER).add(
            "override/99-config_manager.repo",
            "[docker-ce-test]\nenabled=1\n",
        );
        let before = tree.dnf(&["repo", "list", "--all"]).unwrap();

        switch(&tree, "docker-ce", false).unwrap();
        assert!(tree.named("docker-ce").enabled.is_empty());
        switch(&tree, "docker-ce", false).unwrap();
        assert!(tree.named("docker-ce").enabled.is_empty());

        switch(&tree, "docker-ce", true).unwrap();
        assert_eq!(tree.dnf(&["repo", "list", "--all"]).unwrap(), before);
        assert!(!tree.overrides().exists(), "Nothing is left to override");
        let repo_file = fs::read_to_string(tree.root.join("etc/docker-ce.repo")).unwrap();
        assert_eq!(repo_file, DOCKER);
    }

    #[test]
    fn a_repository_that_was_already_off_gets_what_its_file_ships() {
        let tree = Tree::new("already-off");
        tree.add("etc/toolkit.repo", "[a]\nenabled=1\n[b]\n[c]\nenabled=0\n")
            .add(
                "override/99-config_manager.repo",
                "[a]\nenabled=0\n[b]\nenabled=0\n",
            )
            .add(
                "etc/chrome.repo",
                "[chrome]\nenabled=0\n[beta]\nenabled=0\n",
            );
        switch(&tree, "toolkit", true).unwrap();
        assert_eq!(tree.named("toolkit").enabled, ["a", "b"]);
        switch(&tree, "chrome", true).unwrap();
        assert_eq!(tree.named("chrome").enabled, ["chrome"]);

        let written = fs::read_to_string(tree.overrides()).unwrap();
        assert!(written.starts_with('#'));
        assert!(written.ends_with("[a]\nenabled=1\n[b]\nenabled=1\n[chrome]\nenabled=1\n"));
        let mode = fs::metadata(tree.overrides()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o644);
    }

    #[test]
    fn an_override_that_outranks_ours_is_reported_and_nothing_is_kept() {
        let tree = Tree::new("outranked");
        tree.add("etc/docker-ce.repo", DOCKER)
            .add("override/zz-mine.repo", "[docker-ce-stable]\nenabled=1\n");
        let result = switch(&tree, "docker-ce", false);
        assert!(result.unwrap_err().contains("override"));
        assert!(!tree.overrides().exists());
    }

    #[test]
    fn only_hand_added_repositories_can_be_deleted() {
        let tree = Tree::new("remove");
        tree.add("etc/docker-ce.repo", DOCKER)
            .add("etc/other.repo", "[other]\n")
            .add("usr/owned-by-x-release.x.repo", "[x]\n");
        switch(&tree, "docker-ce", false).unwrap();
        switch(&tree, "other", false).unwrap();

        assert!(remove(&tree.named("x"), &tree.overrides()).is_err());
        assert!(tree.root.join("usr/owned-by-x-release.x.repo").exists());

        remove(&tree.named("docker-ce"), &tree.overrides()).unwrap();
        assert!(!tree.root.join("etc/docker-ce.repo").exists());
        let written = fs::read_to_string(tree.overrides()).unwrap();
        assert!(!written.contains("docker") && written.contains("[other]"));
    }

    #[test]
    fn a_failed_rpm_query_is_not_an_unowned_file() {
        assert_eq!(owner_from(true, "pkg\n"), Ok(Some("pkg".into())));
        let unowned = "file /etc/a.repo is not owned by any package\n";
        assert_eq!(owner_from(false, unowned), Ok(None));
        for stdout in ["", "error: rpmdb: damaged\n"] {
            assert!(owner_from(false, stdout).is_err(), "{stdout:?}");
        }
    }
}
