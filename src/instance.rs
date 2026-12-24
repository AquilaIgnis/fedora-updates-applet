//! One applet per session, the way other applets do it: the first owns a D-Bus name, and
//! later launches talk to it, to show its panel or to ask something of it.

use async_channel::Sender;
use zbus::{
    blocking::{Connection, connection::Builder},
    fdo,
};

use crate::Event;

const NAME: &str = "local.FedoraUpdatesApplet";
const PATH: &str = "/local/FedoraUpdatesApplet";

/// What a launch can ask of the running applet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Show,
    Check,
    Install,
    Status,
    Quit,
}

impl Command {
    fn method(self) -> &'static str {
        match self {
            Self::Show => "Show",
            Self::Check => "Check",
            Self::Install => "Install",
            Self::Status => "Status",
            Self::Quit => "Quit",
        }
    }
}

/// Text to print, or why it was not done.
pub type Answer = Result<String, String>;

/// Where the applet puts its answer.
#[derive(Debug)]
pub struct Reply(Sender<Answer>);

impl Reply {
    pub fn send(&self, answer: Answer) {
        let _ = self.0.try_send(answer);
    }
}

impl PartialEq for Reply {
    fn eq(&self, other: &Self) -> bool {
        self.0.same_channel(&other.0)
    }
}

struct Applet(Sender<Event>);

impl Applet {
    async fn ask(&self, command: Command) -> fdo::Result<String> {
        let (reply, answer) = async_channel::bounded(1);
        let _ = self.0.try_send(Event::Command(command, Reply(reply)));
        match answer.recv().await {
            Ok(answer) => answer.map_err(fdo::Error::Failed),
            Err(_) => Err(fdo::Error::Failed("The applet is closing.".into())),
        }
    }
}

#[zbus::interface(name = "local.FedoraUpdatesApplet")]
impl Applet {
    async fn show(&self) -> fdo::Result<String> {
        self.ask(Command::Show).await
    }

    async fn check(&self) -> fdo::Result<String> {
        self.ask(Command::Check).await
    }

    async fn install(&self) -> fdo::Result<String> {
        self.ask(Command::Install).await
    }

    async fn status(&self) -> fdo::Result<String> {
        self.ask(Command::Status).await
    }

    async fn quit(&self) -> fdo::Result<String> {
        self.ask(Command::Quit).await
    }
}

/// Keep the returned connection while running. `None` means another applet already is, and
/// it has been asked to show itself if `show`.
pub fn claim(
    bus: impl Fn() -> zbus::Result<Builder<'static>>,
    events: Sender<Event>,
    show: bool,
) -> zbus::Result<Option<Connection>> {
    let claimed = bus()?
        .serve_at(PATH, Applet(events))?
        .name(NAME)?
        .replace_existing_names(false)
        .build();
    match claimed {
        Ok(connection) => Ok(Some(connection)),
        Err(zbus::Error::NameTaken) => {
            if show {
                call(&bus()?.build()?, Command::Show)?;
            }
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn call(connection: &Connection, command: Command) -> zbus::Result<String> {
    connection
        .call_method(Some(NAME), PATH, Some(NAME), command.method(), &())?
        .body()
        .deserialize()
}

/// Asks the running applet. Never starts one.
pub fn send(bus: impl Fn() -> zbus::Result<Builder<'static>>, command: Command) -> Answer {
    bus()
        .and_then(Builder::build)
        .and_then(|connection| call(&connection, command))
        .map_err(explain)
}

fn explain(error: zbus::Error) -> String {
    let zbus::Error::MethodError(name, message, _) = &error else {
        return format!("Could not reach the applet: {error}");
    };
    match name.as_str() {
        "org.freedesktop.DBus.Error.ServiceUnknown" => "The applet is not running.".into(),
        "org.freedesktop.DBus.Error.UnknownMethod" => {
            "The running applet is an older version. Restart it.".into()
        }
        _ => message.clone().unwrap_or_else(|| error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        process::{Child, Stdio},
        thread,
        time::Duration,
    };

    /// A bus of the test's own, so a running applet is never disturbed.
    struct Bus(Child, String);

    impl Bus {
        fn start() -> Self {
            let mut daemon = std::process::Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address"])
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut address = String::new();
            BufReader::new(daemon.stdout.take().unwrap())
                .read_line(&mut address)
                .unwrap();
            Self(daemon, address.trim().into())
        }

        fn connect(&self) -> zbus::Result<Builder<'static>> {
            Builder::address(self.1.as_str())
        }
    }

    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Stands in for the applet's event loop, refusing installations.
    fn answering() -> (Sender<Event>, async_channel::Receiver<Command>) {
        let (events, inbox) = async_channel::unbounded();
        let (seen, commands) = async_channel::unbounded();
        thread::spawn(move || {
            while let Ok(Event::Command(command, reply)) = inbox.recv_blocking() {
                let _ = seen.try_send(command);
                reply.send(match command {
                    Command::Install => Err("Nothing to install.".into()),
                    _ => Ok(format!("did {command:?}")),
                });
            }
        });
        (events, commands)
    }

    #[test]
    fn a_second_launch_shows_the_first_instead_of_starting() {
        let bus = Bus::start();
        let (events, commands) = answering();
        let first = claim(|| bus.connect(), events, true).unwrap();
        assert!(first.is_some());
        assert!(commands.is_empty());

        let other = async_channel::unbounded().0;
        let again = claim(|| bus.connect(), other.clone(), true).unwrap();
        assert!(again.is_none());
        assert_eq!(commands.try_recv(), Ok(Command::Show));
        // The service starting again must not pop up a panel.
        let service = claim(|| bus.connect(), other.clone(), false).unwrap();
        assert!(service.is_none());
        assert!(commands.is_empty());

        drop(first);
        // The bus releases the name once it notices the connection is gone.
        let taken_over = (0..100).any(|_| {
            thread::sleep(Duration::from_millis(20));
            claim(|| bus.connect(), other.clone(), false)
                .unwrap()
                .is_some()
        });
        assert!(taken_over);
    }

    #[test]
    fn commands_reach_the_running_applet_and_bring_back_its_answer() {
        let bus = Bus::start();
        let ask = |command| send(|| bus.connect(), command);
        assert_eq!(
            ask(Command::Check),
            Err("The applet is not running.".into())
        );

        let (events, commands) = answering();
        let _running = claim(|| bus.connect(), events, true).unwrap();
        for command in [Command::Check, Command::Status, Command::Quit] {
            assert_eq!(ask(command), Ok(format!("did {command:?}")));
            assert_eq!(commands.try_recv(), Ok(command));
        }
        assert_eq!(ask(Command::Install), Err("Nothing to install.".into()));
    }
}
