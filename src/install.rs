//! Installing updates. RPMs from every repository are one DNF transaction, run by the root
//! helper. Flatpak updates run beside it, as the user.

use std::{
    collections::HashSet,
    fs::{self, File},
    io::{BufRead, BufReader, Read},
    path::Path,
    process::{Command, Stdio},
    sync::Arc,
    thread,
    time::Duration,
};

use async_channel::Sender;
use serde::{Deserialize, Serialize};

use crate::{progress, repo::Backend};

/// A system service of its own, so closing the applet or losing the desktop session cannot
/// kill a transaction halfway. Its fixed name also stops two from running at once.
const UNIT: &str = "fedora-updates-applet-upgrade";
const POLL: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    System,
    Flatpak,
}

impl Source {
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System packages",
            Self::Flatpak => "Flatpak",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Event {
    Started {
        system: bool,
        flatpak: bool,
    },
    /// Root access was not granted, so nothing ran.
    Refused(String),
    Progress(Source, String),
    Finished(Source, Result<(), String>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    /// With the latest word on how it is going.
    Running(String),
    Done,
    Failed(String),
}

/// An installation for the caller to run off its main thread, reporting to `events`. It holds
/// the backend, and with it any authorization, until done.
pub fn job(
    backend: Arc<dyn Backend>,
    system: bool,
    flatpak: bool,
    events: Sender<crate::Event>,
) -> impl FnOnce() + Send + 'static {
    move || {
        run(&*backend, system, flatpak, |event| {
            let _ = events.try_send(crate::Event::Install(event));
        })
    }
}

/// Blocks until both are done. Authorization comes first, so cancelling it cancels all.
pub fn run(backend: &dyn Backend, system: bool, flatpak: bool, send: impl Fn(Event) + Sync) {
    if system && let Err(reason) = backend.authorize() {
        send(Event::Refused(reason));
        return;
    }
    let step = |source: Source| {
        send(Event::Progress(source, "Starting…".into()));
        let progress = &mut |line: &str| send(Event::Progress(source, line.into()));
        let result = match source {
            Source::System => backend.upgrade(progress),
            Source::Flatpak => backend.update_flatpaks(progress),
        };
        send(Event::Finished(source, result));
    };
    thread::scope(|scope| {
        if flatpak {
            scope.spawn(|| step(Source::Flatpak));
        }
        if system {
            step(Source::System);
        }
    });
}

/// `-y` would also accept any new signing key. With no key locations to import from, a
/// package signed by an unknown key fails instead, for the user to review in a terminal.
fn transaction_command(log: &Path) -> Command {
    let mut command = Command::new("/usr/bin/systemd-run");
    command
        .args(["--quiet", "--wait", "--collect"])
        .arg(format!("--unit={UNIT}"))
        .arg("--setenv=LC_ALL=C.UTF-8")
        // Has DNF draw how far each package is, though it writes to a file, and leave the
        // names whole.
        .arg("--setenv=DNF5_FORCE_INTERACTIVE=1")
        .arg("--setenv=DNF5_FORCE_COLUMNS=250")
        .arg(format!(
            "--property=StandardOutput=truncate:{}",
            log.display()
        ))
        .arg("--property=StandardError=inherit")
        .args(["--", "/usr/bin/dnf5"])
        // The list came from the user's metadata, which can be newer than root's.
        .args(["--refresh", "--assumeyes", "--color=never"])
        .args(["--setopt=*.gpgkey=", "--disable-plugin=expired-pgp-keys"])
        .arg("upgrade");
    command
}

/// The root side. Upgrades everything DNF can, from all enabled repositories. Each report
/// holds the lines written since the one before, joined by [`progress::SEPARATOR`].
pub fn transaction(progress: &mut dyn FnMut(&str)) -> Result<(), String> {
    let log = format!("/run/{UNIT}-{}.log", std::process::id());
    let log = Path::new(&log);
    supervise(transaction_command(log), log, progress)
}

/// Waits for a command that writes to `log`, passing on what is new in it.
fn supervise(
    mut command: Command,
    log: &Path,
    progress: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let mut child = command
        .stdin(Stdio::null())
        // The helper's own output carries replies to the applet.
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("Could not start the update: {error}"))?;
    let mut tail = Tail {
        path: log,
        file: None,
        pending: Vec::new(),
    };
    let status = loop {
        let status = child
            .try_wait()
            .map_err(|error| format!("Lost track of the update: {error}"))?;
        let new = tail.read(status.is_some());
        if !new.is_empty() {
            progress(&new);
        }
        match status {
            Some(status) => break status,
            None => thread::sleep(POLL),
        }
    };
    let output = fs::read(log).unwrap_or_default();
    let _ = fs::remove_file(log);
    if status.success() {
        return Ok(());
    }
    let mut stderr = String::new();
    if let Some(mut pipe) = child.stderr.take() {
        let _ = pipe.read_to_string(&mut stderr);
    }
    Err(explain(&String::from_utf8_lossy(&output), &stderr))
}

/// Follows a file that a command is still writing.
struct Tail<'a> {
    path: &'a Path,
    file: Option<File>,
    /// Read, but perhaps not all of a line yet.
    pending: Vec<u8>,
}

impl Tail<'_> {
    /// The lines written since the last reading, each once. What follows the last line break
    /// or escape waits until it is whole, unless the writing has `ended`.
    fn read(&mut self, ended: bool) -> String {
        if self.file.is_none() {
            self.file = File::open(self.path).ok();
        }
        if let Some(file) = &mut self.file {
            // Carries on from where the last reading stopped.
            let _ = file.read_to_end(&mut self.pending);
        }
        let whole = match ended {
            true => self.pending.len(),
            false => self
                .pending
                .iter()
                .rposition(|byte| matches!(byte, b'\n' | b'\r' | 0x1b))
                .unwrap_or(0),
        };
        let text: Vec<u8> = self.pending.drain(..whole).collect();
        let mut lines = progress::lines(&String::from_utf8_lossy(&text));
        // DNF redraws the same bars over and over.
        let mut seen = HashSet::new();
        lines.retain(|line| seen.insert(line.clone()));
        lines.join(progress::SEPARATOR)
    }
}

fn latest_line(output: &str) -> Option<String> {
    output
        .split(['\n', '\r'])
        .rev()
        .map(progress::clean)
        .find(|line| !line.is_empty())
}

/// Why a transaction failed, from what it printed.
fn explain(output: &str, stderr: &str) -> String {
    if stderr.contains("already") && stderr.contains(UNIT) {
        return "An update is already running.".into();
    }
    let lower = output.to_lowercase();
    if [
        "signature verification",
        "public key",
        "openpgp check failed",
    ]
    .iter()
    .any(|sign| lower.contains(sign))
    {
        return "A signature could not be verified. Run `sudo dnf upgrade` in a terminal \
                to review the key."
            .into();
    }
    // Progress bars name packages, among them some like `libgpg-error`.
    let mut lines = progress::lines(output);
    lines.retain(|line| !progress::is_bar(line));
    let first_error = lines.iter().position(|line| {
        let line = line.to_lowercase();
        ["error", "failed", "problem"]
            .iter()
            .any(|word| line.contains(word))
    });
    let reason = match first_error {
        Some(at) => lines[at..lines.len().min(at + 3)].join(" "),
        None => lines
            .last()
            .cloned()
            .or_else(|| latest_line(stderr))
            .unwrap_or_else(|| "DNF failed.".into()),
    };
    let reason: String = reason.chars().take(300).collect();
    format!("{reason}\nDetails are in /var/log/dnf5.log")
}

fn flatpak_command() -> Command {
    let mut command = Command::new("/usr/bin/flatpak");
    command
        .env("LC_ALL", "C.UTF-8")
        .args(["update", "--assumeyes", "--noninteractive"]);
    command
}

/// Runs unprivileged: Flatpak asks polkit itself where it needs to, and root would miss
/// the user's own installation.
pub fn update_flatpaks(progress: &mut dyn FnMut(&str)) -> Result<(), String> {
    stream(flatpak_command(), progress)
}

fn stream(mut command: Command, progress: &mut dyn FnMut(&str)) -> Result<(), String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("Could not start Flatpak: {error}"))?;
    let mut errors = child.stderr.take().expect("stderr is piped");
    // Read beside stdout, so neither pipe can fill and stall the other.
    let errors = thread::spawn(move || {
        let mut text = String::new();
        let _ = errors.read_to_string(&mut text);
        text
    });
    let output = BufReader::new(child.stdout.take().expect("stdout is piped"));
    for line in output.split(b'\n').map_while(Result::ok) {
        if let Some(line) = latest_line(&String::from_utf8_lossy(&line)) {
            progress(&line);
        }
    }
    let status = child
        .wait()
        .map_err(|error| format!("Lost track of Flatpak: {error}"))?;
    let errors = errors.join().unwrap_or_default();
    if status.success() {
        return Ok(());
    }
    Err(latest_line(&errors).unwrap_or_else(|| format!("Flatpak failed ({status})")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        flatpak::Remote,
        repo::{Entry, Kind, Verb},
    };
    use std::sync::{Barrier, Mutex};

    fn args(command: &Command) -> Vec<String> {
        command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn the_transaction_is_its_own_service_and_cannot_import_keys() {
        let command = transaction_command(Path::new("/run/x.log"));
        assert_eq!(command.get_program(), "/usr/bin/systemd-run");
        let args = args(&command);
        let dnf = args.iter().position(|arg| arg == "--").unwrap();
        assert!(args[..dnf].contains(&format!("--unit={UNIT}")));
        assert!(args[..dnf].contains(&"--wait".into()));
        for variable in ["DNF5_FORCE_INTERACTIVE=1", "DNF5_FORCE_COLUMNS=250"] {
            assert!(args[..dnf].contains(&format!("--setenv={variable}")));
        }
        assert!(
            !args[..dnf].contains(&"--pipe".into()),
            "Tied to the applet"
        );
        assert_eq!(
            args[dnf + 1..],
            [
                "/usr/bin/dnf5",
                "--refresh",
                "--assumeyes",
                "--color=never",
                "--setopt=*.gpgkey=",
                "--disable-plugin=expired-pgp-keys",
                "upgrade"
            ]
        );
    }

    #[test]
    fn flatpak_updates_everything_without_questions() {
        let command = flatpak_command();
        assert_eq!(command.get_program(), "/usr/bin/flatpak");
        assert_eq!(
            args(&command),
            ["update", "--assumeyes", "--noninteractive"]
        );
    }

    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    #[test]
    fn progress_is_read_from_the_log_and_failures_are_explained() {
        let log = std::env::temp_dir().join(format!("applet-install-{}", std::process::id()));
        let run = |script: &str| {
            let mut command = shell(script);
            command.arg(&log);
            let mut lines = Vec::new();
            let result = supervise(command, &log, &mut |line| lines.push(line.to_owned()));
            assert!(!log.exists(), "The log is cleaned up");
            (result, lines)
        };
        let (result, reports) = run(
            "printf 'one\\ntwo\\nthr' > \"$0\"; sleep 0.8; printf 'ee\\n\\033[2Athree\\nfour' >> \"$0\"",
        );
        assert_eq!(result, Ok(()));
        // Everything, in order, with no line cut in two.
        let found: Vec<_> = reports
            .iter()
            .flat_map(|report| report.split(progress::SEPARATOR))
            .collect();
        assert_eq!(found, ["one", "two", "three", "four"]);
        assert_eq!(reports[0], "one\u{1e}two");

        let (result, _) = run("printf 'Problem: a\\n - b\\n' > \"$0\"; exit 1");
        assert!(result.unwrap_err().starts_with("Problem: a - b\n"));
        // A package's name is not the reason, though it says "error".
        let (result, _) = run(
            "printf '\\033[?25llibgpg-error-0:1-1.x86_64 100%% | 1 B/s | 1 B | 00m00s\\nCurl error (28)\\n' > \"$0\"; exit 1",
        );
        assert!(result.unwrap_err().starts_with("Curl error (28)\n"));
        let (result, _) = run("echo 'Public key is not installed.' > \"$0\"; exit 1");
        assert!(result.unwrap_err().contains("sudo dnf upgrade"));
        let (result, _) = run(&format!(
            ": > \"$0\"; echo 'Unit {UNIT}.service was already loaded' >&2; exit 1"
        ));
        assert_eq!(result, Err("An update is already running.".into()));
    }

    #[test]
    fn streamed_commands_report_lines_and_the_error() {
        let mut lines = Vec::new();
        let result = stream(shell("echo one; echo; echo two"), &mut |line| {
            lines.push(line.to_owned())
        });
        assert_eq!(result, Ok(()));
        assert_eq!(lines, ["one", "two"]);
        let result = stream(shell("echo 'error: offline' >&2; exit 1"), &mut |_| {});
        assert_eq!(result, Err("error: offline".into()));
    }

    /// Each update waits for the other to start, so running them in turn would hang.
    struct Meeting(Barrier, Mutex<bool>);

    impl Backend for Meeting {
        fn list(&self, _: Kind) -> Result<Vec<Entry>, String> {
            unreachable!()
        }
        fn apply(&self, _: Kind, _: Verb, _: &str) -> Result<(), String> {
            unreachable!()
        }
        fn remotes(&self) -> Result<Vec<Remote>, String> {
            unreachable!()
        }
        fn authorize(&self) -> Result<(), String> {
            *self.1.lock().unwrap() = true;
            Ok(())
        }
        fn upgrade(&self, _: &mut dyn FnMut(&str)) -> Result<(), String> {
            self.0.wait();
            Ok(())
        }
        fn update_flatpaks(&self, _: &mut dyn FnMut(&str)) -> Result<(), String> {
            assert!(*self.1.lock().unwrap(), "Started before authorization");
            self.0.wait();
            Err("offline".into())
        }
    }

    #[test]
    fn packages_and_flatpaks_update_at_the_same_time() {
        let backend = Meeting(Barrier::new(2), Mutex::new(false));
        let events = Mutex::new(Vec::new());
        run(&backend, true, true, |event| {
            events.lock().unwrap().push(event)
        });
        let events = events.into_inner().unwrap();
        assert!(events.contains(&Event::Finished(Source::System, Ok(()))));
        assert!(events.contains(&Event::Finished(Source::Flatpak, Err("offline".into()))));
    }
}
