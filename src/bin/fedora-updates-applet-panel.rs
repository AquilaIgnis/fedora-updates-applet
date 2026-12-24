//! The panel, started by the applet. It and the applet are built from the library.

use std::process::ExitCode;

fn main() -> ExitCode {
    fedora_updates_applet::run_panel()
}
