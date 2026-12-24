use std::process::{Command, Stdio};

/// The panel mode is the applet's own. Anyone else is turned away, before a window system is
/// even needed.
#[test]
fn the_panel_mode_refuses_to_run_by_hand() {
    let output = Command::new(env!("CARGO_BIN_EXE_fedora-updates-applet"))
        .arg("--panel")
        .stdin(Stdio::null())
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .unwrap();
    let told = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{told}");
    assert!(told.contains("only for the applet's own use"), "{told}");
}
