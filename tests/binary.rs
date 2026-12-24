//! What the linker was asked for. The applet also runs as root, as its helper, so tuning the
//! programs must not cost them any of their hardening.

use std::fs;

const APPLET: &str = env!("CARGO_BIN_EXE_fedora-updates-applet");
const PANEL: &str = env!("CARGO_BIN_EXE_fedora-updates-applet-panel");

const ET_DYN: u64 = 3;
const PT_LOAD: u64 = 1;
const PT_DYNAMIC: u64 = 2;
const PT_GNU_STACK: u64 = 0x6474_e551;
const PT_GNU_RELRO: u64 = 0x6474_e552;
const PF_EXECUTE: u64 = 1;
const DT_NEEDED: u64 = 1;
const DT_STRTAB: u64 = 5;
const DT_FLAGS: u64 = 30;
const DT_RELRSZ: u64 = 35;
const DT_RELR: u64 = 36;
const DT_FLAGS_1: u64 = 0x6fff_fffb;
const DF_BIND_NOW: u64 = 0x8;
const DF_1_PIE: u64 = 0x0800_0000;

struct Segment {
    kind: u64,
    flags: u64,
    offset: usize,
    address: u64,
    size: usize,
}

struct Elf {
    bytes: Vec<u8>,
    kind: u64,
    segments: Vec<Segment>,
    dynamic: Vec<(u64, u64)>,
}

/// The number of `size` bytes at `at`, little-endian.
fn number(bytes: &[u8], at: usize, size: usize) -> u64 {
    let mut value = [0; 8];
    value[..size].copy_from_slice(&bytes[at..at + size]);
    u64::from_le_bytes(value)
}

impl Elf {
    /// Reads a program under test, which is a 64-bit little-endian ELF on Fedora.
    fn read(path: &str) -> Self {
        let bytes = fs::read(path).unwrap();
        assert_eq!(&bytes[..6], b"\x7fELF\x02\x01");
        let field = |at, size| number(&bytes, at, size);
        let (table, size, count) = (field(32, 8), field(54, 2), field(56, 2));
        let segments: Vec<_> = (0..count)
            .map(|index| {
                let at = (table + index * size) as usize;
                Segment {
                    kind: field(at, 4),
                    flags: field(at + 4, 4),
                    offset: field(at + 8, 8) as usize,
                    address: field(at + 16, 8),
                    size: field(at + 32, 8) as usize,
                }
            })
            .collect();
        let found = segments
            .iter()
            .find(|segment| segment.kind == PT_DYNAMIC)
            .expect("a dynamic segment");
        let dynamic = (found.offset..found.offset + found.size)
            .step_by(16)
            .map(|at| (field(at, 8), field(at + 8, 8)))
            .take_while(|&(tag, _)| tag != 0)
            .collect();
        Self {
            kind: field(16, 2),
            segments,
            dynamic,
            bytes,
        }
    }

    fn entry(&self, tag: u64) -> Option<u64> {
        self.dynamic
            .iter()
            .find(|entry| entry.0 == tag)
            .map(|entry| entry.1)
    }

    fn segment(&self, kind: u64) -> Option<&Segment> {
        self.segments.iter().find(|segment| segment.kind == kind)
    }

    /// The names of the shared libraries it is linked to.
    fn libraries(&self) -> Vec<&str> {
        // Their names are in a table given by address, which the segment that loads it
        // turns into a place in the file.
        let table = self.entry(DT_STRTAB).expect("a string table");
        let load = self
            .segments
            .iter()
            .find(|segment| {
                let end = segment.address + segment.size as u64;
                segment.kind == PT_LOAD && (segment.address..end).contains(&table)
            })
            .expect("the string table is loaded");
        let start = load.offset + (table - load.address) as usize;
        self.dynamic
            .iter()
            .filter(|entry| entry.0 == DT_NEEDED)
            .map(|&(_, name)| {
                let text = &self.bytes[start + name as usize..];
                let end = text.iter().position(|&byte| byte == 0).unwrap();
                std::str::from_utf8(&text[..end]).unwrap()
            })
            .collect()
    }
}

#[test]
fn both_programs_stay_hardened() {
    for path in [APPLET, PANEL] {
        let elf = Elf::read(path);
        assert_eq!(elf.kind, ET_DYN, "{path}");
        let flags = elf.entry(DT_FLAGS_1).unwrap_or(0);
        assert_ne!(flags & DF_1_PIE, 0, "{path} is not PIE");
        // Full RELRO: relocations are applied at load time and then made read-only.
        assert!(elf.segment(PT_GNU_RELRO).is_some(), "{path}: no RELRO");
        let flags = elf.entry(DT_FLAGS).unwrap_or(0);
        assert_ne!(flags & DF_BIND_NOW, 0, "{path} binds lazily");
        let stack = elf.segment(PT_GNU_STACK).expect("stack permissions");
        assert_eq!(stack.flags & PF_EXECUTE, 0, "{path}: executable stack");
    }
}

#[test]
fn relative_relocations_are_packed() {
    for path in [APPLET, PANEL] {
        let elf = Elf::read(path);
        assert!(elf.entry(DT_RELR).is_some(), "{path}: no DT_RELR");
        assert!(elf.entry(DT_RELRSZ).is_some_and(|size| size > 0));
    }
}

/// The panel's libraries would otherwise stay loaded for as long as the applet runs, which
/// is what keeping the two apart is for.
#[test]
fn only_the_panel_links_the_windowing_libraries() {
    let (applet, panel) = (Elf::read(APPLET), Elf::read(PANEL));
    for library in ["libxcb.so.1", "libxkbcommon.so.0"] {
        assert!(panel.libraries().contains(&library), "{library}");
        assert!(!applet.libraries().contains(&library), "{library}");
    }
}
