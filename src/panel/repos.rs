//! The repository sections of the settings view: COPR, and other third-party ones.

use gpui::{
    Context, FontWeight, Pixels, UniformListScrollHandle, Window, div, prelude::*, px, rgb,
};

use super::{COLUMNS, HEADER, Panel, ROW, SETTING, SETTING_ROWS, ScrollIndicator, Tip, WARNING};
use crate::{
    Event,
    icons::{self, glyph},
    repo::{Entry, Kind, Verb},
};
use gpui::accesskit::{Role, Toggled};

/// The most rows one section shows before it scrolls.
pub(super) const VISIBLE: usize = 5;
/// The rows all sections share, so the panel stays on screen.
const SHARED: usize = 6;
/// The tallest the sections get together. Flatpak has no error banner of its own.
pub(super) const MAX_HEIGHT: f32 = 2. * (COLUMNS + WARNING) + COLUMNS + ROW * SHARED as f32;

/// Takes rows from whichever section has most until they fit. In order: COPR, other
/// repositories, Flatpak.
pub(super) fn share(mut wanted: [usize; 3], room: usize) -> [usize; 3] {
    while wanted.iter().sum::<usize>() > room {
        // The last of equals gives way first.
        let largest = (0..wanted.len())
            .max_by_key(|&i| wanted[i])
            .unwrap_or_default();
        wanted[largest] -= 1;
    }
    wanted
}

/// What differs between the sections.
struct Labels {
    title: &'static str,
    empty: &'static str,
    shortcut: &'static str,
    header: &'static str,
    list: &'static str,
    error: &'static str,
    toggle: &'static str,
    delete: &'static str,
    cancel: &'static str,
    confirm: &'static str,
}

fn labels(kind: Kind) -> &'static Labels {
    match kind {
        Kind::Copr => &Labels {
            title: "COPR repositories",
            empty: "No COPR repositories",
            shortcut: "C",
            header: "copr-header",
            list: "copr",
            error: "repo-error",
            toggle: "repo-toggle",
            delete: "repo-delete",
            cancel: "repo-cancel",
            confirm: "repo-confirm",
        },
        Kind::External => &Labels {
            title: "Other external repositories",
            empty: "No other repositories",
            shortcut: "E",
            header: "external-header",
            list: "external",
            error: "external-error",
            toggle: "external-toggle",
            delete: "external-delete",
            cancel: "external-cancel",
            confirm: "external-confirm",
        },
    }
}

#[derive(Default)]
struct Section {
    /// `None` until the first listing finishes.
    list: Option<Vec<Entry>>,
    error: Option<String>,
    /// Remembered for as long as the panel is open.
    collapsed: bool,
    scroll: UniformListScrollHandle,
}

impl Section {
    /// Rows it would fill with the panel to itself. A message takes one.
    fn wanted(&self, most: usize) -> usize {
        match self.collapsed {
            true => 0,
            false => self.list.as_ref().map_or(0, Vec::len).clamp(1, most),
        }
    }

    fn show(&mut self, listed: Result<Vec<Entry>, String>) {
        match listed {
            Ok(list) => self.list = Some(list),
            Err(error) => self.error = Some(error),
        }
    }
}

#[derive(Default)]
pub(super) struct Repos {
    /// In `Kind::ALL` order.
    sections: [Section; 2],
    /// The section whose change is running, possibly waiting on the password dialog.
    pub busy: Option<Kind>,
    /// The repository whose deletion awaits confirmation.
    pub confirm: Option<(Kind, String)>,
}

impl Repos {
    fn section(&self, kind: Kind) -> &Section {
        &self.sections[kind as usize]
    }

    fn section_mut(&mut self, kind: Kind) -> &mut Section {
        &mut self.sections[kind as usize]
    }
}

impl Panel {
    /// The rows each section shows, which shrink while others need room.
    fn section_rows(&self) -> [usize; 3] {
        // The small panel limits each list, a window only by its height.
        let (most, room) = match self.window_rows {
            Some(rows) => (usize::MAX, rows),
            None => (VISIBLE, SHARED),
        };
        let [copr, external] = Kind::ALL.map(|kind| self.repos.section(kind).wanted(most));
        share([copr, external, self.flatpak.wanted(most)], room)
    }

    fn errors(&self) -> usize {
        Kind::ALL
            .into_iter()
            .filter(|&kind| self.repos.section(kind).error.is_some())
            .count()
    }

    /// How many repository rows a window of this height holds, never fewer than the panel.
    pub(super) fn rows_fitting(&self, height: Pixels) -> usize {
        let fixed = HEADER + SETTING * SETTING_ROWS + COLUMNS * 3. + WARNING * self.errors() as f32;
        (((f32::from(height) - fixed) / ROW).max(0.) as usize).max(SHARED)
    }

    pub(super) fn collapsed(&self) -> [bool; 3] {
        let [copr, external] = Kind::ALL.map(|kind| self.repos.section(kind).collapsed);
        [copr, external, self.flatpak.collapsed]
    }

    pub(super) fn set_collapsed(&mut self, [copr, external, flatpak]: [bool; 3]) {
        self.repos.section_mut(Kind::Copr).collapsed = copr;
        self.repos.section_mut(Kind::External).collapsed = external;
        self.flatpak.collapsed = flatpak;
    }

    pub(super) fn sections_height(&self) -> f32 {
        let errors = self.errors();
        let rows: usize = self.section_rows().iter().sum();
        COLUMNS * 3. + WARNING * errors as f32 + ROW * rows as f32
    }

    pub(super) fn flatpak_rows(&self) -> usize {
        self.section_rows()[2]
    }
}

impl Panel {
    pub(super) fn load_repos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for kind in Kind::ALL {
            if self.repos.busy != Some(kind) {
                self.repos.section_mut(kind).error = None;
            }
            // Separately, so a slow listing does not hold back the other.
            let backend = self.backend.clone();
            cx.spawn_in(window, async move |this, cx| {
                let listed = cx.background_spawn(async move { backend.list(kind) }).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.repos.section_mut(kind).show(listed);
                    this.resize(window, cx);
                });
            })
            .detach();
        }
    }

    pub(super) fn toggle_repos(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let section = self.repos.section_mut(kind);
        section.collapsed = !section.collapsed;
        self.repos.confirm = None;
        self.resize(window, cx);
    }

    /// Runs one change at a time, off the UI thread because it may wait for a password.
    fn change_repo(
        &mut self,
        kind: Kind,
        verb: Verb,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.repos.busy.is_some() || self.updates.installing() {
            return;
        }
        self.repos.busy = Some(kind);
        self.repos.section_mut(kind).error = None;
        self.repos.confirm = None;
        self.resize(window, cx);
        let backend = self.backend.clone();
        let events = self.events.clone();
        // A closed panel's process waits for the change, though not for the listing.
        let running = self.jobs.start();
        cx.spawn_in(window, async move |this, cx| {
            let (changed, listed) = cx
                .background_spawn(async move {
                    let changed = backend.apply(kind, verb, &id);
                    // Sent from here so it still happens if the panel has been closed.
                    if changed.is_ok() {
                        let _ = events.try_send(Event::ReposChanged);
                    }
                    drop(running);
                    (changed, backend.list(kind))
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.repos.busy = None;
                let section = this.repos.section_mut(kind);
                section.show(listed);
                if let Err(error) = changed {
                    section.error = Some(error);
                }
                this.resize(window, cx);
            });
        })
        .detach();
    }

    pub(super) fn repos_view(&self, kind: Kind, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette();
        let labels = labels(kind);
        let section = self.repos.section(kind);
        let count = section.list.as_ref().map_or(0, Vec::len);
        let empty = match (&section.list, &section.error) {
            (Some(_), _) => labels.empty,
            (None, Some(_)) => "Unavailable",
            (None, None) => "Loading…",
        };
        let open = !section.collapsed;
        let title = match &section.list {
            Some(list) => format!("{} ({})", labels.title, list.len()),
            None => labels.title.into(),
        };
        let chevron = if open {
            icons::CHEVRON_DOWN
        } else {
            icons::CHEVRON_RIGHT
        };
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .child(
                div()
                    .id(labels.header)
                    .debug_selector(|| labels.header.into())
                    .role(Role::Button)
                    .aria_label(labels.title)
                    .aria_expanded(open)
                    .aria_keyshortcuts(labels.shortcut)
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .px(px(18.))
                    .h(px(COLUMNS))
                    .bg(rgb(palette.column_header))
                    // Keeps the two headers apart when the first is collapsed.
                    .border_t_1()
                    .border_color(rgb(palette.line))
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
                    .when(self.repos.busy == Some(kind), |header| {
                        header.child("Working…")
                    })
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.toggle_repos(kind, window, cx)),
                    ),
            )
            .when_some(section.error.clone(), |view, error| {
                view.child(
                    div()
                        .id(labels.error)
                        .debug_selector(|| labels.error.into())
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
            .when(open && count == 0, |view| {
                view.child(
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
            .when(open && count > 0, |view| {
                view.child(
                    gpui::uniform_list(
                        labels.list,
                        count,
                        cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                            range
                                .filter_map(|index| this.repo_row(kind, index, cx))
                                .collect()
                        }),
                    )
                    .track_scroll(&section.scroll)
                    .with_decoration(ScrollIndicator(palette.scroll_thumb))
                    .h(px(ROW * self.section_rows()[kind as usize] as f32)),
                )
            })
    }

    fn repo_row(
        &self,
        kind: Kind,
        index: usize,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let labels = labels(kind);
        let repo = self.repos.section(kind).list.as_ref()?.get(index)?.clone();
        let palette = self.palette();
        let busy = self.repos.busy.is_some() || self.updates.installing();
        let confirming = self
            .repos
            .confirm
            .as_ref()
            .is_some_and(|(asked, id)| *asked == kind && *id == repo.id);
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
        let detail = repo.detail.clone();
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
                    .tooltip(move |_, cx| cx.new(|_| Tip(detail.clone(), palette)).into())
                    .child(
                        div()
                            .truncate()
                            .text_size(px(14.))
                            .line_height(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(repo.name.clone()),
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
                    button(labels.cancel)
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
                    button(labels.confirm)
                        .px(px(12.))
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .bg(rgb(palette.danger))
                        .text_color(rgb(palette.on_danger))
                        .child("Delete")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.change_repo(kind, Verb::Remove, id.clone(), window, cx)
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
        let toggle = button(labels.toggle)
            .role(Role::Switch)
            .aria_label(format!("Enable {}", repo.name))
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
                this.change_repo(kind, verb, toggle_id.clone(), window, cx)
            }));
        if !repo.removable {
            // Keeps the switches in one column.
            return Some(row.child(toggle).child(div().w(px(30.)).flex_shrink_0()));
        }
        Some(
            row.child(toggle).child(
                button(labels.delete)
                    .aria_label(format!("Delete {}", repo.name))
                    .w(px(30.))
                    .hover(|button| button.bg(rgb(palette.control_hover)))
                    .child(glyph(icons::TRASH, 16., palette.icon))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.repos.busy.is_none() {
                            this.repos.confirm = Some((kind, delete_id.clone()));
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
    use crate::{
        flatpak::Remote,
        panel::tests::panel_with_events,
        repo::{Backend, Entry, Kind, Verb},
        updates::Updates,
    };
    use gpui::{Modifiers, Size, TestAppContext, VisualTestContext, WindowHandle, point, size};
    use std::sync::{Arc, Mutex};

    /// An in-memory stand-in, so tests never run DNF or polkit.
    #[derive(Default)]
    pub(in crate::panel) struct Fake {
        /// In `Kind::ALL` order.
        pub repos: Mutex<[Vec<Entry>; 2]>,
        pub calls: Mutex<Vec<(Kind, Verb, String)>>,
        pub refusal: Option<String>,
        pub remotes: Vec<Remote>,
        pub remote_listings: Mutex<usize>,
        /// What an installation asked for. `refusal` also refuses authorization.
        pub installs: Mutex<Vec<&'static str>>,
    }

    impl Backend for Fake {
        fn list(&self, kind: Kind) -> Result<Vec<Entry>, String> {
            Ok(self.repos.lock().unwrap()[kind as usize].clone())
        }

        fn apply(&self, kind: Kind, verb: Verb, id: &str) -> Result<(), String> {
            self.calls.lock().unwrap().push((kind, verb, id.into()));
            if let Some(reason) = &self.refusal {
                return Err(reason.clone());
            }
            let repos = &mut self.repos.lock().unwrap()[kind as usize];
            if verb == Verb::Remove {
                repos.retain(|repo| repo.id != id);
            } else if let Some(repo) = repos.iter_mut().find(|repo| repo.id == id) {
                repo.enabled = verb == Verb::Enable;
            }
            Ok(())
        }

        fn remotes(&self) -> Result<Vec<Remote>, String> {
            *self.remote_listings.lock().unwrap() += 1;
            Ok(self.remotes.clone())
        }

        fn authorize(&self) -> Result<(), String> {
            self.installs.lock().unwrap().push("authorize");
            self.refusal.clone().map_or(Ok(()), Err)
        }

        fn upgrade(&self, _: &mut dyn FnMut(&str)) -> Result<(), String> {
            self.installs.lock().unwrap().push("upgrade");
            Ok(())
        }

        fn update_flatpaks(&self, _: &mut dyn FnMut(&str)) -> Result<(), String> {
            self.installs.lock().unwrap().push("flatpak");
            Ok(())
        }
    }

    fn entries(count: usize) -> Vec<Entry> {
        (0..count)
            .map(|i| Entry {
                id: id(i),
                name: format!("owner/project-{i}"),
                detail: id(i),
                enabled: true,
                removable: true,
            })
            .collect()
    }

    fn fake(count: usize, refusal: Option<&str>) -> Arc<Fake> {
        Arc::new(Fake {
            repos: Mutex::new([entries(count), Vec::new()]),
            refusal: refusal.map(str::to_owned),
            ..Default::default()
        })
    }

    /// Both sections filled. The first external repository comes from a package.
    fn both(copr: usize, external: usize) -> Arc<Fake> {
        let backend = fake(copr, None);
        let mut others = entries(external);
        if let Some(first) = others.first_mut() {
            first.removable = false;
        }
        backend.repos.lock().unwrap()[1] = others;
        backend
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
        for (count, expected) in [(0, 456.), (2, 510.), (11, 672.)] {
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
            assert_eq!(
                backend.calls.lock().unwrap().pop(),
                Some((Kind::Copr, verb, id(1)))
            );
            assert_eq!(next_change(&rx), Some(Event::ReposChanged));
            handle
                .update(&mut cx, |panel, _, _| {
                    assert!(panel.repos.busy.is_none());
                    let list = panel.repos.sections[0].list.as_ref().unwrap();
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
        assert_eq!(
            *backend.calls.lock().unwrap(),
            [(Kind::Copr, Verb::Remove, id(0))]
        );
        assert_eq!(next_change(&rx), Some(Event::ReposChanged));
        assert_eq!(height(&mut cx, handle), size(px(440.), px(456.)));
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
        assert_eq!(height(&mut cx, handle), size(px(440.), px(514.)));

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
        let (expanded, collapsed) = (size(px(440.), px(510.)), size(px(440.), px(402.)));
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
        assert_eq!(height(&mut cx, handle), size(px(440.), px(510.)));
        cx.simulate_keystrokes("c");
        cx.run_until_parked();
        assert_eq!(height(&mut cx, handle), size(px(440.), px(402.)));
        cx.simulate_keystrokes("c");
        cx.run_until_parked();
        assert_eq!(height(&mut cx, handle), size(px(440.), px(510.)));
    }

    #[gpui::test]
    fn a_failure_stays_visible_when_the_list_is_collapsed(cx: &mut TestAppContext) {
        let (handle, mut cx, _rx) = open(cx, true, fake(2, Some("Refused.")));
        cx.simulate_keystrokes("ctrl-,");
        cx.run_until_parked();
        handle
            .update(&mut cx, |panel, window, cx| {
                panel.change_repo(Kind::Copr, Verb::Disable, id(0), window, cx);
                panel.toggle_repos(Kind::Copr, window, cx);
            })
            .unwrap();
        cx.run_until_parked();
        // The header and the error banner, with no rows.
        assert_eq!(height(&mut cx, handle), size(px(440.), px(460.)));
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
                panel.change_repo(Kind::Copr, Verb::Disable, id(0), window, cx);
                panel.change_repo(Kind::Copr, Verb::Disable, id(1), window, cx);
                // The pointer leaves for the password dialog.
                panel.hovered = false;
                assert!(panel.expanded());
                assert!(panel.jobs.running());
            })
            .unwrap();
        cx.run_until_parked();
        handle
            .update(&mut cx, |panel, _, _| assert!(!panel.jobs.running()))
            .unwrap();
        assert_eq!(
            *backend.calls.lock().unwrap(),
            [(Kind::Copr, Verb::Disable, id(0))]
        );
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

    #[gpui::test]
    fn the_two_sections_share_the_room(cx: &mut TestAppContext) {
        // Settings rows, two headers and the rows shown.
        for (copr, external, rows) in [
            (11, 7, 3 + 3),
            (11, 2, 4 + 2),
            (2, 11, 2 + 4),
            (0, 11, 1 + 5),
            (2, 2, 2 + 2),
        ] {
            let (handle, mut cx, _rx) = open(cx, true, both(copr, external));
            cx.simulate_keystrokes("ctrl-,");
            cx.run_until_parked();
            let expected = 348. + 54. * rows as f32;
            assert_eq!(
                height(&mut cx, handle),
                size(px(440.), px(expected)),
                "{copr} and {external}"
            );
            // A collapsed section gives its room to the other.
            cx.simulate_keystrokes("c");
            cx.run_until_parked();
            let expected = 348. + 54. * external.clamp(1, 5) as f32;
            assert_eq!(height(&mut cx, handle), size(px(440.), px(expected)));
        }
    }

    #[gpui::test]
    fn e_collapses_the_external_section(cx: &mut TestAppContext) {
        let (handle, mut cx, _rx) = open(cx, true, both(2, 2));
        cx.simulate_keystrokes("ctrl-, e");
        cx.run_until_parked();
        assert_eq!(height(&mut cx, handle), size(px(440.), px(456.)));
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn external_repositories_are_switched_and_deleted_on_their_own(cx: &mut TestAppContext) {
        let backend = both(2, 2);
        let (_handle, mut cx, rx) = open(cx, true, backend.clone());
        click(&mut cx, "settings");
        // A packaged repository can be switched off but not deleted.
        assert!(cx.debug_bounds("external-delete-0").is_none());
        click(&mut cx, "external-toggle-0");
        assert_eq!(next_change(&rx), Some(Event::ReposChanged));

        // Both lists use the same IDs here, so only the right row may ask.
        click(&mut cx, "external-delete-1");
        assert!(cx.debug_bounds("external-confirm-1").is_some());
        assert!(cx.debug_bounds("repo-confirm-1").is_none());
        click(&mut cx, "external-confirm-1");
        assert_eq!(
            *backend.calls.lock().unwrap(),
            [
                (Kind::External, Verb::Disable, id(0)),
                (Kind::External, Verb::Remove, id(1)),
            ]
        );
        assert!(cx.debug_bounds("external-toggle-1").is_none());
        assert!(cx.debug_bounds("repo-toggle-1").is_some());

        click(&mut cx, "external-header");
        assert!(cx.debug_bounds("external-toggle-0").is_none());
        assert!(cx.debug_bounds("repo-toggle-0").is_some());
    }

    #[gpui::test]
    fn a_window_shows_as_many_rows_as_it_has_room_for(cx: &mut TestAppContext) {
        let (handle, mut cx, _rx) = open(cx, true, both(11, 7));
        cx.simulate_keystrokes("ctrl-,");
        cx.run_until_parked();
        handle
            .update(&mut cx, |panel, _, _| {
                assert_eq!(panel.section_rows(), [3, 3, 0]);
                panel.window_rows = Some(panel.rows_fitting(gpui::px(1400.)));
                assert_eq!(panel.section_rows(), [11, 7, 0]);
                panel.window_rows = Some(panel.rows_fitting(gpui::px(800.)));
                assert_eq!(panel.section_rows(), [4, 4, 0]);
                // A short window scrolls instead of showing less than the panel does.
                assert_eq!(panel.rows_fitting(gpui::px(300.)), 6);
            })
            .unwrap();
    }
}
