//! The Flatpak section of the settings view: the switch for update checks and the remotes.

use gpui::{Context, FontWeight, UniformListScrollHandle, Window, div, prelude::*, px, rgb};

use super::{COLUMNS, Panel, RADIUS, ROW, ScrollIndicator, Tip};
use crate::{
    flatpak::Remote,
    icons::{self, glyph},
    settings::Change,
};
use gpui::accesskit::{Role, Toggled};

pub(super) struct Section {
    /// `None` until a listing finishes.
    remotes: Option<Result<Vec<Remote>, String>>,
    /// Starts collapsed, so Flatpak is not run for someone who never opens it.
    pub collapsed: bool,
    scroll: UniformListScrollHandle,
}

impl Default for Section {
    fn default() -> Self {
        Self {
            remotes: None,
            collapsed: true,
            scroll: Default::default(),
        }
    }
}

impl Section {
    fn count(&self) -> usize {
        match &self.remotes {
            Some(Ok(remotes)) => remotes.len(),
            _ => 0,
        }
    }

    /// Rows it would fill with the panel to itself. A message takes one.
    pub fn wanted(&self, most: usize) -> usize {
        match self.collapsed {
            true => 0,
            false => self.count().clamp(1, most),
        }
    }
}

impl Panel {
    /// Lists the remotes, only while the section is open.
    pub(super) fn load_remotes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.flatpak.collapsed {
            return;
        }
        let backend = self.backend.clone();
        cx.spawn_in(window, async move |this, cx| {
            let listed = cx.background_spawn(async move { backend.remotes() }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.flatpak.remotes = Some(listed);
                this.resize(window, cx);
            });
        })
        .detach();
    }

    pub(super) fn toggle_remotes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flatpak.collapsed = !self.flatpak.collapsed;
        self.repos.confirm = None;
        self.load_remotes(window, cx);
        self.resize(window, cx);
    }

    pub(super) fn flatpak_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette();
        let section = &self.flatpak;
        let open = !section.collapsed;
        let on = self.settings.flatpak;
        let count = section.count();
        let message = match &section.remotes {
            None => "Loading…".to_owned(),
            Some(Ok(_)) => "No Flatpak remotes".to_owned(),
            Some(Err(error)) => error.clone(),
        };
        let title = match &section.remotes {
            Some(Ok(remotes)) => format!("Flatpak remotes ({})", remotes.len()),
            _ => "Flatpak remotes".to_owned(),
        };
        let chevron = if open {
            icons::CHEVRON_DOWN
        } else {
            icons::CHEVRON_RIGHT
        };
        let switch = div()
            .id("flatpak-toggle")
            .debug_selector(|| "flatpak-toggle".into())
            .role(Role::Switch)
            .aria_label("Check for Flatpak updates")
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .flex()
            .flex_shrink_0()
            .items_center()
            .when(on, |switch| switch.justify_end())
            .w(px(44.))
            .h(px(24.))
            .px(px(3.))
            .rounded_full()
            .cursor_pointer()
            .bg(rgb(if on {
                palette.switch_on
            } else {
                palette.switch_off
            }))
            .child(div().size(px(18.)).rounded_full().bg(rgb(if on {
                palette.knob_on
            } else {
                palette.knob_off
            })))
            .on_click(cx.listener(move |this, _, _, cx| {
                // The header behind it would expand or collapse the list.
                cx.stop_propagation();
                this.choose(Change::Flatpak(!on), cx);
            }));
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .child(
                div()
                    .id("flatpak-header")
                    .debug_selector(|| "flatpak-header".into())
                    .role(Role::Button)
                    .aria_label("Flatpak remotes")
                    .aria_expanded(open)
                    .aria_keyshortcuts("F")
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .px(px(18.))
                    .h(px(COLUMNS))
                    .bg(rgb(palette.column_header))
                    .border_t_1()
                    .border_color(rgb(palette.line))
                    // The last section reaches the panel's rounded corners.
                    .when(!open && !self.is_window(), |header| {
                        header.rounded_b(px(RADIUS - 1.))
                    })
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
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child("Check for updates")
                            .child(switch),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_remotes(window, cx))),
            )
            .when(open && count == 0, |view| {
                view.child(
                    div()
                        .flex()
                        .items_center()
                        .h(px(ROW))
                        .px(px(18.))
                        .text_size(px(13.))
                        .text_color(rgb(palette.muted))
                        .child(div().truncate().child(message)),
                )
            })
            .when(open && count > 0, |view| {
                view.child(
                    gpui::uniform_list(
                        "flatpak",
                        count,
                        cx.processor(|this, range: std::ops::Range<usize>, _, _| {
                            range.filter_map(|index| this.remote_row(index)).collect()
                        }),
                    )
                    .track_scroll(&section.scroll)
                    .with_decoration(ScrollIndicator(palette.scroll_thumb))
                    .h(px(ROW * self.flatpak_rows() as f32)),
                )
            })
    }

    fn remote_row(&self, index: usize) -> Option<impl IntoElement + use<>> {
        let Some(Ok(remotes)) = &self.flatpak.remotes else {
            return None;
        };
        let remote = remotes.get(index)?;
        let palette = self.palette();
        let title = if remote.title.is_empty() {
            &remote.name
        } else {
            &remote.title
        };
        let scope = if remote.user { "User" } else { "System" };
        let detail = format!("{}\n{}", remote.name, remote.url);
        Some(
            div()
                .id(index)
                .debug_selector(|| format!("remote-{index}"))
                .w_full()
                .flex()
                .flex_col()
                .justify_center()
                .h(px(ROW))
                .px(px(18.))
                .border_t_1()
                .border_color(rgb(palette.line))
                .tooltip(move |_, cx| cx.new(|_| Tip(detail.clone(), palette)).into())
                .child(
                    div()
                        .truncate()
                        .text_size(px(14.))
                        .line_height(px(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(rgb(palette.muted))
                        .child(format!("{scope}  ·  {}", remote.url)),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Event,
        panel::{repos::tests::Fake, tests::panel_with_events},
        updates::Updates,
    };
    use gpui::{Modifiers, Pixels, Size, TestAppContext, VisualTestContext, WindowHandle, size};
    use std::sync::Arc;

    fn remotes(count: usize) -> Arc<Fake> {
        Arc::new(Fake {
            remotes: (0..count)
                .map(|i| Remote {
                    name: format!("remote-{i}"),
                    title: String::new(),
                    url: "https://example.com/repo/".into(),
                    user: i % 2 == 1,
                })
                .collect(),
            ..Default::default()
        })
    }

    fn open(
        cx: &mut TestAppContext,
        backend: Arc<Fake>,
    ) -> (
        WindowHandle<Panel>,
        VisualTestContext,
        async_channel::Receiver<Event>,
    ) {
        let (tx, rx) = async_channel::unbounded();
        let handle = panel_with_events(cx, true, Updates::default(), tx);
        handle
            .update(cx, |panel, _, _| panel.backend = backend)
            .unwrap();
        let cx = VisualTestContext::from_window(handle.into(), cx);
        cx.run_until_parked();
        (handle, cx, rx)
    }

    fn height(cx: &mut VisualTestContext, handle: WindowHandle<Panel>) -> Size<Pixels> {
        handle
            .update(cx, |_, window, _| window.bounds().size)
            .unwrap()
    }

    fn listings(backend: &Fake) -> usize {
        *backend.remote_listings.lock().unwrap()
    }

    #[gpui::test]
    fn remotes_are_listed_only_once_the_section_is_opened(cx: &mut TestAppContext) {
        let backend = remotes(2);
        let (handle, mut cx, _rx) = open(cx, backend.clone());
        cx.simulate_keystrokes("f ctrl-,");
        cx.run_until_parked();
        assert_eq!(listings(&backend), 0);
        assert_eq!(height(&mut cx, handle), size(px(440.), px(456.)));

        cx.simulate_keystrokes("f");
        cx.run_until_parked();
        assert_eq!(listings(&backend), 1);
        assert_eq!(height(&mut cx, handle), size(px(440.), px(564.)));

        cx.simulate_keystrokes("f");
        cx.run_until_parked();
        assert_eq!(height(&mut cx, handle), size(px(440.), px(456.)));
    }

    #[test]
    fn three_sections_share_six_rows() {
        use super::super::repos::share;
        assert_eq!(share([5, 5, 5], 6), [2, 2, 2]);
        assert_eq!(share([5, 5, 0], 6), [3, 3, 0]);
        assert_eq!(share([5, 2, 0], 6), [4, 2, 0]);
        assert_eq!(share([1, 5, 0], 6), [1, 5, 0]);
        assert_eq!(share([1, 1, 4], 6), [1, 1, 4]);
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn the_switch_saves_the_choice_without_opening_the_list(cx: &mut TestAppContext) {
        use crate::settings::Change;
        let backend = remotes(1);
        let (handle, mut cx, rx) = open(cx, backend.clone());
        cx.simulate_keystrokes("ctrl-,");
        cx.run_until_parked();
        for on in [false, true] {
            let size = cx.update(|window, _| window.bounds().size);
            cx.simulate_resize(size);
            cx.run_until_parked();
            let target = cx.debug_bounds("flatpak-toggle").unwrap().center();
            cx.simulate_click(target, Modifiers::default());
            cx.run_until_parked();
            let saved = std::iter::from_fn(|| rx.try_recv().ok())
                .find(|event| *event != Event::ReloadSettings);
            assert_eq!(saved, Some(Event::Save(Change::Flatpak(on))));
            handle
                .update(&mut cx, |panel, _, _| {
                    assert_eq!(panel.settings.flatpak, on);
                    assert!(panel.flatpak.collapsed);
                })
                .unwrap();
        }
        assert_eq!(listings(&backend), 0);
    }
}
