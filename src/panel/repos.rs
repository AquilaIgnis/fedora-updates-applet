//! The COPR section of the settings view.

use gpui::{Context, FontWeight, UniformListScrollHandle, Window, div, prelude::*, px, rgb};

use super::{COLUMNS, Panel, RADIUS, ROW, ScrollIndicator, Tip, WARNING};
use crate::{
    Event,
    copr::{Repo, Verb},
    icons::{self, glyph},
};
use gpui::accesskit::{Role, Toggled};

pub(super) const VISIBLE: usize = 5;

#[derive(Default)]
pub(super) struct Repos {
    /// `None` until the first listing finishes.
    list: Option<Vec<Repo>>,
    error: Option<String>,
    /// A change is running, possibly waiting on the password dialog.
    pub busy: bool,
    /// The repository whose deletion awaits confirmation.
    pub confirm: Option<String>,
    /// Remembered for as long as the panel is open.
    collapsed: bool,
    scroll: UniformListScrollHandle,
}

impl Repos {
    pub fn height(&self) -> f32 {
        let rows = self.list.as_ref().map_or(0, Vec::len).clamp(1, VISIBLE);
        let error = if self.error.is_some() { WARNING } else { 0. };
        let rows = if self.collapsed { 0 } else { rows };
        COLUMNS + error + ROW * rows as f32
    }

    fn show(&mut self, listed: Result<Vec<Repo>, String>) {
        match listed {
            Ok(list) => self.list = Some(list),
            Err(error) => self.error = Some(error),
        }
    }
}

impl Panel {
    pub(super) fn load_repos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.repos.busy {
            self.repos.error = None;
        }
        let backend = self.backend.clone();
        cx.spawn_in(window, async move |this, cx| {
            let listed = cx.background_spawn(async move { backend.list() }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.repos.show(listed);
                this.resize(window, cx);
            });
        })
        .detach();
    }

    pub(super) fn toggle_repos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.repos.collapsed = !self.repos.collapsed;
        self.repos.confirm = None;
        self.resize(window, cx);
    }

    /// Runs one change at a time, off the UI thread because it may wait for a password.
    fn change_repo(&mut self, verb: Verb, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.repos.busy {
            return;
        }
        self.repos.busy = true;
        self.repos.error = None;
        self.repos.confirm = None;
        self.resize(window, cx);
        let backend = self.backend.clone();
        let events = self.events.clone();
        cx.spawn_in(window, async move |this, cx| {
            let (changed, listed) = cx
                .background_spawn(async move {
                    let changed = backend.apply(verb, &id);
                    // Sent from here so it still happens if the panel has been closed.
                    if changed.is_ok() {
                        let _ = events.try_send(Event::ReposChanged);
                    }
                    (changed, backend.list())
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.repos.busy = false;
                this.repos.show(listed);
                if let Err(error) = changed {
                    this.repos.error = Some(error);
                }
                this.resize(window, cx);
            });
        })
        .detach();
    }

    pub(super) fn repos_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette();
        let count = self.repos.list.as_ref().map_or(0, Vec::len);
        let empty = match (&self.repos.list, &self.repos.error) {
            (Some(_), _) => "No COPR repositories",
            (None, Some(_)) => "Unavailable",
            (None, None) => "Loading…",
        };
        let open = !self.repos.collapsed;
        let title = match &self.repos.list {
            Some(list) => format!("COPR repositories ({})", list.len()),
            None => "COPR repositories".into(),
        };
        let chevron = if open {
            icons::CHEVRON_DOWN
        } else {
            icons::CHEVRON_RIGHT
        };
        // The header is the bottom of the panel when nothing is shown below it.
        let last = !open && self.repos.error.is_none();
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .child(
                div()
                    .id("copr-header")
                    .debug_selector(|| "copr-header".into())
                    .role(Role::Button)
                    .aria_label("COPR repositories")
                    .aria_expanded(open)
                    .aria_keyshortcuts("C")
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .px(px(18.))
                    .h(px(COLUMNS))
                    .bg(rgb(palette.column_header))
                    .when(last, |header| header.rounded_b(px(RADIUS - 1.)))
                    .text_size(px(12.))
                    .text_color(rgb(palette.header_text))
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .hover(|header| header.text_color(rgb(palette.ink)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(glyph(chevron, 14., palette.header_text))
                            .child(title),
                    )
                    .when(self.repos.busy, |header| header.child("Working…"))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_repos(window, cx))),
            )
            .when_some(self.repos.error.clone(), |section, error| {
                section.child(
                    div()
                        .id("repo-error")
                        .debug_selector(|| "repo-error".into())
                        .when(!open, |banner| banner.rounded_b(px(RADIUS - 1.)))
                        .h(px(WARNING))
                        .flex_shrink_0()
                        .overflow_y_scroll()
                        .bg(rgb(palette.warning_background))
                        .px(px(18.))
                        .py(px(10.))
                        .text_color(rgb(palette.warning_text))
                        .text_size(px(13.))
                        .line_height(px(18.))
                        .child(error),
                )
            })
            .when(open && count == 0, |section| {
                section.child(
                    div()
                        .flex()
                        .items_center()
                        .h(px(ROW))
                        .px(px(18.))
                        .text_size(px(13.))
                        .text_color(rgb(palette.muted))
                        .child(empty),
                )
            })
            .when(open && count > 0, |section| {
                section.child(
                    gpui::uniform_list(
                        "copr",
                        count,
                        cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                            range.filter_map(|index| this.repo_row(index, cx)).collect()
                        }),
                    )
                    .track_scroll(&self.repos.scroll)
                    .with_decoration(ScrollIndicator(palette.scroll_thumb))
                    .h(px(ROW * count.min(VISIBLE) as f32)),
                )
            })
    }

    fn repo_row(&self, index: usize, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let repo = self.repos.list.as_ref()?.get(index)?.clone();
        let palette = self.palette();
        let busy = self.repos.busy;
        let confirming = self.repos.confirm.as_ref() == Some(&repo.id);
        let (status, status_color) = match (confirming, repo.enabled) {
            (true, _) => ("Delete this repository?", palette.warning_text),
            (false, true) => ("Enabled", palette.muted),
            (false, false) => ("Disabled", palette.muted),
        };
        let button = |name: &'static str| {
            div()
                .id((name, index))
                .debug_selector(move || format!("{name}-{index}"))
                .role(Role::Button)
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .h(px(30.))
                .rounded(px(8.))
                .when(busy, |button| button.opacity(0.5))
                .when(!busy, |button| button.cursor_pointer())
        };
        let full_id = repo.id.clone();
        let row = div()
            .id(index)
            .w_full()
            .flex()
            .items_center()
            .h(px(ROW))
            .px(px(18.))
            .gap(px(8.))
            .border_t_1()
            .border_color(rgb(palette.line))
            .child(
                div()
                    .id("name")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .tooltip(move |_, cx| cx.new(|_| Tip(full_id.clone(), palette)).into())
                    .child(
                        div()
                            .truncate()
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(repo.name().to_owned()),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .line_height(px(18.))
                            .text_color(rgb(status_color))
                            .child(status),
                    ),
            );
        if confirming {
            let id = repo.id;
            return Some(
                row.child(
                    button("repo-cancel")
                        .px(px(12.))
                        .text_size(px(13.))
                        .bg(rgb(palette.cancel_button))
                        .child("Cancel")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.repos.confirm = None;
                            cx.notify();
                        })),
                )
                .child(
                    button("repo-confirm")
                        .px(px(12.))
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .bg(rgb(palette.danger))
                        .text_color(rgb(palette.on_danger))
                        .child("Delete")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.change_repo(Verb::Remove, id.clone(), window, cx)
                        })),
                ),
            );
        }
        let verb = if repo.enabled {
            Verb::Disable
        } else {
            Verb::Enable
        };
        let (toggle_id, delete_id) = (repo.id.clone(), repo.id.clone());
        Some(
            row.child(
                button("repo-toggle")
                    .role(Role::Switch)
                    .aria_label(format!("Enable {}", repo.name()))
                    .aria_toggled(if repo.enabled {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .justify_start()
                    .when(repo.enabled, |switch| switch.justify_end())
                    .w(px(44.))
                    .h(px(24.))
                    .px(px(3.))
                    .rounded_full()
                    .bg(rgb(if repo.enabled {
                        palette.switch_on
                    } else {
                        palette.switch_off
                    }))
                    .child(div().size(px(18.)).rounded_full().bg(rgb(if repo.enabled {
                        palette.knob_on
                    } else {
                        palette.knob_off
                    })))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.change_repo(verb, toggle_id.clone(), window, cx)
                    })),
            )
            .child(
                button("repo-delete")
                    .aria_label(format!("Delete {}", repo.name()))
                    .w(px(30.))
                    .hover(|button| button.bg(rgb(palette.control_hover)))
                    .child(glyph(icons::TRASH, 16., palette.icon))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.repos.busy {
                            this.repos.confirm = Some(delete_id.clone());
                            cx.notify();
                        }
                    })),
            ),
        )
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::{copr::Backend, panel::tests::panel_with_events, updates::Updates};
    use gpui::{Modifiers, Size, TestAppContext, VisualTestContext, WindowHandle, point, size};
    use std::sync::{Arc, Mutex};

    /// An in-memory stand-in, so tests never run DNF or polkit.
    #[derive(Default)]
    pub(in crate::panel) struct Fake {
        repos: Mutex<Vec<Repo>>,
        calls: Mutex<Vec<(Verb, String)>>,
        refusal: Option<String>,
    }

    impl Backend for Fake {
        fn list(&self) -> Result<Vec<Repo>, String> {
            Ok(self.repos.lock().unwrap().clone())
        }

        fn apply(&self, verb: Verb, id: &str) -> Result<(), String> {
            self.calls.lock().unwrap().push((verb, id.into()));
            if let Some(reason) = &self.refusal {
                return Err(reason.clone());
            }
            let mut repos = self.repos.lock().unwrap();
            if verb == Verb::Remove {
                repos.retain(|repo| repo.id != id);
            } else if let Some(repo) = repos.iter_mut().find(|repo| repo.id == id) {
                repo.enabled = verb == Verb::Enable;
            }
            Ok(())
        }
    }

    fn fake(count: usize, refusal: Option<&str>) -> Arc<Fake> {
        let repos = (0..count)
            .map(|i| Repo {
                id: format!("copr.fedorainfracloud.org/owner/project-{i}"),
                enabled: true,
            })
            .collect();
        Arc::new(Fake {
            repos: Mutex::new(repos),
            refusal: refusal.map(str::to_owned),
            ..Default::default()
        })
    }

    #[cfg(debug_assertions)]
    /// The next event that changes something, skipping requests to reread the file.
    fn next_change(rx: &async_channel::Receiver<Event>) -> Option<Event> {
        std::iter::from_fn(|| rx.try_recv().ok()).find(|event| *event != Event::ReloadSettings)
    }

    fn id(index: usize) -> String {
        format!("copr.fedorainfracloud.org/owner/project-{index}")
    }

    fn open(
        cx: &mut TestAppContext,
        stays_open: bool,
        backend: Arc<Fake>,
    ) -> (
        WindowHandle<Panel>,
        VisualTestContext,
        async_channel::Receiver<Event>,
    ) {
        let (tx, rx) = async_channel::unbounded();
        let handle = panel_with_events(cx, stays_open, Updates::default(), tx);
        handle
            .update(cx, |panel, _, _| panel.backend = backend)
            .unwrap();
        let cx = VisualTestContext::from_window(handle.into(), cx);
        cx.run_until_parked();
        (handle, cx, rx)
    }

    fn height(cx: &mut VisualTestContext, handle: WindowHandle<Panel>) -> Size<gpui::Pixels> {
        handle
            .update(cx, |_, window, _| window.bounds().size)
            .unwrap()
    }

    #[cfg(debug_assertions)]
    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        // The test window does not report its own `resize` back, as a compositor would.
        let size = cx.update(|window, _| window.bounds().size);
        cx.simulate_resize(size);
        cx.run_until_parked();
        let target = cx.debug_bounds(selector).unwrap().center();
        cx.simulate_click(target, Modifiers::default());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn settings_grow_with_the_repositories_up_to_five_rows(cx: &mut TestAppContext) {
        for (count, expected) in [(0, 280.), (2, 334.), (11, 496.)] {
            let (handle, mut cx, _) = open(cx, true, fake(count, None));
            cx.simulate_keystrokes("ctrl-,");
            cx.run_until_parked();
            assert_eq!(height(&mut cx, handle), size(px(440.), px(expected)));
        }
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn the_switch_disables_and_enables_and_asks_for_a_new_check(cx: &mut TestAppContext) {
        let backend = fake(2, None);
        let (handle, mut cx, rx) = open(cx, true, backend.clone());
        click(&mut cx, "settings");
        for verb in [Verb::Disable, Verb::Enable] {
            click(&mut cx, "repo-toggle-1");
            assert_eq!(backend.calls.lock().unwrap().pop(), Some((verb, id(1))));
            assert_eq!(next_change(&rx), Some(Event::ReposChanged));
            handle
                .update(&mut cx, |panel, _, _| {
                    assert!(!panel.repos.busy);
                    let list = panel.repos.list.as_ref().unwrap();
                    assert_eq!(list[1].enabled, verb == Verb::Enable);
                })
                .unwrap();
        }
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn deleting_needs_confirmation(cx: &mut TestAppContext) {
        let backend = fake(2, None);
        let (handle, mut cx, rx) = open(cx, true, backend.clone());
        click(&mut cx, "settings");

        click(&mut cx, "repo-delete-0");
        click(&mut cx, "repo-cancel-0");
        click(&mut cx, "repo-delete-0");
        // Escape backs out of the question and leaves settings open.
        cx.simulate_keystrokes("enter escape");
        cx.run_until_parked();
        assert!(cx.debug_bounds("repo-confirm-0").is_none());
        assert!(cx.debug_bounds("repo-delete-0").is_some());
        assert!(backend.calls.lock().unwrap().is_empty());
        assert_eq!(
            next_change(&rx),
            None,
            "Enter must not change the theme either"
        );

        click(&mut cx, "repo-delete-0");
        click(&mut cx, "repo-confirm-0");
        assert_eq!(*backend.calls.lock().unwrap(), [(Verb::Remove, id(0))]);
        assert_eq!(next_change(&rx), Some(Event::ReposChanged));
        assert_eq!(height(&mut cx, handle), size(px(440.), px(280.)));
        assert!(cx.debug_bounds("repo-delete-1").is_none());
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn a_refused_change_is_explained_and_triggers_no_check(cx: &mut TestAppContext) {
        let backend = fake(1, Some("Authorization was cancelled."));
        let (handle, mut cx, rx) = open(cx, true, backend);
        click(&mut cx, "settings");
        click(&mut cx, "repo-toggle-0");
        assert_eq!(next_change(&rx), None);
        assert!(cx.debug_bounds("repo-error").is_some());
        assert_eq!(height(&mut cx, handle), size(px(440.), px(338.)));

        // Reopening settings starts clean.
        click(&mut cx, "settings");
        click(&mut cx, "settings");
        assert!(cx.debug_bounds("repo-error").is_none());
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn the_header_collapses_the_list_and_remembers_it(cx: &mut TestAppContext) {
        let backend = fake(2, None);
        let (handle, mut cx, rx) = open(cx, true, backend.clone());
        let (expanded, collapsed) = (size(px(440.), px(334.)), size(px(440.), px(226.)));
        click(&mut cx, "settings");
        assert_eq!(height(&mut cx, handle), expanded);

        // Collapsing also drops a pending delete question.
        click(&mut cx, "repo-delete-0");
        click(&mut cx, "copr-header");
        assert_eq!(height(&mut cx, handle), collapsed);
        assert!(cx.debug_bounds("repo-toggle-0").is_none());

        click(&mut cx, "settings");
        click(&mut cx, "settings");
        assert_eq!(height(&mut cx, handle), collapsed);

        click(&mut cx, "copr-header");
        assert_eq!(height(&mut cx, handle), expanded);
        assert!(cx.debug_bounds("repo-confirm-0").is_none());
        assert!(cx.debug_bounds("repo-delete-0").is_some());
        assert!(backend.calls.lock().unwrap().is_empty());
        assert_eq!(next_change(&rx), None);
    }

    #[gpui::test]
    fn c_collapses_the_list_only_in_settings(cx: &mut TestAppContext) {
        let (handle, mut cx, _rx) = open(cx, true, fake(2, None));
        cx.simulate_keystrokes("c ctrl-,");
        cx.run_until_parked();
        assert_eq!(height(&mut cx, handle), size(px(440.), px(334.)));
        cx.simulate_keystrokes("c");
        cx.run_until_parked();
        assert_eq!(height(&mut cx, handle), size(px(440.), px(226.)));
        cx.simulate_keystrokes("c");
        cx.run_until_parked();
        assert_eq!(height(&mut cx, handle), size(px(440.), px(334.)));
    }

    #[gpui::test]
    fn a_failure_stays_visible_when_the_list_is_collapsed(cx: &mut TestAppContext) {
        let (handle, mut cx, _rx) = open(cx, true, fake(2, Some("Refused.")));
        cx.simulate_keystrokes("ctrl-,");
        cx.run_until_parked();
        handle
            .update(&mut cx, |panel, window, cx| {
                panel.change_repo(Verb::Disable, id(0), window, cx);
                panel.toggle_repos(window, cx);
            })
            .unwrap();
        cx.run_until_parked();
        // The header and the error banner, with no rows.
        assert_eq!(height(&mut cx, handle), size(px(440.), px(284.)));
    }

    #[gpui::test]
    fn a_hover_panel_waits_for_the_change_and_runs_only_one(cx: &mut TestAppContext) {
        let backend = fake(2, None);
        let (handle, mut cx, _rx) = open(cx, false, backend.clone());
        cx.simulate_mouse_move(point(px(92.), px(33.)), None, Modifiers::default());
        cx.simulate_keystrokes("ctrl-,");
        cx.run_until_parked();
        handle
            .update(&mut cx, |panel, window, cx| {
                panel.change_repo(Verb::Disable, id(0), window, cx);
                panel.change_repo(Verb::Disable, id(1), window, cx);
                // The pointer leaves for the password dialog.
                panel.hovered = false;
                assert!(panel.expanded());
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(*backend.calls.lock().unwrap(), [(Verb::Disable, id(0))]);
        handle
            .update(&mut cx, |panel, _, _| {
                assert!(!panel.expanded());
                assert!(!panel.settings_open);
            })
            .unwrap();
    }

    #[gpui::test]
    fn closing_the_panel_releases_the_authorization(cx: &mut TestAppContext) {
        let backend = fake(1, None);
        let (handle, mut cx, _rx) = open(cx, true, backend.clone());
        cx.simulate_keystrokes("ctrl-,");
        cx.run_until_parked();
        assert_eq!(Arc::strong_count(&backend), 2);
        handle
            .update(&mut cx, |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert_eq!(Arc::strong_count(&backend), 1);
    }
}
