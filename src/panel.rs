mod flatpak;
mod install;
pub mod process;
mod repos;

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_channel::Sender;
use gpui::{
    App, AsyncApp, Bounds, CursorStyle, Decorations, FocusHandle, FontWeight, Global,
    HoverListenerMode, KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Point, ResizeEdge,
    ScrollStrategy, SharedString, Size, Subscription, UniformListScrollHandle, Window,
    WindowBounds, WindowDecorations, WindowHandle, WindowKind, WindowOptions,
    accesskit::{Role, Toggled},
    div,
    layer_shell::{
        Anchor, KeyboardInteractivity, Layer, LayerShellNotSupportedError, LayerShellOptions,
    },
    prelude::*,
    px, rgb, size, uniform_list,
};

use crate::{
    Event,
    dnf::repo_label,
    icons::{self, glyph},
    packages::Package,
    repo::{self, Backend, Kind},
    settings::{Change, Settings, Theme},
    theme::Palette,
    updates::{Phase, Updates},
};

const WIDTH: f32 = 440.;
const RADIUS: f32 = 13.;
const HEADER: f32 = 76.;
const FOOTER: f32 = 58.;
const COLUMNS: f32 = 32.;
const ROW: f32 = 54.;
const WARNING: f32 = 58.;
const SETTING: f32 = 58.;
/// Rows above the repository sections in settings.
const SETTING_ROWS: f32 = 3.;
/// The interval control's segments. The settings file also accepts other values.
const INTERVALS: [(&str, &str, Duration); 4] = [
    ("interval-15m", "15 min", Duration::from_secs(15 * 60)),
    ("interval-30m", "30 min", Duration::from_secs(30 * 60)),
    ("interval-1h", "1 h", Duration::from_secs(60 * 60)),
    ("interval-3h", "3 h", Duration::from_secs(3 * 60 * 60)),
];
/// The tray icon control's segments: whether it hides while there are no updates.
const TRAY: [(&str, &str, bool); 2] = [
    ("tray-always", "Always", false),
    ("tray-updates", "With updates", true),
];
/// The theme control's segments, in order. `None` follows the desktop.
const THEMES: [(&str, &str, Option<Theme>); 3] = [
    ("theme-default", "Default", None),
    ("theme-light", "Light", Some(Theme::Light)),
    ("theme-dark", "Dark", Some(Theme::Dark)),
];
const VISIBLE_ROWS: usize = 6;
/// The panel's font where the applet names none.
const FONT: &str = "Noto Sans";
/// The size a full window asks for, and the least it shrinks to.
const WINDOW: (f32, f32) = (720., 800.);
const WINDOW_MIN: (f32, f32) = (WIDTH, 480.);
/// How close to the border a press resizes a window that draws its own frame.
const RESIZE_MARGIN: f32 = 6.;
/// The tallest the panel gets, showing either updates or settings.
const MAX_HEIGHT: f32 =
    (HEADER + 2. + COLUMNS + ROW * VISIBLE_ROWS as f32 + WARNING + 2. * install::INSTALL + FOOTER)
        .max(HEADER + 2. + SETTING * SETTING_ROWS + repos::MAX_HEIGHT);

fn panel_size(updates: &Updates, expanded: bool) -> Size<Pixels> {
    let mut height = HEADER + 2.;
    if expanded {
        height += FOOTER;
        // Kept at its full height, so it does not grow as DNF starts on each package.
        if updates.installing() {
            height += COLUMNS + ROW * VISIBLE_ROWS as f32;
        } else if !updates.packages.is_empty() {
            height += COLUMNS + ROW * updates.packages.len().min(VISIBLE_ROWS) as f32;
        }
        if updates.warning.is_some() {
            height += WARNING;
        }
        height += install::INSTALL * updates.install.len() as f32;
    }
    size(px(WIDTH), px(height))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Placement {
    TopRight,
    Dialog,
    /// An ordinary application window, only on request.
    Window,
}

impl Placement {
    fn preferred(compositor: &str) -> Self {
        match compositor {
            "Wayland" => Self::TopRight,
            _ => Self::Dialog,
        }
    }

    fn options(self, stays_open: bool, updates: &Updates, cx: &gpui::App) -> WindowOptions {
        if self == Self::Window {
            return WindowOptions {
                app_id: Some(env!("CARGO_PKG_NAME").into()),
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(WINDOW.0), px(WINDOW.1)),
                    cx,
                ))),
                window_min_size: Some(size(px(WINDOW_MIN.0), px(WINDOW_MIN.1))),
                // Where the compositor offers no frame, the panel moves and resizes itself.
                window_decorations: Some(WindowDecorations::Server),
                titlebar: None,
                ..Default::default()
            };
        }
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
                Bounds::new(Default::default(), panel_size(updates, stays_open)),
            ),
            // Leave room to expand downwards after the compositor places the dialog.
            Self::Dialog | Self::Window => (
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
            focus: stays_open,
            is_movable: self == Self::Dialog,
            is_resizable: false,
            ..Default::default()
        }
    }
}

pub async fn open(
    stays_open: bool,
    events: Sender<Event>,
    updates: Updates,
    settings: Settings,
    cx: &AsyncApp,
) -> gpui::Result<WindowHandle<Panel>> {
    let placement = cx.update(|cx| Placement::preferred(cx.compositor_name()));
    open_at(placement, stays_open, events, updates, settings, cx).await
}

/// Replaces `old` with a full window or the small panel, keeping the view and any
/// authorization. A window cannot change its kind, so this opens another one.
pub async fn switch(
    old: WindowHandle<Panel>,
    full: bool,
    stays_open: bool,
    events: Sender<Event>,
    updates: Updates,
    settings: Settings,
    cx: &AsyncApp,
) -> gpui::Result<WindowHandle<Panel>> {
    let (carried, was_full) =
        cx.update(|cx| old.update(cx, |panel, _, _| (panel.carried(), panel.is_window())))?;
    // A second click can arrive after the first one was served.
    if full == was_full {
        return Ok(old);
    }
    let placement = match full {
        true => Placement::Window,
        false => cx.update(|cx| Placement::preferred(cx.compositor_name())),
    };
    let new = open_at(placement, stays_open || full, events, updates, settings, cx).await?;
    // The new one first, so there is never no window, which would quit without a tray.
    cx.update(|cx| {
        new.update(cx, |panel, window, cx| panel.restore(carried, window, cx))?;
        old.update(cx, |_, window, _| window.remove_window())
    })?;
    Ok(new)
}

async fn open_at(
    placement: Placement,
    stays_open: bool,
    events: Sender<Event>,
    updates: Updates,
    settings: Settings,
    cx: &AsyncApp,
) -> gpui::Result<WindowHandle<Panel>> {
    let open = |placement: Placement| {
        let options = cx.update(|cx| placement.options(stays_open, &updates, cx));
        let events = events.clone();
        let updates = updates.clone();
        cx.open_window(options, move |window, cx| {
            cx.new(|cx| Panel::new(placement, stays_open, events, updates, settings, window, cx))
        })
    };
    match open(placement).await {
        Err(error) if error.is::<LayerShellNotSupportedError>() => open(Placement::Dialog).await,
        result => result,
    }
}

/// Counts what the panel started that must be seen through, such as an installation, so that
/// its process does not exit under it.
#[derive(Clone, Default)]
struct Jobs(Arc<AtomicUsize>);

/// Held by a job until it is done.
struct Running(Arc<AtomicUsize>);

impl Jobs {
    fn start(&self) -> Running {
        self.0.fetch_add(1, Ordering::SeqCst);
        Running(self.0.clone())
    }

    fn running(&self) -> bool {
        self.0.load(Ordering::SeqCst) != 0
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// What moves to the panel that replaces this one.
struct Carried {
    backend: Arc<dyn Backend>,
    jobs: Jobs,
    settings_open: bool,
    /// COPR, other repositories, Flatpak.
    collapsed: [bool; 3],
}

pub struct Panel {
    updates: Updates,
    events: Sender<Event>,
    placement: Placement,
    settings: Settings,
    /// The desktop's preference, used while the settings name no theme.
    system_theme: Theme,
    _appearance: Subscription,
    /// Opened on request from the tray, so it does not collapse when the pointer leaves.
    stays_open: bool,
    settings_open: bool,
    hovered: bool,
    /// Owned by the panel, so closing it gives up any root authorization.
    backend: Arc<dyn Backend>,
    jobs: Jobs,
    repos: repos::Repos,
    flatpak: flatpak::Section,
    /// The repository rows a full window has space for. `None` in the small panel.
    window_rows: Option<usize>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    /// Of the list that takes the updates' place while installing.
    activity_scroll: UniformListScrollHandle,
}

impl Panel {
    fn new(
        placement: Placement,
        stays_open: bool,
        events: Sender<Event>,
        updates: Updates,
        settings: Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        window.set_window_title("Fedora Updates");
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        if placement == Placement::Dialog {
            cx.on_next_frame(window, Self::resize);
        }
        let appearance = cx.observe_window_appearance(window, |this, window, cx| {
            this.set_system_theme(window.appearance().into(), cx)
        });
        let activity_scroll = UniformListScrollHandle::new();
        install::follow(&activity_scroll, &updates);
        Self {
            system_theme: window.appearance().into(),
            _appearance: appearance,
            updates,
            events,
            placement,
            settings,
            stays_open,
            settings_open: false,
            hovered: false,
            backend: Arc::new(repo::System::default()),
            jobs: Jobs::default(),
            repos: Default::default(),
            flatpak: Default::default(),
            window_rows: None,
            focus,
            scroll: UniformListScrollHandle::new(),
            activity_scroll,
        }
    }

    fn is_window(&self) -> bool {
        self.placement == Placement::Window
    }

    fn carried(&self) -> Carried {
        Carried {
            backend: self.backend.clone(),
            jobs: self.jobs.clone(),
            settings_open: self.settings_open,
            collapsed: self.collapsed(),
        }
    }

    fn restore(&mut self, carried: Carried, window: &mut Window, cx: &mut Context<Self>) {
        self.backend = carried.backend;
        self.jobs = carried.jobs;
        self.set_collapsed(carried.collapsed);
        self.settings_open = carried.settings_open;
        if self.settings_open {
            self.load_repos(window, cx);
            self.load_remotes(window, cx);
        }
        self.resize(window, cx);
    }

    /// A change still running would lose its result with this panel.
    fn switch_window(&self) {
        if self.repos.busy.is_none() {
            let _ = self.events.try_send(Event::FullWindow(!self.is_window()));
        }
    }

    fn expanded(&self) -> bool {
        // The pointer leaves for the password dialog, which must not collapse the panel.
        self.stays_open || self.hovered || (self.settings_open && self.repos.busy.is_some())
    }

    fn desired_size(&self) -> Size<Pixels> {
        if self.expanded() && self.settings_open {
            size(
                px(WIDTH),
                px(HEADER + 2. + SETTING * SETTING_ROWS + self.sections_height()),
            )
        } else {
            panel_size(&self.updates, self.expanded())
        }
    }

    fn resize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.placement == Placement::Dialog {
            let desired = self.desired_size();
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
        // New lines are followed, unless the user has scrolled back to look at others.
        let follows = !self.updates.installing()
            || self.updates.activity.installing != updates.activity.installing
            || install::at_end(&self.activity_scroll);
        if follows && self.updates.activity != updates.activity {
            install::follow(&self.activity_scroll, &updates);
        }
        self.updates = updates;
        self.resize(window, cx);
    }

    pub fn show_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stays_open = true;
        self.settings_open = false;
        self.repos.confirm = None;
        self.resize(window, cx);
    }

    fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.settings_open = !self.settings_open;
        self.repos.confirm = None;
        if self.settings_open {
            // Picks up hand edits, including for a panel that is never reopened.
            let _ = self.events.try_send(Event::ReloadSettings);
            self.load_repos(window, cx);
            self.load_remotes(window, cx);
        }
        self.resize(window, cx);
    }

    fn theme(&self) -> Theme {
        self.settings.theme.unwrap_or(self.system_theme)
    }

    fn palette(&self) -> Palette {
        let theme = self.theme();
        theme.palette(self.settings.colors(theme))
    }

    pub fn set_settings(
        &mut self,
        settings: Settings,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings = settings;
        self.resize(window, cx);
    }

    fn set_system_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.system_theme = theme;
        cx.notify();
    }

    /// Moves the theme choice along the control, wrapping at either end.
    fn step_theme(&mut self, steps: usize, cx: &mut Context<Self>) {
        let current = THEMES
            .iter()
            .position(|(_, _, theme)| *theme == self.settings.theme)
            .unwrap_or_default();
        self.choose_theme(THEMES[(current + steps) % THEMES.len()].2, cx);
    }

    fn choose_theme(&mut self, theme: Option<Theme>, cx: &mut Context<Self>) {
        if self.settings.theme != theme {
            self.choose(Change::Theme(theme), cx);
        }
    }

    fn choose_interval(&mut self, interval: Duration, cx: &mut Context<Self>) {
        if self.settings.check_interval != interval {
            self.choose(Change::CheckInterval(interval), cx);
        }
    }

    fn step_interval(&mut self, cx: &mut Context<Self>) {
        // A hand-written value that is not on the control starts again from the first.
        let next = INTERVALS
            .iter()
            .position(|(_, _, interval)| *interval == self.settings.check_interval)
            .map_or(0, |current| (current + 1) % INTERVALS.len());
        self.choose_interval(INTERVALS[next].2, cx);
    }

    fn choose_tray(&mut self, hide_idle: bool, cx: &mut Context<Self>) {
        if self.settings.hide_idle_icon != hide_idle {
            self.choose(Change::HideIdleIcon(hide_idle), cx);
        }
    }

    fn choose(&mut self, change: Change, cx: &mut Context<Self>) {
        change.apply(&mut self.settings);
        let _ = self.events.try_send(Event::Save(change));
        cx.notify();
    }

    fn refresh(&self) {
        if !self.updates.checking() && !self.updates.installing() {
            let _ = self.events.try_send(Event::Check { refresh: true });
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let control = event.keystroke.modifiers.control;
        match event.keystroke.key.as_str() {
            "escape" if self.repos.confirm.is_some() => {
                self.repos.confirm = None;
                cx.notify();
            }
            "escape" if self.settings_open => self.toggle_settings(window, cx),
            "escape" => window.remove_window(),
            "," if control && self.expanded() => self.toggle_settings(window, cx),
            "f11" if !event.is_held => self.switch_window(),
            "right" | "space" | "enter" | "left"
                if self.settings_open && self.repos.confirm.is_none() && !event.is_held =>
            {
                let back = event.keystroke.key == "left";
                self.step_theme(if back { THEMES.len() - 1 } else { 1 }, cx)
            }
            "f" if self.settings_open && !control && !event.is_held => {
                self.toggle_remotes(window, cx)
            }
            "e" if self.settings_open && !control && !event.is_held => {
                self.toggle_repos(Kind::External, window, cx)
            }
            "c" if self.settings_open && !control && !event.is_held => {
                self.toggle_repos(Kind::Copr, window, cx)
            }
            "i" if self.settings_open && !control && !event.is_held => self.step_interval(cx),
            "t" if self.settings_open && !control && !event.is_held => {
                self.choose_tray(!self.settings.hide_idle_icon, cx)
            }
            "r" if control => self.refresh(),
            "u" if control && self.expanded() && !self.settings_open && !event.is_held => {
                self.install(window, cx)
            }
            "down" | "up" | "pagedown" | "pageup" if !self.settings_open => {
                // Whichever list is shown.
                let (list, rows) = if self.updates.installing() {
                    (&self.activity_scroll, self.updates.activity.items.len())
                } else {
                    (&self.scroll, self.updates.packages.len())
                };
                let Some(last) = rows.checked_sub(1) else {
                    return;
                };
                let handle = list.0.borrow().base_handle.clone();
                let top = (-handle.offset().y / px(ROW)) as usize;
                let page = ((handle.bounds().size.height / px(ROW)) as usize).max(1);
                let next = match event.keystroke.key.as_str() {
                    "up" => top.saturating_sub(1),
                    "pageup" => top.saturating_sub(page),
                    "down" => top + 1,
                    _ => top + page,
                };
                list.scroll_to_item_strict(next.min(last), ScrollStrategy::Top);
                cx.notify();
            }
            _ => {}
        }
    }

    fn header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let (path, color) = icons::status(&self.updates);
        let palette = self.palette();
        let status_text = self.theme().status_text(&self.updates);
        let (window_label, window_icon) = if self.is_window() {
            ("Back to the small panel", icons::SHRINK)
        } else {
            ("Open as a window", icons::EXPAND)
        };
        let busy = self.repos.busy.is_some();
        let settings_label = if self.settings_open {
            "Close settings"
        } else {
            "Settings"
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
                    .when(self.placement != Placement::TopRight, |header| {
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
                            .child(if self.updates.checking() || self.updates.installing() {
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
                                    .text_color(rgb(status_text))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(self.updates.summary()),
                            ),
                    ),
            )
            .child(
                div()
                    .id("full-window")
                    .debug_selector(|| "full-window".into())
                    .role(Role::Button)
                    .aria_label(window_label)
                    .aria_keyshortcuts("F11")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(32.))
                    .rounded(px(8.))
                    .when(busy, |button| button.opacity(0.5))
                    .when(!busy, |button| {
                        button
                            .cursor_pointer()
                            .hover(|button| button.bg(rgb(palette.control_hover)))
                    })
                    .tooltip(move |_, cx| {
                        cx.new(|_| Tip(format!("{window_label}  ·  F11"), palette))
                            .into()
                    })
                    .child(glyph(window_icon, 17., palette.icon))
                    .on_click(cx.listener(|this, _, _, _| this.switch_window())),
            )
            .child(
                div()
                    .id("settings")
                    .debug_selector(|| "settings".into())
                    .role(Role::Button)
                    .aria_label(settings_label)
                    .aria_keyshortcuts("Control+,")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(32.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .when(self.settings_open, |button| {
                        button.bg(rgb(palette.control_active))
                    })
                    .hover(|button| button.bg(rgb(palette.control_hover)))
                    .tooltip(move |_, cx| {
                        cx.new(|_| Tip(format!("{settings_label}  ·  Ctrl+,"), palette))
                            .into()
                    })
                    .child(glyph(
                        icons::GEAR,
                        18.,
                        if self.settings_open {
                            palette.ink
                        } else {
                            palette.icon
                        },
                    ))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_settings(window, cx))),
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
                    .hover(|button| button.bg(rgb(palette.control_hover)))
                    .child(glyph(icons::CLOSE, 17., palette.icon))
                    .on_click(|_, window, _| window.remove_window()),
            )
    }

    fn settings_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .child(self.segmented_row(
                ("theme", "Theme", "ArrowLeft ArrowRight", 76.),
                &THEMES,
                self.settings.theme,
                Self::choose_theme,
                cx,
            ))
            .child(self.segmented_row(
                ("interval", "Check every", "I", 62.),
                &INTERVALS,
                self.settings.check_interval,
                Self::choose_interval,
                cx,
            ))
            .child(self.segmented_row(
                ("tray", "Tray icon", "T", 96.),
                &TRAY,
                self.settings.hide_idle_icon,
                Self::choose_tray,
                cx,
            ))
    }

    /// A labelled setting with one segment for each of its values.
    fn segmented_row<T: Copy + PartialEq + 'static>(
        &self,
        (id, label, shortcuts, width): (&'static str, &'static str, &'static str, f32),
        options: &[(&'static str, &'static str, T)],
        current: T,
        choose: fn(&mut Self, T, &mut Context<Self>),
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<T> {
        let palette = self.palette();
        let segments: Vec<_> = options
            .iter()
            .map(|&(id, label, value)| {
                let selected = current == value;
                div()
                    .id(id)
                    .debug_selector(|| id.into())
                    .role(Role::RadioButton)
                    .aria_label(label)
                    .aria_toggled(if selected {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(width))
                    .h(px(28.))
                    .rounded(px(6.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .when(selected, |segment| {
                        segment
                            .bg(rgb(palette.button))
                            .text_color(rgb(palette.on_button))
                    })
                    .when(!selected, |segment| {
                        segment
                            .text_color(rgb(palette.muted))
                            .hover(|s| s.bg(rgb(palette.control_active)))
                    })
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| choose(this, value, cx)))
            })
            .collect();
        div()
            .flex()
            .flex_shrink_0()
            .h(px(SETTING))
            .items_center()
            .justify_between()
            .px(px(18.))
            .border_t_1()
            .border_color(rgb(palette.line))
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label),
            )
            .child(
                div()
                    .id(id)
                    .role(Role::RadioGroup)
                    .aria_label(label)
                    .aria_keyshortcuts(shortcuts)
                    .flex()
                    .gap(px(2.))
                    .p(px(3.))
                    .rounded(px(9.))
                    .bg(rgb(palette.control_hover))
                    .children(segments),
            )
    }

    fn footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette();
        let checked = match &self.updates.last_checked {
            Some(time) => format!("Last checked at {time}"),
            None => "DNF repositories".into(),
        };
        let idle = !self.updates.checking() && !self.updates.installing();
        let primary = |id, label: &'static str| {
            install::button(id, label)
                .bg(rgb(palette.button))
                .text_color(rgb(palette.on_button))
        };
        let update = self.can_install().then(|| {
            primary("update", "Update all")
                .aria_keyshortcuts("Control+U")
                .cursor_pointer()
                .hover(|s| s.bg(rgb(palette.button_hover)))
                .child(glyph(icons::DOWNLOAD, 16., palette.on_button))
                .child("Update all")
                .on_click(cx.listener(|this, _, window, cx| this.install(window, cx)))
        });
        let refresh = primary("refresh", "Refresh")
            .aria_keyshortcuts("Control+R")
            .when(!idle, |button| button.opacity(0.6))
            .when(idle, |button| {
                button
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(palette.button_hover)))
                    .on_click(cx.listener(|this, _, _, _| this.refresh()))
            })
            .child(glyph(icons::REFRESH, 16., palette.on_button))
            .child("Refresh");
        div()
            .flex()
            .flex_shrink_0()
            .h(px(FOOTER))
            .items_center()
            .justify_between()
            .px(px(18.))
            .border_t_1()
            .border_color(rgb(palette.line))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .text_color(rgb(palette.muted))
                    .text_size(px(12.))
                    .min_w_0()
                    .child(glyph(icons::CLOCK, 15., palette.icon).flex_shrink_0())
                    .child(div().truncate().child(checked)),
            )
            // Refresh stays at the edge, so it never moves from under the pointer.
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .gap(px(8.))
                    .children(update)
                    .child(refresh),
            )
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Leaving a hover panel also leaves settings, so the next hover shows updates.
        if !self.expanded() {
            self.settings_open = false;
            self.repos.confirm = None;
        }
        let palette = self.palette();
        let full = self.is_window();
        self.window_rows = full.then(|| self.rows_fitting(window.viewport_size().height));
        // A compositor's own frame already has corners and a border.
        let framed = !full;
        let resizable_edges =
            full && matches!(window.window_decorations(), Decorations::Client { .. });
        let desired = self.desired_size();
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
            .when(!full, |panel| panel.max_h(desired.height))
            .when(framed, |panel| {
                panel
                    .rounded(px(RADIUS))
                    .border_1()
                    .border_color(rgb(palette.border))
            })
            .when(resizable_edges, |panel| {
                panel.on_mouse_down(MouseButton::Left, |event: &MouseDownEvent, window, _| {
                    if let Some(edge) = resize_edge(event.position, window.viewport_size()) {
                        window.start_window_resize(edge);
                    }
                })
            })
            .font_family(font_family(cx))
            .overflow_hidden()
            .bg(rgb(palette.background))
            .text_color(rgb(palette.ink))
            .hover_listener_mode(HoverListenerMode::InputModalityIndependent)
            .on_hover(cx.listener(|this, hovered: &bool, window, cx| {
                this.hovered = *hovered;
                if !this.stays_open {
                    this.resize(window, cx);
                }
            }))
            .on_key_down(cx.listener(Self::key_down))
            .child(self.header(cx))
            .when(self.expanded() && self.settings_open, |panel| {
                panel.child(
                    // Scrolls when a window is too short for every section.
                    div()
                        .id("settings-view")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(self.settings_view(cx))
                        .child(self.repos_view(Kind::Copr, cx))
                        .child(self.repos_view(Kind::External, cx))
                        .child(self.flatpak_view(cx)),
                )
            })
            .when(self.expanded() && !self.settings_open, |panel| {
                panel
                    .when_some(self.updates.warning.as_deref(), |panel, error| {
                        panel.child(
                            div()
                                .id("warning")
                                .h(px(WARNING))
                                .flex_shrink_0()
                                .overflow_y_scroll()
                                .bg(rgb(palette.warning_background))
                                .px(px(18.))
                                .py(px(10.))
                                .text_color(rgb(palette.warning_text))
                                .text_size(px(13.))
                                .line_height(px(18.))
                                .child(error.to_owned()),
                        )
                    })
                    .when(self.updates.installing(), |panel| {
                        panel.child(self.activity_view(palette))
                    })
                    .when(
                        !self.updates.installing() && !self.updates.packages.is_empty(),
                        |panel| {
                            let packages = self.updates.packages.clone();
                            let label =
                                if matches!(self.updates.phase, Phase::Failed | Phase::Checking) {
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
                                        .bg(rgb(palette.column_header))
                                        .text_size(px(12.))
                                        .text_color(rgb(palette.header_text))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(label)
                                        .child("New version"),
                                )
                                .child(
                                    uniform_list("packages", packages.len(), move |range, _, _| {
                                        range
                                            .map(|i| package_row(i, packages.get(i), palette))
                                            .collect()
                                    })
                                    .track_scroll(&self.scroll)
                                    .with_decoration(ScrollIndicator(palette.scroll_thumb))
                                    .flex_1(),
                                )
                        },
                    )
                    // Keeps the footer at the bottom of a window with nothing to list.
                    .when(
                        full && !self.updates.installing() && self.updates.packages.is_empty(),
                        |panel| panel.child(div().flex_1()),
                    )
                    .child(self.install_view(palette))
                    .child(self.footer(cx))
            })
    }
}

/// The border or corner of the window under a press, if any.
fn resize_edge(at: Point<Pixels>, window: Size<Pixels>) -> Option<ResizeEdge> {
    let margin = px(RESIZE_MARGIN);
    let (left, right) = (at.x < margin, at.x >= window.width - margin);
    let (top, bottom) = (at.y < margin, at.y >= window.height - margin);
    Some(match (left, right, top, bottom) {
        (true, _, true, _) => ResizeEdge::TopLeft,
        (_, true, true, _) => ResizeEdge::TopRight,
        (true, _, _, true) => ResizeEdge::BottomLeft,
        (_, true, _, true) => ResizeEdge::BottomRight,
        (true, ..) => ResizeEdge::Left,
        (_, true, ..) => ResizeEdge::Right,
        (_, _, true, _) => ResizeEdge::Top,
        (_, _, _, true) => ResizeEdge::Bottom,
        _ => return None,
    })
}

struct ScrollIndicator(u32);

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
                    .bg(rgb(self.0)),
            )
            .into_any_element()
    }
}

fn package_row(index: usize, pkg: Package, palette: Palette) -> impl IntoElement + use<> {
    let id = match pkg.app_id {
        Some(id) => format!("{}\n{id}", pkg.name),
        None => format!("{}.{}", pkg.name, pkg.arch),
    };
    let detail = format!("{id}\n{}\n{}", pkg.version, pkg.repo);
    div()
        .id(index)
        .w_full()
        .debug_selector(|| format!("row-{index}"))
        .flex()
        .items_center()
        .h(px(ROW))
        .px(px(18.))
        .gap(px(11.))
        .when(index > 0, |row| {
            row.border_t_1().border_color(rgb(palette.line))
        })
        .hover(|row| row.bg(rgb(palette.row_hover)))
        .tooltip(move |_, cx| cx.new(|_| Tip(detail.clone(), palette)).into())
        .child(glyph(icons::BOX, 18., palette.package_icon).flex_shrink_0())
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
                        .child(pkg.name.to_owned()),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .line_height(px(18.))
                        .text_color(rgb(palette.muted))
                        .child(format!("{}  ·  {}", pkg.arch, repo_label(pkg.repo))),
                ),
        )
        .child(
            div()
                .max_w(px(175.))
                .debug_selector(|| format!("version-{index}"))
                .truncate()
                .text_size(px(13.))
                .text_color(rgb(palette.version))
                .child(pkg.version.to_owned()),
        )
}

/// The system's default sans-serif family, which the panel draws with. The applet names it
/// when it has narrowed down the fonts to load, to what that family needs.
pub struct Font(pub SharedString);

impl Global for Font {}

fn font_family(cx: &App) -> SharedString {
    cx.try_global::<Font>()
        .map_or_else(|| FONT.into(), |font| font.0.clone())
}

struct Tip(String, Palette);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .font_family(font_family(cx))
            .px(px(10.))
            .py(px(6.))
            .rounded(px(6.))
            .bg(rgb(self.1.tip_background))
            .text_color(rgb(self.1.ink))
            // Sets the tooltip apart from a panel of nearly the same color.
            .border_1()
            .border_color(rgb(self.1.border))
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
        let names: Vec<_> = (0..25).map(|i| format!("package-{i}")).collect();
        let mut packages: Vec<_> = names.iter().map(|name| package(name)).collect();
        packages[1].repo = "copr:copr.fedorainfracloud.org:example:long-repository-name";
        updates.finish(Report::Complete(packages.into()));
        updates
    }

    fn layer_panel(
        cx: &mut TestAppContext,
        stays_open: bool,
        state: Updates,
    ) -> WindowHandle<Panel> {
        let events = async_channel::unbounded().0;
        panel_with_events(cx, stays_open, state, events)
    }

    pub(super) fn panel_with_events(
        cx: &mut TestAppContext,
        stays_open: bool,
        state: Updates,
        events: Sender<Event>,
    ) -> WindowHandle<Panel> {
        cx.open_window(panel_size(&state, stays_open), |window, cx| {
            let mut panel = Panel::new(
                Placement::TopRight,
                stays_open,
                events,
                state,
                Settings::default(),
                window,
                cx,
            );
            panel.backend = Arc::<repos::tests::Fake>::default();
            panel
        })
    }

    #[gpui::test]
    fn wayland_panel_requests_only_the_space_its_contents_need(cx: &mut TestAppContext) {
        let mut state = sample();
        state.finish(Report::Partial(
            (*state.packages).clone(),
            "Missing repository".into(),
        ));
        let placement = Placement::preferred("Wayland");
        for (stays_open, height) in [(false, 78.), (true, 550.)] {
            let options = cx.update(|cx| placement.options(stays_open, &state, cx));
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
    fn the_panel_draws_with_the_family_the_applet_names(cx: &mut TestAppContext) {
        cx.update(|cx| {
            assert_eq!(font_family(cx), FONT);
            cx.set_global(Font("Example Sans".into()));
            assert_eq!(font_family(cx), "Example Sans");
        });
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
        let events = async_channel::unbounded().0;
        let handle = open(false, events, state.clone(), Settings::default(), &app)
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
                panel.show_list(window, cx);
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

    fn settings_size() -> Size<Pixels> {
        size(px(WIDTH), px(456.))
    }

    #[cfg(debug_assertions)]
    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let target = cx.debug_bounds(selector).unwrap().center();
        cx.simulate_click(target, Modifiers::default());
        cx.run_until_parked();
    }

    fn window_size(cx: &mut VisualTestContext, handle: WindowHandle<Panel>) -> Size<Pixels> {
        handle
            .update(cx, |_, window, _| window.bounds().size)
            .unwrap()
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn hovering_expands_and_leaving_always_collapses(cx: &mut TestAppContext) {
        let state = sample();
        let (compact, list) = (panel_size(&state, false), panel_size(&state, true));
        let handle = layer_panel(cx, false, state);
        let mut cx = VisualTestContext::from_window(handle.into(), cx);
        cx.run_until_parked();
        let inside = point(px(92.), px(33.));
        let outside = point(px(-10.), px(-10.));
        cx.simulate_mouse_move(outside, None, Modifiers::default());
        assert_eq!(window_size(&mut cx, handle), compact);
        cx.simulate_mouse_move(inside, None, Modifiers::default());
        assert_eq!(window_size(&mut cx, handle), list);
        assert!(cx.debug_bounds("pin").is_none());
        // Neither the old pin shortcut nor scrolling may hold the list open.
        cx.simulate_keystrokes("enter down pagedown");
        cx.simulate_mouse_move(outside, None, Modifiers::default());
        assert_eq!(window_size(&mut cx, handle), compact);

        // Settings are left behind too, so the next hover shows updates again.
        cx.simulate_mouse_move(inside, None, Modifiers::default());
        click(&mut cx, "settings");
        assert_eq!(window_size(&mut cx, handle), settings_size());
        cx.simulate_mouse_move(outside, None, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(window_size(&mut cx, handle), compact);
        cx.simulate_mouse_move(inside, None, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(window_size(&mut cx, handle), list);
        assert!(cx.debug_bounds("theme-dark").is_none());
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn gear_swaps_the_list_for_settings_and_back(cx: &mut TestAppContext) {
        let state = sample();
        let list = panel_size(&state, true);
        let handle = layer_panel(cx, true, state);
        let mut cx = VisualTestContext::from_window(handle.into(), cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("theme-dark").is_none());

        click(&mut cx, "settings");
        assert_eq!(window_size(&mut cx, handle), settings_size());
        assert!(cx.debug_bounds("theme-dark").is_some());
        assert!(cx.debug_bounds("refresh").is_none());

        click(&mut cx, "settings");
        assert_eq!(window_size(&mut cx, handle), list);
        assert!(cx.debug_bounds("theme-dark").is_none());
        assert!(cx.debug_bounds("refresh").is_some());

        // Showing the updates from the tray leaves settings.
        click(&mut cx, "settings");
        handle
            .update(&mut cx, |panel, window, cx| panel.show_list(window, cx))
            .unwrap();
        cx.run_until_parked();
        assert_eq!(window_size(&mut cx, handle), list);
    }

    #[cfg(debug_assertions)]
    fn assert_theme(
        cx: &mut VisualTestContext,
        handle: WindowHandle<Panel>,
        chosen: Option<Theme>,
        shown: Theme,
    ) {
        handle
            .update(cx, |panel, _, _| {
                assert_eq!(panel.settings.theme, chosen);
                assert_eq!(panel.theme(), shown);
            })
            .unwrap();
    }

    #[cfg(debug_assertions)]
    fn system_prefers(cx: &mut VisualTestContext, handle: WindowHandle<Panel>, theme: Theme) {
        handle
            .update(cx, |panel, _, cx| panel.set_system_theme(theme, cx))
            .unwrap();
        cx.run_until_parked();
    }

    fn saved(theme: Option<Theme>) -> Change {
        Change::Theme(theme)
    }

    /// The next choice to be saved, skipping requests to reread the file.
    fn next_save(rx: &async_channel::Receiver<Event>) -> Option<Change> {
        std::iter::from_fn(|| rx.try_recv().ok()).find_map(|event| match event {
            Event::Save(change) => Some(change),
            _ => None,
        })
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn theme_follows_the_system_until_the_user_chooses(cx: &mut TestAppContext) {
        use Theme::{Dark, Light};
        let (tx, rx) = async_channel::unbounded();
        let handle = panel_with_events(cx, true, sample(), tx);
        let mut cx = VisualTestContext::from_window(handle.into(), cx);
        cx.run_until_parked();
        assert_theme(&mut cx, handle, None, Light);
        system_prefers(&mut cx, handle, Dark);
        assert_theme(&mut cx, handle, None, Dark);
        assert!(
            rx.is_empty(),
            "Following the system is not a choice to save"
        );

        click(&mut cx, "settings");
        // An explicit choice survives system changes.
        click(&mut cx, "theme-light");
        assert_eq!(next_save(&rx).unwrap(), saved(Some(Light)));
        system_prefers(&mut cx, handle, Dark);
        assert_theme(&mut cx, handle, Some(Light), Light);
        click(&mut cx, "theme-dark");
        assert_eq!(next_save(&rx).unwrap(), saved(Some(Dark)));
        system_prefers(&mut cx, handle, Light);
        assert_theme(&mut cx, handle, Some(Dark), Dark);

        click(&mut cx, "theme-default");
        assert_eq!(next_save(&rx).unwrap(), saved(None));
        assert_theme(&mut cx, handle, None, Light);
        click(&mut cx, "theme-default");
        assert!(
            rx.is_empty(),
            "Selecting the current choice changes nothing"
        );
    }

    #[gpui::test]
    fn settings_work_from_the_keyboard(cx: &mut TestAppContext) {
        use Theme::{Dark, Light};
        let (tx, rx) = async_channel::unbounded();
        let state = sample();
        let list = panel_size(&state, true);
        let handle = panel_with_events(cx, true, state, tx);
        let mut cx = VisualTestContext::from_window(handle.into(), cx);
        cx.run_until_parked();
        cx.simulate_keystrokes("space left right i");
        assert!(rx.is_empty());

        cx.simulate_keystrokes("ctrl-,");
        assert_eq!(window_size(&mut cx, handle), settings_size());
        // Default, Light, Dark, wrapping at both ends.
        cx.simulate_keystrokes("right right right left left space enter");
        for theme in [
            Some(Light),
            Some(Dark),
            None,
            Some(Dark),
            Some(Light),
            Some(Dark),
            None,
        ] {
            assert_eq!(next_save(&rx).unwrap(), saved(theme));
        }
        assert_eq!(next_save(&rx), None);
        // Escape leaves settings before it closes the panel.
        cx.simulate_keystrokes("escape");
        assert_eq!(window_size(&mut cx, handle), list);
        cx.simulate_keystrokes("escape");
        assert!(handle.update(&mut cx, |_, _, _| ()).is_err());
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn the_interval_control_saves_its_choice(cx: &mut TestAppContext) {
        let minutes = |m: u64| Change::CheckInterval(Duration::from_secs(m * 60));
        let (tx, rx) = async_channel::unbounded();
        let handle = panel_with_events(cx, true, sample(), tx);
        let mut cx = VisualTestContext::from_window(handle.into(), cx);
        cx.run_until_parked();
        click(&mut cx, "settings");
        // Opening settings asks for the file to be read again.
        assert_eq!(rx.try_recv().unwrap(), Event::ReloadSettings);
        click(&mut cx, "interval-30m");
        assert_eq!(next_save(&rx), None);
        click(&mut cx, "interval-3h");
        assert_eq!(next_save(&rx), Some(minutes(180)));
        cx.simulate_keystrokes("i i");
        assert_eq!(next_save(&rx), Some(minutes(15)));
        assert_eq!(next_save(&rx), Some(minutes(30)));
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn the_tray_icon_control_saves_its_choice(cx: &mut TestAppContext) {
        let (tx, rx) = async_channel::unbounded();
        let handle = panel_with_events(cx, true, sample(), tx);
        let mut cx = VisualTestContext::from_window(handle.into(), cx);
        cx.run_until_parked();
        click(&mut cx, "settings");
        click(&mut cx, "tray-always");
        assert_eq!(next_save(&rx), None);
        click(&mut cx, "tray-updates");
        assert_eq!(next_save(&rx), Some(Change::HideIdleIcon(true)));
        cx.simulate_keystrokes("t");
        assert_eq!(next_save(&rx), Some(Change::HideIdleIcon(false)));
    }

    #[gpui::test]
    fn reloaded_colors_reach_an_open_panel(cx: &mut TestAppContext) {
        let handle = layer_panel(cx, true, sample());
        let mut settings = Settings {
            theme: Some(Theme::Dark),
            ..Default::default()
        };
        settings.dark.background = Some(0x1e1e2e);
        settings.light.background = Some(0xeff1f5);
        handle
            .update(cx, |panel, window, cx| {
                panel.set_settings(settings, window, cx);
                assert_eq!(panel.palette().background, 0x1e1e2e);
            })
            .unwrap();
    }

    #[gpui::test]
    async fn a_new_panel_uses_the_saved_theme_or_the_system(cx: &mut TestAppContext) {
        let app = cx.update(|cx| cx.to_async());
        // The test platform reports a light desktop.
        for (theme, shown) in [(Some(Theme::Dark), Theme::Dark), (None, Theme::Light)] {
            let events = async_channel::unbounded().0;
            let settings = Settings {
                theme,
                ..Default::default()
            };
            let handle = open(true, events, sample(), settings, &app).await.unwrap();
            handle
                .update(cx, |panel, _, _| assert_eq!(panel.theme(), shown))
                .unwrap();
        }
    }

    #[gpui::test]
    fn open_panel_resizes_when_results_or_warnings_change(cx: &mut TestAppContext) {
        let handle = layer_panel(cx, true, Updates::default());
        let mut cx = VisualTestContext::from_window(handle.into(), cx);
        for (result, height) in [
            (
                Report::Partial((*sample().packages).clone(), "Offline".into()),
                550.,
            ),
            (Report::Complete((*sample().packages).clone()), 492.),
            (Report::Complete(vec![package("firefox")].into()), 222.),
            (Report::Complete(vec![].into()), 136.),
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
            (*state.packages).clone(),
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
        let handle = panel_with_events(cx, true, state.clone(), tx);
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

    fn window_panel(cx: &mut TestAppContext, state: Updates) -> WindowHandle<Panel> {
        let events = async_channel::unbounded().0;
        cx.open_window(size(px(720.), px(800.)), |window, cx| {
            let mut panel = Panel::new(
                Placement::Window,
                true,
                events,
                state,
                Settings::default(),
                window,
                cx,
            );
            panel.backend = Arc::<repos::tests::Fake>::default();
            panel
        })
    }

    #[gpui::test]
    fn a_full_window_is_an_ordinary_resizable_one(cx: &mut TestAppContext) {
        let options = cx.update(|cx| Placement::Window.options(true, &sample(), cx));
        assert_eq!(options.kind, WindowKind::Normal);
        assert!(options.is_movable && options.is_resizable);
        assert_eq!(options.window_decorations, Some(WindowDecorations::Server));
        assert_eq!(options.window_min_size, Some(size(px(440.), px(480.))));
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn the_button_beside_the_gear_and_f11_switch_both_ways(cx: &mut TestAppContext) {
        let (tx, rx) = async_channel::unbounded();
        let handle = panel_with_events(cx, true, sample(), tx);
        let mut cx = VisualTestContext::from_window(handle.into(), cx);
        cx.run_until_parked();
        let button = cx.debug_bounds("full-window").unwrap();
        assert!(button.right() <= cx.debug_bounds("settings").unwrap().left());
        click(&mut cx, "full-window");
        cx.simulate_keystrokes("f11");
        assert_eq!(rx.try_recv().unwrap(), Event::FullWindow(true));
        assert_eq!(rx.try_recv().unwrap(), Event::FullWindow(true));

        let handle = window_panel(&mut cx, sample());
        handle
            .update(&mut cx, |panel, _, _| {
                let (tx, rx) = async_channel::unbounded();
                panel.events = tx;
                panel.switch_window();
                assert_eq!(rx.try_recv().unwrap(), Event::FullWindow(false));
                // Not while a repository change would lose its result.
                panel.repos.busy = Some(Kind::Copr);
                panel.switch_window();
                assert!(rx.is_empty());
            })
            .unwrap();
    }

    #[cfg(debug_assertions)]
    #[gpui::test]
    fn a_full_window_fills_itself_and_never_collapses(cx: &mut TestAppContext) {
        let handle = window_panel(cx, sample());
        let mut cx = VisualTestContext::from_window(handle.into(), cx);
        cx.run_until_parked();
        cx.simulate_mouse_move(point(px(-10.), px(-10.)), None, Modifiers::default());
        assert_eq!(window_size(&mut cx, handle), size(px(720.), px(800.)));
        // More rows than the small panel's six, down to a footer at the bottom.
        assert!(cx.debug_bounds("row-9").is_some());
        assert!(cx.debug_bounds("refresh").unwrap().bottom() > px(760.));

        // A page is what the window shows, not the panel's six rows.
        cx.simulate_keystrokes("pagedown");
        cx.run_until_parked();
        assert!(cx.debug_bounds("row-12").is_some());
        assert!(cx.debug_bounds("row-6").is_none());

        handle
            .update(&mut cx, |panel, window, cx| {
                panel.set_updates(Updates::default(), window, cx)
            })
            .unwrap();
        cx.run_until_parked();
        assert!(cx.debug_bounds("refresh").unwrap().bottom() > px(760.));
    }

    #[gpui::test]
    async fn switching_keeps_the_view_and_the_authorization(cx: &mut TestAppContext) {
        let app = cx.update(|cx| cx.to_async());
        let events = async_channel::unbounded().0;
        let backend = Arc::<repos::tests::Fake>::default();
        let small = layer_panel(cx, true, sample());
        small
            .update(cx, |panel, window, cx| {
                panel.backend = backend.clone();
                panel.toggle_settings(window, cx);
                panel.toggle_repos(Kind::Copr, window, cx);
            })
            .unwrap();
        cx.run_until_parked();

        let mut current = small;
        for (full, stays_open) in [(true, false), (false, true)] {
            let next = switch(
                current,
                full,
                stays_open,
                events.clone(),
                sample(),
                Settings::default(),
                &app,
            )
            .await
            .unwrap();
            cx.run_until_parked();
            assert!(current.update(cx, |_, _, _| ()).is_err(), "Left open");
            assert_eq!(cx.windows().len(), 1);
            next.update(cx, |panel, _, _| {
                assert_eq!(panel.is_window(), full);
                assert!(panel.stays_open && panel.settings_open);
                assert_eq!(panel.collapsed(), [true, false, true]);
            })
            .unwrap();
            // Held by this test and the one panel, so the helper was never dropped.
            assert_eq!(Arc::strong_count(&backend), 2);
            current = next;
        }

        // A repeated request leaves the window alone.
        let same = switch(
            current,
            false,
            true,
            events,
            sample(),
            Settings::default(),
            &app,
        )
        .await
        .unwrap();
        assert_eq!(same, current);
    }

    #[test]
    fn only_presses_at_the_border_resize() {
        let window = size(px(720.), px(800.));
        for (x, y, edge) in [
            (0., 0., Some(ResizeEdge::TopLeft)),
            (719., 0., Some(ResizeEdge::TopRight)),
            (2., 799., Some(ResizeEdge::BottomLeft)),
            (719., 799., Some(ResizeEdge::BottomRight)),
            (2., 400., Some(ResizeEdge::Left)),
            (718., 400., Some(ResizeEdge::Right)),
            (300., 1., Some(ResizeEdge::Top)),
            (300., 795., Some(ResizeEdge::Bottom)),
            (6., 6., None),
            (300., 400., None),
        ] {
            let found = resize_edge(point(px(x), px(y)), window);
            assert_eq!(format!("{found:?}"), format!("{edge:?}"), "{x}, {y}");
        }
    }
}
