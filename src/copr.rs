//! Installed COPR repositories and how to ask for a change to one.

use std::{
    process::Command,
    sync::{Mutex, PoisonError},
};

use crate::session::{Failure, Session};

const DEFAULT_HUB: &str = "copr.fedorainfracloud.org";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repo {
    /// `hub/owner/project`, as `dnf copr` prints and accepts it.
    pub id: String,
    pub enabled: bool,
}

impl Repo {
    /// The ID without the usual Fedora hub.
    pub fn name(&self) -> &str {
        self.id
            .strip_prefix(DEFAULT_HUB)
            .and_then(|rest| rest.strip_prefix('/'))
            .unwrap_or(&self.id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    Enable,
    Disable,
    Remove,
}

impl Verb {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Enable => "enable",
            Self::Disable => "disable",
            Self::Remove => "remove",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Enable, Self::Disable, Self::Remove]
            .into_iter()
            .find(|verb| verb.as_str() == text)
    }
}

/// Accepts only plain `hub/owner/project` names. The root helper relies on this.
pub fn valid_spec(spec: &str) -> bool {
    let word = |text: &str, extra: char| {
        !text.is_empty()
            && !text.starts_with(['-', '.'])
            && text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c) || c == extra)
    };
    let parts: Vec<_> = spec.split('/').collect();
    let [hub, owner, project] = parts[..] else {
        return false;
    };
    word(hub, '.') && word(owner.strip_prefix('@').unwrap_or(owner), '.') && word(project, ':')
}

/// Reads `dnf copr list`: one ID per line, followed by optional flags.
pub fn parse_list(output: &str) -> Vec<Repo> {
    output
        .lines()
        .filter_map(|line| {
            let (id, flags) = line.split_once(' ').unwrap_or((line, ""));
            valid_spec(id).then(|| Repo {
                id: id.into(),
                enabled: !flags.contains("(disabled)"),
            })
        })
        .collect()
}

pub fn dnf_command(args: &[&str]) -> Command {
    let mut command = Command::new("/usr/bin/timeout");
    command
        .env("LC_ALL", "C")
        .args(["--kill-after=5s", "120s", "/usr/bin/dnf5"])
        .args(args);
    command
}

/// Returns standard output, or the first line of the error.
pub fn run(mut command: Command) -> Result<String, String> {
    let output = command
        .output()
        .map_err(|error| format!("Could not start DNF: {error}"))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(match stderr.lines().find(|line| !line.trim().is_empty()) {
        Some(line) => line.chars().take(200).collect(),
        None => format!("DNF failed ({})", output.status),
    })
}

pub trait Backend: Send + Sync {
    fn list(&self) -> Result<Vec<Repo>, String>;
    /// Changes a repository, asking polkit for authorization if not yet held.
    fn apply(&self, verb: Verb, id: &str) -> Result<(), String>;
}

/// The real system. Dropping it ends the root helper, and with it the authorization.
#[derive(Default)]
pub struct System {
    session: Mutex<Option<Session>>,
}

impl Backend for System {
    fn list(&self) -> Result<Vec<Repo>, String> {
        run(dnf_command(&["copr", "list"])).map(|output| parse_list(&output))
    }

    fn apply(&self, verb: Verb, id: &str) -> Result<(), String> {
        let mut slot = self.session.lock().unwrap_or_else(PoisonError::into_inner);
        request(&mut slot, Session::pkexec, verb, id)
    }
}

/// Reuses the running helper, starting one only when there is none.
fn request(
    slot: &mut Option<Session>,
    helper: impl FnOnce() -> Result<Command, String>,
    verb: Verb,
    id: &str,
) -> Result<(), String> {
    let session = match slot {
        Some(session) => session,
        None => slot.insert(Session::start(helper()?)?),
    };
    match session.request(&format!("{} {id}", verb.as_str())) {
        Ok(()) => Ok(()),
        Err(Failure::Refused(reason)) => Err(reason),
        Err(Failure::Lost) => {
            *slot = None;
            Err("The privileged helper stopped. Try again.".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_output_keeps_the_id_and_enabled_state() {
        let repos = parse_list(
            "copr.fedorainfracloud.org/atim/lazygit\n\
             copr.fedorainfracloud.org/solopasha/hyprland (disabled)\n\
             copr.fedorainfracloud.org/tofik/nwg-shell [eternal_deps]\n\
             copr.example.org/@group/app [multilib] (disabled)\n\
             Some unrelated warning\n\n",
        );
        let seen: Vec<_> = repos.iter().map(|r| (r.name(), r.enabled)).collect();
        assert_eq!(
            seen,
            [
                ("atim/lazygit", true),
                ("solopasha/hyprland", false),
                ("tofik/nwg-shell", true),
                ("copr.example.org/@group/app", false),
            ]
        );
    }

    #[test]
    fn specs_that_could_be_options_or_paths_are_rejected() {
        for spec in [
            "hub.org/owner/project",
            "hub.org/@group/project:custom:12",
            "hub.org/owner/gtk+",
        ] {
            assert!(valid_spec(spec), "{spec}");
        }
        for spec in [
            "",
            "owner/project",
            "hub/owner/project/extra",
            "--installroot=/tmp/owner/project",
            "hub/../project",
            "hub/owner/..",
            "hub/owner/-y",
            "hub/owner/a b",
            "hub/owner/a;b",
            "hub/owner/a\nremove",
            "hub//project",
            "hub/@/project",
        ] {
            assert!(!valid_spec(spec), "{spec:?}");
        }
    }

    #[test]
    fn one_helper_serves_every_request_until_it_stops() {
        let shell = |script: &str| {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script]);
            Ok(command)
        };
        let mut slot = None;
        let twice = "echo ready; read a; echo ok; read b; echo \"error $b\"";
        request(&mut slot, || shell(twice), Verb::Disable, "h/o/p").unwrap();
        let reply = request(
            &mut slot,
            || panic!("The running helper must be reused"),
            Verb::Remove,
            "h/o/p",
        );
        assert_eq!(reply, Err("remove h/o/p".into()));

        // The script has ended, so the next request drops the dead session.
        assert!(request(&mut slot, || panic!("unused"), Verb::Enable, "h/o/p").is_err());
        assert!(slot.is_none());
    }

    #[test]
    fn verbs_round_trip() {
        for verb in [Verb::Enable, Verb::Disable, Verb::Remove] {
            assert_eq!(Verb::parse(verb.as_str()), Some(verb));
        }
        assert_eq!(Verb::parse("install"), None);
    }
}
