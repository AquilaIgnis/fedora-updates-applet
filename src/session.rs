//! The unprivileged end of the pipe to the root helper.

use std::{
    ffi::OsStr,
    io::{BufRead, BufReader, Write},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

use crate::helper;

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
    /// Runs this same program as root in helper mode.
    pub fn pkexec() -> Result<Command, String> {
        let program = std::env::current_exe()
            .map_err(|error| format!("Could not locate the applet: {error}"))
            .and_then(installed)?;
        let mut command = Command::new("/usr/bin/pkexec");
        command
            .arg("--disable-internal-agent")
            .arg(program)
            .arg(helper::ARGUMENT);
        Ok(command)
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

/// An update or rebuild replaces the file of a running applet, and Linux then reports its
/// old path with " (deleted)" added. Use what is at that path now, as a restart would.
fn installed(program: PathBuf) -> Result<PathBuf, String> {
    if program.is_file() {
        return Ok(program);
    }
    let bytes = program.as_os_str().as_bytes();
    bytes
        .strip_suffix(b" (deleted)")
        .map(|path| PathBuf::from(OsStr::from_bytes(path)))
        .filter(|path| path.is_file())
        .ok_or_else(|| "The applet's program file is gone. Restart the applet.".into())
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
    fn pkexec_runs_this_binary_as_the_helper() {
        let command = Session::pkexec().unwrap();
        assert_eq!(command.get_program(), "/usr/bin/pkexec");
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args[0], "--disable-internal-agent");
        assert_eq!(args[1], std::env::current_exe().unwrap().as_os_str());
        assert_eq!(args[2], "--helper");
    }

    #[test]
    fn a_replaced_program_is_found_at_its_old_path() {
        let program = std::env::temp_dir().join(format!("applet-program-{}", std::process::id()));
        let reported = PathBuf::from(format!("{} (deleted)", program.display()));
        assert!(installed(reported.clone()).is_err(), "Nothing replaced it");

        fs::write(&program, "").unwrap();
        assert_eq!(installed(reported.clone()), Ok(program.clone()));
        assert_eq!(installed(program.clone()), Ok(program.clone()));

        // A file really named that way is left alone.
        fs::write(&reported, "").unwrap();
        assert_eq!(installed(reported.clone()), Ok(reported.clone()));
        fs::remove_file(program).unwrap();
        fs::remove_file(reported).unwrap();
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
