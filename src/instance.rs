//! One applet per session, the way other applets do it: the first owns a D-Bus name, and
//! a later launch asks it to show its panel.

use async_channel::Sender;
use zbus::blocking::{Connection, connection::Builder};

use crate::Event;

const NAME: &str = "local.FedoraUpdatesApplet";
const PATH: &str = "/local/FedoraUpdatesApplet";

struct Applet(Sender<Event>);

#[zbus::interface(name = "local.FedoraUpdatesApplet")]
impl Applet {
    fn show(&self) {
        let _ = self.0.try_send(Event::Show);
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
                bus()?
                    .build()?
                    .call_method(Some(NAME), PATH, Some(NAME), "Show", &())?;
            }
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        process::{Child, Command, Stdio},
    };

    /// A bus of the test's own, so a running applet is never disturbed.
    struct Bus(Child, String);

    impl Bus {
        fn start() -> Self {
            let mut daemon = Command::new("dbus-daemon")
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
    }

    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn a_second_launch_shows_the_first_instead_of_starting() {
        let bus = Bus::start();
        let connect = || Builder::address(bus.1.as_str());
        let (tx, rx) = async_channel::unbounded();
        let first = claim(connect, tx, true).unwrap();
        assert!(first.is_some());
        assert!(rx.is_empty());

        let other = async_channel::unbounded().0;
        assert!(claim(connect, other.clone(), true).unwrap().is_none());
        assert_eq!(rx.recv_blocking().unwrap(), Event::Show);
        // The service starting again must not pop up a panel.
        assert!(claim(connect, other.clone(), false).unwrap().is_none());
        assert!(rx.is_empty());

        drop(first);
        // The bus releases the name once it notices the connection is gone.
        let again = std::iter::repeat_with(|| claim(connect, other.clone(), false).unwrap())
            .take(100)
            .inspect(|claimed| {
                if claimed.is_none() {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
            })
            .flatten()
            .next();
        assert!(again.is_some());
    }
}
