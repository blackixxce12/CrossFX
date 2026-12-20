//! Test-only hooks compiled strictly under `#[cfg(feature = "test-hooks")]` (never in shipping
//! release builds). Provides a thread-local allocation counter and a one-shot panic trigger for
//! `APOProcess`.

use core::alloc::{GlobalAlloc, Layout};
use core::cell::Cell;
use core::sync::atomic::{AtomicBool, Ordering};
use std::alloc::System;

struct Counting;

#[global_allocator]
static GLOBAL: Counting = Counting;

thread_local! {
    static THREAD_ALLOCS: Cell<u64> = const { Cell::new(0) };
}

static FAULT_ARM: AtomicBool = AtomicBool::new(false);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        THREAD_ALLOCS.with(|c| c.set(c.get().wrapping_add(1)));
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        THREAD_ALLOCS.with(|c| c.set(c.get().wrapping_add(1)));
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

pub(crate) fn take_fault_arm() -> bool {
    FAULT_ARM.swap(false, Ordering::Relaxed)
}

#[unsafe(no_mangle)]
pub extern "system" fn crossfx_apo_thread_allocs() -> u64 {
    THREAD_ALLOCS.with(Cell::get)
}

#[unsafe(no_mangle)]
pub extern "system" fn crossfx_apo_arm_fault() {
    FAULT_ARM.store(true, Ordering::Relaxed);
}

#[unsafe(no_mangle)]
pub extern "system" fn crossfx_apo_live_objects() -> u32 {
    crate::LIVE.load(Ordering::Acquire)
}
