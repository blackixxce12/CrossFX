//! Test-only hooks compiled strictly under `#[cfg(feature = "test-hooks")]` (never in shipping
//! release builds). Provides a thread-local allocation counter and a one-shot panic trigger for
//! `APOProcess`.

use core::alloc::{GlobalAlloc, Layout};
use core::cell::Cell;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::alloc::System;
use std::sync::Mutex;

struct Counting;

#[global_allocator]
static GLOBAL: Counting = Counting;

thread_local! {
    static THREAD_ALLOCS: Cell<u64> = const { Cell::new(0) };
}

static FAULT_ARM: AtomicBool = AtomicBool::new(false);
static OOM_ARM: AtomicBool = AtomicBool::new(false);
static WATCHER_DISABLED: AtomicBool = AtomicBool::new(false);
static CONTEXT_OVERRIDE: AtomicBool = AtomicBool::new(false);
static CONTEXT_KEYS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static FAKE_QPC_ACTIVE: AtomicBool = AtomicBool::new(false);
static FAKE_QPC_BITS: AtomicU64 = AtomicU64::new(0);

/// Test-only deterministic QPC clock (seconds), when set by
/// [`crossfx_apo_set_fake_qpc_seconds`].
pub(crate) fn fake_qpc_seconds() -> Option<f64> {
    if FAKE_QPC_ACTIVE.load(Ordering::Acquire) {
        Some(f64::from_bits(FAKE_QPC_BITS.load(Ordering::Relaxed)))
    } else {
        None
    }
}

/// Test-only: make the capture APO read this deterministic QPC time (seconds) instead of the
/// real performance counter, so synthetic presence scenarios can run faster than real time.
#[unsafe(no_mangle)]
pub extern "system" fn crossfx_apo_set_fake_qpc_seconds(seconds: f64) {
    FAKE_QPC_BITS.store(seconds.to_bits(), Ordering::Relaxed);
    FAKE_QPC_ACTIVE.store(true, Ordering::Release);
}

/// Test-only: return to the real performance counter.
#[unsafe(no_mangle)]
pub extern "system" fn crossfx_apo_clear_fake_qpc() {
    FAKE_QPC_ACTIVE.store(false, Ordering::Release);
}

/// Test-only: whether the watcher thread must not be spawned (lease-expiry tests without a
/// watcher refreshing the blob).
pub(crate) fn watcher_disabled() -> bool {
    WATCHER_DISABLED.load(Ordering::Acquire)
}

/// Test-only override of the context-key existence probe: `Some(..)` while the override is on.
pub(crate) fn context_key_override(endpoint_id: &str) -> Option<bool> {
    if !CONTEXT_OVERRIDE.load(Ordering::Acquire) {
        return None;
    }
    Some(
        CONTEXT_KEYS
            .lock()
            .map(|keys| keys.iter().any(|key| key == endpoint_id))
            .unwrap_or(false),
    )
}

/// Test-only: enable/disable the watcher thread in `LockForProcess`.
#[unsafe(no_mangle)]
pub extern "system" fn crossfx_apo_disable_watcher(disable: bool) {
    WATCHER_DISABLED.store(disable, Ordering::Release);
}

/// Test-only: start an empty in-memory context-key set (replaces HKLM reads in the harness).
#[unsafe(no_mangle)]
pub extern "system" fn crossfx_apo_context_keys_reset() {
    if let Ok(mut keys) = CONTEXT_KEYS.lock() {
        keys.clear();
    }
    CONTEXT_OVERRIDE.store(true, Ordering::Release);
}

/// Test-only: add an endpoint id (UTF-16 code units, no NUL needed) whose context key exists in
/// the in-memory set.
///
/// # Safety
/// `ptr` must point to `len` readable `u16` code units for the duration of the call.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn crossfx_apo_context_key_add(ptr: *const u16, len: usize) -> bool {
    if ptr.is_null() || len == 0 {
        return false;
    }
    let units = unsafe { core::slice::from_raw_parts(ptr, len) };
    let text = String::from_utf16_lossy(units);
    match CONTEXT_KEYS.lock() {
        Ok(mut keys) => {
            keys.push(text);
            true
        }
        Err(_) => false,
    }
}

/// Test-only: turn the context-key override off and clear its set.
#[unsafe(no_mangle)]
pub extern "system" fn crossfx_apo_context_keys_clear() {
    CONTEXT_OVERRIDE.store(false, Ordering::Release);
    if let Ok(mut keys) = CONTEXT_KEYS.lock() {
        keys.clear();
    }
}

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

/// Test-only one-shot allocation failure for the capture shell's headroom/canceller build at
/// the next engaged lock (exercises the `out_of_memory` pass-through path).
pub(crate) fn take_oom_arm() -> bool {
    OOM_ARM.swap(false, Ordering::Relaxed)
}

#[unsafe(no_mangle)]
pub extern "system" fn crossfx_apo_arm_oom() {
    OOM_ARM.store(true, Ordering::Relaxed);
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
