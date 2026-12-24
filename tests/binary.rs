//! What the linker was asked for. The same binary runs as root for the helper, so tuning it
//! must not cost any of its hardening.

use std::fs;

const ET_DYN: u64 = 3;
const PT_DYNAMIC: u64 = 2;
const PT_GNU_STACK: u64 = 0x6474_e551;
const PT_GNU_RELRO: u64 = 0x6474_e552;
const PF_EXECUTE: u64 = 1;
const DT_RELRSZ: u64 = 35;
const DT_RELR: u64 = 36;
const DT_FLAGS: u64 = 30;
const DT_FLAGS_1: u64 = 0x6fff_fffb;
const DF_BIND_NOW: u64 = 0x8;
const DF_1_PIE: u64 = 0x0800_0000;

struct Elf {
    kind: u64,
    /// Type, flags, offset in the file and size there of every program header.
    segments: Vec<(u64, u64, usize, usize)>,
    dynamic: Vec<(u64, u64)>,
}

impl Elf {
    /// Reads the binary under test, which is a 64-bit little-endian ELF on Fedora.
    fn read() -> Self {
        let bytes = fs::read(env!("CARGO_BIN_EXE_fedora-updates-applet")).unwrap();
        assert_eq!(&bytes[..6], b"\x7fELF\x02\x01");
        let number = |at: usize, size: usize| {
            let mut value = [0; 8];
            value[..size].copy_from_slice(&bytes[at..at + size]);
            u64::from_le_bytes(value)
        };
        let (table, size, count) = (number(32, 8), number(54, 2), number(56, 2));
        let segments: Vec<_> = (0..count)
            .map(|index| {
                let at = (table + index * size) as usize;
                (
                    number(at, 4),
                    number(at + 4, 4),
                    number(at + 8, 8) as usize,
                    number(at + 32, 8) as usize,
                )
            })
            .collect();
        let &(_, _, start, length) = segments
            .iter()
            .find(|segment| segment.0 == PT_DYNAMIC)
            .expect("a dynamic segment");
        let dynamic = (start..start + length)
            .step_by(16)
            .map(|at| (number(at, 8), number(at + 8, 8)))
            .take_while(|&(tag, _)| tag != 0)
            .collect();
        Self {
            kind: number(16, 2),
            segments,
            dynamic,
        }
    }

    fn entry(&self, tag: u64) -> Option<u64> {
        self.dynamic
            .iter()
            .find(|entry| entry.0 == tag)
            .map(|entry| entry.1)
    }

    fn segment(&self, kind: u64) -> Option<u64> {
        self.segments
            .iter()
            .find(|segment| segment.0 == kind)
            .map(|segment| segment.1)
    }
}

#[test]
fn the_binary_stays_hardened() {
    let elf = Elf::read();
    assert_eq!(elf.kind, ET_DYN);
    assert_ne!(elf.entry(DT_FLAGS_1).unwrap_or(0) & DF_1_PIE, 0, "not PIE");
    // Full RELRO: relocations are applied at load time and then made read-only.
    assert!(elf.segment(PT_GNU_RELRO).is_some(), "no RELRO");
    assert_ne!(elf.entry(DT_FLAGS).unwrap_or(0) & DF_BIND_NOW, 0, "lazy");
    let stack = elf.segment(PT_GNU_STACK).expect("stack permissions");
    assert_eq!(stack & PF_EXECUTE, 0, "executable stack");
}

#[test]
fn relative_relocations_are_packed() {
    let elf = Elf::read();
    assert!(elf.entry(DT_RELR).is_some(), "no DT_RELR");
    assert!(elf.entry(DT_RELRSZ).is_some_and(|size| size > 0));
}
