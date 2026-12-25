//! What DNF is doing with each package, read from the progress bars it draws. The helper
//! has it draw them as for a terminal, so they come among escape sequences.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// Joins the lines of one reading of DNF's output, so that they travel as one message. No
/// cleaned line holds a control character.
pub const SEPARATOR: &str = "\u{1e}";

/// The longest line kept: wider than the terminal DNF is told it has.
const LINE: usize = 300;

/// The words DNF puts before a package while it installs.
const VERBS: [&str; 7] = [
    "Installing",
    "Upgrading",
    "Downgrading",
    "Reinstalling",
    "Removing",
    "Replacing",
    "Cleanup",
];

/// One line, without control characters and the padding of a table.
pub fn clean(line: &str) -> String {
    let words: Vec<String> = line
        .split_whitespace()
        .map(|word| word.chars().filter(|c| !c.is_control()).collect())
        .filter(|word: &String| !word.is_empty())
        .collect();
    words.join(" ").chars().take(LINE).collect()
}

/// The lines of what was written to a terminal. Whatever moved the cursor ends a line.
pub fn lines(output: &str) -> Vec<String> {
    let mut text = String::with_capacity(output.len());
    let mut chars = output.chars();
    while let Some(c) = chars.next() {
        match c {
            '\r' => text.push('\n'),
            '\x1b' => {
                match chars.next() {
                    // A control sequence ends at its first letter or symbol past the digits.
                    Some('[') => {
                        chars.find(|c| matches!(c, '@'..='~'));
                    }
                    // A command to the terminal ends at a bell, or an escape and a backslash.
                    Some(']') => {
                        let end = chars.find(|c| matches!(c, '\x07' | '\x1b'));
                        if end == Some('\x1b') {
                            chars.next();
                        }
                    }
                    _ => {}
                }
                text.push('\n');
            }
            c => text.push(c),
        }
    }
    text.split('\n')
        .map(clean)
        .filter(|line| !line.is_empty())
        .collect()
}

/// A line with a progress bar: `[3/6] subject 40% [====  ] | speed | size | time`. The
/// count and the bar are not always there.
struct Bar<'a> {
    step: Option<(u32, u32)>,
    subject: &'a str,
    percent: u8,
    size: &'a str,
}

fn bar(line: &str) -> Option<Bar<'_>> {
    let (head, tail) = line.split_once('|')?;
    let mut head = head.trim_end();
    if head.ends_with(']') {
        head = head[..head.rfind('[')?].trim_end();
    }
    let (rest, percent) = head.rsplit_once(' ')?;
    let percent = percent.strip_suffix('%')?.parse().ok()?;
    let (step, subject) = match rest.strip_prefix('[') {
        Some(counted) => {
            let (count, subject) = counted.split_once(']')?;
            let (at, of) = count.split_once('/')?;
            let step = (at.trim().parse().ok()?, of.trim().parse().ok()?);
            (Some(step), subject.trim())
        }
        None => (None, rest.trim()),
    };
    let size = tail.split('|').nth(1).unwrap_or_default().trim();
    Some(Bar {
        step,
        subject,
        percent,
        size,
    })
}

/// Whether a cleaned line only says how far something is.
pub fn is_bar(line: &str) -> bool {
    bar(line).is_some()
}

/// The name, version and architecture in `name-epoch:version-release.arch`. The usual epoch,
/// 0, is left out of the version.
fn nevra(text: &str) -> Option<(&str, &str, &str)> {
    if text.contains(' ') {
        return None;
    }
    let (rest, arch) = text.rsplit_once('.')?;
    let (name_version, _release) = rest.rsplit_once('-')?;
    let (name, version) = name_version.rsplit_once('-')?;
    if !version.contains(':') {
        return None;
    }
    let evr = &rest[name.len() + 1..];
    Some((name, evr.strip_prefix("0:").unwrap_or(evr), arch))
}

/// A package DNF has begun to download, or a step of installing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    /// As `name-epoch:version-release.arch`.
    pub package: String,
    /// DNF's word for the step, such as "Upgrading". `None` for a download.
    pub verb: Option<String>,
    pub percent: u8,
    /// How much has been downloaded, as DNF writes it.
    pub size: String,
}

impl Item {
    pub fn done(&self) -> bool {
        self.percent >= 100
    }

    /// The name, version and architecture.
    pub fn parts(&self) -> (&str, &str, &str) {
        nevra(&self.package).unwrap_or((&self.package, "", ""))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    /// As DNF lists them: those finished, then those under way.
    pub items: Arc<Vec<Item>>,
    /// DNF has gone on from downloading to installing.
    pub installing: bool,
}

impl Activity {
    /// Takes in a cleaned line of DNF's output, and returns what it says about the update as
    /// a whole, if anything.
    pub fn read(&mut self, line: &str) -> Option<String> {
        if line == "Running transaction" {
            self.begin_installing();
            return Some(line.into());
        }
        let Some(bar) = bar(line) else {
            // Of what scriptlets print, only which one is running is worth showing.
            return match line.strip_prefix(">>>") {
                Some(rest) => {
                    let rest = rest.trim_start();
                    rest.starts_with("Running ").then(|| rest.into())
                }
                None => Some(line.into()),
            };
        };
        let (verb, package) = match bar.subject.split_once(' ') {
            Some((verb, package)) if VERBS.contains(&verb) => (Some(verb), package),
            _ => (None, bar.subject),
        };
        // Repository metadata and the checks before installing have bars too.
        if nevra(package).is_none() {
            return Some(bar.subject.into());
        }
        if verb.is_some() {
            self.begin_installing();
        } else if self.installing {
            return None;
        }
        self.record(package, verb, bar.percent.min(100), bar.size);
        Some(self.summary(bar.step))
    }

    /// The downloads make way for the steps of installing.
    fn begin_installing(&mut self) {
        if !self.installing {
            self.installing = true;
            self.items = Default::default();
        }
    }

    fn record(&mut self, package: &str, verb: Option<&str>, percent: u8, size: &str) {
        let items = Arc::make_mut(&mut self.items);
        let found = items
            .iter()
            .position(|item| item.package == package && item.verb.as_deref() == verb);
        let at = found.unwrap_or_else(|| {
            items.push(Item {
                package: package.into(),
                verb: verb.map(str::to_owned),
                percent: 0,
                size: String::new(),
            });
            items.len() - 1
        });
        // DNF redraws what has finished, which changes nothing.
        if items[at].done() {
            return;
        }
        items[at].percent = percent;
        items[at].size = size.into();
        if items[at].done() {
            // Up to the others that finished, leaving those under way at the end.
            let item = items.remove(at);
            let finished = items.iter().take_while(|item| item.done()).count();
            items.insert(finished, item);
        }
    }

    fn summary(&self, step: Option<(u32, u32)>) -> String {
        let done = self.items.iter().filter(|item| item.done()).count();
        match (self.installing, step) {
            (true, Some((at, of))) => format!("Installing · step {at} of {of}"),
            (true, None) => "Installing…".into(),
            (false, Some((_, of))) => format!("Downloading · {done} of {of} done"),
            (false, None) => format!("Downloading · {done} done"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // As `dnf5` 5.4.10 wrote these with DNF5_FORCE_INTERACTIVE=1, the padding shortened.
    const DOWNLOADING: &str = "Repositories loaded.\nDownloading Packages:\n\x1b[?25l \
        gcc-0:16.2.1-3.fc45.x86_64   0% [<=>      ] |   1.0   B/s |   0.0   B |  ?     \
        \x1b]9;4;1;0\x1b\\\r\x1b[0J tree-0:2.3.1-2.fc45.x86_64   100% |   5.9 MiB/s |  65.9 KiB |  00m00s\n \
        gcc-0:16.2.1-3.fc45.x86_64   17% [===               ] |   1.0   B/s |   7.7 MiB |  ?     \n \
        vim-common-2:9.2.1514-1.fc45.noarch   28% [=====   ] |   1.0   B/s |   2.5 MiB |  73d17h\
        \x1b]9;4;1;25\x1b\\\x1b[2A\r\x1b[0J vim-common-2:9.2.1514-1.fc45.noarch   100% |  43.8 MiB/s |   8.5 MiB |  00m00s\n";

    const INSTALLING: &str = "Running transaction\n\x1b[?25l\
        [1/6] Verify package files  100% [==================] | 230.0   B/s |   2.0   B |  00m00s\
        \x1b]9;4;1;0\x1b\\\r\x1b[0J[1/6] Verify package files  100% | 153.0   B/s |   2.0   B |  00m00s\n\
        [3/6] Upgrading demo-libgpg-error-0:2.0-1.noarch  100% [==================] | 953.8 MiB/s |   2.9 MiB |  00m00s\n\
        >>> Running %post scriptlet: demo-libgpg-error-0:2.0-1.noarch\x1b]9;4;1;33\x1b\\\x1b[1A\r\x1b[0J\
        >>> Scriptlet output:\n>>> an error occurred: not really\n>>> \n";

    fn read(activity: &mut Activity, output: &str) -> Vec<String> {
        lines(output)
            .iter()
            .filter_map(|line| activity.read(line))
            .collect()
    }

    fn names(activity: &Activity) -> Vec<(&str, u8)> {
        activity
            .items
            .iter()
            .map(|item| (item.parts().0, item.percent))
            .collect()
    }

    #[test]
    fn escape_sequences_and_padding_are_removed() {
        let found = lines(DOWNLOADING);
        assert_eq!(found[0], "Repositories loaded.");
        assert_eq!(
            found[2],
            "gcc-0:16.2.1-3.fc45.x86_64 0% [<=> ] | 1.0 B/s | 0.0 B | ?"
        );
        assert!(found.iter().all(|line| !line.chars().any(char::is_control)));
        assert!(!found.iter().any(|line| line.contains("9;4;")));
        // Cut off in the middle of a sequence.
        assert_eq!(lines("one\x1b]9;4"), ["one"]);
        assert_eq!(lines("one\x1b["), ["one"]);
    }

    #[test]
    fn downloads_are_listed_with_the_finished_ones_first() {
        let mut activity = Activity::default();
        let said = read(&mut activity, DOWNLOADING);
        assert_eq!(
            names(&activity),
            [("tree", 100), ("vim-common", 100), ("gcc", 17)]
        );
        assert!(!activity.installing);
        assert_eq!(said.last().unwrap(), "Downloading · 2 done");
        let gcc = &activity.items[2];
        assert_eq!(gcc.parts(), ("gcc", "16.2.1-3.fc45", "x86_64"));
        assert_eq!((gcc.size.as_str(), gcc.verb.as_deref()), ("7.7 MiB", None));
        // Another epoch is part of the version, as in the list.
        assert_eq!(activity.items[1].parts().1, "2:9.2.1514-1.fc45");
    }

    #[test]
    fn a_redraw_does_not_restart_what_finished() {
        let mut activity = Activity::default();
        activity.read("a-0:1-1.noarch 100% | 1 B/s | 2 MiB | 00m00s");
        activity.read("a-0:1-1.noarch 40% | 1 B/s | 1 MiB | 00m00s");
        assert_eq!(names(&activity), [("a", 100)]);
        assert_eq!(activity.items[0].size, "2 MiB");
    }

    #[test]
    fn a_counted_download_says_how_many_there_are() {
        let mut activity = Activity::default();
        let said = activity.read("[ 1/24] a-0:1-1.noarch 100% | 1 B/s | 2 MiB | 00m00s");
        assert_eq!(said.unwrap(), "Downloading · 1 of 24 done");
    }

    #[test]
    fn installing_replaces_the_downloads_with_its_steps() {
        let mut activity = Activity::default();
        read(&mut activity, DOWNLOADING);
        let said = read(&mut activity, INSTALLING);
        assert!(activity.installing);
        assert_eq!(names(&activity), [("demo-libgpg-error", 100)]);
        assert_eq!(activity.items[0].verb.as_deref(), Some("Upgrading"));
        assert_eq!(
            said,
            [
                "Running transaction",
                "Verify package files",
                "Verify package files",
                "Installing · step 3 of 6",
                "Running %post scriptlet: demo-libgpg-error-0:2.0-1.noarch",
            ]
        );
        // A download drawn late does not come back.
        assert_eq!(activity.read("b-0:1-1.noarch 5% | 1 B/s | 1 B | ?"), None);
        assert_eq!(activity.items.len(), 1);
    }

    /// `benchit/mock_update.py` pretends to be DNF, so it has to stay readable.
    #[test]
    fn the_mock_update_reads_as_an_update() {
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/benchit/mock_update.py");
        let mock = |extra: &[&str]| {
            std::process::Command::new("python3")
                .args(["-I", script, "play", "--print", "--packages=20"])
                .args(extra)
                .output()
        };
        // A build root need not have Python.
        let Ok(output) = mock(&[]) else { return };
        assert!(output.status.success());
        let written = String::from_utf8(output.stdout).unwrap();
        let (download, install) = written.split_once("Running transaction").unwrap();

        let mut activity = Activity::default();
        read(&mut activity, download);
        assert_eq!(activity.items.len(), 20);
        assert!(activity.items.iter().all(Item::done));
        read(&mut activity, &format!("Running transaction{install}"));
        let steps = |verb| {
            let verb = Some(verb);
            let of_verb = activity.items.iter().filter(|i| i.verb.as_deref() == verb);
            of_verb.filter(|item| item.done()).count()
        };
        // Both kernel packages are installed beside the old ones.
        assert_eq!(
            (steps("Installing"), steps("Upgrading"), steps("Removing")),
            (2, 18, 18)
        );

        let failed = mock(&["--fail"]).unwrap();
        assert!(!failed.status.success());
        let written = String::from_utf8(failed.stdout).unwrap();
        assert!(written.contains("Curl error (28)"));
        assert!(!written.contains("Running transaction"));
    }

    #[test]
    fn repository_metadata_is_not_a_package() {
        let mut activity = Activity::default();
        let line = "Fedora 45 - x86_64 - Updates 100% | 2.0 MiB/s | 9.9 MiB | 00m05s";
        assert_eq!(activity.read(line).unwrap(), "Fedora 45 - x86_64 - Updates");
        assert!(activity.items.is_empty() && !activity.installing);
        assert_eq!(
            activity.read("Transaction Summary:").unwrap(),
            "Transaction Summary:"
        );
        assert!(nevra("google-chrome-stable").is_none());
    }
}
