//! Flatpak updates and remotes. Only reads: nothing is installed or changed, and nothing
//! needs root. Without --system or --user, flatpak covers both installations.

use std::process::{Command, Output};

use crate::dnf::{Package, Report};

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

fn updates_command() -> Command {
    command(&[
        "remote-ls",
        "--updates",
        "--columns=name,application,version,branch,arch,origin",
    ])
}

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

pub fn updates() -> Result<Vec<Package>, String> {
    read_updates(updates_command().output())
}

fn read_updates(result: std::io::Result<Output>) -> Result<Vec<Package>, String> {
    // Checks are on by default, so a system without Flatpak must not be warned about it.
    if matches!(&result, Ok(output) if output.status.code() == Some(127)) {
        return Ok(Vec::new());
    }
    parse_updates(&output(result)?)
}

pub fn remotes() -> Result<Vec<Remote>, String> {
    let mut command = command(&["remotes", "--columns=name,title,url,options"]);
    Ok(parse_remotes(&output(command.output())?))
}

/// Adds the Flatpak result to the DNF one. A failure of either is never an all-clear.
pub fn merge(dnf: Report, flatpak: Result<Vec<Package>, String>) -> Report {
    let (mut packages, mut warning) = match dnf {
        Report::Complete(packages) => (packages, None),
        Report::Partial(packages, warning) => (packages, Some(warning)),
        // Keeps the previous results on screen, as without Flatpak.
        failed @ Report::Failed(_) => return failed,
    };
    match flatpak {
        Ok(updates) => packages.extend(updates),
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

fn parse_updates(rows: &str) -> Result<Vec<Package>, String> {
    let mut packages = Vec::new();
    for row in rows.lines().filter(|line| !line.is_empty()) {
        let fields: Vec<_> = row.split('\t').collect();
        let [name, id, version, branch, arch, origin] = fields[..] else {
            return Err("Flatpak returned unexpected data.".into());
        };
        if id.is_empty() || origin.is_empty() {
            return Err("Flatpak returned unexpected data.".into());
        }
        // Runtimes often have no version, and some refs no name.
        let or = |value: &str, other: &str| if value.is_empty() { other } else { value }.to_owned();
        packages.push(Package {
            name: or(name, id),
            arch: arch.into(),
            version: or(version, branch),
            repo: format!("{LABEL}{origin}"),
            app_id: Some(format!("{id}//{branch}")),
        });
    }
    packages.sort_by(|a, b| {
        (a.name.to_lowercase(), &a.app_id, &a.arch).cmp(&(
            b.name.to_lowercase(),
            &b.app_id,
            &b.arch,
        ))
    });
    // Installed both system-wide and for the user, it is still one update to show.
    packages.dedup();
    Ok(packages)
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
    use std::{os::unix::process::ExitStatusExt, process::ExitStatus};

    #[test]
    fn only_reads_from_flatpak() {
        let command = updates_command();
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args[2..5], ["/usr/bin/flatpak", "remote-ls", "--updates"]);
    }

    #[test]
    fn parses_applications_and_runtimes_without_a_version() {
        let packages = parse_updates(
            "Postman\tcom.getpostman.Postman\t12.42.2\tstable\tx86_64\tflathub\n\
             Mesa\torg.fedoraproject.Platform.GL.default\t\tf45\tx86_64\tfedora\n\
             \torg.example.Nameless\t\tstable\tx86_64\tflathub\n\
             Postman\tcom.getpostman.Postman\t12.42.2\tstable\tx86_64\tflathub\n",
        )
        .unwrap();
        let names: Vec<_> = packages.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Mesa", "org.example.Nameless", "Postman"]);
        assert_eq!(packages[0].version, "f45");
        assert_eq!(packages[0].repo, "Flatpak fedora");
        assert_eq!(
            packages[2].app_id.as_deref(),
            Some("com.getpostman.Postman//stable")
        );
        assert!(parse_updates("").unwrap().is_empty());
        assert!(parse_updates("too\tfew").is_err());
        assert!(parse_updates("name\t\t1\tstable\tx86_64\tflathub").is_err());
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
        let exit = |code: i32| {
            Ok(Output {
                status: ExitStatus::from_raw(code << 8),
                stdout: Vec::new(),
                stderr: Vec::new(),
            })
        };
        assert_eq!(read_updates(exit(127)), Ok(Vec::new()));
        assert!(read_updates(exit(1)).is_err());
        assert!(read_updates(exit(124)).is_err());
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
        assert_eq!(
            merge(Report::Complete(vec![rpm.clone()]), Ok(vec![app.clone()])),
            Report::Complete(vec![rpm.clone(), app.clone()])
        );
        assert_eq!(
            merge(Report::Complete(vec![]), Err("offline".into())),
            Report::Partial(vec![], "Flatpak check failed. offline".into())
        );
        assert_eq!(
            merge(
                Report::Partial(vec![rpm.clone()], "Copr down".into()),
                Err("offline".into())
            ),
            Report::Partial(vec![rpm], "Copr down\nFlatpak check failed. offline".into())
        );
        assert_eq!(
            merge(Report::Failed("DNF".into()), Ok(vec![app])),
            Report::Failed("DNF".into())
        );
    }
}
