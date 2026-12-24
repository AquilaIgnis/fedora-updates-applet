use std::{
    path::Path,
    process::{Command, Stdio},
};

/// Runs the panel program by hand, and returns what it says as it gives up.
fn turned_away(arguments: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_fedora-updates-applet-panel"))
        .args(arguments)
        .stdin(Stdio::null())
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .unwrap();
    let told = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(!output.status.success(), "{told}");
    assert!(told.contains("only for the applet's own use"), "{told}");
    told
}

/// The applet looks for the panel beside itself, under its own name plus "-panel".
#[test]
fn the_panel_is_built_beside_the_applet() {
    let applet = Path::new(env!("CARGO_BIN_EXE_fedora-updates-applet"));
    let wanted = applet.with_file_name(concat!(env!("CARGO_PKG_NAME"), "-panel"));
    assert_eq!(
        wanted,
        Path::new(env!("CARGO_BIN_EXE_fedora-updates-applet-panel"))
    );
}

/// The panel is the applet's own. Anyone else is turned away, before a window system is
/// even needed.
#[test]
fn the_panel_refuses_to_run_by_hand() {
    assert!(!turned_away(&[]).contains("other sources"));
    // The build the applet would name, but no applet on the standard input.
    assert!(!turned_away(&[env!("BUILD_ID")]).contains("other sources"));
}

#[test]
fn the_panel_says_when_another_build_starts_it() {
    assert!(turned_away(&["0000000000000000"]).contains("built from other sources"));
}
