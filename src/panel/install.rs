//! The update button and how the installation is going.

use gpui::{
    AnimationExt, Context, FontWeight, ScrollStrategy, SharedString, SpringAnimation, SpringConfig,
    UniformListScrollHandle, Window, div, prelude::*, px, relative, rgb, uniform_list,
};

use super::{COLUMNS, Panel, ROW, ScrollIndicator, Tip};
use crate::{
    Event,
    install::{self, Source, Step},
    progress::Item,
    theme::Palette,
    updates::Updates,
};
use gpui::accesskit::Role;

/// The height of one source's status.
pub(super) const INSTALL: f32 = 46.;

/// How a progress bar gets to its newest value. Critically damped, so it does not swing past
/// it, and soft enough to still be moving when DNF next reports.
const GLIDE: SpringConfig = SpringConfig::new(49., 14., 1.);

pub(super) fn button(id: &'static str, label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .role(Role::Button)
        .aria_label(label)
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .gap(px(7.))
        .h(px(32.))
        .px(px(13.))
        .rounded(px(8.))
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
}

/// Whether the list of what is installing shows its last row, or has no more than fits.
pub(super) fn at_end(list: &UniformListScrollHandle) -> bool {
    let handle = list.0.borrow().base_handle.clone();
    -handle.offset().y >= handle.max_offset().y - px(ROW / 2.)
}

/// Scrolls to the newest of what is installing.
pub(super) fn follow(list: &UniformListScrollHandle, updates: &Updates) {
    if let Some(last) = updates.activity.items.len().checked_sub(1) {
        list.scroll_to_item_strict(last, ScrollStrategy::Bottom);
    }
}

fn activity_row(index: usize, item: &Item, palette: Palette) -> impl IntoElement + use<> {
    let (name, version, _) = item.parts();
    let action = match &item.verb {
        Some(verb) => verb.as_str(),
        None if item.done() => "Downloaded",
        None => "Downloading",
    };
    let mut about = format!("{action}  ·  {version}");
    if item.verb.is_none() && !item.size.is_empty() {
        about = format!("{about}  ·  {}", item.size);
    }
    let status = match item.done() {
        true => "Done".into(),
        false => format!("{}%", item.percent),
    };
    let package = item.package.clone();
    // By what it shows, not where, so a bar keeps gliding when its row moves up.
    let id = SharedString::from(format!(
        "{}{}",
        item.verb.as_deref().unwrap_or_default(),
        item.package
    ));
    div()
        .id(id)
        .w_full()
        .debug_selector(|| format!("activity-{index}"))
        .flex()
        .flex_col()
        .justify_center()
        .gap(px(2.))
        .h(px(ROW))
        .px(px(18.))
        .when(index > 0, |row| {
            row.border_t_1().border_color(rgb(palette.line))
        })
        .hover(|row| row.bg(rgb(palette.row_hover)))
        .tooltip(move |_, cx| cx.new(|_| Tip(package.clone(), palette)).into())
        .child(
            div()
                .flex()
                .justify_between()
                .gap(px(11.))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(14.))
                        .line_height(px(19.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(name.to_owned()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(13.))
                        .line_height(px(19.))
                        .text_color(rgb(palette.version))
                        .child(status),
                ),
        )
        .child(
            div()
                .truncate()
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(rgb(palette.muted))
                .child(about),
        )
        .child(
            div()
                .debug_selector(|| format!("track-{index}"))
                .h(px(4.))
                .flex_shrink_0()
                .rounded_full()
                .bg(rgb(palette.control_active))
                .child(
                    div()
                        .debug_selector(|| format!("bar-{index}"))
                        .h_full()
                        .rounded_full()
                        .bg(rgb(palette.accent))
                        .with_spring(
                            "glide",
                            SpringAnimation::new(GLIDE).to(f32::from(item.percent) / 100.),
                            |bar, share| bar.w(relative(share.clamp(0., 1.))),
                        ),
                ),
        )
}

impl Panel {
    /// Takes the place of the list while installing: how far DNF is with each package.
    pub(super) fn activity_view(&self, palette: Palette) -> impl IntoElement + use<> {
        let items = self.updates.activity.items.clone();
        let label = match &self.updates.activity {
            activity if activity.installing => "Installing",
            activity if !activity.items.is_empty() => "Downloading",
            _ => "Updating",
        };
        let system =
            self.updates.install.iter().any(|(source, step)| {
                *source == Source::System && matches!(step, Step::Running(_))
            });
        let waiting = match system {
            true => "Preparing packages…",
            false => "Updating Flatpak apps…",
        };
        div()
            .id("activity")
            .debug_selector(|| "activity".into())
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .px(px(18.))
                    .h(px(COLUMNS))
                    .bg(rgb(palette.column_header))
                    .text_size(px(12.))
                    .text_color(rgb(palette.header_text))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label)
                    .child("Progress"),
            )
            .when(items.is_empty(), |view| {
                view.child(
                    div()
                        .flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .text_size(px(13.))
                        .text_color(rgb(palette.muted))
                        .child(waiting),
                )
            })
            .when(!items.is_empty(), |view| {
                view.child(
                    uniform_list("activity-rows", items.len(), move |range, _, _| {
                        range.map(|i| activity_row(i, &items[i], palette)).collect()
                    })
                    .track_scroll(&self.activity_scroll)
                    .with_decoration(ScrollIndicator(palette.scroll_thumb))
                    .flex_1(),
                )
            })
    }

    /// There is something to install and nothing in the way.
    pub(super) fn can_install(&self) -> bool {
        self.updates.sources().is_some() && self.repos.busy.is_none()
    }

    pub(super) fn install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_install() {
            return;
        }
        let Some((system, flatpak)) = self.updates.sources() else {
            return;
        };
        let started = install::Event::Started { system, flatpak };
        // Shown at once, which also stops a second click.
        self.updates.apply_install(&started);
        let _ = self.events.try_send(Event::Install(started));
        // Outlives the panel, whose process waits for it.
        let running = self.jobs.start();
        let job = install::job(self.backend.clone(), system, flatpak, self.events.clone());
        cx.background_spawn(async move {
            job();
            drop(running);
        })
        .detach();
        self.resize(window, cx);
    }

    pub(super) fn install_view(&self, palette: Palette) -> impl IntoElement + use<> {
        let rows = self.updates.install.iter().map(|(source, step)| {
            let (status, failed) = match step {
                Step::Running(line) => (line.clone(), false),
                Step::Done => ("Updates installed".into(), false),
                Step::Failed(reason) => (reason.clone(), true),
            };
            let detail = status.clone();
            div()
                .id(source.label())
                .debug_selector(move || format!("install-{source:?}"))
                .flex()
                .flex_col()
                .flex_shrink_0()
                .justify_center()
                .h(px(INSTALL))
                .px(px(18.))
                .border_t_1()
                .border_color(rgb(palette.line))
                .when(failed, |row| {
                    row.bg(rgb(palette.warning_background))
                        .text_color(rgb(palette.warning_text))
                })
                .tooltip(move |_, cx| cx.new(|_| Tip(detail.clone(), palette)).into())
                .child(
                    div()
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(source.label()),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .line_height(px(17.))
                        .when(!failed, |line| line.text_color(rgb(palette.muted)))
                        .child(status.replace('\n', " ")),
                )
        });
        div().flex().flex_col().flex_shrink_0().children(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        dnf::Report,
        packages::Package,
        panel::{repos::tests::Fake, tests::panel_with_events},
        updates::{Updates, package},
    };
    use gpui::{Modifiers, TestAppContext, VisualTestContext, WindowHandle};
    use std::sync::Arc;

    fn state(flatpak: bool) -> Updates {
        let mut packages = vec![package("rpm")];
        if flatpak {
            packages.push(Package {
                app_id: Some("org.example.App//stable"),
                ..package("app")
            });
        }
        let mut updates = Updates::default();
        updates.finish(Report::Complete(packages.into()));
        updates
    }

    fn open(
        cx: &mut TestAppContext,
        state: Updates,
        backend: Arc<Fake>,
    ) -> (
        WindowHandle<Panel>,
        VisualTestContext,
        async_channel::Receiver<Event>,
    ) {
        let (tx, rx) = async_channel::unbounded();
        let handle = panel_with_events(cx, true, state, tx);
        handle
            .update(cx, |panel, _, _| panel.backend = backend)
            .unwrap();
        let cx = VisualTestContext::from_window(handle.into(), cx);
        cx.run_until_parked();
        (handle, cx, rx)
    }

    fn sent(rx: &async_channel::Receiver<Event>) -> Vec<install::Event> {
        std::iter::from_fn(|| rx.try_recv().ok())
            .filter_map(|event| match event {
                Event::Install(event) => Some(event),
                _ => None,
            })
            .collect()
    }

    fn installs(backend: &Fake) -> Vec<&'static str> {
        let mut calls = backend.installs.lock().unwrap().clone();
        calls.sort();
        calls
    }

    #[cfg(debug_assertions)]
    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let size = cx.update(|window, _| window.bounds().size);
        cx.simulate_resize(size);
        cx.run_until_parked();
        let target = cx.debug_bounds(selector).unwrap().center();
        cx.simulate_click(target, Modifiers::default());
        cx.run_until_parked();
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn one_click_updates_each_source_once(cx: &mut TestAppContext) {
        let backend = Arc::<Fake>::default();
        let (handle, mut cx, rx) = open(cx, state(true), backend.clone());
        click(&mut cx, "update");
        assert_eq!(installs(&backend), ["authorize", "flatpak", "upgrade"]);
        let events = sent(&rx);
        assert_eq!(
            events[0],
            install::Event::Started {
                system: true,
                flatpak: true
            }
        );
        assert!(events.contains(&install::Event::Finished(Source::System, Ok(()))));
        assert!(events.contains(&install::Event::Finished(Source::Flatpak, Ok(()))));
        // Busy until the results are in, so it cannot be started twice.
        assert!(cx.debug_bounds("update").is_none());
        assert!(cx.debug_bounds("install-System").is_some());
        handle
            .update(&mut cx, |panel, window, cx| panel.install(window, cx))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(installs(&backend).len(), 3);
    }

    #[gpui::test]
    fn ctrl_u_updates_at_once_but_not_from_settings(cx: &mut TestAppContext) {
        let backend = Arc::<Fake>::default();
        let (_handle, mut cx, rx) = open(cx, state(false), backend.clone());
        cx.simulate_keystrokes("ctrl-, ctrl-u");
        cx.run_until_parked();
        assert!(installs(&backend).is_empty());

        cx.simulate_keystrokes("escape ctrl-u");
        cx.run_until_parked();
        // Flatpak is left alone when it has nothing listed.
        assert_eq!(installs(&backend), ["authorize", "upgrade"]);
        assert!(matches!(
            sent(&rx)[0],
            install::Event::Started {
                system: true,
                flatpak: false
            }
        ));
    }

    #[gpui::test]
    fn an_installation_is_counted_until_it_is_done(cx: &mut TestAppContext) {
        let (handle, mut cx, _rx) = open(cx, state(true), Arc::default());
        handle
            .update(&mut cx, |panel, window, cx| {
                panel.install(window, cx);
                assert!(panel.jobs.running());
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(&mut cx, |panel, _, _| assert!(!panel.jobs.running()))
            .unwrap();
    }

    #[gpui::test]
    fn cancelled_authorization_installs_nothing(cx: &mut TestAppContext) {
        let backend = Arc::new(Fake {
            refusal: Some("Authorization was cancelled.".into()),
            ..Default::default()
        });
        let (_handle, mut cx, rx) = open(cx, state(true), backend.clone());
        cx.simulate_keystrokes("ctrl-u");
        cx.run_until_parked();
        assert_eq!(installs(&backend), ["authorize"]);
        assert_eq!(
            sent(&rx)[1],
            install::Event::Refused("Authorization was cancelled.".into())
        );
    }

    /// An installation that has started to download this many packages, all but the last done.
    #[cfg(debug_assertions)]
    fn downloading(count: usize) -> Updates {
        let mut updates = state(false);
        updates.apply_install(&install::Event::Started {
            system: true,
            flatpak: false,
        });
        let lines: Vec<_> = (0..count)
            .map(|i| {
                let percent = if i + 1 < count { 100 } else { 25 };
                format!("p{i}-0:1-1.noarch {percent}% | 1 B/s | 1 MiB | 00m00s")
            })
            .collect();
        let report = lines.join(crate::progress::SEPARATOR);
        updates.apply_install(&install::Event::Progress(Source::System, report));
        updates
    }

    #[cfg(debug_assertions)]
    fn show(cx: &mut VisualTestContext, handle: WindowHandle<Panel>, updates: Updates) {
        handle
            .update(cx, |panel, window, cx| {
                panel.set_updates(updates, window, cx)
            })
            .unwrap();
        cx.run_until_parked();
        let size = cx.update(|window, _| window.bounds().size);
        cx.simulate_resize(size);
        cx.run_until_parked();
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn each_package_takes_the_lists_place_while_installing(cx: &mut TestAppContext) {
        let (handle, mut cx, _rx) = open(cx, state(false), Arc::default());
        show(&mut cx, handle, state(false));
        assert!(cx.debug_bounds("row-0").is_some());
        assert!(cx.debug_bounds("activity").is_none());

        // Before DNF names a package, there is room for them already.
        let mut waiting = state(false);
        waiting.apply_install(&install::Event::Started {
            system: true,
            flatpak: false,
        });
        show(&mut cx, handle, waiting);
        assert!(cx.debug_bounds("row-0").is_none());
        assert!(cx.debug_bounds("activity").is_some());
        assert!(cx.debug_bounds("activity-0").is_none());
        let size = cx.update(|window, _| window.bounds().size);

        show(&mut cx, handle, downloading(2));
        let after = cx.update(|window, _| window.bounds().size);
        assert_eq!(after, size, "The panel does not jump about");
        for (bar, track, share) in [("bar-0", "track-0", 1.), ("bar-1", "track-1", 0.25)] {
            let bar = cx.debug_bounds(bar).unwrap().size.width;
            let track = cx.debug_bounds(track).unwrap().size.width;
            assert!((bar - track * share).abs() < px(1.), "{bar:?} of {track:?}");
        }

        let mut over = downloading(2);
        over.apply_install(&install::Event::Finished(Source::System, Ok(())));
        show(&mut cx, handle, over);
        assert!(cx.debug_bounds("activity").is_none());
        assert!(cx.debug_bounds("row-0").is_some());
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn bars_glide_to_what_dnf_reports(cx: &mut TestAppContext) {
        let at = |percent: u8| {
            let mut updates = downloading(0);
            let report = [
                "a-0:1-1.noarch 25% | 1 B/s | 1 MiB | ?".to_owned(),
                format!("b-0:1-1.noarch {percent}% | 1 B/s | 1 MiB | ?"),
            ]
            .join(crate::progress::SEPARATOR);
            updates.apply_install(&install::Event::Progress(Source::System, report));
            updates
        };
        fn frame(cx: &mut VisualTestContext, after: u64) {
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(after));
            cx.update(|window, cx| window.simulate_next_frame(cx));
            cx.run_until_parked();
        }
        fn share(cx: &mut VisualTestContext, bar: &'static str, track: &'static str) -> f32 {
            let bar = cx.debug_bounds(bar).unwrap().size.width;
            bar / cx.debug_bounds(track).unwrap().size.width
        }

        let (handle, mut cx, _rx) = open(cx, state(false), Arc::default());
        show(&mut cx, handle, at(50));
        assert!((share(&mut cx, "bar-1", "track-1") - 0.5).abs() < 0.01);

        // Finishing moves the second row above the first, and its bar goes along.
        show(&mut cx, handle, at(100));
        let start = share(&mut cx, "bar-0", "track-0");
        assert!((0.49..0.6).contains(&start), "Jumped to {start}");
        frame(&mut cx, 200);
        let between = share(&mut cx, "bar-0", "track-0");
        assert!(start < between && between < 0.99, "{start} to {between}");
        frame(&mut cx, 5000);
        frame(&mut cx, 16);
        assert!((share(&mut cx, "bar-0", "track-0") - 1.).abs() < 0.01);
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn the_newest_package_is_followed_until_the_user_scrolls_back(cx: &mut TestAppContext) {
        let (handle, mut cx, _rx) = open(cx, state(false), Arc::default());
        show(&mut cx, handle, downloading(3));
        show(&mut cx, handle, downloading(20));
        assert!(cx.debug_bounds("activity-19").is_some());
        assert!(cx.debug_bounds("activity-0").is_none());

        cx.simulate_keystrokes("pageup pageup");
        show(&mut cx, handle, downloading(25));
        assert!(
            cx.debug_bounds("activity-24").is_none(),
            "Left where it was"
        );

        cx.simulate_keystrokes("pagedown pagedown pagedown pagedown");
        cx.run_until_parked();
        show(&mut cx, handle, downloading(30));
        assert!(cx.debug_bounds("activity-29").is_some());
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn a_panel_opened_during_an_installation_shows_the_newest(cx: &mut TestAppContext) {
        let (handle, mut cx, _rx) = open(cx, downloading(20), Arc::default());
        show(&mut cx, handle, downloading(20));
        assert!(cx.debug_bounds("activity-19").is_some());
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn progress_is_shown_and_blocks_other_changes(cx: &mut TestAppContext) {
        let (handle, mut cx, rx) = open(cx, state(true), Arc::default());
        let mut running = state(true);
        running.apply_install(&install::Event::Started {
            system: true,
            flatpak: true,
        });
        handle
            .update(&mut cx, |panel, window, cx| {
                panel.set_updates(running, window, cx)
            })
            .unwrap();
        cx.run_until_parked();
        assert!(cx.debug_bounds("install-System").is_some());
        assert!(cx.debug_bounds("install-Flatpak").is_some());
        assert!(cx.debug_bounds("update").is_none());
        cx.simulate_keystrokes("ctrl-r ctrl-u");
        assert!(rx.is_empty());
    }
}
