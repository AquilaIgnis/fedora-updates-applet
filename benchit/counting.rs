//! An allocator that keeps count, shared by the microbenchmarks.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
};

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static CALLS: AtomicUsize = AtomicUsize::new(0);

/// The system allocator. `realloc` goes through these two by default.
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

pub struct Usage {
    /// Bytes still held by the result.
    pub kept: usize,
    /// The most held at once while making it.
    pub peak: usize,
    pub allocations: usize,
}

/// Runs `make` once and counts what it allocates.
pub fn count<T>(make: impl FnOnce() -> T) -> (T, Usage) {
    let before = LIVE.load(SeqCst);
    PEAK.store(before, SeqCst);
    CALLS.store(0, SeqCst);
    let made = make();
    let usage = Usage {
        kept: LIVE.load(SeqCst) - before,
        peak: PEAK.load(SeqCst) - before,
        allocations: CALLS.load(SeqCst),
    };
    (made, usage)
}
