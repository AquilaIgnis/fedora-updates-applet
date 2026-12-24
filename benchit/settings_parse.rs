//! Heap use and time of loading the settings file. See memory.md for how to run it.
#![allow(dead_code)]
#[path = "../src/config.rs"]
mod config;
#[path = "../src/settings.rs"]
mod settings;

use std::{
    alloc::{GlobalAlloc, Layout, System},
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
    time::Instant,
};

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static CALLS: AtomicUsize = AtomicUsize::new(0);

/// The system allocator, keeping count. `realloc` goes through these two by default.
struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        CALLS.fetch_add(1, SeqCst);
        PEAK.fetch_max(
            LIVE.fetch_add(layout.size(), SeqCst) + layout.size(),
            SeqCst,
        );
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), SeqCst);
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

fn main() {
    let path = PathBuf::from(std::env::args_os().nth(1).expect("settings file path"));
    let before = LIVE.load(SeqCst);
    PEAK.store(before, SeqCst);
    CALLS.store(0, SeqCst);
    let start = Instant::now();
    let loaded = settings::Settings::load(&path).unwrap();
    let time = start.elapsed();
    let peak = PEAK.load(SeqCst) - before;
    let calls = CALLS.load(SeqCst);
    let kept = LIVE.load(SeqCst) - before;
    std::hint::black_box(&loaded);
    println!(
        "peak={peak}B allocations={calls} kept_after={kept}B struct={}B time={time:?}",
        size_of_val(&loaded)
    );
}
