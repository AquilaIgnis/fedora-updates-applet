const UNIT: &str = include_str!("../data/fedora-updates-applet.service");
const AUTOSTART: &str = include_str!("../data/fedora-updates-applet.desktop");

#[test]
fn the_user_service_runs_this_binary_quietly_with_the_session() {
    let command = format!(
        "ExecStart=%h/.cargo/bin/{} --daemon",
        env!("CARGO_PKG_NAME")
    );
    assert!(UNIT.lines().any(|line| line == command), "{command}");
    for line in [
        "PartOf=graphical-session.target",
        "WantedBy=graphical-session.target",
    ] {
        assert!(UNIT.lines().any(|found| found == line), "{line}");
    }
}

/// The installed package starts the applet at login. With `--daemon` it opens no window, also
/// when the service has started it already.
#[test]
fn the_autostart_entry_runs_the_installed_applet_quietly() {
    let command = format!("Exec=/usr/bin/{} --daemon", env!("CARGO_PKG_NAME"));
    for line in ["Type=Application", &command] {
        assert!(AUTOSTART.lines().any(|found| found == line), "{line}");
    }
}
