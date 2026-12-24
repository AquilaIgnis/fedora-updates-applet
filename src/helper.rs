//! The part of the applet that runs as root, started through pkexec.
//!
//! It trusts nothing on its input: an upgrade that takes no arguments, and three verbs only
//! for COPR or other third-party repositories that are already installed. It can never add
//! a repository or install a package of the applet's choosing.

use std::{
    fs,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use crate::{
    copr,
    external::{self, header, is_off, setting},
    install,
    repo::{self, Verb},
};

pub const ARGUMENT: &str = "--helper";
/// Written above each line this helper turns off, so only those are turned back on.
const MARKER: &str = "# fedora-updates-applet disabled this";

/// What the helper may read and change.
struct Paths {
    /// DNF's repository directories. The first holds COPR and hand-added files.
    directories: Vec<PathBuf>,
    overrides: PathBuf,
}

pub fn run() -> ExitCode {
    let paths = Paths {
        directories: external::DIRECTORIES.map(PathBuf::from).into(),
        overrides: external::OVERRIDES.into(),
    };
    let dnf = |args: &[&str]| repo::run(repo::dnf_command(args));
    let (input, output) = (io::stdin().lock(), io::stdout());
    let served = serve(
        input,
        output,
        &paths,
        dnf,
        external::rpm_owner,
        install::transaction,
    );
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// Answers one request per line until the applet closes the pipe.
fn serve(
    input: impl BufRead,
    mut output: impl Write,
    paths: &Paths,
    mut dnf: impl FnMut(&[&str]) -> Result<String, String>,
    mut owner: impl FnMut(&Path) -> Result<Option<String>, String>,
    mut upgrade: impl FnMut(&mut dyn FnMut(&str)) -> Result<(), String>,
) -> io::Result<()> {
    writeln!(output, "ready")?;
    output.flush()?;
    for line in input.lines() {
        let line = line?;
        let result = if line == repo::UPGRADE {
            // A closed pipe must not stop the wait. The transaction carries on regardless.
            upgrade(&mut |progress| {
                let progress = progress.replace(['\r', '\n'], " ");
                let _ = writeln!(output, "progress {progress}").and_then(|()| output.flush());
            })
        } else {
            match line.strip_prefix("external ") {
                Some(request) => handle_external(request, paths, &mut dnf, &mut owner),
                None => handle(&line, &paths.directories[0], &mut dnf),
            }
        };
        match result {
            Ok(()) => writeln!(output, "ok")?,
            Err(reason) => writeln!(output, "error {}", reason.replace(['\r', '\n'], " "))?,
        }
        output.flush()?;
    }
    Ok(())
}

/// The name is only matched against what is installed, never passed on.
fn handle_external(
    request: &str,
    paths: &Paths,
    dnf: &mut impl FnMut(&[&str]) -> Result<String, String>,
    owner: &mut impl FnMut(&Path) -> Result<Option<String>, String>,
) -> Result<(), String> {
    let (verb, name) = request
        .split_once(' ')
        .and_then(|(verb, name)| Some((Verb::parse(verb)?, name)))
        .ok_or("Unsupported request.")?;
    let repository = external::discover(&paths.directories, dnf, owner)?
        .into_iter()
        .find(|repository| repository.name == name)
        .ok_or("That repository is not installed.")?;
    match verb {
        Verb::Remove => external::remove(&repository, &paths.overrides),
        Verb::Enable | Verb::Disable => {
            external::set_enabled(&repository, verb == Verb::Enable, &paths.overrides, dnf)
        }
    }
}

fn handle(
    request: &str,
    repos: &Path,
    dnf: &mut impl FnMut(&[&str]) -> Result<String, String>,
) -> Result<(), String> {
    let (verb, spec) = request
        .split_once(' ')
        .and_then(|(verb, spec)| Some((Verb::parse(verb)?, spec)))
        .filter(|(_, spec)| copr::valid_spec(spec))
        .ok_or("Unsupported request.")?;
    let section = section_id(spec);
    let file = find(repos, &section)?;
    match verb {
        Verb::Remove => dnf(&["copr", "remove", spec]).map(|_| ()),
        Verb::Enable | Verb::Disable => {
            let enable = verb == Verb::Enable;
            let original = fs::read_to_string(&file).map_err(describe)?;
            replace(&file, &switch(&original, &section, enable)).map_err(describe)?;
            // An override elsewhere outranks the repo file, so check what DNF now sees.
            let effective = dnf(&["copr", "list"]).map(|output| {
                copr::parse_list(&output)
                    .iter()
                    .any(|repo| repo.id == spec && repo.enabled)
            });
            if effective == Ok(enable) {
                return Ok(());
            }
            replace(&file, &original).map_err(describe)?;
            effective?;
            Err("Nothing changed. Check /etc/dnf/repos.override.d for an override.".into())
        }
    }
}

fn describe(error: io::Error) -> String {
    format!("Could not change the repository file: {error}")
}

/// `dnf` writes `@group` owners as `group_group` in repository IDs.
fn section_id(spec: &str) -> String {
    let id = spec.replace('/', ":").replacen(":@", ":group_", 1);
    format!("copr:{id}")
}

/// The installed file that declares this project.
fn find(repos: &Path, section: &str) -> Result<PathBuf, String> {
    let multilib = format!("{section}:ml");
    for entry in fs::read_dir(repos).map_err(describe)?.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "repo")
            && entry.file_type().is_ok_and(|kind| kind.is_file())
            && let Ok(text) = fs::read_to_string(&path)
            && text
                .lines()
                .filter_map(header)
                .any(|id| id == section || id == multilib)
        {
            return Ok(path);
        }
    }
    Err("That COPR repository is not installed.".into())
}

/// Disabling turns off every enabled section, including the dependency repositories that
/// came with the project. Enabling restores those, plus the project's own section.
fn switch(text: &str, section: &str, enable: bool) -> String {
    // Split before each header, so every block is one section or the preamble.
    let mut blocks: Vec<Vec<&str>> = vec![Vec::new()];
    for line in text.lines() {
        if header(line).is_some() {
            blocks.push(Vec::new());
        }
        blocks.last_mut().unwrap().push(line);
    }
    let mut result = Vec::new();
    for mut block in blocks {
        let Some(id) = block.first().and_then(|line| header(line)) else {
            result.append(&mut block);
            continue;
        };
        let line = block
            .iter()
            .position(|line| setting(line).is_some_and(|(key, _)| key == "enabled"));
        let on = line.is_none_or(|i| setting(block[i]).is_none_or(|(_, value)| !is_off(value)));
        let marker = block.iter().position(|line| *line == MARKER);
        let restore = marker.is_some() || id == section;
        match line {
            _ if !enable && on => {
                let at = match line {
                    Some(i) => {
                        block.remove(i);
                        i
                    }
                    None => 1,
                };
                block.splice(at..at, [MARKER, "enabled=0"]);
            }
            Some(i) if enable && restore => {
                block[i] = "enabled=1";
            }
            _ => {}
        }
        if enable {
            block.retain(|line| *line != MARKER);
        }
        result.append(&mut block);
    }
    let mut text = result.join("\n");
    text.push('\n');
    text
}

/// Writes beside the file and renames, so an interruption cannot truncate it. DNF ignores
/// the temporary name because it does not end in `.repo`.
fn replace(path: &Path, text: &str) -> io::Result<()> {
    let partial = path.with_extension("applet-tmp");
    fs::write(&partial, text)?;
    fs::set_permissions(&partial, fs::metadata(path)?.permissions())?;
    fs::rename(partial, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::external::fake::{DOCKER, Tree};

    const SPEC: &str = "copr.fedorainfracloud.org/tofik/nwg-shell";
    const SECTION: &str = "copr:copr.fedorainfracloud.org:tofik:nwg-shell";
    /// A project with one accepted and one declined dependency repository.
    const FILE: &str = "\
[copr:copr.fedorainfracloud.org:tofik:nwg-shell]
name=Copr repo for nwg-shell
priority=5
enabled=1

[coprdep:copr.fedorainfracloud.org:tofik:sway]
enabled=1

[coprdep:copr.fedorainfracloud.org:someone:declined]
enabled=0
";

    struct Directory(PathBuf);

    impl Directory {
        fn new(name: &str, text: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("applet-helper-{name}-{}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            fs::write(path.join("_copr:test.repo"), text).unwrap();
            Self(path)
        }

        fn text(&self) -> String {
            fs::read_to_string(self.0.join("_copr:test.repo")).unwrap()
        }

        /// What `dnf copr list` would say about the file, with no overrides.
        fn list(&self) -> String {
            let text = self.text();
            let on = text.split("\n\n").next().unwrap().contains("enabled=1");
            format!("{SPEC}{}\n", if on { "" } else { " (disabled)" })
        }

        fn request(&self, line: &str) -> Result<(), String> {
            handle(line, &self.0, &mut |args| {
                assert_eq!(args, ["copr", "list"]);
                Ok(self.list())
            })
        }
    }

    impl Drop for Directory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn disabling_then_enabling_restores_the_file_exactly() {
        let repos = Directory::new("round-trip", FILE);
        repos.request(&format!("disable {SPEC}")).unwrap();
        let disabled = repos.text();
        assert!(!disabled.contains("enabled=1"));
        assert_eq!(disabled.matches(MARKER).count(), 2);
        assert!(disabled.contains("priority=5"));

        // Disabling twice must not forget what was on.
        repos.request(&format!("disable {SPEC}")).unwrap();
        assert_eq!(repos.text(), disabled);

        repos.request(&format!("enable {SPEC}")).unwrap();
        assert_eq!(repos.text(), FILE);
    }

    #[test]
    fn a_repository_disabled_elsewhere_enables_only_the_project() {
        let off = FILE.replace("enabled=1", "enabled=0");
        let on = switch(&off, SECTION, true);
        assert_eq!(on, off.replacen("enabled=0", "enabled=1", 1));
    }

    #[test]
    fn a_section_without_an_enabled_line_counts_as_enabled() {
        let text = format!("[{SECTION}]\nname=x\n");
        let off = switch(&text, SECTION, false);
        assert_eq!(off, format!("[{SECTION}]\n{MARKER}\nenabled=0\nname=x\n"));
        assert_eq!(
            switch(&off, SECTION, true),
            format!("[{SECTION}]\nenabled=1\nname=x\n")
        );
    }

    #[test]
    fn an_override_is_reported_and_the_file_is_left_alone() {
        let repos = Directory::new("override", FILE);
        let result = handle(&format!("disable {SPEC}"), &repos.0, &mut |_| {
            Ok(format!("{SPEC}\n"))
        });
        assert!(result.unwrap_err().contains("override"));
        assert_eq!(repos.text(), FILE);

        let result = handle(&format!("disable {SPEC}"), &repos.0, &mut |_| {
            Err("DNF failed".into())
        });
        assert_eq!(result, Err("DNF failed".into()));
        assert_eq!(repos.text(), FILE);
    }

    #[test]
    fn only_known_verbs_on_installed_repositories_reach_dnf() {
        let repos = Directory::new("refusals", FILE);
        for request in [
            "enable copr.fedorainfracloud.org/someone/new",
            "remove copr.fedorainfracloud.org/tofik/sway",
            "install copr.fedorainfracloud.org/tofik/nwg-shell",
            "remove --all",
            "remove",
            "",
        ] {
            let result = handle(request, &repos.0, &mut |args| {
                panic!("DNF must not run for {request:?}: {args:?}")
            });
            assert!(result.is_err(), "{request:?}");
        }
        assert_eq!(repos.text(), FILE);
    }

    #[test]
    fn serves_every_line_and_removes_through_dnf() {
        let repos = Directory::new("serve", FILE);
        let input = format!("remove {SPEC}\nbogus\n");
        let mut output = Vec::new();
        let mut calls = Vec::new();
        let paths = Paths {
            directories: vec![repos.0.clone()],
            overrides: repos.0.join("override.repo"),
        };
        serve(
            input.as_bytes(),
            &mut output,
            &paths,
            |args| {
                calls.push(args.join(" "));
                Ok(String::new())
            },
            |_| panic!("COPR requests do not ask RPM"),
            |_| panic!("Nothing asked for an upgrade"),
        )
        .unwrap();
        assert_eq!(calls, [format!("copr remove {SPEC}")]);
        assert_eq!(output, b"ready\nok\nerror Unsupported request.\n");
    }

    #[test]
    fn external_requests_reach_only_installed_third_party_repositories() {
        let tree = Tree::new("helper");
        tree.add("etc/docker-ce.repo", DOCKER)
            .add("usr/owned-by-fedora-repos.fedora.repo", "[fedora]\n")
            .add("usr/owned-by-fusion-release.a.repo", "[fusion]\n");
        let paths = Paths {
            directories: tree.directories(),
            overrides: tree.overrides(),
        };
        let input = "external remove owned-by-fedora-repos.fedora\n\
                     external disable fedora\n\
                     external remove fusion\n\
                     external disable ../docker-ce\n\
                     external install docker-ce\n\
                     external disable docker-ce\n\
                     external enable docker-ce\n\
                     external remove docker-ce\n";
        let mut output = Vec::new();
        serve(
            input.as_bytes(),
            &mut output,
            &paths,
            |args| tree.dnf(args),
            Tree::owner,
            |_| panic!("Nothing asked for an upgrade"),
        )
        .unwrap();
        let replies: Vec<_> = std::str::from_utf8(&output)
            .unwrap()
            .lines()
            .map(|line| line.split(' ').next().unwrap())
            .collect();
        assert_eq!(
            replies,
            [
                "ready", "error", "error", "error", "error", "error", "ok", "ok", "ok"
            ]
        );
        assert!(!tree.root.join("etc/docker-ce.repo").exists());
        for kept in ["owned-by-fedora-repos.fedora", "owned-by-fusion-release.a"] {
            assert!(tree.root.join(format!("usr/{kept}.repo")).exists());
        }
        assert!(!tree.overrides().exists());
    }

    #[test]
    fn only_the_bare_upgrade_request_upgrades() {
        let paths = Paths {
            directories: vec![std::env::temp_dir().join("applet-none")],
            overrides: PathBuf::new(),
        };
        let mut output = Vec::new();
        let mut runs = 0;
        serve(
            &b"upgrade --allowerasing\nupgrade evil\n upgrade\nupgrade\n"[..],
            &mut output,
            &paths,
            |args| panic!("{args:?}"),
            |_| panic!("No RPM query"),
            |progress| {
                runs += 1;
                progress("one\nok");
                Err("broken".into())
            },
        )
        .unwrap();
        assert_eq!(runs, 1);
        let output = String::from_utf8(output).unwrap();
        // Output of DNF can never pass for a reply.
        assert!(
            output.ends_with("progress one ok\nerror broken\n"),
            "{output}"
        );
    }

    #[test]
    fn group_projects_use_the_group_prefix_in_repo_files() {
        assert_eq!(section_id("hub.org/@kde/app"), "copr:hub.org:group_kde:app");
        let repos = Directory::new("group", "[copr:hub.org:group_kde:app:ml]\n");
        assert!(find(&repos.0, "copr:hub.org:group_kde:app").is_ok());
        assert!(find(&repos.0, "copr:hub.org:group_kde:ap").is_err());
    }
}
