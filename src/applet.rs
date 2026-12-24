//! The applet program: the tray, the checks, the command line and the root helper.

use std::{
    cell::RefCell,
    env,
    ffi::OsString,
    path::Path,
    process::ExitCode,
    rc::Rc,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use async_channel::{Receiver, Sender};
use async_io::Timer;
use futures_lite::future;
use ksni::TrayMethods;

use crate::{
    Event, config, dnf, flatpak, fonts, helper, install,
    instance::{self, Command},
    panels::{self, Panels},
    protocol::ToPanel,
    repo,
    settings::Settings,
    tray::Indicator,
    updates::Updates,
};

/// How long a launch by hand waits for a tray before showing a window instead. Bars started
/// at login alongside the applet need a moment.
const TRAY_WAIT: Duration = Duration::from_secs(10);

const VERSION: &str = concat!(env!("CARGO_PKG_NAME"), " ", env!("CARGO_PKG_VERSION"));

const USAGE: &str = concat!(
    "Usage: ",
    env!("CARGO_PKG_NAME"),
    " [--daemon | --window | --check | --install | --status | --quit | --help | --version]"
);

const HELP: &str =
    "Check Fedora packages at startup and then every check_interval (30m by default).
Running it again opens the panel of the running applet.
  --daemon       stay in the tray, waiting for it if needed (for a user service)
  --window       skip the tray and show the hover panel directly
  -h, --help     print this help
  -v, --version  print the version

These ask the running applet:
  --check        check for updates now
  --install      install the listed updates, after the polkit prompt
  --status       print the updates and how an installation is going
  --quit         stop it";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// In the tray, or a window if no tray appears.
    Tray,
    /// Only the tray, however long it takes. Never opens a window on its own.
    Daemon,
    Window,
    Help,
    Version,
    /// Ask the running applet, then exit.
    Send(Command),
}

fn parse(mut args: impl Iterator<Item = OsString>) -> Option<Mode> {
    let mode = match args.next() {
        None => Mode::Tray,
        Some(arg) if arg == "--daemon" => Mode::Daemon,
        Some(arg) if arg == "--window" => Mode::Window,
        Some(arg) if arg == "--check" => Mode::Send(Command::Check),
        Some(arg) if arg == "--install" => Mode::Send(Command::Install),
        Some(arg) if arg == "--status" => Mode::Send(Command::Status),
        Some(arg) if arg == "--quit" => Mode::Send(Command::Quit),
        Some(arg) if arg == "-h" || arg == "--help" => Mode::Help,
        Some(arg) if arg == "-v" || arg == "--version" => Mode::Version,
        Some(_) => return None,
    };
    args.next().is_none().then_some(mode)
}

pub fn main() -> ExitCode {
    let mut args = env::args_os().skip(1).peekable();
    // Started by pkexec as root, with no display of its own.
    if args.peek().is_some_and(|arg| arg == helper::ARGUMENT) {
        return helper::run();
    }
    let mode = match parse(args) {
        Some(Mode::Help) => {
            println!("{VERSION}\n{USAGE}\n\n{HELP}");
            return ExitCode::SUCCESS;
        }
        Some(Mode::Version) => {
            println!("{VERSION}");
            return ExitCode::SUCCESS;
        }
        Some(mode) => mode,
        None => {
            eprintln!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    // Needs no display, so it also works from a console or over SSH.
    if let Mode::Send(command) = mode {
        return match instance::send(zbus::blocking::connection::Builder::session, command) {
            Ok(text) => {
                println!("{text}");
                ExitCode::SUCCESS
            }
            Err(reason) => {
                eprintln!("{reason}");
                ExitCode::FAILURE
            }
        };
    }
    if !["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .any(|key| env::var_os(key).is_some_and(|s| !s.is_empty()))
    {
        eprintln!("Fedora Updates requires a Wayland or X11 session.");
        return ExitCode::FAILURE;
    }
    let (events, inbox) = async_channel::unbounded();
    // The standalone window stays independent, which keeps it usable for testing.
    let _instance = match mode {
        Mode::Window => None,
        _ => match instance::claim(
            zbus::blocking::connection::Builder::session,
            events.clone(),
            mode != Mode::Daemon,
        ) {
            Ok(Some(connection)) => Some(connection),
            Ok(None) => return ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("Could not check for a running applet ({error}).");
                None
            }
        },
    };

    async_io::block_on(run(mode, events, inbox));
    ExitCode::SUCCESS
}

fn start_check(refresh: bool, flatpaks: bool, events: Sender<Event>) {
    thread::spawn(move || {
        // Flatpak is not run at all while its checks are off. Otherwise both run at once.
        let apps = flatpaks.then(|| thread::spawn(flatpak::updates));
        let mut report = dnf::check(refresh);
        if let Some(apps) = apps {
            let apps = apps.join().expect("The Flatpak check panicked.");
            report = flatpak::merge(report, apps);
        }
        let _ = events.try_send(Event::Checked(report));
    });
}

/// Starts a check now, or remembers to run one after the check already in flight.
fn request_recheck(updates: &mut Updates, queued: &mut bool) -> bool {
    let start = updates.begin();
    *queued = !start;
    start
}

/// Records a result and says whether a queued check should start.
fn finish_check(updates: &mut Updates, queued: &mut bool, report: dnf::Report) -> bool {
    updates.finish(report);
    std::mem::take(queued) && updates.begin()
}

/// Records how an installation is going and says whether to check again now it is over.
fn follow_install(updates: &mut Updates, queued: &mut bool, event: &install::Event) -> bool {
    let was_installing = updates.installing();
    updates.apply_install(event);
    let ran = !matches!(event, install::Event::Refused(_));
    was_installing && !updates.installing() && ran && request_recheck(updates, queued)
}

/// Picks up hand edits. Keeps the current settings if the file cannot be read.
fn reload(path: Option<&Path>, current: Settings) -> Settings {
    path.and_then(|path| {
        Settings::load(path)
            .inspect_err(|error| eprintln!("Could not read settings ({error})."))
            .ok()
    })
    .unwrap_or(current)
}

/// Asks for a new check if the Flatpak choice is no longer what it was.
fn notice_flatpak(before: bool, settings: &Settings, events: &Sender<Event>) {
    if settings.flatpak != before {
        let _ = events.try_send(Event::FlatpakChanged);
    }
}

/// When the next things are due.
struct Schedule {
    interval: Duration,
    check: Instant,
    /// When to stop waiting for a tray and show the panel instead.
    tray: Option<Instant>,
}

impl Schedule {
    fn new(interval: Duration, now: Instant) -> Self {
        Self {
            interval,
            check: now + interval,
            tray: None,
        }
    }

    /// Restarts only on a change, so rereading settings does not postpone the next check.
    fn set(&mut self, interval: Duration, now: Instant) {
        if interval != self.interval {
            self.interval = interval;
            self.check = now + interval;
        }
    }

    fn deadline(&self) -> Instant {
        self.tray.map_or(self.check, |tray| tray.min(self.check))
    }

    /// What has come due, one thing at a time.
    fn due(&mut self, now: Instant) -> Option<Event> {
        if self.tray.is_some_and(|tray| tray <= now) {
            self.tray = None;
            Some(Event::NoTray)
        } else if self.check <= now {
            // Counted from now, so waking late does not bring a burst of checks.
            self.check = now + self.interval;
            Some(Event::Check { refresh: false })
        } else {
            None
        }
    }
}

/// The applet: the tray, the checks and the commands. Panel processes show the windows, so
/// the memory those need is returned when they close.
async fn run(mode: Mode, events: Sender<Event>, inbox: Receiver<Event>) {
    let mut updates = Updates::default();
    let mut recheck_queued = false;
    let settings_path = Settings::path();
    if let Some(path) = &settings_path
        && let Err(error) = config::create_directory(path)
    {
        eprintln!("Could not create the config directory ({error}).");
    }
    let mut settings = reload(settings_path.as_deref(), Settings::default());
    // Looked for ahead, so that opening a panel does not wait for it.
    let fonts = Rc::new(RefCell::new(fonts::prepare()));
    let mut panels = Panels::new({
        let events = events.clone();
        let fonts = Rc::clone(&fonts);
        move |id| {
            let mut command = panels::command()?;
            if let Some(fonts) = &*fonts.borrow() {
                fonts.apply(&mut command);
            }
            panels::spawn(command, id, events.clone())
        }
    });
    let mut tray = if mode == Mode::Window {
        None
    } else {
        let mut indicator = Indicator::new(events.clone());
        // Set before registering, so a hidden icon never flashes at startup.
        indicator.hide_when_idle = settings.hide_idle_icon;
        indicator
            // The bar may not be up yet.
            .assume_sni_available(true)
            .spawn()
            .await
            .inspect_err(|err| eprintln!("Tray unavailable ({err})."))
            .ok()
    };
    // Spawning reports an absent tray as an event, so this is true until told otherwise.
    let mut tray_online = tray.is_some();
    let mut schedule = Schedule::new(settings.check_interval, Instant::now());
    match (&tray, mode) {
        // Fails, so that the service is restarted.
        (None, Mode::Daemon) => std::process::exit(1),
        (None, _) => {
            let _ = events.try_send(Event::NoTray);
        }
        (Some(_), Mode::Daemon) => {}
        (Some(_), _) => schedule.tray = Some(Instant::now() + TRAY_WAIT),
    }
    start_check(false, settings.flatpak, events.clone());

    loop {
        // The next event, either sent or because its time came.
        let received = future::or(async { Some(inbox.recv().await) }, async {
            Timer::at(schedule.deadline()).await;
            None
        })
        .await;
        let event = match received {
            Some(Ok(event)) => Some(event),
            Some(Err(_)) => break,
            None => schedule.due(Instant::now()),
        };
        // What a panel process says is handled like what happens here.
        let event = match event {
            Some(Event::Panel(id, message)) => panels.receive(id, message),
            Some(Event::PanelGone(id)) => {
                // Fonts may have come or gone, by updates it installed if nothing else.
                *fonts.borrow_mut() = fonts::prepare();
                panels.gone(id)
            }
            event => event,
        };
        let Some(event) = event else { continue };
        match event {
            Event::TrayOnline(online) => {
                tray_online = online;
                if online {
                    // There is something to come back to, so closing a window is not quitting.
                    panels.quit_when_closed = false;
                }
                panels.tell(|| ToPanel::TrayOnline(online));
                continue;
            }
            Event::NoTray if tray_online => continue,
            Event::Show | Event::NoTray => {
                // A panel that was asked for stays; a fallback one collapses.
                let asked = event == Event::Show;
                if !asked {
                    panels.quit_when_closed = true;
                }
                let flatpak = settings.flatpak;
                settings = reload(settings_path.as_deref(), settings);
                notice_flatpak(flatpak, &settings, &events);
                schedule.set(settings.check_interval, Instant::now());
                let shown = panels.show(asked, settings, || ToPanel::Open {
                    stays_open: asked,
                    tray_online,
                    updates: updates.clone(),
                    settings,
                });
                if let Err(error) = shown {
                    eprintln!("Could not open Fedora Updates ({error}).");
                    if !asked {
                        break;
                    }
                }
                continue;
            }
            Event::Check { refresh } => {
                // With the icon hidden no panel can be opened, so hand edits are read here.
                let flatpak = settings.flatpak;
                settings = reload(settings_path.as_deref(), settings);
                notice_flatpak(flatpak, &settings, &events);
                schedule.set(settings.check_interval, Instant::now());
                panels.tell(|| ToPanel::Settings(settings));
                // DNF is busy, and a check follows the installation anyway.
                if updates.installing() {
                    continue;
                }
                updates.install.clear();
                if !updates.begin() {
                    continue;
                }
                start_check(refresh, settings.flatpak, events.clone());
            }
            Event::Checked(result) => {
                if finish_check(&mut updates, &mut recheck_queued, result) {
                    start_check(false, settings.flatpak, events.clone());
                }
                // The finished check may have started before they were turned off.
                if !settings.flatpak {
                    updates.remove_flatpaks();
                }
            }
            Event::ReposChanged => {
                if !request_recheck(&mut updates, &mut recheck_queued) {
                    continue;
                }
                start_check(false, settings.flatpak, events.clone());
            }
            Event::FlatpakChanged => {
                if !settings.flatpak {
                    updates.remove_flatpaks();
                }
                if !updates.installing() && request_recheck(&mut updates, &mut recheck_queued) {
                    start_check(false, settings.flatpak, events.clone());
                }
            }
            Event::Install(event) => {
                if follow_install(&mut updates, &mut recheck_queued, &event) {
                    start_check(false, settings.flatpak, events.clone());
                }
            }
            Event::Save(change) => {
                // Applied in memory first, so it holds even if saving fails.
                let flatpak = settings.flatpak;
                change.apply(&mut settings);
                notice_flatpak(flatpak, &settings, &events);
                match &settings_path {
                    Some(path) => {
                        if let Err(error) = change.save(path) {
                            eprintln!("Could not save settings ({error}).");
                        }
                    }
                    None => eprintln!("Could not save settings (no config directory)."),
                }
                schedule.set(settings.check_interval, Instant::now());
            }
            Event::ReloadSettings => {
                let flatpak = settings.flatpak;
                settings = reload(settings_path.as_deref(), settings);
                notice_flatpak(flatpak, &settings, &events);
                schedule.set(settings.check_interval, Instant::now());
                panels.tell(|| ToPanel::Settings(settings));
            }
            Event::Command(command, reply) => {
                match answer(command, &updates) {
                    Ok((text, then)) => {
                        reply.send(Ok(text));
                        if let Some(next) = then {
                            let _ = events.try_send(next);
                        }
                    }
                    Err(reason) => reply.send(Err(reason)),
                }
                continue;
            }
            Event::InstallAll => {
                // Asked twice, or a check began in between.
                let Some((system, flatpak)) = updates.sources() else {
                    continue;
                };
                let started = install::Event::Started { system, flatpak };
                updates.apply_install(&started);
                // Its own backend, so the authorization ends with this installation.
                let backend = Arc::new(repo::System::default());
                thread::spawn(install::job(backend, system, flatpak, events.clone()));
            }
            // A panel process changes its own window, and what it says was handled above.
            Event::FullWindow(_) | Event::Panel(..) | Event::PanelGone(_) => continue,
            Event::Quit => {
                // Lets the reply to `--quit` leave first.
                Timer::after(Duration::from_millis(100)).await;
                break;
            }
        }

        panels.tell(|| ToPanel::Updates(updates.clone()));
        if let Some(handle) = &tray
            && handle
                .update(|item| {
                    item.updates = updates.clone();
                    item.hide_when_idle = settings.hide_idle_icon;
                })
                .await
                .is_none()
        {
            // The service only ends if the session bus does.
            tray = None;
            tray_online = false;
            panels.tell(|| ToPanel::TrayOnline(false));
            if mode != Mode::Daemon {
                let _ = events.try_send(Event::NoTray);
            }
        }
    }
}

/// What to tell a command, and what to do about it.
fn answer(command: Command, updates: &Updates) -> Result<(String, Option<Event>), String> {
    let done = |text: &str, next| Ok((text.to_owned(), next));
    match command {
        Command::Show => done("Showing the updates.", Some(Event::Show)),
        Command::Status => Ok((updates.report(), None)),
        Command::Quit => done("Quitting.", Some(Event::Quit)),
        Command::Check if updates.installing() => Err("An installation is running.".into()),
        Command::Check if updates.checking() => done("A check is already running.", None),
        Command::Check => done(
            "Checking for updates.",
            Some(Event::Check { refresh: true }),
        ),
        Command::Install if updates.installing() => {
            Err("An installation is already running.".into())
        }
        Command::Install if updates.checking() => {
            Err("A check is running. Try again when it is done.".into())
        }
        Command::Install if updates.sources().is_none() => Err("Nothing to install.".into()),
        Command::Install => done(
            "Installing updates. Follow it with --status.",
            Some(Event::InstallAll),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{settings, updates};

    #[test]
    fn only_one_known_option_is_accepted() {
        let parse = |args: &[&str]| parse(args.iter().map(OsString::from));
        assert_eq!(parse(&[]), Some(Mode::Tray));
        assert_eq!(parse(&["--daemon"]), Some(Mode::Daemon));
        assert_eq!(parse(&["--window"]), Some(Mode::Window));
        for arg in ["-h", "--help"] {
            assert_eq!(parse(&[arg]), Some(Mode::Help));
        }
        for arg in ["-v", "--version"] {
            assert_eq!(parse(&[arg]), Some(Mode::Version));
        }
        for (arg, command) in [
            ("--check", Command::Check),
            ("--install", Command::Install),
            ("--status", Command::Status),
            ("--quit", Command::Quit),
        ] {
            assert_eq!(parse(&[arg]), Some(Mode::Send(command)));
        }
        for bad in [
            &["--other"][..],
            &["--panel"],
            &["--daemon", "--window"],
            &["-v", "-h"],
        ] {
            assert_eq!(parse(bad), None);
        }
    }

    #[test]
    fn commands_act_only_when_the_state_allows() {
        let next = |command, updates: &Updates| answer(command, updates).map(|(_, next)| next);
        let mut updates = Updates::default();
        // The first check is still running.
        assert_eq!(next(Command::Check, &updates), Ok(None));
        assert!(next(Command::Install, &updates).is_err());

        updates.finish(dnf::Report::Complete(Default::default()));
        assert_eq!(
            next(Command::Check, &updates),
            Ok(Some(Event::Check { refresh: true }))
        );
        assert_eq!(
            answer(Command::Install, &updates),
            Err("Nothing to install.".into())
        );

        updates.finish(dnf::Report::Complete(vec![updates::package("rpm")].into()));
        assert_eq!(
            next(Command::Install, &updates),
            Ok(Some(Event::InstallAll))
        );
        assert_eq!(next(Command::Show, &updates), Ok(Some(Event::Show)));
        assert_eq!(next(Command::Quit, &updates), Ok(Some(Event::Quit)));
        let (status, then) = answer(Command::Status, &updates).unwrap();
        assert!(status.contains("rpm.x86_64") && then.is_none());

        updates.apply_install(&install::Event::Started {
            system: true,
            flatpak: false,
        });
        assert!(next(Command::Install, &updates).is_err());
        assert!(next(Command::Check, &updates).is_err());
    }

    #[test]
    fn the_tray_is_given_time_to_appear() {
        let start = Instant::now();
        let mut schedule = Schedule::new(settings::DEFAULT_INTERVAL, start);
        schedule.tray = Some(start + TRAY_WAIT);
        assert_eq!(schedule.deadline(), start + TRAY_WAIT);
        assert_eq!(
            schedule.due(start + TRAY_WAIT - Duration::from_secs(1)),
            None
        );
        assert_eq!(schedule.due(start + TRAY_WAIT), Some(Event::NoTray));
        // Only once.
        assert_eq!(schedule.due(start + TRAY_WAIT), None);
        assert_eq!(schedule.deadline(), start + settings::DEFAULT_INTERVAL);
    }

    #[test]
    fn a_repository_change_during_a_check_runs_another_one_afterwards() {
        let done = || dnf::Report::Complete(Default::default());
        let mut updates = Updates::default();
        let mut queued = false;
        // The startup check is still running.
        assert!(!request_recheck(&mut updates, &mut queued));
        assert!(finish_check(&mut updates, &mut queued, done()));
        assert!(updates.checking());
        assert!(!finish_check(&mut updates, &mut queued, done()));

        assert!(request_recheck(&mut updates, &mut queued));
        assert!(!finish_check(&mut updates, &mut queued, done()));
    }

    #[test]
    fn a_finished_installation_is_followed_by_one_check() {
        use install::{Event, Source};
        let mut updates = Updates::default();
        updates.finish(dnf::Report::Complete(Default::default()));
        let mut queued = false;
        let mut follow =
            |updates: &mut Updates, event| follow_install(updates, &mut queued, &event);
        let started = Event::Started {
            system: true,
            flatpak: true,
        };
        assert!(!follow(&mut updates, started.clone()));
        assert!(!follow(
            &mut updates,
            Event::Finished(Source::Flatpak, Ok(()))
        ));
        // A failed installation may still have changed something.
        assert!(follow(
            &mut updates,
            Event::Finished(Source::System, Err("broken".into()))
        ));
        assert!(updates.checking());

        updates.finish(dnf::Report::Complete(Default::default()));
        assert!(!follow(&mut updates, started));
        assert!(!follow(&mut updates, Event::Refused("no".into())));
        assert!(!updates.installing() && !updates.checking());
    }

    #[test]
    fn only_a_changed_flatpak_choice_asks_for_a_check() {
        let (tx, rx) = async_channel::unbounded();
        let mut settings = Settings::default();
        notice_flatpak(true, &settings, &tx);
        assert!(rx.is_empty());
        settings.flatpak = false;
        notice_flatpak(true, &settings, &tx);
        assert_eq!(rx.try_recv().unwrap(), Event::FlatpakChanged);
    }

    #[test]
    fn automatic_checks_repeat_at_the_interval_without_forcing_a_refresh() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let check = Some(Event::Check { refresh: false });
        let mut schedule = Schedule::new(settings::DEFAULT_INTERVAL, start);
        for due in [1800, 3600] {
            assert_eq!(schedule.deadline(), at(due));
            assert_eq!(schedule.due(at(due - 1)), None);
            assert_eq!(schedule.due(at(due)), check);
        }

        // Rereading an unchanged interval does not restart the countdown.
        schedule.set(settings::DEFAULT_INTERVAL, at(4600));
        assert_eq!(schedule.due(at(5400)), check);

        // A new interval replaces the old countdown.
        schedule.set(Duration::from_secs(600), at(5400));
        assert_eq!(schedule.due(at(5999)), None);
        assert_eq!(schedule.due(at(6000)), check);

        // Waking late, as after a sleep, brings one check rather than a burst.
        assert_eq!(schedule.due(at(10_000)), check);
        assert_eq!(schedule.due(at(10_000)), None);
        assert_eq!(schedule.deadline(), at(10_600));
    }
}
