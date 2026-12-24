//! The applet. It and the panel are built from the library.

use std::process::ExitCode;

fn main() -> ExitCode {
    fedora_updates_applet::run_applet()
}
