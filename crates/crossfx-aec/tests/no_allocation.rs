//! The canceller runs on the microphone lane's stream thread, where an allocation can block: after
//! [`EchoCanceller::new`], feeding it must not allocate, through everything AEC3 reacts to (its
//! first convergence, the end of its initial phase, a jump in the echo delay, a new echo path,
//! double talk, a new delay hint) and at the formats the lane meets. Only this thread's
//! allocations are counted, so that tests running in parallel do not interfere.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use common::{Change, Path, Rng, Scenario};
use crossfx_aec::{AecConfig, EchoCanceller};

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

fn count() {
    // `try_with`: the allocator also runs while thread-locals are torn down.
    let _ = COUNTING.try_with(|on| {
        if on.get() {
            let _ = ALLOCATIONS.try_with(|n| n.set(n.get() + 1));
        }
    });
}

struct Counting;

// SAFETY: every call goes unchanged to the system allocator; this only counts them.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        // SAFETY: the caller's contract, passed on.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count();
        // SAFETY: the caller's contract, passed on.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller's contract, passed on.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count();
        // SAFETY: the caller's contract, passed on.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Feeds `s`'s signals (built before counting starts) through a new canceller in uneven chunks
/// and returns the allocations made after its construction.
fn allocations(s: &Scenario) -> usize {
    let signals = common::signals(s);
    let mut aec = EchoCanceller::new(AecConfig::new(
        s.rate,
        s.capture_channels,
        s.render_channels,
    ))
    .unwrap();
    let mut capture = signals.capture;
    let render = signals.render;
    let frames = render.len() / s.render_channels;
    let mut rng = Rng::new(17);
    let mut chunk = vec![0usize; 4096];
    for c in chunk.iter_mut() {
        *c = 1 + (rng.next_u64() % 700) as usize;
    }

    ALLOCATIONS.with(|n| n.set(0));
    COUNTING.with(|on| on.set(true));
    let (mut at, mut k) = (0usize, 0usize);
    while at < frames {
        let n = chunk[k % chunk.len()].min(frames - at);
        k += 1;
        aec.analyze_render(&render[at * s.render_channels..(at + n) * s.render_channels]);
        aec.process_capture(&mut capture[at * s.capture_channels..(at + n) * s.capture_channels]);
        if k % 50 == 0 {
            let stats = aec.stats();
            std::hint::black_box(stats);
        }
        if k == 400 {
            aec.set_stream_delay_ms(90);
        }
        at += n;
    }
    COUNTING.with(|on| on.set(false));
    ALLOCATIONS.with(Cell::get)
}

#[test]
fn feeding_the_canceller_allocates_nothing() {
    let mut base = Scenario::base(120.0, Path::Crosstalk, -25.0);
    base.seconds = 16.0;
    base.near_from = Some(9.0);
    base.change = Some((6.0, Change::Delay(50.0)));
    let mut path = base.clone();
    path.change = Some((6.0, Change::Path));
    let mut stereo = base.clone();
    stereo.capture_channels = 2;
    stereo.render_channels = 2;
    stereo.stereo_content = true;
    let mut array = base.clone();
    array.capture_channels = 4;
    let mut cd = base.clone();
    cd.rate = 44_100;
    let mut room = Scenario::base(300.0, Path::Room, -10.0);
    room.seconds = 12.0;
    for (name, s) in [
        ("48 kHz mono, a delay jump", base),
        ("48 kHz mono, a new echo path", path),
        ("48 kHz stereo", stereo),
        ("48 kHz four-channel microphone", array),
        ("44.1 kHz", cd),
        ("a room at 300 ms", room),
    ] {
        assert_eq!(allocations(&s), 0, "{name}");
    }
}

/// The counter counts: an allocation while it is on is seen.
#[test]
fn the_counter_sees_an_allocation() {
    ALLOCATIONS.with(|n| n.set(0));
    COUNTING.with(|on| on.set(true));
    let boxed = std::hint::black_box(Box::new([0u8; 64]));
    COUNTING.with(|on| on.set(false));
    drop(boxed);
    assert_eq!(ALLOCATIONS.with(Cell::get), 1);
}
