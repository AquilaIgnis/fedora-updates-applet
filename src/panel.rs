use async_channel::Sender;
use gpui::{
    AsyncApp, Bounds, CursorStyle, FocusHandle, FontWeight, HoverListenerMode, KeyDownEvent,
    MouseButton, Pixels, ScrollStrategy, Size, UniformListScrollHandle, Window, WindowBounds,
    WindowDecorations, WindowHandle, WindowKind, WindowOptions,
    accesskit::Role,
    div,
    layer_shell::{
        Anchor, KeyboardInteractivity, Layer, LayerShellNotSupportedError, LayerShellOptions,
    },
    prelude::*,
    px, rgb, size, uniform_list,
};

use crate::{
    Event,
    dnf::{Package, repo_label},
    icons::{self, glyph},
    updates::{Phase, Updates},
};

const WIDTH: f32 = 440.;
const HEADER: f32 = 76.;
const FOOTER: f32 = 58.;
const COLUMNS: f32 = 32.;
const ROW: f32 = 54.;
const WARNING: f32 = 58.;
const VISIBLE_ROWS: usize = 6;
const MAX_HEIGHT: f32 = HEADER + 2. + COLUMNS + ROW * VISIBLE_ROWS as f32 + WARNING + FOOTER;
const INK: u32 = 0x192338;
const MUTED: u32 = 0x596980;
const LINE: u32 = 0xe0e6ef;
const BLUE: u32 = 0x265ad7;

fn panel_size(updates: &Updates, expanded: bool) -> Size<Pixels> {
    let mut height = HEADER + 2.;
    if expanded {
        height += FOOTER;
        if !updates.packages.is_empty() {
            height += COLUMNS + ROW * updates.packages.len().min(VISIBLE_ROWS) as f32;
        }
        if updates.warning.is_some() {
            height += WARNING;
        }
    }
    size(px(WIDTH), px(height))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Placement {
    TopRight,
    Dialog,
}

impl Placement {
    fn preferred(compositor: &str) -> Self {
        match compositor {
            "Wayland" => Self::TopRight,
            _ => Self::Dialog,
        }
    }

    fn options(self, pinned: bool, updates: &Updates, cx: &gpui::App) -> WindowOptions {
        let (kind, bounds) = match self {
            // A parentless GPUI floating window is still a tileable Wayland toplevel.
            Self::TopRight => (
                WindowKind::LayerShell(LayerShellOptions {
                    namespace: env!("CARGO_PKG_NAME").into(),
                    layer: Layer::Top,
                    anchor: Anchor::TOP | Anchor::RIGHT,
                    margin: Some((px(12.), px(12.), px(0.), px(0.))),
                    exclusive_zone: Some(px(0.)),
                    keyboard_interactivity: KeyboardInteractivity::OnDemand,
                    ..Default::default()
                }),
                Bounds::new(Default::default(), panel_size(updates, pinned)),
            ),
            // Leave room to expand downwards after the compositor places the dialog.
            Self::Dialog => (
                WindowKind::Dialog,
                Bounds::centered(None, size(px(WIDTH), px(MAX_HEIGHT)), cx),
            ),
        };
        WindowOptions {
            kind,
            app_id: Some(env!("CARGO_PKG_NAME").into()),
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_decorations: Some(WindowDecorations::Client),
            titlebar: None,
            window_background: gpui::WindowBackgroundAppearance::Transparent,
            focus: pinned,
            is_movable: self == Self::Dialog,
            is_resizable: false,
            ..Default::default()
        }
    }
}

pub async fn open(
    pinned: bool,
    events: Sender<Event>,
    updates: Updates,
    cx: &AsyncApp,
) -> gpui::Result<WindowHandle<Panel>> {
    let open_at = |placement: Placement| {
        let options = cx.update(|cx| placement.options(pinned, &updates, cx));
        let events = events.clone();
        let updates = updates.clone();
        cx.open_window(options, move |window, cx| {
            cx.new(|cx| Panel::new(placement, pinned, events, updates, window, cx))
        })
    };
    let placement = cx.update(|cx| Placement::preferred(cx.compositor_name()));
    match open_at(placement).await {
        Err(error) if error.is::<LayerShellNotSupportedError>() => open_at(Placement::Dialog).await,
        result => result,
    }
}

pub struct Panel {
    updates: Updates,
    events: Sender<Event>,
    placement: Placement,
    pinned: bool,
    hovered: bool,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
}

impl Panel {
    fn new(
        placement: Placement,
        pinned: bool,
        events: Sender<Event>,
        updates: Updates,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        window.set_window_title("Fedora Updates");
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        if placement == Placement::Dialog {
            cx.on_next_frame(window, Self::resize);
        }
        Self {
            updates,
            events,
            placement,
            pinned,
            hovered: false,
            focus,
            scroll: UniformListScrollHandle::new(),
        }
    }

    fn expanded(&self) -> bool {
        self.pinned || self.hovered
    }

    fn resize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.placement == Placement::Dialog {
            let desired = panel_size(&self.updates, self.expanded());
            if window.bounds().size != desired {
                window.resize(desired);
            }
        }
        cx.notify();
    }

    pub fn set_updates(&mut self, updates: Updates, window: &mut Window, cx: &mut Context<Self>) {
        if self.updates.packages != updates.packages {
            self.scroll.scroll_to_item_strict(0, ScrollStrategy::Top);
        }
        self.updates = updates;
        self.resize(window, cx);
    }

    pub fn pin(&mut self, pinned: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.pinned = pinned;
        self.resize(window, cx);
    }

    fn refresh(&self) {
        if !self.updates.checking() {
            let _ = self.events.try_send(Event::Check { refresh: true });
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => window.remove_window(),
            "enter" if !event.is_held => self.pin(!self.pinned, window, cx),
            "r" if event.keystroke.modifiers.control => self.refresh(),
            "down" | "up" | "pagedown" | "pageup" if !self.updates.packages.is_empty() => {
                let top = (-self.scroll.0.borrow().base_handle.offset().y / px(ROW)) as usize;
                let last = self.updates.packages.len() - 1;
                let next = match event.keystroke.key.as_str() {
                    "up" => top.saturating_sub(1),
                    "pageup" => top.saturating_sub(VISIBLE_ROWS),
                    "down" => top + 1,
                    _ => top + VISIBLE_ROWS,
                };
                self.scroll
                    .scroll_to_item_strict(next.min(last), ScrollStrategy::Top);
                self.pin(true, window, cx);
            }
            _ => {}
        }
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (path, color) = icons::status(&self.updates);
        let pin_label = if self.pinned {
            "Unpin list"
        } else {
            "Pin list"
        };
        div()
            .flex()
            .items_center()
            .h(px(HEADER))
            .flex_shrink_0()
            .pl(px(18.))
            .pr(px(12.))
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .items_center()
                    .gap(px(13.))
                    .when(self.placement == Placement::Dialog, |header| {
                        header
                            .cursor(CursorStyle::OpenHand)
                            .on_mouse_down(MouseButton::Left, |_, window, _| {
                                window.start_window_move()
                            })
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(42.))
                            .rounded(px(12.))
                            .bg(rgb(color))
                            .child(if self.updates.checking() {
                                icons::spinner(24., 0xffffff)
                            } else {
                                glyph(path, 24., 0xffffff)
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(17.))
                                    .line_height(px(23.))
                                    .font_weight(FontWeight::BOLD)
                                    .child("Fedora Updates"),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .line_height(px(19.))
                                    .text_color(rgb(color))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(self.updates.summary()),
                            ),
                    ),
            )
            .child(
                div()
                    .id("pin")
                    .debug_selector(|| "pin".into())
                    .role(Role::Button)
                    .aria_label(pin_label)
                    .aria_keyshortcuts("Enter")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(32.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .when(self.pinned, |button| button.bg(rgb(0xe6efff)))
                    .hover(|button| button.bg(rgb(0xdbe8ff)))
                    .tooltip(move |_, cx| cx.new(|_| Tip(format!("{pin_label}  ·  Enter"))).into())
                    .child(glyph(
                        icons::PIN,
                        18.,
                        if self.pinned { BLUE } else { MUTED },
                    ))
                    .on_click(
                        cx.listener(|this, _, window, cx| this.pin(!this.pinned, window, cx)),
                    ),
            )
            .child(
                div()
                    .id("close")
                    .role(Role::Button)
                    .aria_label("Close")
                    .aria_keyshortcuts("Escape")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(32.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(|button| button.bg(rgb(0xeef1f6)))
                    .child(glyph(icons::CLOSE, 17., MUTED))
                    .on_click(|_, window, _| window.remove_window()),
            )
    }

    fn footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let checked = match &self.updates.last_checked {
            Some(time) => format!("Last checked at {time}"),
            None => "DNF repositories".into(),
        };
        div()
            .flex()
            .flex_shrink_0()
            .h(px(FOOTER))
            .items_center()
            .justify_between()
            .px(px(18.))
            .border_t_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .text_color(rgb(MUTED))
                    .text_size(px(12.))
                    .child(glyph(icons::CLOCK, 15., MUTED))
                    .child(checked),
            )
            .child(
                div()
                    .id("refresh")
                    .debug_selector(|| "refresh".into())
                    .role(Role::Button)
                    .aria_label("Refresh")
                    .aria_keyshortcuts("Control+R")
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(7.))
                    .h(px(32.))
                    .px(px(13.))
                    .rounded(px(8.))
                    .bg(rgb(BLUE))
                    .text_color(rgb(0xffffff))
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(self.updates.checking(), |button| button.opacity(0.6))
                    .when(!self.updates.checking(), |button| {
                        button
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(0x1c48ad)))
                            .on_click(cx.listener(|this, _, _, _| this.refresh()))
                    })
                    .child(glyph(icons::REFRESH, 16., 0xffffff))
                    .child("Refresh"),
            )
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let desired = panel_size(&self.updates, self.expanded());
        // A Wayland configure can arrive after hover or package state has changed.
        // Commit the configured frame before requesting the current content size.
        if self.placement == Placement::TopRight && window.bounds().size != desired {
            window.defer(cx, move |window, _| window.resize(desired));
        }
        div()
            .id("panel")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .max_h(desired.height)
            .rounded(px(13.))
            .font_family("Noto Sans")
            .overflow_hidden()
            .bg(rgb(0xffffff))
            .text_color(rgb(INK))
            .border_1()
            .border_color(rgb(0xc4cedc))
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                this.hovered = *hovered;
                if !this.pinned {
                    this.resize(window, cx);
                }
            }))
            .on_key_down(cx.listener(Self::key_down))
            .child(self.header(cx))
            .when(self.expanded(), |panel| {
                panel
                    .when_some(self.updates.warning.as_deref(), |panel, error| {
                        panel.child(
                            div()
                                .id("warning")
                                .h(px(WARNING))
                                .flex_shrink_0()
                                .overflow_y_scroll()
                                .bg(rgb(0xfff2eb))
                                .px(px(18.))
                                .py(px(10.))
                                .text_color(rgb(0x963720))
                                .text_size(px(13.))
                                .line_height(px(18.))
                                .child(error.to_owned()),
                        )
                    })
                    .when(!self.updates.packages.is_empty(), |panel| {
                        let packages = self.updates.packages.clone();
                        let label = if matches!(self.updates.phase, Phase::Failed | Phase::Checking)
                        {
                            "Previous results"
                        } else {
                            "Package"
                        };
                        panel
                            .child(
                                div()
                                    .flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .justify_between()
                                    .px(px(18.))
                                    .h(px(COLUMNS))
                                    .bg(rgb(0xf1f5fb))
                                    .text_size(px(12.))
                                    .text_color(rgb(MUTED))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(label)
                                    .child("New version"),
                            )
                            .child(
                                uniform_list("packages", packages.len(), move |range, _, _| {
                                    range.map(|i| package_row(i, &packages[i])).collect()
                                })
                                .track_scroll(&self.scroll)
                                .with_decoration(ScrollIndicator)
                                .flex_1(),
                            )
                    })
                    .child(self.footer(cx))
            })
    }
}

struct ScrollIndicator;

impl gpui::UniformListDecoration for ScrollIndicator {
    fn compute(
        &self,
        _: std::ops::Range<usize>,
        bounds: Bounds<Pixels>,
        offset: gpui::Point<Pixels>,
        row: Pixels,
        count: usize,
        _: &mut Window,
        _: &mut gpui::App,
    ) -> gpui::AnyElement {
        let view = bounds.size.height;
        let total = row * count as f32;
        if total <= view {
            return div().into_any_element();
        }
        let thumb = (view * (view / total)).max(px(18.)).min(view);
        let progress = -offset.y / (total - view);
        div()
            .size_full()
            .child(
                div()
                    .absolute()
                    .right(px(4.))
                    .w(px(4.))
                    .rounded_full()
                    .debug_selector(|| "scroll-indicator".into())
                    .top(-offset.y + (view - thumb) * progress)
                    .h(thumb)
                    .bg(rgb(0xb3c2d9)),
            )
            .into_any_element()
    }
}

fn package_row(index: usize, pkg: &Package) -> impl IntoElement + use<> {
    let detail = format!("{}.{}\n{}\n{}", pkg.name, pkg.arch, pkg.version, pkg.repo);
    div()
        .id(index)
        .w_full()
        .debug_selector(|| format!("row-{index}"))
        .flex()
        .items_center()
        .h(px(ROW))
        .px(px(18.))
        .gap(px(11.))
        .when(index > 0, |row| row.border_t_1().border_color(rgb(LINE)))
        .hover(|row| row.bg(rgb(0xf3f7ff)))
        .tooltip(move |_, cx| cx.new(|_| Tip(detail.clone())).into())
        .child(glyph(icons::BOX, 18., 0x7586a1).flex_shrink_0())
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_size(px(14.))
                        .line_height(px(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(pkg.name.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(rgb(MUTED))
                        .child(format!("{}  ·  {}", pkg.arch, repo_label(&pkg.repo))),
                ),
        )
        .child(
            div()
                .max_w(px(175.))
                .debug_selector(|| format!("version-{index}"))
                .truncate()
                .text_size(px(13.))
                .text_color(rgb(0x344b6a))
                .child(pkg.version.clone()),
        )
}

struct Tip(String);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(10.))
            .py(px(6.))
            .rounded(px(6.))
            .bg(rgb(INK))
            .text_color(rgb(0xffffff))
            .max_w(px(WIDTH - 24.))
            .text_size(px(12.))
            .line_height(px(18.))
            .child(self.0.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{dnf::Report, updates::package};
    use gpui::{Modifiers, TestAppContext, VisualTestContext, point};

    fn sample() -> Updates {
        let mut updates = Updates::default();
        let mut packages: Vec<_> = (0..25).map(|i| package(&format!("package-{i}"))).collect();
        packages[1].repo = "copr:copr.fedorainfracloud.org:example:long-repository-name".into();
        updates.finish(Report::Complete(packages));
        updates
    }

    fn layer_panel(cx: &mut TestAppContext, pinned: bool, state: Updates) -> WindowHandle<Panel> {
        let events = async_channel::unbounded().0;
        cx.open_window(panel_size(&state, pinned), |window, cx| {
            Panel::new(Placement::TopRight, pinned, events, state, window, cx)
        })
    }

    #[gpui::test]
    fn wayland_panel_requests_only_the_space_its_contents_need(cx: &mut TestAppContext) {
        let mut state = sample();
        state.finish(Report::Partial(
            state.packages.to_vec(),
            "Missing repository".into(),
        ));
        let placement = Placement::preferred("Wayland");
        for (pinned, height) in [(false, 78.), (true, 550.)] {
            let options = cx.update(|cx| placement.options(pinned, &state, cx));
            let WindowKind::LayerShell(layer) = options.kind else {
                panic!("A normal toplevel can be tiled over the requested panel size");
            };
            assert_eq!(layer.anchor, Anchor::TOP | Anchor::RIGHT);
            assert_eq!(layer.layer, Layer::Top);
            assert_eq!(layer.exclusive_zone, Some(px(0.)));
            assert_eq!(
                layer.keyboard_interactivity,
                KeyboardInteractivity::OnDemand
            );
            assert!(!options.is_movable);
            assert_eq!(
                options.window_bounds.unwrap().get_bounds().size,
                size(px(440.), px(height))
            );
        }
    }

    #[gpui::test]
    fn fallback_requests_a_movable_dialog(cx: &mut TestAppContext) {
        let placement = Placement::preferred("X11");
        let options = cx.update(|cx| placement.options(false, &sample(), cx));
        assert_eq!(options.kind, WindowKind::Dialog);
        assert!(options.is_movable);
        assert!(!options.is_resizable);
    }

    #[gpui::test]
    async fn initial_placement_leaves_room_for_the_full_list(cx: &mut TestAppContext) {
        let app = cx.update(|cx| cx.to_async());
        let state = sample();
        let handle = open(false, async_channel::unbounded().0, state.clone(), &app)
            .await
            .unwrap();
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, cx| {
            window.simulate_next_frame(cx)
        })
        .unwrap();
        handle
            .update(cx, |panel, window, cx| {
                let reserved = Bounds::centered(None, panel_size(&state, true), cx);
                assert!(window.bounds().top() <= reserved.top());
                assert_eq!(window.bounds().size, panel_size(&state, false));
                panel.pin(true, window, cx);
                assert_eq!(window.bounds().size, panel_size(&state, true));
            })
            .unwrap();
    }

    // GPUI records debug_bounds selectors only in debug builds.
    #[cfg(debug_assertions)]
    #[gpui::test]
    fn long_repository_names_leave_room_for_the_version(cx: &mut TestAppContext) {
        let handle = layer_panel(cx, true, sample());
        let mut cx = VisualTestContext::from_window(handle.into(), cx);
        cx.run_until_parked();
        let first = cx.debug_bounds("version-0").unwrap();
        let second = cx.debug_bounds("version-1").unwrap();
        assert_eq!(first.right(), second.right());
        assert_eq!(second.right(), px(WIDTH - 19.));
        assert!(cx.debug_bounds("row-6").is_none());
        let before = cx.debug_bounds("scroll-indicator").unwrap();
        cx.simulate_keystrokes("pagedown");
        let after = cx.debug_bounds("scroll-indicator").unwrap();
        assert!(after.top() > before.top());
        assert!(cx.debug_bounds("row-6").is_some());
        assert!(cx.debug_bounds("row-0").is_none());
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn hovering_expands_leaving_collapses_and_pin_keeps_the_list_open(cx: &mut TestAppContext) {
        let handle = layer_panel(cx, false, sample());
        let mut cx = VisualTestContext::from_window(handle.into(), cx);
        cx.run_until_parked();
        let inside = point(px(92.), px(33.));
        let outside = point(px(-10.), px(-10.));
        let check_size = |cx: &mut VisualTestContext, expanded| {
            handle
                .update(cx, |panel, window, _| {
                    assert_eq!(panel.expanded(), expanded);
                    assert_eq!(window.bounds().size, panel_size(&panel.updates, expanded));
                })
                .unwrap();
        };
        cx.simulate_mouse_move(outside, None, Modifiers::default());
        check_size(&mut cx, false);
        cx.simulate_mouse_move(inside, None, Modifiers::default());
        check_size(&mut cx, true);
        cx.simulate_mouse_move(outside, None, Modifiers::default());
        check_size(&mut cx, false);

        cx.simulate_mouse_move(inside, None, Modifiers::default());
        let pin = cx.debug_bounds("pin").unwrap().center();
        cx.simulate_click(pin, Modifiers::default());
        cx.simulate_mouse_move(outside, None, Modifiers::default());
        check_size(&mut cx, true);
        cx.simulate_keystrokes("enter");
        check_size(&mut cx, false);
    }

    #[gpui::test]
    fn pinned_panel_resizes_when_results_or_warnings_change(cx: &mut TestAppContext) {
        let handle = layer_panel(cx, true, Updates::default());
        let mut cx = VisualTestContext::from_window(handle.into(), cx);
        for (result, height) in [
            (
                Report::Partial(sample().packages.to_vec(), "Offline".into()),
                550.,
            ),
            (Report::Complete(sample().packages.to_vec()), 492.),
            (Report::Complete(vec![package("firefox")]), 222.),
            (Report::Complete(vec![]), 136.),
        ] {
            let mut state = Updates::default();
            state.finish(result);
            handle
                .update(&mut cx, |panel, window, cx| {
                    panel.set_updates(state, window, cx)
                })
                .unwrap();
            cx.run_until_parked();
            handle
                .update(&mut cx, |_, window, _| {
                    assert_eq!(window.bounds().size, size(px(440.), px(height)));
                })
                .unwrap();
        }
    }

    #[gpui::test]
    fn late_expansion_after_pointer_exit_restores_compact_size(cx: &mut TestAppContext) {
        let state = sample();
        let compact = panel_size(&state, false);
        let expanded = panel_size(&state, true);
        let handle = layer_panel(cx, false, state);
        let mut cx = VisualTestContext::from_window(handle.into(), cx);
        cx.simulate_mouse_move(point(px(92.), px(33.)), None, Modifiers::default());
        cx.simulate_mouse_move(point(px(-10.), px(-10.)), None, Modifiers::default());
        cx.simulate_resize(expanded);
        cx.run_until_parked();
        handle
            .update(&mut cx, |panel, window, _| {
                assert!(!panel.expanded());
                assert_eq!(window.bounds().size, compact);
            })
            .unwrap();
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn refresh_does_not_move_the_button_out_from_under_the_pointer(cx: &mut TestAppContext) {
        let mut state = sample();
        state.finish(Report::Partial(
            state.packages.to_vec(),
            "Missing repository".into(),
        ));
        let handle = layer_panel(cx, true, state.clone());
        let mut cx = VisualTestContext::from_window(handle.into(), cx);
        cx.run_until_parked();
        let button = cx.debug_bounds("refresh").unwrap();
        state.begin();
        handle
            .update(&mut cx, |panel, window, cx| {
                panel.set_updates(state, window, cx)
            })
            .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("refresh"), Some(button));
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn refresh_is_available_after_a_check_and_disabled_while_busy(cx: &mut TestAppContext) {
        let (tx, rx) = async_channel::unbounded();
        let mut state = sample();
        let handle = cx.open_window(panel_size(&state, true), |window, cx| {
            Panel::new(Placement::TopRight, true, tx, state.clone(), window, cx)
        });
        let mut cx = VisualTestContext::from_window(handle.into(), cx);
        cx.run_until_parked();
        let refresh = cx.debug_bounds("refresh").unwrap().center();
        cx.simulate_click(refresh, Modifiers::default());
        assert_eq!(rx.try_recv().unwrap(), Event::Check { refresh: true });
        state.begin();
        handle
            .update(&mut cx, |panel, window, cx| {
                panel.set_updates(state, window, cx)
            })
            .unwrap();
        cx.simulate_click(refresh, Modifiers::default());
        cx.simulate_keystrokes("ctrl-r");
        assert!(rx.is_empty());
    }
}
