//! The applet and the panel are two programs, installed side by side.

use std::{
    io,
    path::{Path, PathBuf},
};

pub const APPLET: &str = env!("CARGO_PKG_NAME");
pub const PANEL: &str = concat!(env!("CARGO_PKG_NAME"), "-panel");

/// Changes with any source file, so the panel can tell whether it was built together with
/// the applet that started it.
pub const BUILD: &str = env!("BUILD_ID");

/// The program of this name beside the one now running.
pub fn find(name: &str) -> io::Result<PathBuf> {
    beside(&std::env::current_exe()?, name)
}

/// An update or rebuild replaces the files of a running applet, and Linux then reports its
/// old path with " (deleted)" added. Taking another name in the same directory drops that,
/// and finds what is there now.
fn beside(running: &Path, name: &str) -> io::Result<PathBuf> {
    let program = running.with_file_name(name);
    if program.is_file() {
        Ok(program)
    } else {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} is missing", program.display()),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn the_other_program_is_found_beside_this_one_even_after_a_rebuild() {
        let directory =
            std::env::temp_dir().join(format!("applet-programs-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join(PANEL), "").unwrap();
        for running in [APPLET.to_owned(), format!("{APPLET} (deleted)")] {
            let found = beside(&directory.join(running), PANEL).unwrap();
            assert_eq!(found, directory.join(PANEL));
        }
        let missing = beside(&directory.join(APPLET), "missing").unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
        assert!(missing.to_string().contains("missing"), "{missing}");
        fs::remove_dir_all(directory).unwrap();
    }
}
