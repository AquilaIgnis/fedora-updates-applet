//! What the applet and the process showing its panel say to each other.
//!
//! The panel runs in a process of its own, so that the memory its GPU and fonts need is
//! returned when it closes. They share one socket and write a JSON message on each line.

use std::io::{self, BufRead, BufReader, Read, Write};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    install,
    settings::{Change, Settings},
    updates::Updates,
};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub enum ToPanel {
    /// The first message.
    Open {
        /// Asked for, rather than opened for want of a tray.
        stays_open: bool,
        tray_online: bool,
        updates: Updates,
        settings: Settings,
    },
    /// The open panel was asked for again. `list` if by the user, who wants the updates.
    Show {
        list: bool,
    },
    Updates(Updates),
    Settings(Settings),
    TrayOnline(bool),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum FromPanel {
    Check {
        refresh: bool,
    },
    Save(Change),
    ReloadSettings,
    ReposChanged,
    Install(install::Event),
    /// A `Show` was acted on.
    Shown,
    /// The window is closed. The process may stay to finish what it started.
    Closed,
    /// No window could be opened.
    Failed,
}

/// Writes one message as a line.
pub fn write(stream: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    stream.write_all(&line)
}

/// Passes on messages until the other side closes. A line that is not one is reported and
/// skipped.
pub fn read<T: DeserializeOwned>(stream: impl Read, mut receive: impl FnMut(T)) {
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        match serde_json::from_str(&line) {
            Ok(message) => receive(message),
            Err(error) => eprintln!("Unreadable message ({error})."),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        dnf::Report,
        install::{Event, Source},
        packages::Package,
        settings::Theme,
        updates::package,
    };
    use std::time::Duration;

    fn round_trip<T: Serialize + DeserializeOwned>(messages: &[T]) -> Vec<T> {
        let mut bytes = Vec::new();
        for message in messages {
            write(&mut bytes, message).unwrap();
        }
        assert_eq!(
            bytes.iter().filter(|&&b| b == b'\n').count(),
            messages.len()
        );
        let mut back = Vec::new();
        read(&*bytes, |message| back.push(message));
        back
    }

    fn state() -> Updates {
        let app = Package {
            name: "Überschrift \"quoted\"\twith a tab",
            app_id: Some("org.example.App//stable"),
            repo: "Flatpak flathub",
            ..package("")
        };
        let mut updates = Updates::default();
        updates.finish(Report::Partial(
            vec![package("bash"), app].into(),
            "First line\nsecond line".into(),
        ));
        updates.apply_install(&Event::Started {
            system: true,
            flatpak: true,
        });
        updates.apply_install(&Event::Progress(
            Source::System,
            "a-0:1-1.noarch 40% | 1 B/s | 1 MiB | ?".into(),
        ));
        assert_eq!(updates.activity.items.len(), 1);
        updates.apply_install(&Event::Finished(Source::System, Err("a\nb".into())));
        updates
    }

    fn settings() -> Settings {
        let mut settings = Settings {
            theme: Some(Theme::Dark),
            check_interval: Duration::from_secs(3 * 60 * 60),
            flatpak: false,
            hide_idle_icon: true,
            ..Default::default()
        };
        settings.dark.background = Some(0x1e1e2e);
        settings.light.control_active = Some(0);
        settings
    }

    #[test]
    fn everything_the_panel_is_told_arrives_intact() {
        let messages = [
            ToPanel::Open {
                stays_open: true,
                tray_online: false,
                updates: state(),
                settings: settings(),
            },
            ToPanel::Show { list: true },
            ToPanel::Updates(state()),
            ToPanel::Updates(Updates::default()),
            ToPanel::Settings(settings()),
            ToPanel::TrayOnline(true),
        ];
        assert_eq!(round_trip(&messages), messages);
    }

    #[test]
    fn everything_the_panel_asks_arrives_intact() {
        let messages = [
            FromPanel::Check { refresh: true },
            FromPanel::Save(Change::Theme(None)),
            FromPanel::Save(Change::CheckInterval(Duration::from_secs(900))),
            FromPanel::Save(Change::Flatpak(false)),
            FromPanel::Save(Change::HideIdleIcon(true)),
            FromPanel::ReloadSettings,
            FromPanel::ReposChanged,
            FromPanel::Install(Event::Refused("no".into())),
            FromPanel::Install(Event::Progress(Source::Flatpak, "90%\r".into())),
            FromPanel::Shown,
            FromPanel::Closed,
            FromPanel::Failed,
        ];
        assert_eq!(round_trip(&messages), messages);
    }

    #[test]
    fn a_line_that_is_not_a_message_is_skipped() {
        let mut found = Vec::new();
        read(
            &b"\"Shown\"\nwarning from a driver\n{\"Check\":{}}\n\"Closed\"\n\"Fail"[..],
            |message: FromPanel| found.push(message),
        );
        assert_eq!(found, [FromPanel::Shown, FromPanel::Closed]);
    }
}
