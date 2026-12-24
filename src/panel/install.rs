//! The update button and how the installation is going.

use gpui::{Context, FontWeight, Window, div, prelude::*, px, rgb};

use super::{Panel, Tip};
use crate::{
    Event,
    install::{self, Step},
    theme::Palette,
};
use gpui::accesskit::Role;

/// The height of one source's status.
pub(super) const INSTALL: f32 = 46.;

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

impl Panel {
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
        install::Source,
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
