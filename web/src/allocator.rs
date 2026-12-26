//! Keeps the memory from growing in tiny steps, and tells when it can't grow any further.

use core::arch::wasm32::memory_size;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = console, js_name = error)]
    fn log_error(message: &str);
}

/// How much memory to add at once.
///
/// The standard allocator only grows the memory by what it needs, often as little as 64 KiB. Each
/// time, browsers replace the `ArrayBuffer` that stands for the memory. They count all of it as
/// newly allocated, and run a full garbage collection before long. With hundreds of megabytes in
/// use, this can take up a large part of the time that it takes to load a movie.
const STEP: usize = 32 * 1024 * 1024;

struct Allocator {
    /// The size of the memory in pages, as of the last allocation.
    pages: AtomicUsize,
}

#[global_allocator]
static ALLOCATOR: Allocator = Allocator {
    pages: AtomicUsize::new(0),
};

impl Allocator {
    #[inline]
    fn after_allocation(&self, block: *mut u8) {
        if block.is_null() {
            report_failure();
        } else if memory_size::<0>() != self.pages.load(Ordering::Relaxed) {
            self.reserve();
        }
    }

    /// Grows the memory by a whole step, and leaves this to the allocations that follow.
    #[cold]
    fn reserve(&self) {
        if let Ok(layout) = Layout::from_size_align(STEP, 8) {
            // SAFETY: The size isn't zero, and nothing uses the block before it is freed again.
            unsafe {
                let block = System.alloc(layout);
                if !block.is_null() {
                    System.dealloc(block, layout);
                }
            }
        }
        self.pages.store(memory_size::<0>(), Ordering::Relaxed);
    }
}

/// The program usually ends right after this, without giving a reason.
#[cold]
fn report_failure() {
    log_error("Ruffle is out of memory");
}

// SAFETY: This passes everything on to the standard allocator.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let block = unsafe { System.alloc(layout) };
        self.after_allocation(block);
        block
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let block = unsafe { System.alloc_zeroed(layout) };
        self.after_allocation(block);
        block
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let block = unsafe { System.realloc(block, layout, new_size) };
        self.after_allocation(block);
        block
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        unsafe { System.dealloc(block, layout) }
    }
}
