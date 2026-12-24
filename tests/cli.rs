//! The options that print something and exit, which need no display or session bus.

use std::process::Command;

const APPLET: &str = env!("CARGO_BIN_EXE_fedora-updates-applet");
const VERSION: &str = concat!(env!("CARGO_PKG_NAME"), " ", env!("CARGO_PKG_VERSION"));

/// What the applet prints for `option`, which must succeed and print no error.
fn output(option: &str) -> String {
    let done = Command::new(APPLET)
        .arg(option)
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .output()
        .unwrap();
    assert!(done.status.success(), "{option}: {done:?}");
    assert!(done.stderr.is_empty(), "{option}: {done:?}");
    String::from_utf8(done.stdout).unwrap()
}

#[test]
fn the_version_options_print_only_the_version() {
    for option in ["-v", "--version"] {
        assert_eq!(output(option), format!("{VERSION}\n"), "{option}");
    }
}

#[test]
fn help_starts_with_the_version_and_lists_the_options() {
    for option in ["-h", "--help"] {
        let help = output(option);
        assert_eq!(help.lines().next(), Some(VERSION), "{option}");
        for listed in [
            "--daemon",
            "--window",
            "--check",
            "--install",
            "--status",
            "--quit",
            "-h, --help",
            "-v, --version",
        ] {
            let line = help
                .lines()
                .find(|line| line.starts_with(&format!("  {listed} ")));
            assert!(line.is_some(), "{option}: {listed}");
        }
    }
}
