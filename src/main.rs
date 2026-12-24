mod copr;
mod dnf;
mod helper;
mod icons;
mod panel;
mod session;
mod settings;
mod theme;
mod tray;
mod updates;

use std::{env, process::ExitCode, time::Duration};

use async_channel::Sender;
use gpui::{AppContext, AsyncApp, QuitMode, WindowHandle};
use ksni::TrayMethods;

use panel::Panel;
use settings::Settings;
use tray::Indicator;
use updates::Updates;

const INTERVAL: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, PartialEq)]
enum Event {
    Show,
    TrayLost,
    Check { refresh: bool },
    SaveSettings(Settings),
    Checked(dnf::Report),
    ReposChanged,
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
                "Usage: updateApplet [--window]\n\nCheck Fedora packages at startup and every 30 minutes.\nUse --window to skip the tray and show the hover panel directly."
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

fn start_check(refresh: bool, events: Sender<Event>, cx: &AsyncApp) {
    cx.background_spawn(async move {
        let _ = events.try_send(Event::Checked(dnf::check(refresh)));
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

async fn run(window_only: bool, cx: &mut AsyncApp) {
    let (events, inbox) = async_channel::unbounded();
    let mut updates = Updates::default();
    let mut recheck_queued = false;
    let settings_path = Settings::path();
    let mut settings = Settings::default();
    if let Some(path) = &settings_path {
        if let Err(error) = Settings::create_directory(path) {
            eprintln!("Could not create the config directory ({error}).");
        }
        settings = Settings::load(path);
    }
    let mut window: Option<WindowHandle<Panel>> = None;
    let mut tray = if window_only {
        None
    } else {
        Indicator::new(events.clone())
            .spawn()
            .await
            .inspect_err(|err| eprintln!("Using the standalone window. Tray unavailable ({err})."))
            .ok()
    };

    if tray.is_none() {
        let _ = events.try_send(Event::TrayLost);
    }
    start_check(false, events.clone(), cx);
    schedule_checks(events.clone(), cx);

    while let Ok(event) = inbox.recv().await {
        match event {
            Event::Show | Event::TrayLost => {
                if event == Event::TrayLost {
                    tray = None;
                    cx.update(|cx| cx.set_quit_mode(QuitMode::LastWindowClosed));
                }
                if let Some(handle) = window
                    && handle
                        .update(cx, |panel, window, cx| {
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
                if !updates.begin() {
                    continue;
                }
                start_check(refresh, events.clone(), cx);
            }
            Event::Checked(result) => {
                if finish_check(&mut updates, &mut recheck_queued, result) {
                    start_check(false, events.clone(), cx);
                }
            }
            Event::ReposChanged => {
                if !request_recheck(&mut updates, &mut recheck_queued) {
                    continue;
                }
                start_check(false, events.clone(), cx);
            }
            Event::SaveSettings(changed) => {
                // Kept in memory too, so a reopened panel uses it even if saving fails.
                settings = changed;
                match &settings_path {
                    Some(path) => {
                        if let Err(error) = settings.save(path) {
                            eprintln!("Could not save settings ({error}).");
                        }
                    }
                    None => eprintln!("Could not save settings (no config directory)."),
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
                .update(|item| item.updates = updates.clone())
                .await
                .is_none()
        {
            let _ = events.try_send(Event::TrayLost);
        }
    }
    cx.update(|cx| cx.quit());
}

fn schedule_checks(events: Sender<Event>, cx: &AsyncApp) {
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(INTERVAL).await;
            if events.try_send(Event::Check { refresh: false }).is_err() {
                break;
            }
        }
    })
    .detach();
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

    #[gpui::test]
    fn automatic_checks_repeat_without_forcing_a_refresh(cx: &mut TestAppContext) {
        let (tx, rx) = async_channel::unbounded();
        schedule_checks(tx, &cx.update(|cx| cx.to_async()));
        cx.run_until_parked();
        for _ in 0..2 {
            cx.executor().advance_clock(Duration::from_secs(1799));
            cx.run_until_parked();
            assert!(rx.is_empty());
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            assert_eq!(rx.try_recv().unwrap(), Event::Check { refresh: false });
        }
    }
}
