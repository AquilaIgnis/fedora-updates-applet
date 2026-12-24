//! The unprivileged end of the pipe to the root helper.

use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

use crate::{helper, programs};

#[derive(Debug, PartialEq)]
pub enum Failure {
    /// The helper is still running and said why it did not do it.
    Refused(String),
    Lost,
}

pub struct Session {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}

impl Session {
    /// Runs the applet program as root in helper mode, for the panel too.
    pub fn pkexec() -> Result<Command, String> {
        programs::find(programs::APPLET)
            .map(Self::as_root)
            .map_err(|error| format!("Could not locate the applet: {error}"))
    }

    fn as_root(program: PathBuf) -> Command {
        let mut command = Command::new("/usr/bin/pkexec");
        command
            .arg("--disable-internal-agent")
            .arg(program)
            .arg(helper::ARGUMENT);
        command
    }

    /// Waits for the helper to report ready, which is after the user authenticates.
    pub fn start(mut command: Command) -> Result<Self, String> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|error| format!("Could not start pkexec: {error}"))?;
        let input = child.stdin.take();
        let mut output = BufReader::new(child.stdout.take().expect("stdout is piped"));
        let mut line = String::new();
        if output.read_line(&mut line).is_ok() && line == "ready\n" {
            return Ok(Self {
                child,
                input,
                output,
            });
        }
        drop((input, output));
        Err(match child.wait().ok().and_then(|status| status.code()) {
            Some(126) => "Authorization was cancelled.",
            Some(127) => "Not authorized. Check that a polkit agent is running.",
            _ => "Could not start the privileged helper.",
        }
        .into())
    }

    pub fn request(&mut self, line: &str) -> Result<(), Failure> {
        self.request_with(line, &mut |_| {})
    }

    /// Passes on any `progress` lines sent before the reply.
    pub fn request_with(
        &mut self,
        line: &str,
        progress: &mut dyn FnMut(&str),
    ) -> Result<(), Failure> {
        let input = self.input.as_mut().ok_or(Failure::Lost)?;
        writeln!(input, "{line}")
            .and_then(|()| input.flush())
            .map_err(|_| Failure::Lost)?;
        let mut reply = String::new();
        loop {
            reply.clear();
            self.output
                .read_line(&mut reply)
                .map_err(|_| Failure::Lost)?;
            match reply
                .strip_suffix('\n')
                .and_then(|reply| reply.strip_prefix("progress "))
            {
                Some(line) => progress(line),
                None => break,
            }
        }
        match reply.strip_suffix('\n') {
            Some("ok") => Ok(()),
            Some(reply) => match reply.strip_prefix("error ") {
                Some(reason) => Err(Failure::Refused(reason.into())),
                None => Err(Failure::Lost),
            },
            None => Err(Failure::Lost),
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Closing its input is what tells the helper to exit.
        self.input.take();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    fn failure(script: &str) -> String {
        Session::start(shell(script)).err().unwrap()
    }

    #[test]
    fn pkexec_runs_the_applet_as_the_helper() {
        let command = Session::as_root(PathBuf::from("/usr/bin/fedora-updates-applet"));
        assert_eq!(command.get_program(), "/usr/bin/pkexec");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "--disable-internal-agent",
                "/usr/bin/fedora-updates-applet",
                "--helper"
            ]
        );
    }

    #[test]
    fn cancelled_and_refused_authorization_are_explained() {
        assert!(failure("exit 126").contains("cancelled"));
        assert!(failure("exit 127").contains("Not authorized"));
        assert!(failure("echo nonsense").contains("Could not start"));
    }

    #[test]
    fn progress_lines_come_before_the_reply() {
        let script = "echo ready; read a; echo 'progress one'; echo 'progress two'; echo ok";
        let mut session = Session::start(shell(script)).unwrap();
        let mut lines = Vec::new();
        let result = session.request_with("go", &mut |line| lines.push(line.to_owned()));
        assert_eq!(result, Ok(()));
        assert_eq!(lines, ["one", "two"]);
    }

    #[test]
    fn replies_are_reported_and_dropping_the_session_ends_the_helper() {
        let marker = std::env::temp_dir().join(format!("applet-session-{}", std::process::id()));
        let mut command = shell(
            "echo ready; read a; echo ok; read b; echo 'error no such repo'; \
             read c; echo garbage; while read d; do :; done; : > \"$0\"",
        );
        command.arg(&marker);
        let mut session = Session::start(command).unwrap();
        assert_eq!(session.request("one"), Ok(()));
        assert_eq!(
            session.request("two"),
            Err(Failure::Refused("no such repo".into()))
        );
        assert_eq!(session.request("three"), Err(Failure::Lost));
        assert!(!marker.exists());
        drop(session);
        assert!(marker.exists(), "The helper must see the end of its input");
        fs::remove_file(marker).unwrap();
    }
}
