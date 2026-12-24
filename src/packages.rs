//! The package updates, stored compactly.
//!
//! A check can list hundreds of packages. Here their text shares one buffer, each package is
//! a 16-byte row of offsets into it, and the few distinct architectures and repositories are
//! stored once, instead of five heap strings for every package.

use std::{cmp::Ordering, fmt};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// One update, borrowed from a [`Packages`] list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Package<'a> {
    pub name: &'a str,
    pub arch: &'a str,
    pub version: &'a str,
    pub repo: &'a str,
    /// `application//branch` of a Flatpak. RPMs have none.
    pub app_id: Option<&'a str>,
}

#[derive(Clone, Copy)]
struct Row {
    /// Where the name starts in the text. The version and app ID follow it.
    start: u32,
    name: u16,
    version: u16,
    app_id: u16,
    arch: u16,
    repo: u16,
}

#[derive(Clone, Default)]
pub struct Packages {
    text: String,
    rows: Vec<Row>,
    /// Architectures and repository labels, each once.
    labels: Vec<Box<str>>,
}

/// Cuts text no real package has, rather than let a length wrap around.
fn bounded(text: &str) -> &str {
    &text[..text.floor_char_boundary(usize::from(u16::MAX))]
}

fn view<'a>(text: &'a str, labels: &'a [Box<str>], row: &Row) -> Package<'a> {
    let name = row.start as usize;
    let version = name + usize::from(row.name);
    let app_id = version + usize::from(row.version);
    let end = app_id + usize::from(row.app_id);
    Package {
        name: &text[name..version],
        arch: &labels[usize::from(row.arch)],
        version: &text[version..app_id],
        repo: &labels[usize::from(row.repo)],
        app_id: (row.app_id > 0).then(|| &text[app_id..end]),
    }
}

impl Packages {
    /// Room for this many packages whose text adds up to about `text` bytes.
    pub fn with_capacity(packages: usize, text: usize) -> Self {
        Self {
            text: String::with_capacity(text),
            rows: Vec::with_capacity(packages),
            labels: Vec::new(),
        }
    }

    fn intern(&mut self, label: &str) -> u16 {
        let found = self.labels.iter().position(|known| **known == *label);
        let index = found.unwrap_or_else(|| {
            // A system has a handful of architectures and repositories, never this many.
            if self.labels.len() < usize::from(u16::MAX) {
                self.labels.push(label.into());
            }
            self.labels.len() - 1
        });
        index as u16
    }

    pub fn push(&mut self, package: Package<'_>) {
        let (name, version) = (bounded(package.name), bounded(package.version));
        let app_id = bounded(package.app_id.unwrap_or_default());
        let row = Row {
            start: self.text.len() as u32,
            name: name.len() as u16,
            version: version.len() as u16,
            app_id: app_id.len() as u16,
            arch: self.intern(package.arch),
            repo: self.intern(package.repo),
        };
        for part in [name, version, app_id] {
            self.text.push_str(part);
        }
        self.rows.push(row);
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Panics past the end, as indexing a slice does.
    pub fn get(&self, index: usize) -> Package<'_> {
        view(&self.text, &self.labels, &self.rows[index])
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = Package<'_>> + Clone {
        self.rows
            .iter()
            .map(|row| view(&self.text, &self.labels, row))
    }

    /// Sorts stably, then keeps the first of each run of packages that are the `same`.
    pub fn sort_dedup(
        &mut self,
        order: impl Fn(Package<'_>, Package<'_>) -> Ordering,
        same: impl Fn(Package<'_>, Package<'_>) -> bool,
    ) {
        let Self { text, rows, labels } = self;
        rows.sort_by(|a, b| order(view(text, labels, a), view(text, labels, b)));
        rows.dedup_by(|a, b| same(view(text, labels, a), view(text, labels, b)));
    }

    /// Returns the unused room to the allocator, as a list is kept until the next check.
    pub fn shrink_to_fit(&mut self) {
        self.text.shrink_to_fit();
        self.rows.shrink_to_fit();
        self.labels.shrink_to_fit();
    }
}

impl<'a> Extend<Package<'a>> for Packages {
    fn extend<T: IntoIterator<Item = Package<'a>>>(&mut self, packages: T) {
        packages.into_iter().for_each(|package| self.push(package));
    }
}

impl<'a> FromIterator<Package<'a>> for Packages {
    fn from_iter<T: IntoIterator<Item = Package<'a>>>(packages: T) -> Self {
        let mut list = Self::default();
        list.extend(packages);
        list
    }
}

impl<'a> From<Vec<Package<'a>>> for Packages {
    fn from(packages: Vec<Package<'a>>) -> Self {
        packages.into_iter().collect()
    }
}

/// As a list of packages, which is rebuilt on the other side.
impl Serialize for Packages {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        fn fields(p: Package<'_>) -> (&str, &str, &str, &str, Option<&str>) {
            (p.name, p.arch, p.version, p.repo, p.app_id)
        }
        serializer.collect_seq(self.iter().map(fields))
    }
}

impl<'de> Deserialize<'de> for Packages {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // Owned, as text with escapes cannot be borrowed.
        let rows =
            Vec::<(String, String, String, String, Option<String>)>::deserialize(deserializer)?;
        let mut packages = Self::default();
        for (name, arch, version, repo, app_id) in &rows {
            packages.push(Package {
                name,
                arch,
                version,
                repo,
                app_id: app_id.as_deref(),
            });
        }
        packages.shrink_to_fit();
        Ok(packages)
    }
}

/// The same packages in the same order, however they were put together.
impl PartialEq for Packages {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

impl Eq for Packages {}

impl fmt::Debug for Packages {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_list().entries(self.iter()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package<'a>(name: &'a str, app_id: Option<&'a str>) -> Package<'a> {
        Package {
            name,
            arch: "x86_64",
            version: "1.0-1.fc45",
            repo: "updates",
            app_id,
        }
    }

    #[test]
    fn packages_come_back_as_they_went_in() {
        let given = [
            package("bash", None),
            package("Flatseal", Some("com.github.tchx84.Flatseal//stable")),
            Package {
                name: "Überschrift",
                arch: "noarch",
                version: "",
                repo: "copr:copr.fedorainfracloud.org:a:b",
                app_id: None,
            },
        ];
        let list: Packages = given.into_iter().collect();
        assert_eq!(list.len(), 3);
        assert_eq!(list.iter().collect::<Vec<_>>(), given);
        assert_eq!(list.get(1), given[1]);
        assert!(!list.is_empty() && Packages::default().is_empty());
    }

    #[test]
    fn repeated_architectures_and_repositories_are_stored_once() {
        let names: Vec<_> = (0..500).map(|i| format!("package-{i}")).collect();
        let list: Packages = names.iter().map(|name| package(name, None)).collect();
        assert_eq!(list.labels.len(), 2);
        assert_eq!(size_of::<Row>(), 16);
        // The text and one row each, with no allocation per package.
        let text: usize = names.iter().map(|name| name.len() + 10).sum();
        assert_eq!(list.text.len(), text);
    }

    #[test]
    fn equality_ignores_how_a_list_was_built() {
        let (a, b) = (package("a", None), package("b", None));
        let b = Package {
            repo: "fedora",
            ..b
        };
        let straight = Packages::from(vec![a, b]);
        let mut reordered = Packages::from(vec![b, a]);
        assert_ne!(straight, reordered);
        reordered.sort_dedup(|x, y| x.name.cmp(y.name), |_, _| false);
        assert_eq!(straight, reordered);
    }

    #[test]
    fn sorting_is_stable_and_keeps_the_first_of_duplicates() {
        let mut list: Packages = [("b", "1"), ("a", "first"), ("b", "2"), ("a", "second")]
            .into_iter()
            .map(|(name, version)| Package {
                version,
                ..package(name, None)
            })
            .collect();
        list.sort_dedup(|x, y| x.name.cmp(y.name), |x, y| x.name == y.name);
        let kept: Vec<_> = list.iter().map(|p| (p.name, p.version)).collect();
        assert_eq!(kept, [("a", "first"), ("b", "1")]);
    }

    #[test]
    fn absurdly_long_text_is_cut_at_a_character() {
        let long = "é".repeat(40_000);
        let list: Packages = [package(&long, None), package("next", None)]
            .into_iter()
            .collect();
        assert_eq!(list.get(0).name.len(), usize::from(u16::MAX) - 1);
        assert_eq!(list.get(1).name, "next");
    }
}
