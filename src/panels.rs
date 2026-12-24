//! The applet's side of the panel processes: at most one with a window, plus any finishing
//! what they started before they exit.

use std::{
    io,
    net::Shutdown,
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::PathBuf,
    process::Command,
    sync::mpsc,
    thread,
};

use async_channel::Sender;

use crate::{
    Event, programs,
    protocol::{self, FromPanel, ToPanel},
    settings::Settings,
};

/// Runs the panel program installed beside this one.
pub fn command() -> io::Result<Command> {
    programs::find(programs::PANEL).map(run)
}

/// Its one argument says which build is asking.
fn run(program: PathBuf) -> Command {
    let mut command = Command::new(program);
    command.arg(programs::BUILD);
    command
}

/// Starts a panel process. What it says arrives as events marked with `id`, then one for its
/// end. Messages for it go to the returned sender, and dropping that ends its input.
pub fn spawn(
    mut command: Command,
    id: u64,
    events: Sender<Event>,
) -> io::Result<mpsc::Sender<ToPanel>> {
    let (ours, theirs) = UnixStream::pair()?;
    let mut child = command.stdin(OwnedFd::from(theirs)).spawn()?;
    let mut writer = ours.try_clone()?;
    let (outbox, messages) = mpsc::channel();
    // Off the event loop, so a panel that stops reading cannot stall the tray.
    thread::spawn(move || {
        for message in messages {
            if protocol::write(&mut writer, &message).is_err() {
                break;
            }
        }
        let _ = writer.shutdown(Shutdown::Write);
    });
    thread::spawn(move || {
        protocol::read(ours, |message| {
            let _ = events.try_send(Event::Panel(id, message));
        });
        // Waited for, so no zombie is left.
        match child.wait() {
            Ok(status) if !status.success() => eprintln!("The panel process failed ({status})."),
            _ => {}
        }
        let _ = events.try_send(Event::PanelGone(id));
    });
    // The command still holds the panel's end, which would keep the socket open after it.
    drop(command);
    Ok(outbox)
}

struct Current {
    id: u64,
    outbox: mpsc::Sender<ToPanel>,
    /// The user asked for it again and it has not yet said it did anything about that.
    asked: bool,
}

/// Keeps track of the panel process with the window.
pub struct Panels<S> {
    spawn: S,
    current: Option<Current>,
    last_id: u64,
    /// The panel was opened for want of a tray, so closing it quits the applet.
    pub quit_when_closed: bool,
}

impl<S: FnMut(u64) -> io::Result<mpsc::Sender<ToPanel>>> Panels<S> {
    pub fn new(spawn: S) -> Self {
        Self {
            spawn,
            current: None,
            last_id: 0,
            quit_when_closed: false,
        }
    }

    /// Brings up the panel: the open one, or a new process that is told `open`.
    pub fn show(
        &mut self,
        list: bool,
        settings: Settings,
        open: impl FnOnce() -> ToPanel,
    ) -> io::Result<()> {
        match &mut self.current {
            Some(current) => {
                let _ = current.outbox.send(ToPanel::Settings(settings));
                let _ = current.outbox.send(ToPanel::Show { list });
                current.asked |= list;
            }
            None => {
                self.last_id += 1;
                let outbox = (self.spawn)(self.last_id)?;
                let _ = outbox.send(open());
                self.current = Some(Current {
                    id: self.last_id,
                    outbox,
                    asked: false,
                });
            }
        }
        Ok(())
    }

    /// Tells the open panel, if there is one.
    pub fn tell(&self, message: impl FnOnce() -> ToPanel) {
        if let Some(current) = &self.current {
            let _ = current.outbox.send(message());
        }
    }

    /// What a message from a panel asks of the applet, if anything. A panel that has closed
    /// may still be installing, so its requests count.
    pub fn receive(&mut self, id: u64, message: FromPanel) -> Option<Event> {
        match message {
            FromPanel::Check { refresh } => Some(Event::Check { refresh }),
            FromPanel::Save(change) => Some(Event::Save(change)),
            FromPanel::ReloadSettings => Some(Event::ReloadSettings),
            FromPanel::ReposChanged => Some(Event::ReposChanged),
            FromPanel::Install(event) => Some(Event::Install(event)),
            FromPanel::Shown => {
                if let Some(current) = self.current.as_mut().filter(|c| c.id == id) {
                    current.asked = false;
                }
                None
            }
            FromPanel::Closed => self.closed(id, true),
            // Another would most likely fail the same way.
            FromPanel::Failed => self.closed(id, false),
        }
    }

    /// A panel process ended, perhaps without saying it had closed.
    pub fn gone(&mut self, id: u64) -> Option<Event> {
        self.closed(id, true)
    }

    fn closed(&mut self, id: u64, reopen: bool) -> Option<Event> {
        let current = self.current.take_if(|current| current.id == id)?;
        if current.asked && reopen {
            // The request arrived while it was closing.
            Some(Event::Show)
        } else {
            self.quit_when_closed.then_some(Event::Quit)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{install, settings::Change, updates::Updates};
    use std::{cell::RefCell, fs, rc::Rc, time::Duration};

    type Inboxes = Rc<RefCell<Vec<mpsc::Receiver<ToPanel>>>>;

    /// Panels whose processes are channels, listed in the order they were started.
    fn panels() -> (
        Panels<impl FnMut(u64) -> io::Result<mpsc::Sender<ToPanel>>>,
        Inboxes,
    ) {
        let started = Inboxes::default();
        let spawn = {
            let started = started.clone();
            move |_| {
                let (outbox, inbox) = mpsc::channel();
                started.borrow_mut().push(inbox);
                Ok(outbox)
            }
        };
        (Panels::new(spawn), started)
    }

    fn open(list: bool) -> ToPanel {
        ToPanel::Open {
            stays_open: list,
            tray_online: true,
            updates: Updates::default(),
            settings: Settings::default(),
        }
    }

    fn show<S: FnMut(u64) -> io::Result<mpsc::Sender<ToPanel>>>(panels: &mut Panels<S>) {
        panels
            .show(true, Settings::default(), || open(true))
            .unwrap();
    }

    fn sent(started: &Inboxes, panel: usize) -> Vec<ToPanel> {
        started.borrow()[panel].try_iter().collect()
    }

    #[test]
    fn a_second_request_goes_to_the_open_panel() {
        let (mut panels, started) = panels();
        show(&mut panels);
        show(&mut panels);
        assert_eq!(started.borrow().len(), 1);
        assert_eq!(
            sent(&started, 0),
            [
                open(true),
                ToPanel::Settings(Settings::default()),
                ToPanel::Show { list: true }
            ]
        );
    }

    #[test]
    fn a_request_made_while_the_panel_closes_opens_another() {
        let (mut panels, started) = panels();
        show(&mut panels);
        show(&mut panels);
        // Closed before the second request reached it.
        assert_eq!(panels.receive(1, FromPanel::Closed), Some(Event::Show));
        show(&mut panels);
        assert_eq!(started.borrow().len(), 2);
        assert_eq!(sent(&started, 1), [open(true)]);
    }

    #[test]
    fn a_request_the_panel_answered_is_not_repeated() {
        let (mut panels, _started) = panels();
        show(&mut panels);
        show(&mut panels);
        assert_eq!(panels.receive(1, FromPanel::Shown), None);
        assert_eq!(panels.receive(1, FromPanel::Closed), None);
        assert_eq!(panels.gone(1), None);
    }

    #[test]
    fn a_crash_counts_as_closing() {
        let (mut panels, started) = panels();
        show(&mut panels);
        assert_eq!(panels.gone(1), None);
        show(&mut panels);
        show(&mut panels);
        assert_eq!(panels.gone(2), Some(Event::Show));
        show(&mut panels);
        // One that crashes on opening is not started over and over.
        assert_eq!(panels.gone(3), None);
        assert_eq!(started.borrow().len(), 3);
    }

    #[test]
    fn a_panel_that_could_not_open_is_not_tried_again() {
        let (mut panels, _started) = panels();
        show(&mut panels);
        show(&mut panels);
        assert_eq!(panels.receive(1, FromPanel::Failed), None);

        panels.quit_when_closed = true;
        show(&mut panels);
        assert_eq!(panels.receive(2, FromPanel::Failed), Some(Event::Quit));
    }

    #[test]
    fn closing_a_fallback_panel_quits() {
        let (mut panels, _started) = panels();
        panels.quit_when_closed = true;
        show(&mut panels);
        assert_eq!(panels.receive(1, FromPanel::Closed), Some(Event::Quit));
        // Its process ending afterwards changes nothing.
        assert_eq!(panels.gone(1), None);
    }

    #[test]
    fn a_closed_panel_can_still_report_but_not_close_the_next() {
        let (mut panels, started) = panels();
        show(&mut panels);
        panels.receive(1, FromPanel::Closed);
        show(&mut panels);
        let finished = install::Event::Finished(install::Source::Flatpak, Ok(()));
        assert_eq!(
            panels.receive(1, FromPanel::Install(finished.clone())),
            Some(Event::Install(finished))
        );
        assert_eq!(panels.receive(1, FromPanel::Closed), None);
        assert_eq!(panels.gone(1), None);
        panels.tell(|| ToPanel::TrayOnline(false));
        assert_eq!(sent(&started, 1), [open(true), ToPanel::TrayOnline(false)]);
    }

    #[test]
    fn what_a_panel_asks_becomes_the_same_event() {
        let (mut panels, _started) = panels();
        for (message, event) in [
            (
                FromPanel::Check { refresh: true },
                Event::Check { refresh: true },
            ),
            (
                FromPanel::Save(Change::Theme(None)),
                Event::Save(Change::Theme(None)),
            ),
            (FromPanel::ReloadSettings, Event::ReloadSettings),
            (FromPanel::ReposChanged, Event::ReposChanged),
        ] {
            assert_eq!(panels.receive(1, message), Some(event));
        }
    }

    /// The socket carries both directions to a real process, which ends with an event.
    #[test]
    fn a_panel_process_is_spoken_to_and_heard_until_it_ends() {
        let copy = std::env::temp_dir().join(format!("applet-panel-{}", std::process::id()));
        let mut command = Command::new("/bin/sh");
        command
            .args([
                "-c",
                "read line; printf '%s' \"$line\" > \"$0\"; \
                 printf '\"Shown\"\\n\"Closed\"\\n' >&0",
            ])
            .arg(&copy);
        let (events, inbox) = async_channel::unbounded();
        let outbox = spawn(command, 7, events).unwrap();
        outbox.send(ToPanel::TrayOnline(true)).unwrap();

        let next = || {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            loop {
                match inbox.try_recv() {
                    Ok(event) => return event,
                    Err(_) => assert!(std::time::Instant::now() < deadline, "Nothing came"),
                }
                thread::sleep(Duration::from_millis(5));
            }
        };
        assert_eq!(next(), Event::Panel(7, FromPanel::Shown));
        assert_eq!(next(), Event::Panel(7, FromPanel::Closed));
        assert_eq!(next(), Event::PanelGone(7));
        assert_eq!(fs::read_to_string(&copy).unwrap(), "{\"TrayOnline\":true}");
        fs::remove_file(copy).unwrap();
    }

    #[test]
    fn the_panel_is_told_which_build_starts_it() {
        let command = run(PathBuf::from("/opt/applet-panel"));
        assert_eq!(command.get_program(), "/opt/applet-panel");
        assert_eq!(command.get_args().collect::<Vec<_>>(), [programs::BUILD]);
    }
}
