//! Frames for a window Windows holds.
//!
//! While the user drags the window, or only holds the mouse button down on its title bar or edge,
//! Windows runs a message loop of its own inside the dispatch of `WM_NCLBUTTONDOWN`. winit's loop
//! stands still for as long, and with it the only thing that looks at when the next frame is due
//! (eframe's `ControlFlow::WaitUntil`): snow, the garland, the wordmark and the visualizer moved
//! only when some other thread happened to ask for a frame, a few times a second.
//!
//! Windows' loop does dispatch the thread's timers and the messages of eframe's proxy. So
//! [`message`], winit's message hook, sets a timer as the button message is taken, and each tick
//! asks for a frame. The hook sees nothing of Windows' loop: the next message it does see says
//! that the loop is over, and the timer goes.

use std::cell::RefCell;
use std::ffi::c_void;
use std::time::Duration;

use eframe::egui;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, MSG, SetTimer, WM_NCLBUTTONDOWN};

/// How often a held window is drawn, in milliseconds. Windows rounds it to its own clock's step.
const TICK_MS: u32 = 16;

#[derive(Default)]
struct Held {
    /// The window to draw, from its creation to its end.
    window: Option<egui::Context>,
    /// The timer of the thread while Windows may be holding the window.
    timer: Option<usize>,
}

thread_local! {
    /// Of the GUI thread, the only one with a hook.
    static HELD: RefCell<Held> = RefCell::default();
}

/// The window the frames are for from now on, or `None` once it is going away. Called on the GUI
/// thread.
pub fn window(ctx: Option<&egui::Context>) {
    HELD.with_borrow_mut(|held| {
        held.window = ctx.cloned();
        if ctx.is_none() {
            stop(held);
        }
    });
}

/// The part of winit's message hook that keeps a held window drawn (`main.rs`,
/// `native_options`). It never takes the message.
///
/// `msg` is the `MSG` winit has just taken from the GUI thread's queue.
pub fn message(msg: *const c_void) {
    // SAFETY: winit passes a pointer to the `MSG` on its stack, which outlives the call.
    let message = unsafe { (*msg.cast::<MSG>()).message };
    HELD.with_borrow_mut(|held| {
        stop(held);
        if message == WM_NCLBUTTONDOWN && held.window.is_some() {
            // SAFETY: a timer of this thread, with a function that lives as long as the program.
            let timer = unsafe { SetTimer(None, 0, TICK_MS, Some(tick)) };
            held.timer = (timer != 0).then_some(timer);
        }
    });
}

fn stop(held: &mut Held) {
    if let Some(timer) = held.timer.take() {
        // SAFETY: a timer this thread has set. A tick already in the queue only asks for a frame.
        let _ = unsafe { KillTimer(None, timer) };
    }
}

/// One tick, dispatched by Windows' own loop.
unsafe extern "system" fn tick(_: HWND, _: u32, _: usize, _: u32) {
    // Cloned out of the cell, so that eframe's callback runs with nothing of ours held.
    let window = HELD.with_borrow(|held| held.window.clone());
    if let Some(ctx) = window {
        // At once, but not `request_repaint`, which makes two frames of every request.
        ctx.request_repaint_after(Duration::from_nanos(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, PM_REMOVE, PeekMessageW, WM_LBUTTONUP,
    };

    fn hook(message: u32) {
        let msg = MSG {
            message,
            ..MSG::default()
        };
        super::message((&raw const msg).cast());
    }

    /// What Windows' loop does while it holds the window: the thread's messages dispatched, the
    /// hook seeing none. Each frame asked for is made, and asks for its own next one in 33 ms.
    fn held_for(ctx: &egui::Context, time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end {
            let mut msg = MSG::default();
            // SAFETY: the messages of this test's own thread.
            unsafe {
                while PeekMessageW(&raw mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&raw const msg);
                }
            }
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.ctx().request_repaint_after(Duration::from_millis(33));
            });
            output.textures_delta.clear();
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn a_held_window_is_asked_for_frames_until_it_is_let_go() {
        let ctx = egui::Context::default();
        let now = Arc::new(AtomicUsize::new(0));
        let asked = Arc::clone(&now);
        ctx.set_request_repaint_callback(move |info| {
            if info.delay < Duration::from_millis(1) {
                asked.fetch_add(1, Ordering::Relaxed);
            }
        });
        // The first passes of a context ask for frames of their own.
        held_for(&ctx, Duration::from_millis(50));
        let taken = || now.swap(0, Ordering::Relaxed);

        // Without a window there is nothing to draw.
        hook(WM_NCLBUTTONDOWN);
        taken();
        held_for(&ctx, Duration::from_millis(100));
        assert_eq!(taken(), 0);

        window(Some(&ctx));
        hook(WM_NCLBUTTONDOWN);
        held_for(&ctx, Duration::from_millis(400));
        let frames = taken();
        assert!(frames >= 5, "{frames} frames asked for in 0.4 s");

        // Let go: winit's loop takes a message again.
        hook(WM_LBUTTONUP);
        held_for(&ctx, Duration::from_millis(100));
        assert_eq!(taken(), 0);

        // The window goes away while it is held.
        hook(WM_NCLBUTTONDOWN);
        window(None);
        held_for(&ctx, Duration::from_millis(100));
        assert_eq!(taken(), 0);
        assert!(HELD.with_borrow(|held| held.timer.is_none()));
    }
}
