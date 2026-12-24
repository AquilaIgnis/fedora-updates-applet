//! How `dnf copr` names repositories.

use crate::repo::Entry;

const DEFAULT_HUB: &str = "copr.fedorainfracloud.org";

/// Accepts only plain `hub/owner/project` names. The root helper relies on this.
pub fn valid_spec(spec: &str) -> bool {
    let word = |text: &str, extra: char| {
        !text.is_empty()
            && !text.starts_with(['-', '.'])
            && text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c) || c == extra)
    };
    let parts: Vec<_> = spec.split('/').collect();
    let [hub, owner, project] = parts[..] else {
        return false;
    };
    word(hub, '.') && word(owner.strip_prefix('@').unwrap_or(owner), '.') && word(project, ':')
}

/// Reads `dnf copr list`: one `hub/owner/project` per line, followed by optional flags.
pub fn parse_list(output: &str) -> Vec<Entry> {
    output
        .lines()
        .filter_map(|line| {
            let (id, flags) = line.split_once(' ').unwrap_or((line, ""));
            // The usual Fedora hub goes without saying.
            let name = id
                .strip_prefix(DEFAULT_HUB)
                .and_then(|rest| rest.strip_prefix('/'))
                .unwrap_or(id);
            valid_spec(id).then(|| Entry {
                id: id.into(),
                name: name.into(),
                detail: id.into(),
                enabled: !flags.contains("(disabled)"),
                removable: true,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_output_keeps_the_id_and_enabled_state() {
        let repos = parse_list(
            "copr.fedorainfracloud.org/atim/lazygit\n\
             copr.fedorainfracloud.org/solopasha/hyprland (disabled)\n\
             copr.fedorainfracloud.org/tofik/nwg-shell [eternal_deps]\n\
             copr.example.org/@group/app [multilib] (disabled)\n\
             Some unrelated warning\n\n",
        );
        let seen: Vec<_> = repos.iter().map(|r| (&*r.name, r.enabled)).collect();
        assert_eq!(
            seen,
            [
                ("atim/lazygit", true),
                ("solopasha/hyprland", false),
                ("tofik/nwg-shell", true),
                ("copr.example.org/@group/app", false),
            ]
        );
    }

    #[test]
    fn specs_that_could_be_options_or_paths_are_rejected() {
        for spec in [
            "hub.org/owner/project",
            "hub.org/@group/project:custom:12",
            "hub.org/owner/gtk+",
        ] {
            assert!(valid_spec(spec), "{spec}");
        }
        for spec in [
            "",
            "owner/project",
            "hub/owner/project/extra",
            "--installroot=/tmp/owner/project",
            "hub/../project",
            "hub/owner/..",
            "hub/owner/-y",
            "hub/owner/a b",
            "hub/owner/a;b",
            "hub/owner/a\nremove",
            "hub//project",
            "hub/@/project",
        ] {
            assert!(!valid_spec(spec), "{spec:?}");
        }
    }
}
