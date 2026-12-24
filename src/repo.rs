//! Repositories as the settings view shows them, and how to ask for a change to one.

use std::{
    path::PathBuf,
    process::Command,
    sync::{Mutex, PoisonError},
};

use crate::{
    copr, external,
    flatpak::{self, Remote},
    install,
    session::{Failure, Session},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Copr,
    /// Any other third-party repository.
    External,
}

impl Kind {
    pub const ALL: [Self; 2] = [Self::Copr, Self::External];
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// What the helper is asked to change.
    pub id: String,
    pub name: String,
    /// Shown on hover.
    pub detail: String,
    pub enabled: bool,
    pub removable: bool,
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
    fn list(&self, kind: Kind) -> Result<Vec<Entry>, String>;
    /// Changes a repository, asking polkit for authorization if not yet held.
    fn apply(&self, kind: Kind, verb: Verb, id: &str) -> Result<(), String>;
    /// The Flatpak remotes, which are only shown.
    fn remotes(&self) -> Result<Vec<Remote>, String>;
    /// Asks polkit for root access, if not yet held.
    fn authorize(&self) -> Result<(), String>;
    /// Upgrades every package, reporting output as it goes.
    fn upgrade(&self, progress: &mut dyn FnMut(&str)) -> Result<(), String>;
    fn update_flatpaks(&self, progress: &mut dyn FnMut(&str)) -> Result<(), String>;
}

/// The real system. Dropping it ends the root helper, and with it the authorization.
#[derive(Default)]
pub struct System {
    session: Mutex<Option<Session>>,
}

impl Backend for System {
    fn list(&self, kind: Kind) -> Result<Vec<Entry>, String> {
        let mut dnf = |args: &[&str]| run(dnf_command(args));
        match kind {
            Kind::Copr => dnf(&["copr", "list"]).map(|output| copr::parse_list(&output)),
            Kind::External => {
                let directories = external::DIRECTORIES.map(PathBuf::from);
                let found = external::discover(&directories, &mut dnf, &mut external::rpm_owner)?;
                Ok(found
                    .into_iter()
                    .map(|repository| Entry {
                        id: repository.name.clone(),
                        name: repository.name,
                        detail: repository.ids.join(", "),
                        enabled: !repository.enabled.is_empty(),
                        removable: repository.removable,
                    })
                    .collect())
            }
        }
    }

    fn apply(&self, kind: Kind, verb: Verb, id: &str) -> Result<(), String> {
        let mut slot = self.session.lock().unwrap_or_else(PoisonError::into_inner);
        request(&mut slot, Session::pkexec, &request_line(kind, verb, id))
    }

    fn remotes(&self) -> Result<Vec<Remote>, String> {
        flatpak::remotes()
    }

    fn authorize(&self) -> Result<(), String> {
        let mut slot = self.session.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_none() {
            *slot = Some(Session::start(Session::pkexec()?)?);
        }
        Ok(())
    }

    fn upgrade(&self, progress: &mut dyn FnMut(&str)) -> Result<(), String> {
        let mut slot = self.session.lock().unwrap_or_else(PoisonError::into_inner);
        let session = slot.as_mut().ok_or("Not authorized.")?;
        match session.request_with(UPGRADE, progress) {
            Ok(()) => Ok(()),
            Err(Failure::Refused(reason)) => Err(reason),
            Err(Failure::Lost) => {
                *slot = None;
                Err("Lost contact with the helper. The update may still be running.".into())
            }
        }
    }

    fn update_flatpaks(&self, progress: &mut dyn FnMut(&str)) -> Result<(), String> {
        install::update_flatpaks(progress)
    }
}

/// The request that takes no argument, so nothing of the applet's choosing reaches DNF.
pub const UPGRADE: &str = "upgrade";

/// The helper's side of this is in `helper::handle`.
fn request_line(kind: Kind, verb: Verb, id: &str) -> String {
    match kind {
        Kind::Copr => format!("{} {id}", verb.as_str()),
        Kind::External => format!("external {} {id}", verb.as_str()),
    }
}

/// Reuses the running helper, starting one only when there is none.
fn request(
    slot: &mut Option<Session>,
    helper: impl FnOnce() -> Result<Command, String>,
    line: &str,
) -> Result<(), String> {
    let session = match slot {
        Some(session) => session,
        None => slot.insert(Session::start(helper()?)?),
    };
    match session.request(line) {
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
    fn one_helper_serves_every_request_until_it_stops() {
        let shell = |script: &str| {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script]);
            Ok(command)
        };
        let mut slot = None;
        let twice = "echo ready; read a; echo ok; read b; echo \"error $b\"";
        let first = request_line(Kind::Copr, Verb::Disable, "h/o/p");
        request(&mut slot, || shell(twice), &first).unwrap();
        let reply = request(
            &mut slot,
            || panic!("The running helper must be reused"),
            &request_line(Kind::External, Verb::Remove, "docker-ce"),
        );
        assert_eq!(reply, Err("external remove docker-ce".into()));

        // The script has ended, so the next request drops the dead session.
        assert!(request(&mut slot, || panic!("unused"), &first).is_err());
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
