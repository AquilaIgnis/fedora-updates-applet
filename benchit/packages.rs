//! The package list: one buffer with offsets, against the five strings per package it
//! replaced. Also what Huffman coding could still save.
//!
//!     cargo bench --bench packages
#![allow(dead_code)]
mod counting;
#[path = "../src/dnf.rs"]
mod dnf;
#[path = "../src/packages.rs"]
mod packages;

use std::{
    cmp::Reverse,
    collections::BinaryHeap,
    hint::black_box,
    time::{Duration, Instant},
};

/// The list as of commit 243dbcc, with the parser that filled it.
mod before {
    pub struct Package {
        pub name: String,
        pub arch: String,
        pub version: String,
        pub repo: String,
        pub app_id: Option<String>,
    }

    pub fn parse(stdout: &[u8]) -> Vec<Package> {
        let rows = std::str::from_utf8(stdout).unwrap();
        let mut packages = Vec::new();
        for row in rows.lines().filter(|line| !line.is_empty()) {
            let fields: Vec<_> = row.split('\t').collect();
            let [name, arch, version, repo] = fields[..] else {
                panic!("{row}");
            };
            assert!(
                !fields
                    .iter()
                    .any(|s| s.is_empty() || s.contains(char::is_whitespace))
            );
            packages.push(Package {
                name: name.into(),
                arch: arch.into(),
                version: version.into(),
                repo: repo.into(),
                app_id: None,
            });
        }
        packages.sort_by(|a, b| (&a.name, &a.arch).cmp(&(&b.name, &b.arch)));
        packages.dedup_by(|a, b| a.name == b.name && a.arch == b.arch);
        packages
    }
}

/// Rows shaped like `dnf5 repoquery` output.
fn output(count: usize) -> String {
    let stems = [
        "python3",
        "libreoffice",
        "kf6",
        "qt6-qtbase",
        "mesa",
        "kernel",
        "glibc",
        "perl",
    ];
    let ends = ["", "-libs", "-devel", "-common", "-core", "-data"];
    let repos = [
        "updates",
        "updates",
        "fedora",
        "copr:copr.fedorainfracloud.org:solopasha:hyprland",
    ];
    (0..count)
        .map(|i| {
            // Scrambled, so there is sorting to do.
            let i = i * 7919 % count;
            format!(
                "{}-{i}{}\t{}\t{}.{}.{}-1.fc45\t{}\n",
                stems[i % 8],
                ends[i % 6],
                ["x86_64", "noarch", "i686"][i % 3],
                i % 9,
                i % 40,
                i % 7,
                repos[i % 4],
            )
        })
        .collect()
}

fn median(mut run: impl FnMut()) -> Duration {
    let mut times: Vec<_> = (0..51)
        .map(|_| {
            let start = Instant::now();
            run();
            start.elapsed()
        })
        .collect();
    times.sort();
    times[times.len() / 2]
}

/// Bytes an optimal Huffman code of single bytes needs for this text, without its table.
fn huffman(text: &[u8]) -> usize {
    let mut counts = [0usize; 256];
    text.iter().for_each(|&byte| counts[usize::from(byte)] += 1);
    let mut nodes: BinaryHeap<_> = counts.into_iter().filter(|&n| n > 0).map(Reverse).collect();
    // Every merge of two subtrees adds one bit to each byte under them.
    let mut bits = 0;
    while nodes.len() > 1 {
        let (Reverse(a), Reverse(b)) = (nodes.pop().unwrap(), nodes.pop().unwrap());
        bits += a + b;
        nodes.push(Reverse(a + b));
    }
    bits.div_ceil(8)
}

fn main() {
    for count in [300, 3000] {
        let rows = output(count);
        let (old, old_use) = counting::count(|| before::parse(rows.as_bytes()));
        let (new, new_use) = counting::count(|| dnf::parse(rows.as_bytes()).unwrap());
        assert_eq!(old.len(), new.len());
        let old_time = median(|| drop(black_box(before::parse(black_box(rows.as_bytes())))));
        let new_time = median(|| drop(black_box(dnf::parse(black_box(rows.as_bytes())))));

        println!("{count} packages            before      after");
        println!(
            "  bytes kept       {:>12} {:>10}",
            old_use.kept, new_use.kept
        );
        println!(
            "  peak while parsing {:>10} {:>10}",
            old_use.peak, new_use.peak
        );
        println!(
            "  allocations      {:>12} {:>10}",
            old_use.allocations, new_use.allocations
        );
        println!("  parse time       {old_time:>12.1?} {new_time:>10.1?}");

        let text: String = new.iter().flat_map(|p| [p.name, p.version]).collect();
        println!(
            "  names and versions: {} bytes, {} as Huffman codes",
            text.len(),
            huffman(text.as_bytes())
        );
    }
}
