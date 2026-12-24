//! The panel process. It shows the panel the applet asks for, passes on to the applet what
//! the panel asks, and exits once the window is closed and whatever it started is done.

use std::{
    io,
    os::{fd::AsFd, unix::net::UnixStream},
    process::ExitCode,
    thread,
    time::Duration,
};

use async_channel::Receiver;
use futures_lite::future;
use gpui::{AsyncApp, QuitMode};

use crate::{
    Event, programs,
    protocol::{self, FromPanel, ToPanel},
};

/// How often a closed panel looks whether what it started is done.
const JOB_POLL: Duration = Duration::from_millis(250);

/// Runs the panel for an applet that started this process with a socket as standard input,
/// its build as the first argument and perhaps a font family as the second.
pub fn main() -> ExitCode {
    match std::env::args_os().nth(1) {
        None => return refuse(),
        Some(build) if build == programs::BUILD => {}
        // It usually still works, as after an update of a running applet. In a checkout,
        // `cargo run` rebuilds only the applet.
        Some(_) => eprintln!(
            "{} was built from other sources than the applet. Restart the applet, or run \
             `cargo build` in a checkout.",
            programs::PANEL
        ),
    }
    // The applet names the default font when it has narrowed down the ones to load.
    let family = std::env::args_os()
        .nth(2)
        .and_then(|family| family.into_string().ok());
    let sockets = io::stdin().as_fd().try_clone_to_owned().and_then(|socket| {
        let socket = UnixStream::from(socket);
        Ok((socket.try_clone()?, socket))
    });
    let (reader, mut writer) = match sockets {
        Ok(sockets) => sockets,
        Err(error) => {
            eprintln!("Could not reach the applet ({error}).");
            return ExitCode::FAILURE;
        }
    };
    let (messages, applet) = async_channel::unbounded();
    thread::spawn(move || {
        protocol::read(reader, |message| {
            let _ = messages.try_send(message);
        });
    });
    // There is nothing to show until the applet says what. Anyone else is turned away.
    let Ok(open @ ToPanel::Open { .. }) = applet.recv_blocking() else {
        return refuse();
    };
    gpui_platform::application()
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            if let Some(family) = family {
                cx.set_global(super::Font(family.into()));
            }
            cx.spawn(async move |cx| {
                let send = move |message| {
                    // Only fails if the applet is gone.
                    let _ = protocol::write(&mut writer, &message);
                };
                serve(open, applet, send, cx).await;
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    ExitCode::SUCCESS
}

fn refuse() -> ExitCode {
    eprintln!("{} is only for the applet's own use.", programs::PANEL);
    ExitCode::FAILURE
}

/// What the panel asks of the applet.
fn forward(event: Event) -> Option<FromPanel> {
    match event {
        Event::Check { refresh } => Some(FromPanel::Check { refresh }),
        Event::Save(change) => Some(FromPanel::Save(change)),
        Event::ReloadSettings => Some(FromPanel::ReloadSettings),
        Event::ReposChanged => Some(FromPanel::ReposChanged),
        Event::Install(event) => Some(FromPanel::Install(event)),
        // Nothing else comes from a panel, and it switches its own window.
        _ => None,
    }
}

#[allow(clippy::large_enum_variant, reason = "One at a time, on the stack")]
enum Input {
    /// `None` once the applet is gone.
    Applet(Option<ToPanel>),
    Panel(Option<Event>),
    WindowClosed,
}

/// Shows the panel as `open` says, keeping it up to date until the window is closed, then
/// waits for what it started.
async fn serve(
    open: ToPanel,
    applet: Receiver<ToPanel>,
    mut send: impl FnMut(FromPanel),
    cx: &mut AsyncApp,
) {
    let ToPanel::Open {
        stays_open,
        mut tray_online,
        updates,
        settings,
    } = open
    else {
        return;
    };
    let (events, asked) = async_channel::unbounded();
    let (closing, closed) = async_channel::unbounded();
    let _watch = cx.update(|cx| {
        cx.on_window_closed(move |_, _| {
            let _ = closing.try_send(());
        })
    });
    let opened = super::open(stays_open, events.clone(), updates, settings, cx).await;
    let mut window = match opened {
        Ok(window) => window,
        Err(error) => {
            eprintln!("Could not open Fedora Updates ({error:#}).");
            send(FromPanel::Failed);
            return;
        }
    };
    // Kept here, as it has to outlive the window.
    let jobs = window
        .update(cx, |panel, _, _| panel.jobs.clone())
        .unwrap_or_default();
    loop {
        // In this order, so what was asked before closing is passed on before that is said.
        let input = future::or(
            async { Input::Applet(applet.recv().await.ok()) },
            future::or(async { Input::Panel(asked.recv().await.ok()) }, async {
                let _ = closed.recv().await;
                Input::WindowClosed
            }),
        )
        .await;
        match input {
            Input::Applet(Some(message)) => match message {
                ToPanel::Show { list } => {
                    let shown = window.update(cx, |panel, window, cx| {
                        if list {
                            panel.show_list(window, cx);
                        }
                        window.activate_window();
                    });
                    // If it is closing instead, the applet opens another.
                    if shown.is_ok() {
                        send(FromPanel::Shown);
                    }
                }
                ToPanel::Updates(updates) => {
                    let _ = window.update(cx, |panel, window, cx| {
                        panel.set_updates(updates, window, cx)
                    });
                }
                ToPanel::Settings(settings) => {
                    let _ = window.update(cx, |panel, window, cx| {
                        panel.set_settings(settings, window, cx)
                    });
                }
                ToPanel::TrayOnline(online) => tray_online = online,
                ToPanel::Open { .. } => {}
            },
            // There is no one left to show updates for.
            Input::Applet(None) => {
                let _ = window.update(cx, |_, window, _| window.remove_window());
                break;
            }
            Input::Panel(Some(Event::FullWindow(full))) => {
                let Ok((updates, settings)) =
                    window.update(cx, |panel, _, _| (panel.updates.clone(), panel.settings))
                else {
                    continue;
                };
                let switched = super::switch(
                    window,
                    full,
                    tray_online,
                    events.clone(),
                    updates,
                    settings,
                    cx,
                )
                .await;
                match switched {
                    Ok(new) => window = new,
                    Err(error) => eprintln!("Could not switch windows ({error:#})."),
                }
            }
            Input::Panel(event) => {
                if let Some(message) = event.and_then(forward) {
                    send(message);
                }
            }
            // Switching windows also closes one.
            Input::WindowClosed => {
                if cx.update(|cx| cx.windows().is_empty()) {
                    send(FromPanel::Closed);
                    break;
                }
            }
        }
    }
    // What the panel started, like an installation, still has to finish.
    while jobs.running() {
        let tick = cx.background_executor().timer(JOB_POLL);
        let event = future::or(async { asked.recv().await.ok() }, async {
            tick.await;
            None
        })
        .await;
        if let Some(message) = event.and_then(forward) {
            send(message);
        }
    }
    // The last of what it reported.
    while let Ok(event) = asked.try_recv() {
        if let Some(message) = forward(event) {
            send(message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{super::Panel, *};
    use crate::{
        dnf::Report,
        install,
        settings::{Change, Settings, Theme},
        updates::{Updates, package},
    };
    use async_channel::Sender;
    use gpui::{TestAppContext, WindowHandle, px, size};
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    /// A panel process served in a test, with the applet's side of it.
    struct Served {
        applet: Sender<ToPanel>,
        heard: Rc<RefCell<Vec<FromPanel>>>,
        done: Rc<Cell<bool>>,
    }

    impl Served {
        fn open(cx: &mut TestAppContext, updates: Updates) -> Self {
            let (applet, messages) = async_channel::unbounded();
            let heard = Rc::new(RefCell::new(Vec::new()));
            let done = Rc::new(Cell::new(false));
            let open = ToPanel::Open {
                stays_open: true,
                tray_online: true,
                updates,
                settings: Settings::default(),
            };
            let send = {
                let heard = heard.clone();
                move |message| heard.borrow_mut().push(message)
            };
            let finished = done.clone();
            cx.spawn(async move |mut cx| {
                serve(open, messages, send, &mut cx).await;
                finished.set(true);
            })
            .detach();
            cx.run_until_parked();
            Self {
                applet,
                heard,
                done,
            }
        }

        fn tell(&self, cx: &mut TestAppContext, message: ToPanel) {
            self.applet.try_send(message).unwrap();
            cx.run_until_parked();
        }

        fn heard(&self) -> Vec<FromPanel> {
            std::mem::take(&mut self.heard.borrow_mut())
        }
    }

    fn window(cx: &mut TestAppContext) -> WindowHandle<Panel> {
        let windows = cx.windows();
        assert_eq!(windows.len(), 1);
        windows[0].downcast().unwrap()
    }

    /// What the panel sends, as if from one of its controls or from work it started.
    fn sender(cx: &mut TestAppContext) -> Sender<Event> {
        let panel = window(cx);
        panel
            .update(cx, |panel, _, _| panel.events.clone())
            .unwrap()
    }

    fn close(cx: &mut TestAppContext) {
        let panel = window(cx);
        panel
            .update(cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
    }

    fn checked() -> Updates {
        let mut updates = Updates::default();
        updates.finish(Report::Complete(vec![package("rpm")].into()));
        updates
    }

    #[gpui::test]
    fn the_panel_follows_the_applet_and_answers_it(cx: &mut TestAppContext) {
        let served = Served::open(cx, Updates::default());
        let panel = window(cx);

        served.tell(cx, ToPanel::Updates(checked()));
        let settings = Settings {
            theme: Some(Theme::Dark),
            ..Default::default()
        };
        served.tell(cx, ToPanel::Settings(settings));
        panel
            .update(cx, |panel, _, _| {
                assert_eq!(panel.updates, checked());
                assert_eq!(panel.settings, settings);
            })
            .unwrap();
        assert!(served.heard().is_empty());

        served.tell(cx, ToPanel::Show { list: true });
        assert_eq!(served.heard(), [FromPanel::Shown]);

        sender(cx)
            .try_send(Event::Save(Change::Flatpak(false)))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(served.heard(), [FromPanel::Save(Change::Flatpak(false))]);
        assert!(!served.done.get());

        close(cx);
        assert_eq!(served.heard(), [FromPanel::Closed]);
        assert!(served.done.get(), "Nothing to wait for");
    }

    #[gpui::test]
    fn closing_waits_for_what_the_panel_started(cx: &mut TestAppContext) {
        let served = Served::open(cx, checked());
        // As an installation does.
        let (job, running) = window(cx)
            .update(cx, |panel, _, _| (panel.events.clone(), panel.jobs.start()))
            .unwrap();
        job.try_send(Event::ReloadSettings).unwrap();
        close(cx);
        // What was asked before closing is passed on first.
        assert_eq!(
            served.heard(),
            [FromPanel::ReloadSettings, FromPanel::Closed]
        );
        assert!(!served.done.get());

        let finished = install::Event::Finished(install::Source::System, Ok(()));
        job.try_send(Event::Install(finished.clone())).unwrap();
        cx.run_until_parked();
        assert_eq!(served.heard(), [FromPanel::Install(finished)]);
        cx.executor().advance_clock(JOB_POLL);
        cx.run_until_parked();
        assert!(!served.done.get());

        // What the job reports as it ends still arrives.
        job.try_send(Event::ReposChanged).unwrap();
        drop(running);
        cx.executor().advance_clock(JOB_POLL);
        cx.run_until_parked();
        assert!(served.done.get());
        assert_eq!(served.heard(), [FromPanel::ReposChanged]);
    }

    #[gpui::test]
    fn the_window_closes_when_the_applet_goes(cx: &mut TestAppContext) {
        let served = Served::open(cx, checked());
        served.applet.close();
        cx.run_until_parked();
        assert!(cx.windows().is_empty());
        assert!(served.done.get());
    }

    #[gpui::test]
    fn the_panel_process_switches_its_own_window(cx: &mut TestAppContext) {
        let served = Served::open(cx, checked());
        let small = window(cx);
        sender(cx).try_send(Event::FullWindow(true)).unwrap();
        cx.run_until_parked();
        let full = window(cx);
        assert_ne!(full, small);
        full.update(cx, |panel, _, _| {
            assert!(panel.is_window() && panel.updates == checked());
        })
        .unwrap();

        // Without a tray the small panel it returns to collapses until hovered.
        served.tell(cx, ToPanel::TrayOnline(false));
        sender(cx).try_send(Event::FullWindow(false)).unwrap();
        cx.run_until_parked();
        window(cx)
            .update(cx, |panel, window, _| {
                assert!(!panel.is_window() && !panel.stays_open);
                assert_eq!(window.bounds().size.width, px(440.));
                assert!(window.bounds().size.height < size(px(0.), px(100.)).height);
            })
            .unwrap();
        // Neither switch was a close.
        assert!(served.heard().is_empty() && !served.done.get());
    }
}
