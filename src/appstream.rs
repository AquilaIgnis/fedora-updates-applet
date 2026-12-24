//! The new versions of Flatpak updates, read from the AppStream catalogs Flatpak keeps.
//!
//! `flatpak remote-ls` can report them, but asking it for names or versions makes it load
//! every catalog whole, Flathub's being over 50 MB of XML: close to 500 MB of memory on every
//! check. Only the newest release of each pending ref is needed, so it is read here in one
//! pass through a buffer the size of the largest entry, with SIMD searches.

use std::{
    collections::HashMap,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

use flate2::read::GzDecoder;
use memchr::{memchr, memmem};

const END: &[u8] = b"</component>";
/// Flathub's largest entry is 308 KB. Anything far beyond that is not a catalog.
const LIMIT: usize = 16 << 20;

/// Refs such as `app/org.example.App/x86_64/stable`, each with its version once found.
pub type Wanted<'a> = HashMap<&'a str, Option<String>>;

/// The catalog of a remote in one installation, uncompressed where Flatpak left it so.
pub fn catalog(installation: &Path, remote: &str, arch: &str) -> Option<PathBuf> {
    let directory = installation.join("appstream").join(remote).join(arch);
    [
        "active/appstream.xml",
        "active/appstream.xml.gz",
        // Remotes of OCI images, such as Fedora's.
        "appstream.xml",
        "appstream.xml.gz",
    ]
    .into_iter()
    .map(|file| directory.join(file))
    .find(|path| path.is_file())
}

/// Fills in what one catalog file knows of the refs still without a version.
pub fn read(path: &Path, wanted: &mut Wanted) -> io::Result<()> {
    let file = File::open(path)?;
    if path.extension().is_some_and(|extension| extension == "gz") {
        scan(GzDecoder::new(file), wanted)
    } else {
        scan(file, wanted)
    }
}

/// Stops reading as soon as every ref has its version.
pub fn scan(mut reader: impl Read, wanted: &mut Wanted) -> io::Result<()> {
    let end = memmem::Finder::new(END);
    let mut missing = wanted.values().filter(|version| version.is_none()).count();
    let mut buffer = vec![0; 64 << 10];
    let (mut filled, mut searched) = (0, 0);
    while missing > 0 {
        let read = reader.read(&mut buffer[filled..])?;
        if read == 0 {
            break;
        }
        filled += read;
        let mut start = 0;
        while missing > 0
            && let Some(at) = end.find(&buffer[searched..filled])
        {
            let stop = searched + at + END.len();
            if component(&buffer[start..stop], wanted) {
                missing -= 1;
            }
            (start, searched) = (stop, stop);
        }
        // Keeps the unfinished entry, whose end may be half read.
        buffer.copy_within(start..filled, 0);
        filled -= start;
        searched = filled.saturating_sub(END.len() - 1);
        if filled == buffer.len() {
            if filled >= LIMIT {
                return Err(io::Error::other("an entry of the catalog is too large"));
            }
            buffer.resize(2 * filled, 0);
        }
    }
    Ok(())
}

/// Records the version of one entry if its ref is wanted. The bundle names the ref, and
/// comes after the releases.
fn component(xml: &[u8], wanted: &mut Wanted) -> bool {
    let Some(bundle) = memmem::rfind(xml, b"<bundle ") else {
        return false;
    };
    let Some(slot) = text_of(&xml[bundle..]).and_then(|name| wanted.get_mut(name)) else {
        return false;
    };
    if slot.is_some() {
        return false;
    }
    // The first release listed is the newest.
    *slot = Some(first_version(&xml[..bundle]).unwrap_or_default());
    true
}

/// The text of the element that starts here.
fn text_of(element: &[u8]) -> Option<&str> {
    let start = memchr(b'>', element)? + 1;
    let end = start + memchr(b'<', &element[start..])?;
    std::str::from_utf8(&element[start..end]).ok()
}

fn first_version(xml: &[u8]) -> Option<String> {
    const TAG: &[u8] = b"<release";
    const KEY: &[u8] = b"version=\"";
    let start = memmem::find_iter(xml, TAG)
        // Not the `<releases>` around them.
        .find(|&at| xml.get(at + TAG.len()).is_some_and(u8::is_ascii_whitespace))?;
    let tag = &xml[start..start + memchr(b'>', &xml[start..])?];
    let value = memmem::find_iter(tag, KEY).find(|&at| tag[at - 1].is_ascii_whitespace())?;
    let value = &tag[value + KEY.len()..];
    let value = std::str::from_utf8(&value[..memchr(b'"', value)?]).ok()?;
    Some(value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write};

    const CATALOG: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<components version="0.8" origin="flatpak">
  <component type="desktop-application">
    <id>org.example.App</id>
    <name>App</name>
    <description xml:lang="pl"><p>&lt;release version="0.0"/&gt;</p></description>
    <releases>
      <release timestamp="2" type="stable" version="2.1"/>
      <release timestamp="1" version="2.0"/>
    </releases>
    <bundle type="flatpak" runtime="org.example.Platform/x86_64/1">app/org.example.App/x86_64/stable</bundle>
  </component>
  <component type="desktop-application">
    <id>org.example.App</id>
    <releases>
      <release api-version="9" version="3.0~beta"
        timestamp="3"></release>
    </releases>
    <bundle type="flatpak">app/org.example.App/x86_64/beta</bundle>
  </component>
  <component type="runtime">
    <id>org.example.Platform</id>
    <bundle type="flatpak">runtime/org.example.Platform/x86_64/1</bundle>
  </component>
</components>
"#;

    const REFS: [&str; 4] = [
        "app/org.example.App/x86_64/stable",
        "app/org.example.App/x86_64/beta",
        "runtime/org.example.Platform/x86_64/1",
        "app/org.example.Missing/x86_64/stable",
    ];

    fn wanted() -> Wanted<'static> {
        REFS.map(|name| (name, None)).into_iter().collect()
    }

    fn found(wanted: &Wanted) -> [Option<String>; 4] {
        REFS.map(|name| wanted[name].clone())
    }

    fn expected() -> [Option<String>; 4] {
        [
            Some("2.1".into()),
            Some("3.0~beta".into()),
            Some("".into()),
            None,
        ]
    }

    /// Hands out a few bytes at a time, so every tag is split across reads.
    struct Trickle<'a>(&'a [u8]);

    impl Read for Trickle<'_> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let count = buffer.len().min(7).min(self.0.len());
            buffer[..count].copy_from_slice(&self.0[..count]);
            self.0 = &self.0[count..];
            Ok(count)
        }
    }

    #[test]
    fn the_newest_release_of_each_wanted_ref_is_found() {
        let mut all = wanted();
        scan(CATALOG.as_bytes(), &mut all).unwrap();
        assert_eq!(found(&all), expected());

        let mut trickled = wanted();
        scan(Trickle(CATALOG.as_bytes()), &mut trickled).unwrap();
        assert_eq!(found(&trickled), expected());
    }

    #[test]
    fn an_entry_larger_than_the_buffer_is_read_whole() {
        let padding = format!("<p>{}</p>", "word ".repeat(100_000));
        let catalog = CATALOG.replacen("<releases>", &format!("{padding}<releases>"), 1);
        let mut all = wanted();
        scan(catalog.as_bytes(), &mut all).unwrap();
        assert_eq!(found(&all), expected());
    }

    #[test]
    fn a_version_already_known_is_kept() {
        let mut all = wanted();
        all.insert(REFS[0], Some("from another catalog".into()));
        scan(CATALOG.as_bytes(), &mut all).unwrap();
        assert_eq!(all[REFS[0]].as_deref(), Some("from another catalog"));
        assert_eq!(all[REFS[1]].as_deref(), Some("3.0~beta"));
    }

    #[test]
    fn reading_stops_once_everything_is_found() {
        // Fails if anything past the first entry is asked for.
        struct Stop(usize);
        impl Read for Stop {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                let first = CATALOG.find("</component>").unwrap() + "</component>".len();
                assert_eq!(self.0, 0, "Read on");
                buffer[..first].copy_from_slice(&CATALOG.as_bytes()[..first]);
                self.0 = first;
                Ok(first)
            }
        }
        let mut one: Wanted = [(REFS[0], None)].into_iter().collect();
        scan(Stop(0), &mut one).unwrap();
        assert_eq!(one[REFS[0]].as_deref(), Some("2.1"));
    }

    #[test]
    fn catalogs_are_found_and_read_compressed_or_not() {
        let root = std::env::temp_dir().join(format!("applet-appstream-{}", std::process::id()));
        let oci = root.join("appstream/fedora/x86_64");
        let deployed = root.join("appstream/flathub/x86_64/active");
        fs::create_dir_all(&oci).unwrap();
        fs::create_dir_all(&deployed).unwrap();
        let mut packed = flate2::write::GzEncoder::new(Vec::new(), Default::default());
        packed.write_all(CATALOG.as_bytes()).unwrap();
        fs::write(oci.join("appstream.xml.gz"), packed.finish().unwrap()).unwrap();
        fs::write(deployed.join("appstream.xml.gz"), "not read").unwrap();
        fs::write(deployed.join("appstream.xml"), CATALOG).unwrap();

        assert_eq!(catalog(&root, "missing", "x86_64"), None);
        assert_eq!(
            catalog(&root, "flathub", "x86_64"),
            Some(deployed.join("appstream.xml"))
        );
        for remote in ["fedora", "flathub"] {
            let mut all = wanted();
            read(&catalog(&root, remote, "x86_64").unwrap(), &mut all).unwrap();
            assert_eq!(found(&all), expected(), "{remote}");
        }
        fs::remove_dir_all(root).unwrap();
    }
}
