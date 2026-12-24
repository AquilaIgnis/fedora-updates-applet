use async_channel::Sender;
use ksni::{MenuItem, Status, ToolTip, Tray, menu::StandardItem};

use crate::{
    Event, icons,
    updates::{Phase, Updates},
};

const PREVIEW_LIMIT: usize = 12;

pub struct Indicator {
    events: Sender<Event>,
    pub updates: Updates,
    pub hide_when_idle: bool,
}

impl Indicator {
    pub fn new(events: Sender<Event>) -> Self {
        Self {
            events,
            updates: Updates::default(),
            hide_when_idle: false,
        }
    }

    fn send(&self, event: Event) {
        let _ = self.events.try_send(event);
    }
}

impl Tray for Indicator {
    fn id(&self) -> String {
        env!("CARGO_PKG_NAME").into()
    }

    fn title(&self) -> String {
        format!("Fedora Updates · {}", self.updates.summary())
    }

    /// Hosts hide passive items. A check that failed is still worth showing, and a running
    /// check keeps whatever was there, so the icon does not flash at every interval.
    fn status(&self) -> Status {
        let idle = self.updates.packages.is_empty() && self.updates.warning.is_none();
        if self.hide_when_idle && idle {
            Status::Passive
        } else {
            Status::Active
        }
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![icons::tray_icon(&self.updates)]
    }

    fn tool_tip(&self) -> ToolTip {
        let packages = &self.updates.packages;
        let mut lines = Vec::new();
        if let Some(reason) = self.updates.warning.as_deref() {
            lines.push(reason.replace(['<', '>', '&'], " "));
        }
        if !packages.is_empty() && matches!(self.updates.phase, Phase::Checking | Phase::Failed) {
            lines.push("Previous results".to_owned());
        }
        for pkg in packages.iter().take(PREVIEW_LIMIT) {
            // Flatpak names are display names, which an architecture would only clutter.
            let name = match pkg.app_id {
                Some(_) => pkg.name.replace(['<', '>', '&'], " "),
                None => format!("{}.{}", pkg.name, pkg.arch),
            };
            lines.push(format!("{name}  {}", pkg.version));
        }
        if packages.len() > PREVIEW_LIMIT {
            lines.push(format!("… and {} more", packages.len() - PREVIEW_LIMIT));
        }
        ToolTip {
            title: self.title(),
            description: lines.join("\n"),
            ..Default::default()
        }
    }

    fn activate(&mut self, _: i32, _: i32) {
        self.send(Event::Show);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        vec![
            StandardItem {
                label: "Show updates".into(),
                activate: Box::new(|tray: &mut Self| tray.send(Event::Show)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Refresh".into(),
                enabled: !self.updates.checking() && !self.updates.installing(),
                activate: Box::new(|tray: &mut Self| tray.send(Event::Check { refresh: true })),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Quit".into(),
                activate: Box::new(|tray: &mut Self| tray.send(Event::Quit)),
                ..Default::default()
            }
            .into(),
        ]
    }

    fn watcher_online(&self) {
        self.send(Event::TrayOnline(true));
    }

    /// Stays registered, so the icon returns when the bar starts or restarts.
    fn watcher_offline(&self, _: ksni::OfflineReason) -> bool {
        self.send(Event::TrayOnline(false));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{dnf::Report, updates::package};

    #[test]
    fn preview_limits_rows_without_losing_the_total_or_stale_state() {
        let mut tray = Indicator::new(async_channel::unbounded().0);
        assert!(tray.tool_tip().title.contains("Checking"));
        let names: Vec<_> = (0..15).map(|i| format!("rpm-{i}")).collect();
        tray.updates.finish(Report::Complete(
            names.iter().map(|name| package(name)).collect(),
        ));
        let tooltip = tray.tool_tip();
        assert!(tooltip.title.contains("15 updates available"));
        assert!(
            tooltip
                .description
                .starts_with("rpm-0.x86_64  2.0-1.fc45\n")
        );
        assert!(tooltip.description.ends_with("… and 3 more"));
        assert_eq!(tooltip.description.lines().count(), PREVIEW_LIMIT + 1);

        tray.updates.finish(Report::Failed("Offline".into()));
        let tooltip = tray.tool_tip();
        assert!(tooltip.title.contains("failed"));
        assert!(
            tooltip
                .description
                .starts_with("Offline\nPrevious results\n")
        );
    }

    #[test]
    fn partial_results_are_identified_in_both_the_title_and_tooltip() {
        let mut tray = Indicator::new(async_channel::unbounded().0);
        tray.updates.finish(Report::Partial(
            vec![package("rpm")].into(),
            "Copr unavailable".into(),
        ));
        let tip = tray.tool_tip();
        assert!(tip.title.contains("1 update · partial results"));
        assert!(tip.description.starts_with("Copr unavailable\nrpm."));
    }

    #[test]
    fn icon_pixels_have_argb_order_and_change_with_status() {
        let mut tray = Indicator::new(async_channel::unbounded().0);
        let checking = tray.icon_pixmap();
        tray.updates
            .finish(Report::Complete(vec![package("rpm")].into()));
        let available = tray.icon_pixmap();
        assert_ne!(checking[0].data, available[0].data);
        assert_eq!(available[0].data.len(), 48 * 48 * 4);
        assert!(
            available[0]
                .data
                .as_chunks::<4>()
                .0
                .contains(&[255, 0x26, 0x5a, 0xd7])
        );
    }

    #[test]
    fn every_state_draws_its_own_icon_instead_of_naming_a_theme_one() {
        let mut tray = Indicator::new(async_channel::unbounded().0);
        let mut seen = Vec::new();
        let mut check = |tray: &Indicator| {
            // A name would take precedence over the drawn icon in the tray host.
            assert_eq!(tray.icon_name(), "");
            let data = tray.icon_pixmap().remove(0).data;
            assert!(!seen.contains(&data), "Two states look the same");
            seen.push(data);
        };
        check(&tray);
        for report in [
            Report::Complete(vec![package("rpm")].into()),
            Report::Complete(vec![].into()),
            Report::Partial(vec![package("rpm")].into(), "Offline".into()),
            Report::Failed("Offline".into()),
        ] {
            tray.updates.finish(report);
            check(&tray);
        }
    }

    #[test]
    fn the_icon_hides_only_when_asked_and_there_is_nothing_to_report() {
        let mut tray = Indicator::new(async_channel::unbounded().0);
        let shown = |tray: &Indicator| matches!(tray.status(), Status::Active);
        tray.updates.finish(Report::Complete(vec![].into()));
        assert!(shown(&tray), "Off by default");
        tray.hide_when_idle = true;
        assert!(!shown(&tray));
        // Stays hidden through the next check.
        tray.updates.begin();
        assert!(!shown(&tray));

        for report in [
            Report::Complete(vec![package("rpm")].into()),
            Report::Failed("Offline".into()),
            Report::Partial(vec![].into(), "Copr down".into()),
        ] {
            tray.updates.finish(report);
            assert!(shown(&tray));
            tray.updates.begin();
            assert!(shown(&tray));
        }
        tray.updates.finish(Report::Complete(vec![].into()));
        assert!(!shown(&tray));
    }

    #[test]
    fn a_missing_tray_is_waited_for() {
        let (tx, rx) = async_channel::unbounded();
        let tray = Indicator::new(tx);
        assert!(tray.watcher_offline(ksni::OfflineReason::No), "Gave up");
        assert_eq!(rx.try_recv().unwrap(), Event::TrayOnline(false));
        tray.watcher_online();
        assert_eq!(rx.try_recv().unwrap(), Event::TrayOnline(true));
    }

    #[test]
    fn activation_and_menu_send_the_expected_events() {
        let (tx, rx) = async_channel::unbounded();
        let mut tray = Indicator::new(tx);
        tray.activate(0, 0);
        assert_eq!(rx.try_recv().unwrap(), Event::Show);
        assert!(matches!(&tray.menu()[1], MenuItem::Standard(item) if !item.enabled));
        tray.updates.finish(Report::Complete(Default::default()));
        for menu in tray.menu() {
            if let MenuItem::Standard(item) = menu {
                assert!(item.enabled);
                (item.activate)(&mut tray);
            }
        }
        assert_eq!(rx.try_recv().unwrap(), Event::Show);
        assert_eq!(rx.try_recv().unwrap(), Event::Check { refresh: true });
        assert_eq!(rx.try_recv().unwrap(), Event::Quit);
    }
}
