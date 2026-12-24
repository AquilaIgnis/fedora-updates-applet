//! The fonts the panel loads.
//!
//! GPUI reads every installed font as the panel starts, which after a boot is most of the time
//! it takes to open. The applet hands the panel a folder of links to the ones it has a use
//! for: the default font's family, and the files fontconfig falls back through for what that
//! lacks, which between them have every character the installed fonts have. fontdb, under
//! GPUI, takes its list of folders from the file that FONTCONFIG_FILE names.

use std::{
    collections::{BTreeSet, HashSet},
    env, fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, Read, Seek, SeekFrom},
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    process::Command,
};

use crate::programs;

/// Families GPUI tries for a font it cannot find, of those Linux systems have. It panics if
/// none of them loads.
const GPUI_FALLBACKS: [&str; 4] = ["Adwaita Sans", "Cantarell", "Noto Sans", "DejaVu Sans"];

/// Below the folder that [`build`] is given.
const CONFIG: &str = "fonts.conf";
const LINKS: &str = "links";

/// What a panel is to load and draw with.
#[derive(Debug)]
pub struct Fonts {
    /// The default sans-serif family, which the panel draws with.
    family: String,
    folder: PathBuf,
}

impl Fonts {
    /// Tells the panel `command` of them. Not if one has gone since, as after an update of the
    /// font packages: the panel loads every font then.
    pub fn apply(&self, command: &mut Command) {
        let config = self.folder.join(CONFIG);
        let complete = config.is_file()
            && fs::read_dir(self.folder.join(LINKS)).is_ok_and(|mut links| {
                links.all(|link| link.is_ok_and(|link| link.path().is_file()))
            });
        if complete {
            command.env("FONTCONFIG_FILE", config).arg(&self.family);
        }
    }
}

/// Looks for what the panel needs, in some 15 ms. `None` leaves it to load every font.
pub fn prepare() -> Option<Fonts> {
    // Someone's own choice of fonts stands.
    if env::var_os("FONTCONFIG_FILE").is_some() {
        return None;
    }
    // Private to the user, and gone with the session.
    let runtime = PathBuf::from(env::var_os("XDG_RUNTIME_DIR")?);
    if !runtime.is_absolute() {
        return None;
    }
    build(&runtime.join(programs::APPLET).join("fonts"), fontconfig)
        .inspect_err(|error| eprintln!("The panel will load every font ({error})."))
        .ok()
}

/// Runs one of fontconfig's tools.
fn fontconfig(program: &str, arguments: &[&str]) -> io::Result<String> {
    let failed = |reason: String| io::Error::other(format!("{program}: {reason}"));
    let output = Command::new(program)
        .args(arguments)
        .output()
        .map_err(|error| failed(error.to_string()))?;
    if !output.status.success() {
        return Err(failed(output.status.to_string()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Fills `folder` with what the panel needs, asking `run` what fontconfig says.
fn build(
    folder: &Path,
    mut run: impl FnMut(&str, &[&str]) -> io::Result<String>,
) -> io::Result<Fonts> {
    const FORMAT: &str = "%{file}\t%{family[0]}\t%{weight}\t%{width}\t%{slant}\t%{spacing}\n";
    // Best first: the default font, then whatever adds characters to those before it.
    let chain = run(
        "/usr/bin/fc-match",
        &["--sort", "--format", FORMAT, "sans-serif"],
    )?;
    let installed = run("/usr/bin/fc-list", &["--format", FORMAT])?;
    let Some(family) = chain
        .lines()
        .next()
        .and_then(|line| line.split('\t').nth(1))
    else {
        return Err(io::Error::other("fontconfig has no default font"));
    };
    let chain: Vec<_> = faces(&chain).collect();
    let installed: Vec<_> = faces(&installed).collect();
    let fallbacks: HashSet<&str> = chain.iter().map(|face| face.family).collect();
    // All of the default family, for its weights and styles, and of GPUI's own fallbacks. Of
    // the other families in the chain, the bold face too, or their names are never bold.
    let more = installed.iter().filter(|face| {
        face.family == family
            || GPUI_FALLBACKS.contains(&face.family)
            || face.for_names && fallbacks.contains(face.family)
    });
    let mut files = BTreeSet::new();
    for face in chain.iter().chain(more) {
        if drawable(face.file) {
            files.insert(face.file);
            continue;
        }
        // A colour font GPUI cannot draw makes way for others of its family that it can.
        let others: Vec<_> = installed
            .iter()
            .filter(|other| other.family == face.family && drawable(other.file))
            .map(|other| other.file)
            .collect();
        if others.is_empty() {
            files.insert(face.file);
        } else {
            files.extend(others);
        }
    }
    if files.is_empty() {
        return Err(io::Error::other("fontconfig lists no usable font"));
    }
    let links = folder.join(LINKS);
    link(&links, &files)?;
    // Renamed into place, so that a starting panel never reads half of it.
    let written = folder.join(format!("{CONFIG}.{}", std::process::id()));
    fs::write(&written, config(&links))?;
    fs::rename(written, folder.join(CONFIG))?;
    Ok(Fonts {
        family: family.to_owned(),
        folder: folder.to_owned(),
    })
}

/// A face as fontconfig describes it.
struct Face<'a> {
    file: &'a Path,
    family: &'a str,
    /// Upright, regular or bold, of normal width and not monospace: what a name is drawn in.
    /// Monospace families are in the chain for their symbols and icons.
    for_names: bool,
}

/// The faces in fontconfig's answer that are in files fontdb loads.
fn faces(said: &str) -> impl Iterator<Item = Face<'_>> {
    said.lines().filter_map(|line| {
        let mut fields = line.split('\t');
        let file = Path::new(fields.next()?);
        let family = fields.next()?;
        let [weight, width, slant, spacing] = std::array::from_fn(|_| fields.next().unwrap_or(""));
        // As fontconfig numbers them: regular and bold, normal, roman, monospace.
        let for_names =
            matches!(weight, "80" | "200") && width == "100" && slant == "0" && spacing != "100";
        loadable(file).then_some(Face {
            file,
            family,
            for_names,
        })
    })
}

/// Whether it is a kind of file that fontdb loads, and there at all.
fn loadable(file: &Path) -> bool {
    let known = |extension: &str| {
        ["ttf", "ttc", "otf", "otc"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    };
    file.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(known)
        && file.is_file()
}

/// Whether GPUI can draw its glyphs. Its renderer has nothing for COLR version 1, which
/// Fedora's emoji font is made of, and shows a blank for such a glyph.
fn drawable(file: &Path) -> bool {
    !only_colr_1(file).unwrap_or(false)
}

fn only_colr_1(file: &Path) -> io::Result<bool> {
    let mut file = fs::File::open(file)?;
    // A font starts with the number of its tables, then a record for each.
    let mut header = [0; 12];
    file.read_exact(&mut header)?;
    let mut colour = None;
    for _ in 0..u16::from_be_bytes([header[4], header[5]]) {
        let mut record = [0; 16];
        file.read_exact(&mut record)?;
        match &record[..4] {
            // Bitmaps, which it does draw.
            b"CBDT" | b"sbix" => return Ok(false),
            b"COLR" => {
                colour = Some(u32::from_be_bytes([
                    record[8], record[9], record[10], record[11],
                ]));
            }
            _ => {}
        }
    }
    let Some(offset) = colour else {
        return Ok(false);
    };
    file.seek(SeekFrom::Start(offset.into()))?;
    // The version, and the number of glyphs also described the way version 0 does.
    let mut table = [0; 4];
    file.read_exact(&mut table)?;
    Ok(u16::from_be_bytes([table[0], table[1]]) >= 1 && table[2..] == [0, 0])
}

/// Makes `folder` hold a link to each of `files` and nothing else. What is wanted stays in
/// place throughout, for a panel that may be reading it.
fn link(folder: &Path, files: &BTreeSet<&Path>) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    let mut wanted = HashSet::new();
    for file in files {
        let mut hasher = DefaultHasher::new();
        file.hash(&mut hasher);
        let name = PathBuf::from(format!("{:016x}", hasher.finish()))
            .with_extension(file.extension().unwrap_or_default());
        match symlink(file, folder.join(&name)) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
        wanted.insert(name.into_os_string());
    }
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if !wanted.contains(&entry.file_name()) {
            match fs::remove_file(entry.path()) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
    }
    Ok(())
}

/// A fontconfig file that names `folder` and nothing else.
fn config(folder: &Path) -> String {
    let folder = folder
        .display()
        .to_string()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        "<?xml version=\"1.0\"?>\n\
         <!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n\
         <fontconfig><dir>{folder}</dir></fontconfig>\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    /// An empty folder for one test.
    fn scratch(name: &str) -> PathBuf {
        let folder = env::temp_dir().join(format!("applet-fonts-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// Stands in for fontconfig: `chain` for fc-match and `installed` for fc-list, each row a
    /// file in `directory`, which is created, and what is said of it from the family on. A
    /// family alone is an upright proportional regular face.
    fn says<'a>(
        directory: &'a Path,
        chain: &'a [(&str, &str)],
        installed: &'a [(&str, &str)],
    ) -> impl FnMut(&str, &[&str]) -> io::Result<String> + 'a {
        move |program, _| {
            let rows = if program.ends_with("fc-match") {
                chain
            } else {
                installed
            };
            Ok(rows
                .iter()
                .map(|(file, about)| {
                    let path = directory.join(file);
                    if !file.starts_with("missing") && !path.exists() {
                        fs::write(&path, "").unwrap();
                    }
                    let rest = if about.contains('\t') {
                        ""
                    } else {
                        "\t80\t100\t0\t"
                    };
                    format!("{}\t{about}{rest}\n", path.display())
                })
                .collect())
        }
    }

    /// The names of the files the links in `fonts` lead to.
    fn linked(fonts: &Fonts) -> BTreeSet<String> {
        fs::read_dir(fonts.folder.join(LINKS))
            .unwrap()
            .map(|link| fs::read_link(link.unwrap().path()).unwrap())
            .map(|file| file.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    fn command_with(fonts: &Fonts) -> Command {
        let mut command = Command::new("panel");
        fonts.apply(&mut command);
        command
    }

    #[test]
    fn the_default_family_and_what_it_lacks_are_linked() {
        let directory = scratch("linked");
        let chain = [
            ("regular.ttf", "Sans"),
            ("arabic.OTF", "Arabic"),
            ("symbols.t1", "Type One"),
            ("missing.ttf", "Gone"),
        ];
        let installed = [
            ("regular.ttf", "Sans"),
            ("bold.ttf", "Sans"),
            ("fallback.ttc", "DejaVu Sans"),
            ("unrelated.ttf", "Serif"),
        ];
        let folder = directory.join("fonts");
        let fonts = build(&folder, says(&directory, &chain, &installed)).unwrap();
        assert_eq!(fonts.family, "Sans");
        assert_eq!(
            linked(&fonts),
            ["arabic.OTF", "bold.ttf", "fallback.ttc", "regular.ttf"]
                .map(String::from)
                .into()
        );

        // A later look follows what has changed, and repeating it changes nothing.
        for _ in 0..2 {
            let fonts = build(&folder, says(&directory, &chain[..1], &installed[..2])).unwrap();
            assert_eq!(
                linked(&fonts),
                ["bold.ttf", "regular.ttf"].map(String::from).into()
            );
        }
        fs::remove_dir_all(directory).unwrap();
    }

    /// The start of a font file holding one table of this name, which begins as `table`.
    fn font(name: &[u8; 4], table: [u16; 2]) -> Vec<u8> {
        let mut font = vec![0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        font.extend_from_slice(name);
        // Checksum, then where the table is and its length.
        font.extend([0; 4]);
        font.extend(28_u32.to_be_bytes());
        font.extend(4_u32.to_be_bytes());
        font.extend(table.into_iter().flat_map(u16::to_be_bytes));
        font
    }

    #[test]
    fn fallback_families_come_with_their_bold_face() {
        let directory = scratch("bold");
        let chain = [
            ("regular.ttf", "Sans"),
            ("arabic.ttf", "Arabic"),
            ("code.ttf", "Code\t80\t100\t0\t100"),
        ];
        let installed = [
            ("arabic-bold.ttf", "Arabic\t200\t100\t0\t"),
            ("arabic-light.ttf", "Arabic\t50\t100\t0\t"),
            ("arabic-italic.ttf", "Arabic\t200\t100\t100\t"),
            ("arabic-narrow.ttf", "Arabic\t200\t75\t0\t"),
            ("code-bold.ttf", "Code\t200\t100\t0\t100"),
            // Every face of the default family is wanted.
            ("italic.ttf", "Sans\t80\t100\t100\t"),
        ];
        let fonts = build(
            &directory.join("fonts"),
            says(&directory, &chain, &installed),
        )
        .unwrap();
        assert_eq!(
            linked(&fonts),
            [
                "arabic-bold.ttf",
                "arabic.ttf",
                "code.ttf",
                "italic.ttf",
                "regular.ttf"
            ]
            .map(String::from)
            .into()
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn only_colour_fonts_of_version_1_cannot_be_drawn() {
        let directory = scratch("drawable");
        let file = directory.join("font.ttf");
        for (name, table, expected) in [
            (b"COLR", [1, 0], false),
            (b"COLR", [0, 9], true),
            // Both ways, so the older one draws.
            (b"COLR", [1, 9], true),
            (b"CBDT", [3, 0], true),
            (b"glyf", [1, 0], true),
        ] {
            fs::write(&file, font(name, table)).unwrap();
            assert_eq!(drawable(&file), expected, "{name:?} {table:?}");
        }
        // Not for this to judge.
        fs::write(&file, "").unwrap();
        assert!(drawable(&file));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_colour_font_gpui_cannot_draw_makes_way_for_one_it_can() {
        let directory = scratch("colour");
        fs::write(directory.join("vectors.ttf"), font(b"COLR", [1, 0])).unwrap();
        fs::write(directory.join("bitmaps.ttf"), font(b"CBDT", [3, 0])).unwrap();
        let chain = [("regular.ttf", "Sans"), ("vectors.ttf", "Emoji")];
        let installed = [("vectors.ttf", "Emoji"), ("bitmaps.ttf", "Emoji")];
        let folder = directory.join("fonts");
        let fonts = build(&folder, says(&directory, &chain, &installed)).unwrap();
        assert_eq!(
            linked(&fonts),
            ["bitmaps.ttf", "regular.ttf"].map(String::from).into()
        );

        // With no other, it stays, as it would with every font loaded.
        let fonts = build(&folder, says(&directory, &chain, &installed[..1])).unwrap();
        assert_eq!(
            linked(&fonts),
            ["regular.ttf", "vectors.ttf"].map(String::from).into()
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn the_panel_is_told_the_fonts_only_while_they_are_all_there() {
        let directory = scratch("told");
        let chain = [("regular.ttf", "Sans"), ("other.ttf", "Other")];
        let folder = directory.join("fonts");
        let fonts = build(&folder, says(&directory, &chain, &[])).unwrap();
        let command = command_with(&fonts);
        assert_eq!(
            command.get_envs().collect::<Vec<_>>(),
            [(
                OsStr::new("FONTCONFIG_FILE"),
                Some(folder.join(CONFIG).as_os_str())
            )]
        );
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["Sans"]);

        fs::remove_file(directory.join("other.ttf")).unwrap();
        let command = command_with(&fonts);
        assert_eq!(command.get_envs().count(), 0);
        assert_eq!(command.get_args().count(), 0);
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn no_font_at_all_is_an_error() {
        let directory = scratch("none");
        let folder = directory.join("fonts");
        for chain in [&[][..], &[("missing.ttf", "Sans")]] {
            assert!(build(&folder, says(&directory, chain, &[])).is_err());
        }
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_folder_name_is_escaped() {
        let config = config(Path::new("/run/a&<b>"));
        assert!(
            config.contains("<dir>/run/a&amp;&lt;b&gt;</dir>"),
            "{config}"
        );
    }

    /// With the real fontconfig, and fontdb reading the result as it does under GPUI. That
    /// takes its environment, so the reading is done by this test run again.
    #[test]
    fn fontdb_loads_only_the_linked_fonts() {
        const NAME: &str = "fonts::tests::fontdb_loads_only_the_linked_fonts";
        if let Ok(family) = env::var("APPLET_TEST_FONT_FAMILY") {
            let mut fonts = fontdb::Database::new();
            fonts.load_system_fonts();
            let linked = PathBuf::from(env::var_os("APPLET_TEST_FONT_LINKS").unwrap());
            let targets: HashSet<PathBuf> = fs::read_dir(linked)
                .unwrap()
                .map(|link| fs::canonicalize(link.unwrap().path()).unwrap())
                .collect();
            assert!(!fonts.is_empty());
            for face in fonts.faces() {
                let fontdb::Source::File(file) = &face.source else {
                    panic!("{:?} is not from a file", face.source);
                };
                assert!(targets.contains(file), "{} is not linked", file.display());
            }
            let query = fontdb::Query {
                families: &[fontdb::Family::Name(&family)],
                ..Default::default()
            };
            assert!(fonts.query(&query).is_some(), "{family} is not loaded");
            println!("loaded {} faces", fonts.len());
            return;
        }
        let directory = scratch("fontdb");
        let fonts = build(&directory, fontconfig).unwrap();
        let mut command = Command::new(env::current_exe().unwrap());
        command
            .args(["--exact", NAME, "--nocapture"])
            .env("FONTCONFIG_FILE", directory.join(CONFIG))
            .env("APPLET_TEST_FONT_FAMILY", &fonts.family)
            .env("APPLET_TEST_FONT_LINKS", directory.join(LINKS));
        let output = command.output().unwrap();
        let told = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{told}");
        assert!(told.contains("loaded "), "The test did not run: {told}");
        fs::remove_dir_all(directory).unwrap();
    }
}
