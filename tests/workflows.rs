//! A workflow copied from another repository can point at files that did not come with it.

use std::{fs, path::Path, process::Command};

#[test]
fn workflows_only_reference_files_that_exist() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for entry in fs::read_dir(root.join(".github/workflows")).unwrap() {
        let path = entry.unwrap().path();
        let workflow = fs::read_to_string(&path).unwrap();
        for word in workflow.split(|c: char| c.is_whitespace() || "'\"=".contains(c)) {
            if word.starts_with(".github/") {
                assert!(
                    root.join(word).exists(),
                    "{} needs {word}, which is missing",
                    path.display()
                );
            }
        }
    }
}

const COPR: &str = include_str!("../.github/workflows/copr.yml");

/// It publishes to a repository people install from, so nothing else may start it.
#[test]
fn copr_is_sent_to_only_by_hand_or_on_a_version_tag() {
    let triggers: Vec<_> = COPR
        .lines()
        .skip_while(|line| *line != "on:")
        .skip(1)
        .take_while(|line| line.starts_with(' '))
        .map(str::trim)
        .collect();
    assert_eq!(triggers, ["push:", "tags: ['v*']", "workflow_dispatch:"]);
}

#[test]
fn a_tag_that_is_not_the_packages_version_is_refused() {
    assert!(COPR.contains(r#"$GITHUB_REF_TYPE == tag && $GITHUB_REF_NAME != "v$version""#));
}

/// Otherwise a -dev build could be published under the last release's version.
#[test]
fn a_crate_that_is_not_at_the_specs_version_is_refused() {
    let read = COPR
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("cargo_version=$("))
        .expect("reads Cargo.toml");
    let done = Command::new("bash")
        .args(["-c", &format!("{read}\necho \"$cargo_version\"")])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(done.stdout).unwrap().trim(),
        env!("CARGO_PKG_VERSION")
    );
    assert!(COPR.contains(r#"if [[ $cargo_version != "$version" ]]; then"#));
}

/// COPR stops in %prep when Cargo.lock lags behind Cargo.toml, as it did for 1.0.2, so the
/// workflow makes the same check first. A test cannot look at the lock file itself: cargo
/// brings it up to date before it builds the tests, unless given --locked.
#[test]
fn a_stale_cargo_lock_is_refused_before_copr_gets_it() {
    let lines: Vec<_> = COPR.lines().map(str::trim).collect();
    let at = |wanted: &str| lines.iter().position(|line| line.starts_with(wanted));
    let check = at("run: cargo fetch --locked").expect("checks Cargo.lock");
    assert!(check < at("rpmbuild -bs ").expect("makes the source RPM"));
    let install = at("run: dnf install ").expect("installs the tools");
    assert!(
        lines[install]
            .split_whitespace()
            .any(|word| word == "cargo")
    );
}

/// The spec downloads the crates as it builds.
#[test]
fn copr_builds_with_network_access() {
    assert!(COPR.contains(r#"copr-cli build --enable-net on "$COPR_PROJECT""#));
}
