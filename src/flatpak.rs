//! Flatpak updates and remotes. Only reads: nothing is installed or changed, and nothing
//! needs root. Without --system or --user, flatpak covers both installations.

use std::{
    collections::HashMap,
    ffi::OsString,
    fs, io,
    path::PathBuf,
    process::{Command, Output},
};

use crate::{
    appstream::{self, Wanted},
    dnf::Report,
    packages::{Package, Packages},
};

/// Starts the `repo` label of every Flatpak update.
pub const LABEL: &str = "Flatpak ";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    pub name: String,
    pub title: String,
    pub url: String,
    /// Added for this user only, instead of the whole system.
    pub user: bool,
}

fn command(args: &[&str]) -> Command {
    let mut command = Command::new("/usr/bin/timeout");
    command
        // Keeps application names that are not ASCII.
        .env("LC_ALL", "C.UTF-8")
        .args(["--kill-after=5s", "120s", "/usr/bin/flatpak"])
        .args(args);
    command
}

// Asking remote-ls for names or versions makes it load every AppStream catalog, close to
// 500 MB, so it is only asked what has an update. Names come from what is installed and
// versions from the catalogs.
const PENDING: &[&str] = &["remote-ls", "--updates", "--columns=ref,origin,commit"];
// Every ref, as a locale or debug extension can be listed as pending too.
const INSTALLED: &[&str] = &["list", "--all", "--columns=ref,origin,name,options"];

/// Returns standard output, or a message saying why there is none.
fn output(result: std::io::Result<Output>) -> Result<String, String> {
    let output = result.map_err(|error| format!("Could not start Flatpak: {error}"))?;
    match output.status.code() {
        Some(0) => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
        Some(127) => Err("Flatpak is not installed.".into()),
        Some(124 | 137) => Err("Flatpak timed out.".into()),
        _ => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            Err(match stderr.lines().find(|line| !line.trim().is_empty()) {
                Some(line) => line.chars().take(200).collect(),
                None => format!("Flatpak failed ({})", output.status),
            })
        }
    }
}

pub fn updates() -> Result<Packages, String> {
    collect(|args| command(args).output(), installations)
}

fn collect(
    mut run: impl FnMut(&[&str]) -> io::Result<Output>,
    installations: impl FnOnce() -> Vec<PathBuf>,
) -> Result<Packages, String> {
    let result = run(PENDING);
    // Checks are on by default, so a system without Flatpak must not be warned about it.
    if matches!(&result, Ok(output) if output.status.code() == Some(127)) {
        return Ok(Packages::default());
    }
    let rows = output(result)?;
    let mut pending = parse_pending(&rows)?;
    if pending.is_empty() {
        return Ok(Packages::default());
    }
    // Without this list every row is still worth offering, by its ID.
    let listed = output(run(INSTALLED)).unwrap_or_else(|error| {
        eprintln!("Could not list the installed Flatpaks ({error}).");
        String::new()
    });
    let installed = parse_installed(&listed);
    pending.retain(|pending| outdated(pending, &installed));
    let names = installed
        .iter()
        .filter(|installed| !installed.name.is_empty())
        .map(|installed| (installed.short, installed.name))
        .collect();
    let versions = versions(&pending, &installations());
    Ok(describe(&pending, &names, &versions))
}

/// Where Flatpak keeps its installations, the system-wide ones first.
fn installations() -> Vec<PathBuf> {
    locate(|name| std::env::var_os(name))
}

fn locate(var: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let path = |name: &str| {
        var(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let system = path("FLATPAK_SYSTEM_DIR").unwrap_or_else(|| "/var/lib/flatpak".into());
    let user = path("FLATPAK_USER_DIR")
        .or_else(|| path("XDG_DATA_HOME").map(|data| data.join("flatpak")))
        .or_else(|| path("HOME").map(|home| home.join(".local/share/flatpak")));
    // Further system installations are declared in key files.
    let config = path("FLATPAK_CONFIG_DIR").unwrap_or_else(|| "/etc/flatpak".into());
    let extra = fs::read_dir(config.join("installations.d"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "conf")
        })
        .filter_map(|path| fs::read_to_string(path).ok())
        .flat_map(|text| {
            text.lines()
                .filter_map(|line| line.trim().strip_prefix("Path="))
                .map(PathBuf::from)
                .collect::<Vec<_>>()
        });
    [system].into_iter().chain(extra).chain(user).collect()
}

/// A ref with an update, such as `app/org.example.App/x86_64/stable`.
struct Pending<'a> {
    full: &'a str,
    /// Without its kind, which is how `flatpak list` writes it.
    short: &'a str,
    id: &'a str,
    arch: &'a str,
    branch: &'a str,
    origin: &'a str,
    /// What the remote offers, shortened.
    commit: &'a str,
}

fn parse_pending(rows: &str) -> Result<Vec<Pending<'_>>, String> {
    let invalid = || "Flatpak returned unexpected data.".to_owned();
    rows.lines()
        .filter(|line| !line.is_empty())
        .map(|row| {
            let mut fields = row.split('\t');
            let [Some(full), Some(origin), Some(commit), None] =
                std::array::from_fn(|_| fields.next())
            else {
                return Err(invalid());
            };
            let (kind, short) = full.split_once('/').ok_or_else(invalid)?;
            let mut parts = short.split('/');
            let [Some(id), Some(arch), Some(branch), None] = std::array::from_fn(|_| parts.next())
            else {
                return Err(invalid());
            };
            if !matches!(kind, "app" | "runtime")
                || [id, arch, branch, origin]
                    .iter()
                    .any(|part| part.is_empty())
            {
                return Err(invalid());
            }
            Ok(Pending {
                full,
                short,
                id,
                arch,
                branch,
                origin,
                commit,
            })
        })
        .collect()
}

/// An installed ref, as `flatpak list` reports it.
struct Installed<'a> {
    short: &'a str,
    origin: &'a str,
    name: &'a str,
    /// What the remote calls the installed commit, where that differs: an image digest.
    alt_id: Option<&'a str>,
}

fn parse_installed(rows: &str) -> Vec<Installed<'_>> {
    rows.lines()
        .filter_map(|row| {
            let mut fields = row.split('\t');
            let short = fields.next().filter(|short| !short.is_empty())?;
            let origin = fields.next()?;
            let name = fields.next().unwrap_or_default();
            let alt_id = fields
                .next()
                .unwrap_or_default()
                .split(',')
                .find_map(|option| option.strip_prefix("alt-id="))
                .filter(|id| !id.is_empty());
            Some(Installed {
                short,
                origin,
                name,
                alt_id,
            })
        })
        .collect()
}

/// Whether some installed copy of the ref lacks what its remote offers.
///
/// `remote-ls --updates` compares that with the installed commit. An OCI remote, such as
/// Fedora's, offers image digests, which are installed as the alt-id, so it always lists
/// everything installed from there, while `flatpak update` finds nothing to do.
fn outdated(pending: &Pending, installed: &[Installed]) -> bool {
    let mut copies = installed
        .iter()
        .filter(|copy| (copy.short, copy.origin) == (pending.short, pending.origin))
        .peekable();
    // A ref missing from the list is still worth offering.
    copies.peek().is_none()
        || copies.any(|copy| !copy.alt_id.is_some_and(|id| pending.commit.starts_with(id)))
}

/// The new version of each pending ref, where a catalog of its remote gives one.
fn versions(pending: &[Pending], installations: &[PathBuf]) -> Vec<Option<String>> {
    let mut versions = vec![None; pending.len()];
    let mut sources: Vec<_> = pending.iter().map(|p| (p.origin, p.arch)).collect();
    sources.sort_unstable();
    sources.dedup();
    for (origin, arch) in sources {
        let from_source = |p: &&Pending| (p.origin, p.arch) == (origin, arch);
        let mut wanted: Wanted = pending
            .iter()
            .filter(from_source)
            .map(|p| (p.full, None))
            .collect();
        // The same remote can be set up system-wide and for the user.
        for installation in installations {
            if wanted.values().all(Option::is_some) {
                break;
            }
            if let Some(path) = appstream::catalog(installation, origin, arch)
                && let Err(error) = appstream::read(&path, &mut wanted)
            {
                eprintln!("Could not read {} ({error}).", path.display());
            }
        }
        for (version, pending) in versions.iter_mut().zip(pending) {
            if from_source(&pending) {
                *version = wanted.get(pending.full).cloned().flatten();
            }
        }
    }
    versions
}

fn describe(
    pending: &[Pending],
    names: &HashMap<&str, &str>,
    versions: &[Option<String>],
) -> Packages {
    let mut packages = Packages::default();
    for (pending, version) in pending.iter().zip(versions) {
        packages.push(Package {
            // Some refs have no name.
            name: names.get(pending.short).copied().unwrap_or(pending.id),
            arch: pending.arch,
            // Runtimes often have no version.
            version: version
                .as_deref()
                .filter(|version| !version.is_empty())
                .unwrap_or(pending.branch),
            repo: &format!("{LABEL}{}", pending.origin),
            app_id: Some(&format!("{}//{}", pending.id, pending.branch)),
        });
    }
    fn lowercase(name: &str) -> impl Iterator<Item = char> {
        name.chars().flat_map(char::to_lowercase)
    }
    packages.sort_dedup(
        |a, b| {
            lowercase(a.name)
                .cmp(lowercase(b.name))
                .then_with(|| (a.app_id, a.arch).cmp(&(b.app_id, b.arch)))
        },
        // Installed both system-wide and for the user, it is still one update to show.
        |a, b| a == b,
    );
    packages.shrink_to_fit();
    packages
}

pub fn remotes() -> Result<Vec<Remote>, String> {
    let mut command = command(&["remotes", "--columns=name,title,url,options"]);
    Ok(parse_remotes(&output(command.output())?))
}

/// Adds the Flatpak result to the DNF one. A failure of either is never an all-clear.
pub fn merge(dnf: Report, flatpak: Result<Packages, String>) -> Report {
    let (mut packages, mut warning) = match dnf {
        Report::Complete(packages) => (packages, None),
        Report::Partial(packages, warning) => (packages, Some(warning)),
        // Keeps the previous results on screen, as without Flatpak.
        failed @ Report::Failed(_) => return failed,
    };
    match flatpak {
        Ok(updates) => packages.extend(updates.iter()),
        Err(error) => {
            let error = format!("Flatpak check failed. {error}");
            warning = Some(match warning {
                Some(first) => format!("{first}\n{error}"),
                None => error,
            });
        }
    }
    match warning {
        Some(warning) => Report::Partial(packages, warning),
        None => Report::Complete(packages),
    }
}

fn parse_remotes(rows: &str) -> Vec<Remote> {
    rows.lines()
        .filter_map(|row| {
            let mut fields = row.split('\t');
            let name = fields.next().filter(|name| !name.is_empty())?;
            let title = fields.next().unwrap_or_default();
            let url = fields.next().unwrap_or_default();
            let options = fields.next().unwrap_or_default();
            Some(Remote {
                name: name.into(),
                title: title.into(),
                url: url.into(),
                user: options.split(',').any(|option| option == "user"),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::updates::package;
    use std::{os::unix::process::ExitStatusExt, path::Path, process::ExitStatus};

    const ROWS: &str = "app/com.getpostman.Postman/x86_64/stable\tflathub\tbbbbbbbbbbbb\n\
         runtime/org.fedoraproject.Platform.GL.default/x86_64/f45\tfedora\tcccccccccccc\n\
         runtime/org.example.Nameless/x86_64/stable\tflathub\tdddddddddddd\n\
         app/com.getpostman.Postman/x86_64/stable\tflathub\tbbbbbbbbbbbb\n";
    const LISTED: &str = "com.getpostman.Postman/x86_64/stable\tflathub\tPostman\tsystem,current\n\
         org.fedoraproject.Platform.GL.default/x86_64/f45\tfedora\tMesa\t\
         system,alt-id=aaaaaaaaaaaa,runtime\n\
         org.example.Nameless/x86_64/stable\tflathub\t\tuser,runtime\n";

    fn answered(code: i32, stdout: &str) -> io::Result<Output> {
        Ok(Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: stdout.into(),
            stderr: Vec::new(),
        })
    }

    /// Answers like Flatpak and notes what was asked.
    fn fake<'a>(
        asked: &'a mut Vec<String>,
        pending: &'a str,
        installed: (i32, &'a str),
    ) -> impl FnMut(&[&str]) -> io::Result<Output> + use<'a> {
        move |args| {
            asked.push(args.join(" "));
            match args[0] {
                "remote-ls" => answered(0, pending),
                _ => answered(installed.0, installed.1),
            }
        }
    }

    /// An installation whose catalog of `remote` lists one release of `full`.
    fn catalog(root: &Path, remote: &str, full: &str, version: &str) {
        let directory = root.join("appstream").join(remote).join("x86_64/active");
        fs::create_dir_all(&directory).unwrap();
        let xml = format!(
            "<components><component><releases><release version=\"{version}\"/></releases>\
             <bundle type=\"flatpak\">{full}</bundle></component></components>"
        );
        fs::write(directory.join("appstream.xml"), xml).unwrap();
    }

    fn scratch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("applet-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn only_reads_from_flatpak() {
        for (args, expected) in [
            (
                PENDING,
                ["remote-ls", "--updates", "--columns=ref,origin,commit"].as_slice(),
            ),
            (
                INSTALLED,
                &["list", "--all", "--columns=ref,origin,name,options"],
            ),
        ] {
            let command = command(args);
            let args: Vec<_> = command.get_args().collect();
            assert_eq!(args[2], "/usr/bin/flatpak");
            assert_eq!(&args[3..], expected);
        }
    }

    /// Either column would make `remote-ls` load every catalog, close to 500 MB.
    #[test]
    fn remote_ls_is_never_asked_for_what_needs_the_catalogs() {
        assert_eq!(PENDING.last(), Some(&"--columns=ref,origin,commit"));
    }

    #[test]
    fn lists_applications_and_runtimes_with_and_without_a_version() {
        let root = scratch("flatpak-list");
        catalog(
            &root,
            "flathub",
            "app/com.getpostman.Postman/x86_64/stable",
            "12.42.2",
        );
        let mut asked = Vec::new();
        let packages = collect(fake(&mut asked, ROWS, (0, LISTED)), || vec![root.clone()]).unwrap();
        assert_eq!(asked, [PENDING.join(" "), INSTALLED.join(" ")]);
        let listed: Vec<_> = packages
            .iter()
            .map(|p| (p.name, p.version, p.repo))
            .collect();
        // Sorted by name, with the second Postman left out.
        assert_eq!(
            listed,
            [
                ("Mesa", "f45", "Flatpak fedora"),
                ("org.example.Nameless", "stable", "Flatpak flathub"),
                ("Postman", "12.42.2", "Flatpak flathub"),
            ]
        );
        assert_eq!(
            packages.get(2).app_id,
            Some("com.getpostman.Postman//stable")
        );
        assert_eq!(packages.get(2).arch, "x86_64");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_user_catalog_fills_in_what_the_system_one_lacks() {
        let (system, user) = (scratch("flatpak-system"), scratch("flatpak-user"));
        let full = "app/com.getpostman.Postman/x86_64/stable";
        catalog(
            &system,
            "flathub",
            "app/org.example.Other/x86_64/stable",
            "1",
        );
        catalog(&user, "flathub", full, "12.42.2");
        let pending =
            parse_pending("app/com.getpostman.Postman/x86_64/stable\tflathub\t\n").unwrap();
        assert_eq!(
            versions(&pending, &[system.clone(), user.clone()]),
            [Some("12.42.2".into())]
        );
        assert_eq!(versions(&pending, std::slice::from_ref(&system)), [None]);
        for root in [system, user] {
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn updates_are_listed_even_without_names_or_catalogs() {
        let mut asked = Vec::new();
        let packages = collect(fake(&mut asked, ROWS, (1, "")), Vec::new).unwrap();
        let names: Vec<_> = packages.iter().map(|p| p.name).collect();
        assert_eq!(
            names,
            [
                "com.getpostman.Postman",
                "org.example.Nameless",
                "org.fedoraproject.Platform.GL.default"
            ]
        );
        assert_eq!(packages.get(0).version, "stable");
    }

    #[test]
    fn nothing_else_is_read_when_nothing_has_an_update() {
        let mut asked = Vec::new();
        let packages = collect(fake(&mut asked, "", (0, LISTED)), || panic!("Looked"));
        assert_eq!(packages, Ok(Packages::default()));
        assert_eq!(asked, [PENDING.join(" ")]);
    }

    #[test]
    fn rejects_unexpected_rows() {
        for rows in [
            "too-few",
            "app/org.example.App/x86_64/stable\tflathub",
            "app/org.example.App/x86_64\tflathub\tabc",
            "app/org.example.App/x86_64/stable/more\tflathub\tabc",
            "other/org.example.App/x86_64/stable\tflathub\tabc",
            "app//x86_64/stable\tflathub\tabc",
            "app/org.example.App/x86_64/stable\t\tabc",
            "app/org.example.App/x86_64/stable\tflathub\tabc\textra",
        ] {
            assert!(parse_pending(rows).is_err(), "{rows}");
        }
        assert!(parse_pending("").unwrap().is_empty());
    }

    #[test]
    fn finds_every_installation() {
        let config = scratch("flatpak-config");
        fs::create_dir_all(config.join("installations.d")).unwrap();
        fs::write(
            config.join("installations.d/extra.conf"),
            "[Installation \"extra\"]\nPath=/mnt/flatpak\nDisplayName=Extra\n",
        )
        .unwrap();
        fs::write(config.join("installations.d/notes.txt"), "Path=/not/this\n").unwrap();
        let env = |pairs: &'static [(&str, &str)]| {
            let config = config.clone();
            move |name: &str| match name {
                "FLATPAK_CONFIG_DIR" => Some(config.clone().into_os_string()),
                _ => pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.into()),
            }
        };
        assert_eq!(
            locate(env(&[("HOME", "/home/a")])),
            [
                "/var/lib/flatpak",
                "/mnt/flatpak",
                "/home/a/.local/share/flatpak"
            ]
            .map(PathBuf::from)
        );
        assert_eq!(
            locate(env(&[("HOME", "/home/a"), ("XDG_DATA_HOME", "/data")])),
            ["/var/lib/flatpak", "/mnt/flatpak", "/data/flatpak"].map(PathBuf::from)
        );
        assert_eq!(
            locate(env(&[
                ("FLATPAK_SYSTEM_DIR", "/s"),
                ("FLATPAK_USER_DIR", "/u")
            ])),
            ["/s", "/mnt/flatpak", "/u"].map(PathBuf::from)
        );
        fs::remove_dir_all(config).unwrap();
    }

    /// The same updates as the single, expensive command that listed them before.
    #[test]
    #[ignore = "reads this machine's remotes and needs about 500 MB; run by hand"]
    fn updates_match_what_flatpak_lists() {
        let columns = "--columns=name,application,version,branch,arch,origin,commit";
        let rows = output(command(&["remote-ls", "--updates", columns]).output()).unwrap();
        let columns = "--columns=application,arch,branch,origin,options";
        let installed = output(command(&["list", "--all", columns]).output()).unwrap();
        let or = |value: &str, other: &str| if value.is_empty() { other } else { value }.to_owned();
        let mut expected: Vec<_> = rows
            .lines()
            .filter_map(|row| {
                let fields: Vec<_> = row.split('\t').collect();
                let [name, id, version, branch, arch, origin, commit] = fields[..] else {
                    panic!("{row}");
                };
                // Less what is offered although it is the image that is installed.
                let copy = format!("{id}\t{arch}\t{branch}\t{origin}\t");
                let image = format!("alt-id={commit}");
                let mut copies = installed.lines().filter(|line| line.starts_with(&copy));
                if copies.clone().next().is_some() && copies.all(|line| line.contains(&image)) {
                    return None;
                }
                let app_id = format!("{id}//{branch}");
                let repo = format!("{LABEL}{origin}");
                Some((
                    or(name, id),
                    arch.to_owned(),
                    or(version, branch),
                    repo,
                    app_id,
                ))
            })
            .collect();
        expected.sort();
        expected.dedup();
        let mut listed: Vec<_> = updates()
            .unwrap()
            .iter()
            .map(|p| {
                let app_id = p.app_id.unwrap().to_owned();
                (
                    p.name.to_owned(),
                    p.arch.to_owned(),
                    p.version.to_owned(),
                    p.repo.to_owned(),
                    app_id,
                )
            })
            .collect();
        listed.sort();
        println!("{} pending updates", listed.len());
        assert_eq!(listed, expected);
    }

    /// Differential test against the installed Flatpak, which reports versions itself.
    #[test]
    #[ignore = "reads this machine's remotes and needs about 500 MB; run by hand"]
    fn versions_match_what_flatpak_reports() {
        let rows =
            output(command(&["remote-ls", "--columns=ref,origin,version"]).output()).unwrap();
        let mut reported = Vec::new();
        let mut pending_rows = String::new();
        for row in rows.lines() {
            let mut fields = row.split('\t');
            let (full, origin) = (fields.next().unwrap(), fields.next().unwrap());
            reported.push(fields.next().unwrap_or_default());
            pending_rows.push_str(&format!("{full}\t{origin}\t\n"));
        }
        let pending = parse_pending(&pending_rows).unwrap();
        let read = versions(&pending, &installations());
        let mismatched: Vec<_> = pending
            .iter()
            .zip(&read)
            .zip(&reported)
            .filter(|((_, read), reported)| read.as_deref().unwrap_or_default() != **reported)
            .map(|((pending, read), reported)| (pending.full, read.clone(), *reported))
            .collect();
        println!(
            "{} refs, {} with a version",
            pending.len(),
            reported
                .iter()
                .filter(|version| !version.is_empty())
                .count()
        );
        assert!(mismatched.is_empty(), "{mismatched:?}");
    }

    /// `remote-ls --updates` lists everything installed from an OCI remote, however current,
    /// because it offers image digests and compares them with commits.
    #[test]
    fn an_image_that_is_already_installed_is_not_an_update() {
        let offered = |id: &str| format!("app/{id}/x86_64/stable\tfedora\t005681e2ebcb\n");
        let copy = |id: &str, origin: &str, options: &str| {
            format!("{id}/x86_64/stable\t{origin}\t{id}\t{options}\n")
        };
        let pending: String = [
            "current",
            "newer",
            "one-copy-behind",
            "unlisted",
            "other-remote",
        ]
        .map(offered)
        .concat();
        let installed = [
            copy("current", "fedora", "system,alt-id=005681e2ebcb,current"),
            copy("newer", "fedora", "system,alt-id=8943fa63fb7f,current"),
            copy("one-copy-behind", "fedora", "system,alt-id=005681e2ebcb"),
            copy("one-copy-behind", "fedora", "user,alt-id=8943fa63fb7f"),
            copy("other-remote", "flathub", "system,alt-id=005681e2ebcb"),
        ]
        .concat();
        let mut asked = Vec::new();
        let packages = collect(fake(&mut asked, &pending, (0, &installed)), Vec::new).unwrap();
        let listed: Vec<_> = packages.iter().map(|p| p.name).collect();
        assert_eq!(
            listed,
            ["newer", "one-copy-behind", "other-remote", "unlisted"]
        );

        let current = offered("current");
        let installed = copy("current", "fedora", "system,alt-id=005681e2ebcb");
        let packages = collect(fake(&mut asked, &current, (0, &installed)), Vec::new).unwrap();
        assert!(packages.is_empty());
    }

    #[test]
    fn parses_system_and_user_remotes() {
        let remotes = parse_remotes(
            "fedora\tFedora Flatpaks\toci+https://registry.fedoraproject.org\tsystem,oci\n\
             flathub\tFlathub\thttps://dl.flathub.org/repo/\tuser\n\
             bare\t\t\tsystem\n",
        );
        assert_eq!(remotes.len(), 3);
        assert!(!remotes[0].user);
        assert_eq!(remotes[1].title, "Flathub");
        assert!(remotes[1].user);
        assert_eq!(remotes[2].url, "");
    }

    #[test]
    fn a_system_without_flatpak_has_no_updates_rather_than_a_warning() {
        let exit = |code| collect(|_| answered(code, ""), Vec::new);
        assert_eq!(exit(127), Ok(Packages::default()));
        assert!(exit(1).is_err());
        assert!(exit(124).is_err());
    }

    #[test]
    fn explains_why_flatpak_gave_no_answer() {
        let failed = |code: i32, stderr: &str| {
            output(Ok(Output {
                status: ExitStatus::from_raw(code << 8),
                stdout: Vec::new(),
                stderr: stderr.into(),
            }))
            .unwrap_err()
        };
        assert_eq!(failed(127, ""), "Flatpak is not installed.");
        assert_eq!(failed(124, ""), "Flatpak timed out.");
        assert_eq!(failed(1, "error: offline\nmore"), "error: offline");
    }

    #[test]
    fn merging_never_turns_a_failure_into_an_all_clear() {
        let (rpm, app) = (package("rpm"), package("app"));
        let list = |packages: &[Package]| -> Packages { packages.iter().copied().collect() };
        assert_eq!(
            merge(Report::Complete(list(&[rpm])), Ok(list(&[app]))),
            Report::Complete(list(&[rpm, app]))
        );
        assert_eq!(
            merge(Report::Complete(list(&[])), Err("offline".into())),
            Report::Partial(list(&[]), "Flatpak check failed. offline".into())
        );
        assert_eq!(
            merge(
                Report::Partial(list(&[rpm]), "Copr down".into()),
                Err("offline".into())
            ),
            Report::Partial(
                list(&[rpm]),
                "Copr down\nFlatpak check failed. offline".into()
            )
        );
        assert_eq!(
            merge(Report::Failed("DNF".into()), Ok(list(&[app]))),
            Report::Failed("DNF".into())
        );
    }
}
