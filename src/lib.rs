//! The Fedora Updates applet and the panel it opens: two programs built from these modules.
//!
//! The applet stays in the tray. The panel is a process of its own for each opening, so
//! that what GPUI needs is returned when it closes and is no part of the applet.

mod applet;
mod appstream;
mod config;
mod copr;
mod dnf;
mod external;
mod flatpak;
mod fonts;
mod helper;
mod icons;
mod install;
mod instance;
mod packages;
mod panel;
mod panels;
mod programs;
mod progress;
mod protocol;
mod repo;
mod session;
mod settings;
mod theme;
mod tray;
mod updates;

use std::process::ExitCode;

use instance::{Command, Reply};
use protocol::FromPanel;
use settings::Change;

#[derive(Debug, PartialEq)]
enum Event {
    /// The user asked for the panel, from the tray or by launching the applet again.
    Show,
    /// Another launch asked for something over D-Bus.
    Command(Command, Reply),
    /// Install everything listed, with no panel needed.
    InstallAll,
    /// Show the standalone panel if there is still no tray.
    NoTray,
    TrayOnline(bool),
    Check {
        refresh: bool,
    },
    Save(Change),
    ReloadSettings,
    Checked(dnf::Report),
    ReposChanged,
    /// Flatpak checks were turned on or off.
    FlatpakChanged,
    /// Moves the UI into a normal window, or back to the small panel. The panel process does
    /// this itself.
    FullWindow(bool),
    Install(install::Event),
    /// What the panel process with this number says.
    Panel(u64, FromPanel),
    /// The panel process with this number has ended.
    PanelGone(u64),
    Quit,
}

/// Runs the applet program.
pub fn run_applet() -> ExitCode {
    applet::main()
}

/// Runs the panel program, which only the applet starts.
pub fn run_panel() -> ExitCode {
    panel::process::main()
}
