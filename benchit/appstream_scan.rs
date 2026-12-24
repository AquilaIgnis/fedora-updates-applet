//! Reading versions out of an AppStream catalog: the whole pass, and the SIMD search
//! against scalar ones.
//!
//!     cargo bench --bench appstream_scan [-- CATALOG.xml[.gz]]
//!
//! One wanted ref is missing on purpose, so every pass reads to the end.
// Cargo compiles benchmarks as tests, but without the functions that use the imports.
#![allow(dead_code, unused_imports)]
#[path = "../src/appstream.rs"]
mod appstream;
mod counting;

use std::{
    hint::black_box,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use appstream::Wanted;

const SYSTEM: &str = "/var/lib/flatpak/appstream/flathub/x86_64/active/appstream.xml";
const REFS: [&str; 3] = [
    "app/com.getpostman.Postman/x86_64/stable",
    "app/org.telegram.desktop/x86_64/stable",
    "app/org.example.Missing/x86_64/stable",
];

fn median(mut run: impl FnMut()) -> Duration {
    let mut times: Vec<_> = (0..9)
        .map(|_| {
            let start = Instant::now();
            run();
            start.elapsed()
        })
        .collect();
    times.sort();
    times[times.len() / 2]
}

fn read(path: &Path) -> Wanted<'static> {
    let mut wanted: Wanted = REFS.map(|name| (name, None)).into_iter().collect();
    appstream::read(path, &mut wanted).unwrap();
    wanted
}

fn main() {
    // Cargo passes `--bench` itself.
    let given = std::env::args().skip(1).find(|arg| !arg.starts_with('-'));
    let catalogs = match given {
        Some(path) => vec![PathBuf::from(path)],
        None => [SYSTEM.to_owned(), format!("{SYSTEM}.gz")]
            .map(PathBuf::from)
            .into(),
    };
    for path in &catalogs {
        let size = std::fs::metadata(path).unwrap().len();
        let (wanted, usage) = counting::count(|| read(path));
        let found = wanted.values().filter(|version| version.is_some()).count();
        println!(
            "{}: {:.1} MB, {found} of {} refs",
            path.display(),
            size as f64 / 1e6,
            REFS.len()
        );
        println!(
            "  read and scan {:>10.1?}, peak heap {} bytes",
            median(|| drop(black_box(read(path)))),
            usage.peak
        );
    }

    // The search alone, on the catalog already in memory.
    let path = &catalogs[0];
    if path.extension().is_some_and(|extension| extension == "gz") {
        return;
    }
    let text = std::fs::read_to_string(path).unwrap();
    let needle = "</component>";
    let simd = memchr::memmem::Finder::new(needle);
    let entries = simd.find_iter(text.as_bytes()).count();
    println!("finding the end of {entries} entries");
    let time = median(|| {
        assert_eq!(simd.find_iter(black_box(text.as_bytes())).count(), entries);
    });
    println!("  memchr::memmem (SIMD) {time:>10.1?}");
    let time = median(|| assert_eq!(black_box(&*text).matches(needle).count(), entries));
    println!("  str::matches          {time:>10.1?}");
    let time = median(|| {
        let windows = black_box(text.as_bytes()).windows(needle.len());
        assert_eq!(windows.filter(|w| *w == needle.as_bytes()).count(), entries);
    });
    println!("  byte by byte          {time:>10.1?}");
}
