const UNIT: &str = include_str!("../data/fedora-updates-applet.service");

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
