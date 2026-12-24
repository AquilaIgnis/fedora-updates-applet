mod appstream;
mod config;
mod copr;
mod dnf;
mod external;
mod flatpak;
mod helper;
mod icons;
mod install;
mod instance;
mod packages;
mod panel;
mod repo;
mod session;
mod settings;
mod theme;
mod tray;
mod updates;

use std::{env, ffi::OsString, path::Path, process::ExitCode, sync::Arc, time::Duration};

use async_channel::{Receiver, Sender};
use gpui::{AppContext, AsyncApp, QuitMode, Task, WindowHandle};
use ksni::TrayMethods;

use instance::{Command, Reply};
use panel::Panel;
use settings::{Change, Settings};
use tray::Indicator;
use updates::Updates;

#[derive(Debug, PartialEq)]
enum Event {
    /// The user asked for the panel, from the tray or by launching the applet again.
    Show,
    /// Another launch asked for something over D-Bus.
    Command(Command, Reply),
    /// Install everything listed, with no panel needed.
    InstallAll,
    /// Show the standalone panel if there is still no tray.
    NoTray,
    TrayOnline(bool),
    Check {
        refresh: bool,
    },
    Save(Change),
    ReloadSettings,
    Checked(dnf::Report),
    ReposChanged,
    /// Flatpak checks were turned on or off.
    FlatpakChanged,
    /// Moves the UI into a normal window, or back to the small panel.
    FullWindow(bool),
    Install(install::Event),
    Quit,
}

/// How long a launch by hand waits for a tray before showing a window instead. Bars started
/// at login alongside the applet need a moment.
const TRAY_WAIT: Duration = Duration::from_secs(10);

const USAGE: &str =
    "Usage: updateApplet [--daemon | --window | --check | --install | --status | --quit]";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// In the tray, or a window if no tray appears.
    Tray,
    /// Only the tray, however long it takes. Never opens a window on its own.
    Daemon,
    Window,
    Help,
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
        Some(_) => return None,
    };
    args.next().is_none().then_some(mode)
}

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1).peekable();
    // Started by pkexec as root, with no display of its own.
    if args.peek().is_some_and(|arg| arg == helper::ARGUMENT) {
        return helper::run();
    }
    let mode = match parse(args) {
        Some(Mode::Help) => {
            println!(
                "{USAGE}\n\nCheck Fedora packages at startup and then every check_interval (30m by default).\nRunning it again opens the panel of the running applet.\n  --daemon   stay in the tray, waiting for it if needed (for a user service)\n  --window   skip the tray and show the hover panel directly\n\nThese ask the running applet:\n  --check    check for updates now\n  --install  install the listed updates, after the polkit prompt\n  --status   print the updates and how an installation is going\n  --quit     stop it"
            );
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

    gpui_platform::application()
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            cx.spawn(async move |cx| run(mode, events, inbox, cx).await)
                .detach();
        });
    ExitCode::SUCCESS
}

fn start_check(refresh: bool, flatpaks: bool, events: Sender<Event>, cx: &AsyncApp) {
    let rpms = cx.background_spawn(async move { dnf::check(refresh) });
    // Flatpak is not run at all while its checks are off.
    let apps = flatpaks.then(|| cx.background_spawn(async { flatpak::updates() }));
    cx.background_spawn(async move {
        let mut report = rpms.await;
        if let Some(apps) = apps {
            report = flatpak::merge(report, apps.await);
        }
        let _ = events.try_send(Event::Checked(report));
    })
    .detach();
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

/// The repeating update check. Dropping it stops the checks.
struct Timer {
    interval: Duration,
    _task: Task<()>,
}

impl Timer {
    fn start(interval: Duration, events: Sender<Event>, cx: &AsyncApp) -> Self {
        Self {
            interval,
            _task: schedule_checks(interval, events, cx),
        }
    }

    /// Restarts only on a change, so rereading settings does not postpone the next check.
    fn set(&mut self, interval: Duration, events: &Sender<Event>, cx: &AsyncApp) {
        if interval != self.interval {
            *self = Self::start(interval, events.clone(), cx);
        }
    }
}

async fn run(mode: Mode, events: Sender<Event>, inbox: Receiver<Event>, cx: &mut AsyncApp) {
    let mut updates = Updates::default();
    let mut recheck_queued = false;
    let settings_path = Settings::path();
    if let Some(path) = &settings_path
        && let Err(error) = config::create_directory(path)
    {
        eprintln!("Could not create the config directory ({error}).");
    }
    let mut settings = reload(settings_path.as_deref(), Settings::default());
    let mut window: Option<WindowHandle<Panel>> = None;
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
    match (&tray, mode) {
        // Fails, so that the service is restarted.
        (None, Mode::Daemon) => std::process::exit(1),
        (None, _) => {
            let _ = events.try_send(Event::NoTray);
        }
        (Some(_), Mode::Daemon) => {}
        (Some(_), _) => wait_for_tray(events.clone(), cx),
    }
    start_check(false, settings.flatpak, events.clone(), cx);
    let mut timer = Timer::start(settings.check_interval, events.clone(), cx);

    while let Ok(event) = inbox.recv().await {
        match event {
            Event::TrayOnline(online) => {
                tray_online = online;
                if online {
                    // There is something to come back to, so closing a window is not quitting.
                    cx.update(|cx| cx.set_quit_mode(QuitMode::Explicit));
                }
                continue;
            }
            Event::NoTray if tray_online => continue,
            Event::Show | Event::NoTray => {
                if event == Event::NoTray {
                    cx.update(|cx| cx.set_quit_mode(QuitMode::LastWindowClosed));
                }
                let flatpak = settings.flatpak;
                settings = reload(settings_path.as_deref(), settings);
                notice_flatpak(flatpak, &settings, &events);
                timer.set(settings.check_interval, &events, cx);
                if let Some(handle) = window
                    && handle
                        .update(cx, |panel, window, cx| {
                            panel.set_settings(settings, window, cx);
                            if event == Event::Show {
                                panel.show_list(window, cx);
                            }
                            window.activate_window();
                        })
                        .is_ok()
                {
                    continue;
                }
                let opened = panel::open(
                    // A panel that was asked for stays; a fallback one collapses.
                    event == Event::Show,
                    events.clone(),
                    updates.clone(),
                    settings,
                    cx,
                )
                .await;
                match opened {
                    Ok(handle) => window = Some(handle),
                    Err(error) => {
                        eprintln!("Could not open Fedora Updates ({error:#}).");
                        if event == Event::NoTray {
                            break;
                        }
                    }
                }
                continue;
            }
            Event::Check { refresh } => {
                // With the icon hidden no panel can be opened, so hand edits are read here.
                let flatpak = settings.flatpak;
                settings = reload(settings_path.as_deref(), settings);
                notice_flatpak(flatpak, &settings, &events);
                timer.set(settings.check_interval, &events, cx);
                if let Some(handle) = window {
                    let _ = handle.update(cx, |panel, window, cx| {
                        panel.set_settings(settings, window, cx);
                    });
                }
                // DNF is busy, and a check follows the installation anyway.
                if updates.installing() {
                    continue;
                }
                updates.install.clear();
                if !updates.begin() {
                    continue;
                }
                start_check(refresh, settings.flatpak, events.clone(), cx);
            }
            Event::Checked(result) => {
                if finish_check(&mut updates, &mut recheck_queued, result) {
                    start_check(false, settings.flatpak, events.clone(), cx);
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
                start_check(false, settings.flatpak, events.clone(), cx);
            }
            Event::FlatpakChanged => {
                if !settings.flatpak {
                    updates.remove_flatpaks();
                }
                if !updates.installing() && request_recheck(&mut updates, &mut recheck_queued) {
                    start_check(false, settings.flatpak, events.clone(), cx);
                }
            }
            Event::Install(event) => {
                if follow_install(&mut updates, &mut recheck_queued, &event) {
                    start_check(false, settings.flatpak, events.clone(), cx);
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
                timer.set(settings.check_interval, &events, cx);
            }
            Event::ReloadSettings => {
                let flatpak = settings.flatpak;
                settings = reload(settings_path.as_deref(), settings);
                notice_flatpak(flatpak, &settings, &events);
                timer.set(settings.check_interval, &events, cx);
                if let Some(handle) = window {
                    let _ = handle.update(cx, |panel, window, cx| {
                        panel.set_settings(settings, window, cx);
                    });
                }
            }
            Event::FullWindow(full) => {
                if let Some(old) = window {
                    let switched = panel::switch(
                        old,
                        full,
                        tray_online,
                        events.clone(),
                        updates.clone(),
                        settings,
                        cx,
                    )
                    .await;
                    match switched {
                        Ok(handle) => window = Some(handle),
                        Err(error) => eprintln!("Could not switch windows ({error:#})."),
                    }
                }
                continue;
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
                let events = events.clone();
                cx.update(|cx| install::start(backend, system, flatpak, events, cx));
            }
            Event::Quit => {
                // Lets the reply to `--quit` leave first.
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                break;
            }
        }

        if let Some(handle) = window {
            let _ = handle.update(cx, |panel, window, cx| {
                panel.set_updates(updates.clone(), window, cx);
            });
        }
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
            if mode != Mode::Daemon {
                let _ = events.try_send(Event::NoTray);
            }
        }
    }
    cx.update(|cx| cx.quit());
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

fn wait_for_tray(events: Sender<Event>, cx: &AsyncApp) {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(TRAY_WAIT).await;
        let _ = events.try_send(Event::NoTray);
    })
    .detach();
}

fn schedule_checks(interval: Duration, events: Sender<Event>, cx: &AsyncApp) -> Task<()> {
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(interval).await;
            if events.try_send(Event::Check { refresh: false }).is_err() {
                break;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[test]
    fn only_one_known_option_is_accepted() {
        let parse = |args: &[&str]| parse(args.iter().map(OsString::from));
        assert_eq!(parse(&[]), Some(Mode::Tray));
        assert_eq!(parse(&["--daemon"]), Some(Mode::Daemon));
        assert_eq!(parse(&["--window"]), Some(Mode::Window));
        assert_eq!(parse(&["-h"]), Some(Mode::Help));
        for (arg, command) in [
            ("--check", Command::Check),
            ("--install", Command::Install),
            ("--status", Command::Status),
            ("--quit", Command::Quit),
        ] {
            assert_eq!(parse(&[arg]), Some(Mode::Send(command)));
        }
        for bad in [&["--other"][..], &["--daemon", "--window"]] {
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

    #[gpui::test]
    fn the_tray_is_given_time_to_appear(cx: &mut TestAppContext) {
        let (tx, rx) = async_channel::unbounded();
        wait_for_tray(tx, &cx.update(|cx| cx.to_async()));
        cx.run_until_parked();
        cx.executor()
            .advance_clock(TRAY_WAIT - Duration::from_secs(1));
        cx.run_until_parked();
        assert!(rx.is_empty());
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(rx.try_recv().unwrap(), Event::NoTray);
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

    #[gpui::test]
    fn automatic_checks_repeat_at_the_interval_without_forcing_a_refresh(cx: &mut TestAppContext) {
        let (tx, rx) = async_channel::unbounded();
        let app = cx.update(|cx| cx.to_async());
        let mut timer = Timer::start(settings::DEFAULT_INTERVAL, tx.clone(), &app);
        let wait = |seconds| {
            cx.run_until_parked();
            cx.executor().advance_clock(Duration::from_secs(seconds));
            cx.run_until_parked();
            rx.try_recv().ok()
        };
        let check = Some(Event::Check { refresh: false });
        for _ in 0..2 {
            assert_eq!(wait(1799), None);
            assert_eq!(wait(1), check);
        }

        // Rereading an unchanged interval does not restart the countdown.
        assert_eq!(wait(1000), None);
        timer.set(settings::DEFAULT_INTERVAL, &tx, &app);
        assert_eq!(wait(800), check);

        // A new interval replaces the old timer.
        timer.set(Duration::from_secs(600), &tx, &app);
        assert_eq!(wait(599), None);
        assert_eq!(wait(1), check);
        assert_eq!(wait(600), check);
    }
}
