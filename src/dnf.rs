use std::process::{Command, Output};

use crate::packages::{Package, Packages};

#[derive(Debug, PartialEq)]
pub enum Report {
    Complete(Packages),
    Partial(Packages, String),
    Failed(String),
}

pub fn check(refresh: bool) -> Report {
    collect(|skip_unavailable| check_with(|dnf| query(dnf, refresh, skip_unavailable).output()))
}

fn collect(mut query: impl FnMut(bool) -> Result<Packages, String>) -> Report {
    let error = match query(false) {
        Ok(packages) => return Report::Complete(packages),
        Err(error) => error,
    };
    // A repository that is down must neither hide other upgrades nor produce
    // a false all-clear. Only retry a metadata failure and label the result.
    if (error.contains("metadata") || error.contains("repomd.xml"))
        && let Ok(packages) = query(true)
        && !packages.is_empty()
    {
        return Report::Partial(packages, error);
    }
    Report::Failed(error)
}

fn query(dnf: &str, refresh: bool, skip_unavailable: bool) -> Command {
    // Fedora's coreutils timeout also terminates subprocesses holding the output pipes.
    let mut command = Command::new("/usr/bin/timeout");
    command
        .env("LC_ALL", "C")
        // One heap for all of DNF's threads: 5 MB less, at no cost in time.
        .env("MALLOC_ARENA_MAX", "1")
        .args(["--kill-after=5s", "120s", dnf])
        .args(["--quiet", "--assumeno", "--color=never"])
        // Upgrades come from the primary metadata alone. Leaving out groups and advisories
        // saves 20 MB and a fifth of the time, with the same results.
        .arg("--setopt=optional_metadata_types=")
        .arg(if skip_unavailable {
            "--setopt=*.skip_if_unavailable=True"
        } else {
            "--setopt=*.skip_if_unavailable=False"
        });
    if refresh {
        command.arg("--refresh");
    }
    command.args([
        "repoquery",
        "--upgrades",
        "--latest-limit=1",
        r"--queryformat=%{name}\t%{arch}\t%{evr}\t%{repoid}\n",
    ]);
    command
}

fn check_with(mut run: impl FnMut(&str) -> std::io::Result<Output>) -> Result<Packages, String> {
    for dnf in ["dnf5", "dnf"] {
        let output = run(dnf).map_err(|err| format!("Could not start the update check: {err}"))?;
        match output.status.code() {
            Some(0) => return parse(&output.stdout),
            Some(127) => continue, // timeout could not find this executable.
            Some(124 | 137) => return Err("DNF timed out. Check your connection and retry.".into()),
            _ => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let Some(line) = stderr.lines().find(|line| !line.trim().is_empty()) else {
                    return Err(format!("DNF failed ({})", output.status));
                };
                if line.contains("metadata")
                    && let Some((_, repo)) = line.split_once(" for repository \"")
                    && let Some((id, reason)) = repo.split_once("\": ")
                {
                    let message =
                        format!("Could not load metadata for {}. {reason}", repo_label(id));
                    return Err(message.chars().take(200).collect());
                }
                return Err(line.chars().take(200).collect());
            }
        }
    }
    Err("DNF was not found. Install dnf5 or dnf to check for updates.".into())
}

pub fn repo_label(repo: &str) -> String {
    if let Some(copr) = repo.strip_prefix("copr:copr.fedorainfracloud.org:")
        && let Some((owner, project)) = copr.split_once(':')
    {
        return format!("Copr {owner}/{project}");
    }
    repo.to_owned()
}

pub(crate) fn parse(stdout: &[u8]) -> Result<Packages, String> {
    const INVALID: &str = "DNF returned unexpected package data.";
    let rows = std::str::from_utf8(stdout).map_err(|_| INVALID)?;
    let count = memchr::memchr_iter(b'\n', stdout).count() + 1;
    let mut packages = Packages::with_capacity(count, stdout.len());
    // DNF 4 adds a second newline after the query format's row terminator.
    for row in rows.lines().filter(|line| !line.is_empty()) {
        let mut fields = row.split('\t');
        let [Some(name), Some(arch), Some(version), Some(repo), None] =
            std::array::from_fn(|_| fields.next())
        else {
            return Err(INVALID.into());
        };
        if [name, arch, version, repo]
            .iter()
            .any(|s| s.is_empty() || s.contains(char::is_whitespace))
        {
            return Err(INVALID.into());
        }
        packages.push(Package {
            name,
            arch,
            version,
            repo,
            app_id: None,
        });
    }
    // The latest release can be available from several repositories.
    packages.sort_dedup(
        |a, b| (a.name, a.arch).cmp(&(b.name, b.arch)),
        |a, b| a.name == b.name && a.arch == b.arch,
    );
    packages.shrink_to_fit();
    Ok(packages)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    fn output(code: i32, stdout: &str, stderr: &str) -> Output {
        Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: stdout.into(),
            stderr: stderr.into(),
        }
    }

    #[test]
    fn automatic_checks_respect_expiry_and_manual_checks_force_refresh() {
        for refresh in [false, true] {
            let command = query("dnf5", refresh, false);
            let args = command.get_args().collect::<Vec<_>>();
            assert!(command.get_envs().any(|(key, value)| {
                key == "MALLOC_ARENA_MAX" && value.is_some_and(|value| value == "1")
            }));
            assert_eq!(args.iter().any(|arg| *arg == "--refresh"), refresh);
            for required in [
                "--assumeno",
                "--setopt=optional_metadata_types=",
                "--setopt=*.skip_if_unavailable=False",
                "repoquery",
                "--upgrades",
                "--latest-limit=1",
            ] {
                assert!(args.iter().any(|arg| *arg == required));
            }
        }
    }

    #[test]
    fn one_unavailable_repository_does_not_hide_updates_or_report_a_false_all_clear() {
        let error = "Failed to download metadata".to_owned();
        let mut calls = vec![];
        let result = collect(|skip_unavailable| {
            calls.push(skip_unavailable);
            if skip_unavailable {
                parse(b"firefox\tx86_64\t12.3\tupdates\n")
            } else {
                Err(error.clone())
            }
        });
        assert_eq!(calls, [false, true]);
        assert!(
            matches!(result, Report::Partial(pkgs, msg) if pkgs.get(0).name == "firefox" && msg == error)
        );
        assert!(
            query("dnf5", false, true)
                .get_args()
                .any(|arg| arg == "--setopt=*.skip_if_unavailable=True")
        );
        let empty = collect(|skip| {
            if skip {
                Ok(Packages::default())
            } else {
                Err(error.clone())
            }
        });
        assert_eq!(empty, Report::Failed(error));
        let failed = collect(|skip| {
            assert!(!skip);
            Err("DNF timed out".into())
        });
        assert_eq!(failed, Report::Failed("DNF timed out".into()));
    }

    #[test]
    fn repository_errors_identify_the_source_without_exposing_a_download_url() {
        let failure = check_with(|_| {
            Ok(output(1, "", r#"Failed to download metadata (baseurl: "https://example.com/") for repository "copr:copr.fedorainfracloud.org:example:app": Usable URL not found"#))
        }).unwrap_err();
        assert_eq!(
            failure,
            "Could not load metadata for Copr example/app. Usable URL not found"
        );
        assert_eq!(repo_label("updates"), "updates");
    }

    #[test]
    fn sorts_and_counts_each_package_architecture_once() {
        let packages = parse(
            b"zlib\ti686\t1.0-1.fc45\tupdates\n\n\
              dot.name\tnoarch\t2:1.2~rc1-1.fc45\tcopr:org:project\n\n\
              zlib\tx86_64\t1.0-1.fc45\tupdates\n\
              zlib\ti686\t1.0-1.fc45\tmirror\n",
        )
        .unwrap();
        assert_eq!(packages.len(), 3);
        assert_eq!(packages.get(0).name, "dot.name");
        assert_eq!(packages.get(0).version, "2:1.2~rc1-1.fc45");
        assert_eq!(packages.get(0).repo, "copr:org:project");
        assert_eq!(packages.get(1).arch, "i686");
        assert_eq!(packages.get(2).arch, "x86_64");
    }

    #[test]
    fn rejects_malformed_or_partial_results() {
        assert!(parse(b"").unwrap().is_empty());
        assert!(parse(b"fedora\tx86_64\t45\tupdates\nbad row").is_err());
        assert!(parse(b"pkg\t\tv1\tupdates\n").is_err());
        assert!(parse(b"pkg\tnoarch\tv1\tupdates\tunexpected").is_err());
        assert!(parse(b"\xff").is_err());
    }

    #[test]
    fn falls_back_only_for_a_missing_executable() {
        let packages = check_with(|dnf| match dnf {
            "dnf5" => Ok(output(127, "", "")),
            "dnf" => Ok(output(0, "bash\tx86_64\t1.0\tupdates\n", "")),
            _ => unreachable!(),
        })
        .unwrap();
        assert_eq!(packages.get(0).name, "bash");
        assert!(
            check_with(|_| Ok(output(127, "", "")))
                .unwrap_err()
                .contains("not found")
        );
        let error = check_with(|dnf| {
            assert_eq!(dnf, "dnf5");
            Ok(output(
                1,
                "partial result",
                "Cannot fetch metadata\nMore details",
            ))
        })
        .unwrap_err();
        assert_eq!(error, "Cannot fetch metadata");
    }

    #[test]
    fn reports_timeout_and_launch_failures() {
        assert!(
            check_with(|_| Ok(output(124, "", "")))
                .unwrap_err()
                .contains("timed out")
        );
        assert!(check_with(|_| Err(std::io::Error::other("no timeout command"))).is_err());
    }
}
