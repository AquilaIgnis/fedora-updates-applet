mod config;
mod copr;
mod dnf;
mod external;
mod flatpak;
mod helper;
mod icons;
mod install;
mod panel;
mod repo;
mod session;
mod settings;
mod theme;
mod tray;
mod updates;

use std::{env, path::Path, process::ExitCode, time::Duration};

use async_channel::Sender;
use gpui::{AppContext, AsyncApp, QuitMode, Task, WindowHandle};
use ksni::TrayMethods;

use panel::Panel;
use settings::{Change, Settings};
use tray::Indicator;
use updates::Updates;

#[derive(Debug, PartialEq)]
enum Event {
    Show,
    TrayLost,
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

fn main() -> ExitCode {
    let mut args = env::args_os().skip(1).peekable();
    // Started by pkexec as root, with no display of its own.
    if args.peek().is_some_and(|arg| arg == helper::ARGUMENT) {
        return helper::run();
    }
    let window_only = match (args.next().as_deref(), args.next()) {
        (None, None) => false,
        (Some(arg), None) if arg == "--window" => true,
        (Some(arg), None) if arg == "-h" || arg == "--help" => {
            println!(
                "Usage: updateApplet [--window]\n\nCheck Fedora packages at startup and then every check_interval (30m by default).\nUse --window to skip the tray and show the hover panel directly."
            );
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("Usage: updateApplet [--window]");
            return ExitCode::FAILURE;
        }
    };
    if !["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .any(|key| env::var_os(key).is_some_and(|s| !s.is_empty()))
    {
        eprintln!("Fedora Updates requires a Wayland or X11 session.");
        return ExitCode::FAILURE;
    }

    gpui_platform::application()
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            cx.spawn(async move |cx| run(window_only, cx).await)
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

async fn run(window_only: bool, cx: &mut AsyncApp) {
    let (events, inbox) = async_channel::unbounded();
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
    let mut tray = if window_only {
        None
    } else {
        let mut indicator = Indicator::new(events.clone());
        // Set before registering, so a hidden icon never flashes at startup.
        indicator.hide_when_idle = settings.hide_idle_icon;
        indicator
            .spawn()
            .await
            .inspect_err(|err| eprintln!("Using the standalone window. Tray unavailable ({err})."))
            .ok()
    };

    if tray.is_none() {
        let _ = events.try_send(Event::TrayLost);
    }
    start_check(false, settings.flatpak, events.clone(), cx);
    let mut timer = Timer::start(settings.check_interval, events.clone(), cx);

    while let Ok(event) = inbox.recv().await {
        match event {
            Event::Show | Event::TrayLost => {
                if event == Event::TrayLost {
                    tray = None;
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
                    tray.is_some(),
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
                        if tray.is_none() {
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
                        tray.is_some(),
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
            Event::Quit => break,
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
            let _ = events.try_send(Event::TrayLost);
        }
    }
    cx.update(|cx| cx.quit());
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
    fn a_repository_change_during_a_check_runs_another_one_afterwards() {
        let done = || dnf::Report::Complete(Vec::new());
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
        updates.finish(dnf::Report::Complete(Vec::new()));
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

        updates.finish(dnf::Report::Complete(Vec::new()));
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
