//! The window's edges as Windows draws them, and whether Windows shows the window at all.
//!
//! CrossFX draws its own frame: a transparent, undecorated window with corners of its own radius
//! (`crossfx_ui::layout::WINDOW_CORNER_RADIUS`). On Linux that is all there is. On Windows the
//! desktop compositor draws a second one round it: egui-winit asks for the shadow of an undecorated
//! window whenever it makes one, and Windows 11 gives a window with a shadow a line of one pixel
//! and corners rounded by its own, smaller radius. Between the two arcs the desktop behind the
//! window showed, a notch in every corner. [`plain_edges`] takes that second frame away.
//!
//! The shadow goes with it. Windows draws one round the window's rectangle only, so with corners
//! rounder than Windows' it would leave the same notch. What the window has instead is CrossFX's
//! own, line and shadow both, in a transparent band of the window that is kept for them
//! (`crossfx_ui::widgets::window_frame`). To Windows that band is a part of the window: a click on
//! it goes to CrossFX, which does nothing with it, and not to what shows through.

use std::ffi::c_void;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use winit::platform::windows::{CornerPreference, WindowExtWindows as _};
use winit::raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
use winit::window::Window;

/// Leave the window's edges to what CrossFX paints: no shadow, no border line, no rounding of
/// Windows' own, which would be drawn round the band of CrossFX's shadow and not round the window.
///
/// Called once for each window, as it is made and before it is first shown. It holds for the
/// window's life: in winit 0.30 only `set_undecorated_shadow` changes the shadow, and in
/// egui-winit 0.38 only `ViewportCommand::Decorations` calls that, which CrossFX never sends
/// (`tests/window_features.rs`). Minimising, a change of theme, size or scale leave all three as
/// they are, and showing the window from the tray makes a new one, which comes through here again.
///
/// The border and the corners are attributes of Windows 11. Windows 10 refuses them, having
/// neither, and winit passes over the refusal.
pub fn plain_edges(window: &Window) {
    window.set_undecorated_shadow(false);
    window.set_corner_preference(CornerPreference::DoNotRound);
    window.set_border_color(None);
}

/// Whether Windows keeps the window off the screen although it is neither hidden nor minimised: it
/// is on another virtual desktop. No message says so, so it is asked for.
#[must_use]
pub fn is_cloaked(window: &Window) -> bool {
    let Ok(handle) = window.window_handle() else {
        return false;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return false;
    };
    let mut cloaked = 0_u32;
    // SAFETY: the window outlives the call, and the attribute is a `DWORD` written to a local.
    let asked = unsafe {
        DwmGetWindowAttribute(
            HWND(handle.hwnd.get() as *mut c_void),
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        )
    };
    asked.is_ok() && cloaked != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::application::ApplicationHandler;
    use winit::event::WindowEvent;
    use winit::event_loop::{ActiveEventLoop, EventLoop};
    use winit::platform::run_on_demand::EventLoopExtRunOnDemand as _;
    use winit::platform::windows::{
        EventLoopBuilderExtWindows as _, WindowAttributesExtWindows as _,
    };
    use winit::window::{Theme, WindowId};

    /// How far the client area's top is below the window's: the one pixel winit gives up for the
    /// shadow, or nothing.
    fn shadow_line(window: &Window) -> i32 {
        let inner = window.inner_position().expect("the client area's place");
        let outer = window.outer_position().expect("the window's place");
        inner.y - outer.y
    }

    /// Runs once on a window made as egui-winit makes CrossFX's, but never shown.
    #[derive(Default)]
    struct Checked(bool);

    impl ApplicationHandler for Checked {
        fn resumed(&mut self, events: &ActiveEventLoop) {
            let attributes = Window::default_attributes()
                .with_visible(false)
                .with_decorations(false)
                .with_transparent(true)
                .with_resizable(false)
                .with_undecorated_shadow(true);
            let window = events.create_window(attributes).expect("a window");
            assert_eq!(shadow_line(&window), 1, "as egui-winit makes it");
            let size = window.inner_size();

            plain_edges(&window);
            assert_eq!(shadow_line(&window), 0, "no shadow");
            assert_eq!(window.inner_size(), size, "the content keeps its size");

            // What CrossFX does to its window later on brings nothing back.
            window.set_theme(Some(Theme::Dark));
            window.set_theme(Some(Theme::Light));
            window.set_resizable(false);
            window.set_min_inner_size(Some(winit::dpi::LogicalSize::new(550.0, 189.0)));
            let _ = window.request_inner_size(winit::dpi::LogicalSize::new(1040.0, 588.0));
            assert_eq!(shadow_line(&window), 0, "still none");

            assert!(!is_cloaked(&window), "not on another desktop");
            super::super::dialog::tests::on_real_windows(events);
            self.0 = true;
            events.exit();
        }

        fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
    }

    /// Ends as eframe does: lets go of a dialog's window, the main one's and another's together,
    /// and ends the loop with the first event after that.
    #[derive(Default)]
    struct Ended {
        windows: Vec<super::super::dialog::Window>,
        let_go: bool,
    }

    impl ApplicationHandler for Ended {
        fn resumed(&mut self, events: &ActiveEventLoop) {
            use super::super::dialog::{Window, adopt, set_owner, tests::made};
            let main = made(events, "crossfx test main", (800.0, 500.0));
            let main_own = Window::of(&main).expect("its handle");
            let [lower, upper] = ["crossfx test lower", "crossfx test upper"].map(|title| {
                let window = made(events, title, (100.0, 100.0));
                (window, adopt(title, main_own).expect("taken in"))
            });
            set_owner(lower.1, main_own);
            set_owner(upper.1, lower.1);
            self.windows = vec![upper.1, lower.1, main_own];
            self.let_go = true;
            drop(upper);
            drop(lower);
            drop(main);
        }

        fn window_event(&mut self, events: &ActiveEventLoop, _: WindowId, _: WindowEvent) {
            if self.let_go {
                events.exit();
            }
        }
    }

    #[test]
    fn the_shadow_goes_and_stays_away() {
        // The one event loop of this test binary: winit makes no second one in a process.
        let mut events = EventLoop::builder()
            .with_any_thread(true)
            .build()
            .expect("an event loop");
        let mut checked = Checked::default();
        events.run_app_on_demand(&mut checked).expect("a run");
        assert!(checked.0, "the window was never made");

        // The loop's end leaves windows behind, and what the program does next takes them away.
        let mut ended = Ended::default();
        events.run_app_on_demand(&mut ended).expect("another run");
        let there = || {
            let there = |window: &&_| super::super::dialog::tests::there(**window);
            ended.windows.iter().filter(there).count()
        };
        assert_eq!(ended.windows.len(), 3);
        assert_ne!(there(), 0, "nothing was left to take away");
        super::super::dispatch_posted_messages();
        assert_eq!(there(), 0);
    }
}
