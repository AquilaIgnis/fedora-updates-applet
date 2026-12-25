//! The RPM spec repeats things that are written elsewhere, which this keeps it in step with.

use std::{fs, path::Path};

const SPEC: &str = include_str!("../project.spec");
const UNIT: &str = include_str!("../data/fedora-updates-applet.service");
const NAME: &str = env!("CARGO_PKG_NAME");

/// The first word after each line's `tag:`.
fn tags(tag: &str) -> impl Iterator<Item = &str> {
    SPEC.lines().filter_map(move |line| {
        line.strip_prefix(tag)?
            .strip_prefix(':')?
            .split_whitespace()
            .next()
    })
}

/// The lines of the section that starts with `%name`.
fn section(name: &str) -> impl Iterator<Item = &'static str> {
    SPEC.lines()
        .skip_while(move |line| *line != name)
        .skip(1)
        .take_while(|line| !line.is_empty())
}

#[test]
fn name_and_version_are_the_packages() {
    assert_eq!(tags("Name").collect::<Vec<_>>(), [NAME]);
    // The spec is only used to build a tag. Between tags the crate is at a -dev version and
    // the spec keeps the last release. The copr workflow refuses to build while they differ.
    if !env!("CARGO_PKG_VERSION_PRE").starts_with("dev") {
        assert_eq!(
            tags("Version").collect::<Vec<_>>(),
            [env!("CARGO_PKG_VERSION")]
        );
    }
}

#[test]
fn the_programs_the_startup_files_and_the_license_are_packaged() {
    let files: Vec<_> = section("%files").collect();
    for file in [
        "%{_bindir}/%{name}",
        "%{_bindir}/%{name}-panel",
        "%{_userunitdir}/%{name}.service",
        "%license License LICENSE.dependencies",
        "%config(noreplace) %{_sysconfdir}/xdg/autostart/%{name}.desktop",
    ] {
        assert!(files.contains(&file), "{file}");
    }
}

#[test]
fn the_installed_unit_runs_the_installed_applet() {
    let script = SPEC
        .lines()
        .find_map(|line| line.strip_prefix("sed 's|"))
        .expect("the unit is rewritten");
    let mut parts = script.split('|');
    // A percent sign is doubled in a spec.
    let from = parts.next().unwrap().replace("%%", "%");
    let to = parts.next().unwrap();
    assert!(UNIT.contains(&from), "{from} is not in the unit");
    let command = format!("ExecStart=%{{_bindir}}/{NAME} --daemon");
    assert!(
        UNIT.replace(&from, to).lines().any(|line| line == command),
        "{command}"
    );
}

/// COPR downloads the crates as it builds, so there is no tarball of them. What it gets is
/// held to Cargo.lock.
#[test]
fn the_crates_are_downloaded_as_cargo_lock_says() {
    assert_eq!(SPEC.lines().filter(|l| l.starts_with("Source")).count(), 1);
    assert!(section("%prep").any(|line| line == "%{__cargo} fetch --locked"));
    assert!(section("%check").any(|line| line.starts_with("%cargo_test -- --locked ")));
}

/// `%cargo_install` rewrote Cargo.lock, then took newer crates and linked all of it again.
#[test]
fn install_copies_what_was_built() {
    let copy = "install -Dpm0755 -t %{buildroot}%{_bindir} target/rpm/%{name} \
                target/rpm/%{name}-panel";
    assert!(section("%install").any(|line| line == copy), "{copy}");
    assert!(!SPEC.contains("\n%cargo_install"));
}

/// Linking both at once took more than 16 GB.
#[test]
fn the_programs_are_linked_one_at_a_time() {
    let builds: Vec<_> = section("%build")
        .filter(|line| line.starts_with("%cargo_build"))
        .collect();
    assert_eq!(
        builds,
        [
            "%cargo_build -- --bin %{name}",
            "%cargo_build -- --bin %{name}-panel"
        ]
    );
}

/// Building them with it once ran the machine out of memory.
#[test]
fn the_tests_are_built_without_link_time_optimization() {
    let lines: Vec<_> = section("%check").collect();
    let at = |wanted| lines.iter().position(|line| line.starts_with(wanted));
    let off = at("export CARGO_PROFILE_RPM_LTO=off").expect("turned off");
    assert!(off < at("%cargo_test ").expect("the tests run"));
}

/// Without it the applet links the panel's libraries, so tests/binary.rs cannot tell in the
/// build whether the applet that ships does.
#[test]
fn the_shipped_applet_is_checked_for_the_panels_libraries() {
    let check = section("%check").collect::<Vec<_>>().join("\n");
    for part in [
        "--skip only_the_panel_links_the_windowing_libraries",
        "readelf -d %{buildroot}%{_bindir}/%{name} > applet.dynamic",
        "if grep -E 'libxcb|libxkbcommon' applet.dynamic; then\n    exit 1",
    ] {
        assert!(check.contains(part), "{part}");
    }
}

/// The programs under /usr/bin that the sources name, each in quotes.
fn programs(folder: &Path, found: &mut Vec<String>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            programs(&path, found);
            continue;
        }
        let source = fs::read_to_string(&path).unwrap();
        for rest in source.split("\"/usr/bin/").skip(1) {
            found.push(rest.split('"').next().unwrap().to_owned());
        }
    }
}

#[test]
fn every_program_that_is_run_is_depended_on() {
    let mut found = Vec::new();
    programs(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut found,
    );
    assert!(!found.is_empty());
    let needed: Vec<_> = tags("Requires").chain(tags("Recommends")).collect();
    for program in found {
        let package = match program.as_str() {
            "dnf5" => "dnf5",
            "fc-list" | "fc-match" => "fontconfig",
            "flatpak" => "flatpak",
            "pkexec" => "polkit",
            "rpm" => "rpm",
            "systemd-run" => "systemd",
            "timeout" => "coreutils",
            // Itself, as a test names it.
            NAME => continue,
            _ => panic!("which package has /usr/bin/{program}?"),
        };
        assert!(needed.contains(&package), "{package}, for {program}");
    }
    // `dnf5 copr` is a plugin, packaged apart from dnf5.
    assert!(needed.contains(&"dnf5-plugins"));
}
