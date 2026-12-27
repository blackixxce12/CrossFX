//! What the dialogs' windows of their own need of Windows past what eframe does for them
//! (`own_windows.rs` in the binary, which decides when).
//!
//! eframe makes a dialog's window as it makes any other: with a button on the taskbar, with nothing
//! to keep it over CrossFX's main window, with Windows' frame round a frame of CrossFX's own
//! ([`super::frame`]), and wherever Windows likes. It hands the window out to nobody, so
//! [`adopt`] finds it by the title it was made with, while it is still hidden, and sees to all of
//! that; [`set_owner`] puts it over another.
//!
//! Every function here is for windows of the thread that calls it, the GUI thread. A window is
//! passed as [`Window`], a number that says nothing of whether it is still there: every call here
//! fails on one that is not, and none reads through it.

use windows::Win32::Foundation::{E_FAIL, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    GetDC, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, ReleaseDC,
};
use windows::Win32::Graphics::OpenGL::{
    DescribePixelFormat, GetPixelFormat, PIXELFORMATDESCRIPTOR, SetPixelFormat,
    wglGetCurrentContext, wglGetCurrentDC, wglMakeCurrent,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetActiveWindow, SetActiveWindow};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, FindWindowW, GWL_EXSTYLE, GWLP_HWNDPARENT, GetForegroundWindow,
    GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    SHOW_WINDOW_STATUS, STYLESTRUCT, SW_PARENTCLOSING, SW_PARENTOPENING, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, ShowOwnedPopups, WM_NCCALCSIZE, WM_NCDESTROY, WM_SHOWWINDOW,
    WM_STYLECHANGING, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{PCWSTR, w};
use winit::raw_window_handle::{HasWindowHandle as _, RawWindowHandle};

use super::wide;

/// A top-level window of the GUI thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window(isize);

impl Window {
    /// winit's `window`.
    #[must_use]
    pub fn of(window: &winit::window::Window) -> Option<Self> {
        match window.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(Self(handle.hwnd.get())),
            _ => None,
        }
    }

    fn raw(self) -> HWND {
        HWND(self.0 as *mut _)
    }
}

/// CrossFX's subclass of a dialog's window: `SetWindowSubclass` tells it from others by procedure
/// and id.
const SUBCLASS: usize = 1;

/// Whether one more window like `main` can be made and drawn in now: tried on a window of its own,
/// which is never shown and is gone when this returns.
///
/// eframe has no way to be told no. A window it cannot make, or cannot draw in, ends the program
/// in a panic, and the sound with it: `show_viewport_immediate` expects its closure to have run,
/// and a drawing context that would not go to the new window is lost for the main one. So the same
/// steps are taken here first — a window, the main one's pixel format, the context on it — where a
/// failure is only an answer. The context goes back to the window it was on. Should it not, because
/// that window has gone, eframe finds it on none and moves it itself (`change_gl_context`).
///
/// It is an answer for this moment and no longer. While a dialog's window is up eframe moves the
/// context to it and back in every frame, and a display driver that refuses then, having been reset
/// or updated, ends the program: a panic, which aborts. So does one that refuses here after the
/// loss, since a context it would not move is on no window any more. The crash guard then gives the
/// default devices back and starts CrossFX in the tray, on its terms ([`crate::guard`]: not in the
/// first minute, not twice in ten). With the main window alone the context stays where it is, and
/// the sound may outlast such a loss. No driver has been seen at it yet.
#[must_use]
pub fn can_open(main: Window) -> bool {
    // SAFETY: a system class, no parent, no parameter; the window is this thread's own.
    let made = unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("STATIC"),
            PCWSTR::null(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            None,
            None,
        )
    };
    let window = match made {
        Ok(window) => window,
        Err(err) => {
            log::warn!("no more windows can be made: {err}");
            return false;
        }
    };
    let drawn_in = can_draw_in(window, main.raw());
    // SAFETY: made above, on this thread, and used by nothing any more.
    let _ = unsafe { DestroyWindow(window) };
    if let Err(err) = &drawn_in {
        log::warn!("another window could not be drawn in: {err}");
    }
    drawn_in.is_ok()
}

/// Whether the thread's drawing context goes to `window` given the pixel format of `main`.
fn can_draw_in(window: HWND, main: HWND) -> windows::core::Result<()> {
    // SAFETY: device contexts of windows of this thread, each given back below; the descriptor
    // outlives the calls that read and write it; the context is this thread's current one, and only
    // moves from one window to the other and back.
    unsafe {
        let context = wglGetCurrentContext();
        if context.is_invalid() {
            // Not drawn with WGL (eframe's EGL fallback): nothing to try.
            return Ok(());
        }
        let before = wglGetCurrentDC();
        let on_main = GetDC(Some(main));
        let format = GetPixelFormat(on_main);
        ReleaseDC(Some(main), on_main);
        if format == 0 {
            // The context was made for the main window, so it has a format: asking for it failed.
            let err = "the main window's pixel format is not to be had";
            return Err(windows::core::Error::new(E_FAIL, err));
        }
        let on_window = GetDC(Some(window));
        let mut described = PIXELFORMATDESCRIPTOR::default();
        let size = size_of::<PIXELFORMATDESCRIPTOR>() as u32;
        DescribePixelFormat(on_window, format, size, Some(&raw mut described));
        let drawn_in = SetPixelFormat(on_window, format, &raw const described)
            .and_then(|()| wglMakeCurrent(on_window, context));
        let _ = wglMakeCurrent(before, context);
        ReleaseDC(Some(window), on_window);
        drawn_in
    }
}

/// Take in the window eframe made with the title `title`, hidden so far: no button on the taskbar,
/// no frame of Windows', and in the middle of `over`, whole on its display. `None` when there is no
/// such window.
///
/// Its place is set here, and changed afterwards only by [`keep_in_sight`].
#[must_use]
pub fn adopt(title: &str, over: Window) -> Option<Window> {
    let title = wide(title);
    // SAFETY: a NUL-terminated string that outlives the call, and plain queries.
    let found = unsafe {
        FindWindowW(PCWSTR::null(), PCWSTR(title.as_ptr()))
            .ok()
            .filter(|&found| GetWindowThreadProcessId(found, None) == GetCurrentThreadId())
    };
    let Some(window) = found else {
        log::warn!("a dialog's window was made and is not to be found");
        return None;
    };
    // SAFETY: a window of this thread's, and a procedure with the signature subclasses have.
    if !unsafe { SetWindowSubclass(window, Some(dialog_window), SUBCLASS, 0) }.as_bool() {
        log::warn!("a dialog's window keeps Windows' frame: it could not be subclassed");
    }
    // SAFETY: as above; the attributes are a `DWORD` each, read from locals. Windows 10 refuses
    // both, having neither.
    unsafe {
        let style = GetWindowLongPtrW(window, GWL_EXSTYLE);
        SetWindowLongPtrW(window, GWL_EXSTYLE, style & !(WS_EX_APPWINDOW.0 as isize));
        for (attribute, value) in [
            (DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND.0),
            (DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE.cast_signed()),
        ] {
            let _ = DwmSetWindowAttribute(
                window,
                attribute,
                (&raw const value).cast(),
                size_of_val(&value) as u32,
            );
        }
        // Has Windows ask again how much of the window is frame: none, says `dialog_window`.
        let _ = SetWindowPos(
            window,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    place(window, over.raw());
    Some(Window(window.0 as isize))
}

/// Put `window` in the middle of `over`, but whole on the display `over` is on.
fn place(window: HWND, over: HWND) {
    // SAFETY: plain queries, writing to locals that outlive them, and a move of a window of this
    // thread's.
    unsafe {
        if IsIconic(over).as_bool() {
            // It has no place to be in the middle of.
            return;
        }
        let mut under = RECT::default();
        let Some(work) = work_area(over) else {
            return;
        };
        if GetWindowRect(over, &raw mut under).is_err() {
            return;
        }
        // Twice: on a display of another scale the window takes another size as it arrives.
        for _ in 0..2 {
            let mut own = RECT::default();
            if GetWindowRect(window, &raw mut own).is_err() {
                return;
            }
            let size = SIZE {
                cx: own.right - own.left,
                cy: own.bottom - own.top,
            };
            let at = middle(&under, size, &work);
            let _ = SetWindowPos(
                window,
                None,
                at.x,
                at.y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

/// What the taskbar leaves of the display `window` is on, or most of it.
fn work_area(window: HWND) -> Option<RECT> {
    let mut display = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..MONITORINFO::default()
    };
    // SAFETY: plain queries, the second into a local that says how large it is.
    let told = unsafe {
        let monitor = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &raw mut display).as_bool()
    };
    told.then_some(display.rcWork)
}

/// Move `window`, which has just grown downwards, up until its bottom is inside the display it is
/// on, or its title bar at the top of it: the buttons of a dialog are along its bottom. One that is
/// inside already stays where the user has it.
pub fn keep_in_sight(window: Window) {
    let window = window.raw();
    let Some(work) = work_area(window) else {
        return;
    };
    let mut own = RECT::default();
    // SAFETY: a plain query into a local, and a move of a window of this thread's.
    unsafe {
        if GetWindowRect(window, &raw mut own).is_err() {
            return;
        }
        let top = raised(&own, &work);
        if top < own.top {
            let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
            let _ = SetWindowPos(window, None, own.left, top, 0, 0, flags);
        }
    }
}

/// Where the top of a window at `own` has to be for its bottom to be inside `work`, or for its title
/// bar to be if it is taller than that.
fn raised(own: &RECT, work: &RECT) -> i32 {
    own.top
        .min(work.bottom - (own.bottom - own.top))
        .max(work.top)
}

/// Where a window of `size` goes to be in the middle of `over` and inside `work`; one larger than
/// that keeps its title bar, at the top, inside.
fn middle(over: &RECT, size: SIZE, work: &RECT) -> POINT {
    let along = |from: i32, to: i32, size: i32, first: i32, last: i32| {
        (from + (to - from - size) / 2).min(last - size).max(first)
    };
    POINT {
        x: along(over.left, over.right, size.cx, work.left, work.right),
        y: along(over.top, over.bottom, size.cy, work.top, work.bottom),
    }
}

/// A dialog's window as CrossFX subclasses it, over winit's own procedure:
///
/// - all of it is content. winit keeps back a line at the top for Windows' shadow
///   ([`super::frame`]), and only a winit window, which eframe does not hand out, can ask it not to;
/// - the windows over it are hidden and shown with it as the main window is minimised and brought
///   back. Windows does that for the windows the minimised one owns, and not for what those own;
/// - no button on the taskbar: winit writes the window's whole style anew when it shows it, with
///   the bit that asks for the button in it.
unsafe extern "system" fn dialog_window(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _subclass: usize,
    _data: usize,
) -> LRESULT {
    // SAFETY: called by Windows on the window's own thread, for the window, while the subclass is
    // installed; it takes itself away at the window's last message. `WM_STYLECHANGING` carries a
    // `STYLESTRUCT` to be changed in place.
    unsafe {
        match message {
            // The rectangle Windows proposes for the whole window is left as the content's.
            WM_NCCALCSIZE if wparam.0 != 0 => LRESULT(0),
            WM_STYLECHANGING if wparam.0 as i32 == GWL_EXSTYLE.0 => {
                let answer = DefSubclassProc(window, message, wparam, lparam);
                if let Some(style) = (lparam.0 as *mut STYLESTRUCT).as_mut() {
                    style.styleNew &= !WS_EX_APPWINDOW.0;
                }
                answer
            }
            WM_SHOWWINDOW => {
                let answer = DefSubclassProc(window, message, wparam, lparam);
                // Tells each of those the same, and so on up.
                match SHOW_WINDOW_STATUS(lparam.0 as u32) {
                    SW_PARENTCLOSING => drop(ShowOwnedPopups(window, false)),
                    SW_PARENTOPENING => drop(ShowOwnedPopups(window, true)),
                    _ => {}
                }
                answer
            }
            WM_NCDESTROY => {
                let _ = RemoveWindowSubclass(window, Some(dialog_window), SUBCLASS);
                DefSubclassProc(window, message, wparam, lparam)
            }
            _ => DefSubclassProc(window, message, wparam, lparam),
        }
    }
}

/// Have Windows keep `window` over `owner`, and minimise and bring it back with it. It does not turn
/// to `owner` once `window` goes: see [`hand_on`].
///
/// Windows destroys a window together with its owner. The window must be given another before that
/// one goes.
///
/// An owner still to be shown is put right under the window: Windows moves neither for the change
/// itself, and one made later than the window it is to own is above it.
pub fn set_owner(window: Window, owner: Window) {
    // SAFETY: windows of this thread's. For a window that is no child, this is its owner. Then a
    // plain query, and a change of nothing but the owner's place among the windows.
    unsafe {
        SetWindowLongPtrW(window.raw(), GWLP_HWNDPARENT, owner.0);
        if !IsWindowVisible(owner.raw()).as_bool() {
            let _ = SetWindowPos(
                owner.raw(),
                Some(window.raw()),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }
}

/// The windows `gone` are about to be destroyed. If the user is in one of them, turn to `next` first.
///
/// Windows can be relied on to turn to the owner of an active window it destroys only if that window
/// has the style `WS_POPUP`, which winit's have not. For others it may be another program's: so it
/// was with Settings each time the list of changes had been open over them. That program then
/// covers CrossFX's main window, which looks as if it had closed.
///
/// Nothing is taken from another program: while the user is in one, no window of this thread is
/// active.
pub fn hand_on(gone: &[Window], next: Window) {
    // SAFETY: a plain query about this thread, and a change of its active window.
    unsafe {
        let active = GetActiveWindow();
        if gone.iter().any(|window| window.raw() == active) {
            let _ = SetActiveWindow(next.raw());
        }
    }
}

/// Turn the keyboard to `window`. winit's own way would do more: it makes up a press of Alt, which
/// a row that records a shortcut would take for the user's.
///
/// Returns whether it went there. Windows allows it to the program the user is in, to one whose tray
/// icon was just clicked, and to one another program has let ([`super::pipe`]).
pub fn focus(window: Window) -> bool {
    // SAFETY: a plain call and a plain query. The first may answer yes for a button that only
    // flashes on the taskbar.
    unsafe {
        let _ = SetForegroundWindow(window.raw());
        GetForegroundWindow() == window.raw()
    }
}

/// Whether the user is in one of the GUI thread's windows. Windows moves this from one of them to
/// another in one step, where egui, told of each window's focus apart, has a frame with none.
#[must_use]
pub fn is_program_active() -> bool {
    // SAFETY: a plain query about this thread.
    !unsafe { GetActiveWindow() }.is_invalid()
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use windows::Win32::Foundation::GENERIC_ALL;
    use windows::Win32::Graphics::Dwm::DWMWA_CLOAK;
    use windows::Win32::Graphics::OpenGL::{
        ChoosePixelFormat, PFD_DOUBLEBUFFER, PFD_DRAW_TO_WINDOW, PFD_SUPPORT_OPENGL, PFD_TYPE_RGBA,
        wglCreateContext, wglDeleteContext,
    };
    use windows::Win32::System::StationsAndDesktops::{
        CloseDesktop, CreateDesktopW, DESKTOP_CONTROL_FLAGS, SetThreadDesktop,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GW_HWNDNEXT, GW_OWNER, GetWindow, IsWindow, SW_HIDE, SW_SHOW, SW_SHOWMINNOACTIVE,
        SW_SHOWNOACTIVATE, ShowWindow, WS_CAPTION, WS_CLIPSIBLINGS, WS_EX_WINDOWEDGE, WS_SYSMENU,
    };
    use winit::event_loop::ActiveEventLoop;
    use winit::platform::windows::WindowAttributesExtWindows as _;

    /// A window made as egui-winit makes a dialog's, and never shown.
    pub(in super::super) fn made(
        events: &ActiveEventLoop,
        title: &str,
        size: (f64, f64),
    ) -> winit::window::Window {
        let attributes = winit::window::Window::default_attributes()
            .with_title(title)
            .with_visible(false)
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_undecorated_shadow(true)
            .with_skip_taskbar(true)
            .with_drag_and_drop(false)
            .with_inner_size(winit::dpi::PhysicalSize::new(size.0, size.1));
        events.create_window(attributes).expect("a window")
    }

    /// Let the windows that were dropped go: winit posts itself a message for it.
    fn dispatch() {
        crate::win::dispatch_posted_messages();
    }

    fn rect(window: Window) -> RECT {
        let mut rect = RECT::default();
        // SAFETY: a plain query into a local.
        unsafe { GetWindowRect(window.raw(), &raw mut rect) }.expect("its place");
        rect
    }

    pub(in super::super) fn there(window: Window) -> bool {
        // SAFETY: a plain query, of a window that may have gone.
        unsafe { IsWindow(Some(window.raw())) }.as_bool()
    }

    fn owner(window: Window) -> Option<HWND> {
        // SAFETY: a plain query.
        unsafe { GetWindow(window.raw(), GW_OWNER) }.ok()
    }

    fn on_the_taskbar(window: Window) -> bool {
        // SAFETY: a plain query.
        let style = unsafe { GetWindowLongPtrW(window.raw(), GWL_EXSTYLE) };
        style & WS_EX_APPWINDOW.0 as isize != 0
    }

    /// What this module does to windows, on winit's own. Called from the one event loop this test
    /// binary can have (`super::super::frame`).
    pub(in super::super) fn on_real_windows(events: &ActiveEventLoop) {
        let main_window = made(events, "crossfx test main", (800.0, 500.0));
        let main = Window::of(&main_window).expect("its handle");
        a_dialog_is_taken_in(events, main);
        owned_windows_go_in_any_order(events, main);
        an_owner_made_later_goes_under_what_it_is_to_own(events, main);
        a_minimised_window_takes_along_all_that_stand_over_it(events, main);
        a_window_that_cannot_be_drawn_in_is_only_an_answer(events, main);
        assert!(there(main));
    }

    fn a_dialog_is_taken_in(events: &ActiveEventLoop, main: Window) {
        assert_eq!(adopt("crossfx test: no such window", main), None);
        let window = made(events, "crossfx test dialog", (460.0, 229.0));
        let own = Window::of(&window).expect("its handle");
        assert!(on_the_taskbar(own), "as winit makes it");
        assert_eq!(adopt("crossfx test dialog", main), Some(own));

        let plain = || {
            let (outer, inner) = (window.outer_position(), window.inner_position());
            assert_eq!(inner.expect("inside"), outer.expect("outside"), "no line");
            assert_eq!(
                window.inner_size(),
                window.outer_size(),
                "all of it is content"
            );
            assert!(!on_the_taskbar(own));
        };
        plain();
        assert_eq!(window.inner_size(), winit::dpi::PhysicalSize::new(460, 229));
        let work = work_area(main.raw()).expect("its display");
        let at = rect(own);
        let middle = middle(&rect(main), SIZE { cx: 460, cy: 229 }, &work);
        assert_eq!((at.left, at.top), (middle.x, middle.y));

        // Each of these has winit write the window's styles anew, as showing it does.
        window.set_resizable(true);
        window.set_resizable(false);
        window.set_enabled_buttons(winit::window::WindowButtons::CLOSE);
        let _ = window.request_inner_size(winit::dpi::PhysicalSize::new(500, 300));
        plain();
        assert_eq!(window.inner_size(), winit::dpi::PhysicalSize::new(500, 300));
        assert!(!is_program_active(), "nothing here is shown");

        // It grows at the bottom of the display, and in the middle of it.
        for (top, wanted) in [
            (work.bottom - 300, work.bottom - 400),
            (work.top + 20, work.top + 20),
        ] {
            let (left, as_it_is) = (work.left + 30, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            // SAFETY: a window of this thread's.
            unsafe { SetWindowPos(own.raw(), None, left, top, 0, 0, as_it_is) }.expect("moved");
            let _ = window.request_inner_size(winit::dpi::PhysicalSize::new(500, 400));
            assert_eq!(rect(own).bottom, top + 400, "downwards");
            keep_in_sight(own);
            let now = rect(own);
            assert_eq!((now.left, now.top), (work.left + 30, wanted));
            assert_eq!((now.right - now.left, now.bottom - now.top), (500, 400));
            let _ = window.request_inner_size(winit::dpi::PhysicalSize::new(500, 300));
        }
        drop(window);
        dispatch();
        assert!(!there(own));
    }

    fn owned_windows_go_in_any_order(events: &ActiveEventLoop, main: Window) {
        let pair = || {
            let lower = made(events, "crossfx test lower", (300.0, 300.0));
            let upper = made(events, "crossfx test upper", (100.0, 100.0));
            let lower_own = adopt("crossfx test lower", main).expect("taken in");
            let upper_own = adopt("crossfx test upper", main).expect("taken in");
            set_owner(lower_own, main);
            set_owner(upper_own, lower_own);
            assert_eq!(owner(lower_own), Some(main.raw()));
            assert_eq!(owner(upper_own), Some(lower_own.raw()));
            ((lower, lower_own), (upper, upper_own))
        };
        // All at once, the owner first and last: the windows of a main window that goes.
        for upper_first in [true, false] {
            let ((lower, lower_own), (upper, upper_own)) = pair();
            if upper_first {
                drop(upper);
                drop(lower);
            } else {
                drop(lower);
                drop(upper);
            }
            dispatch();
            assert!(!there(lower_own) && !there(upper_own) && there(main));
        }
        // The lower one alone, once the upper has another owner: that one stays, and winit has it.
        let ((lower, lower_own), (upper, upper_own)) = pair();
        set_owner(upper_own, main);
        drop(lower);
        dispatch();
        assert!(!there(lower_own) && there(upper_own));
        assert_eq!(owner(upper_own), Some(main.raw()));
        assert_eq!(upper.inner_size().width, 100);
        drop(upper);
        dispatch();
        // What that is for: Windows takes an owned window along.
        let ((lower, _), (upper, upper_own)) = pair();
        drop(lower);
        dispatch();
        assert!(!there(upper_own));
        drop(upper);
        dispatch();
        assert!(there(main));
    }

    fn an_owner_made_later_goes_under_what_it_is_to_own(events: &ActiveEventLoop, main: Window) {
        // Whether `upper` is over `lower`, hidden as they are.
        let over = |upper: Window, lower: Window| {
            let mut next = upper.raw();
            // SAFETY: plain queries.
            while let Ok(below) = unsafe { GetWindow(next, GW_HWNDNEXT) } {
                if below == lower.raw() {
                    return true;
                }
                next = below;
            }
            false
        };
        let upper_window = made(events, "crossfx test upper", (100.0, 100.0));
        let upper = adopt("crossfx test upper", main).expect("taken in");
        set_owner(upper, main);
        let lower_window = made(events, "crossfx test lower", (300.0, 300.0));
        let lower = adopt("crossfx test lower", main).expect("taken in");
        // Where a window made later mostly is.
        // SAFETY: a change of nothing but the place of a hidden window of this thread's.
        unsafe {
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
            SetWindowPos(upper.raw(), Some(lower.raw()), 0, 0, 0, 0, flags).expect("moved");
        }
        assert!(over(lower, upper));
        set_owner(upper, lower);
        set_owner(lower, main);
        assert!(over(upper, lower));
        drop((upper_window, lower_window));
        dispatch();
    }

    /// The only one here with windows Windows holds for shown: cloaked, so that nobody sees them, and
    /// never given the focus.
    fn a_minimised_window_takes_along_all_that_stand_over_it(
        events: &ActiveEventLoop,
        main: Window,
    ) {
        let cloaked = |window: Window| {
            let on = 1_i32;
            // SAFETY: the attribute is a `BOOL`, read from a local.
            unsafe { DwmSetWindowAttribute(window.raw(), DWMWA_CLOAK, (&raw const on).cast(), 4) }
                .is_ok()
        };
        let show = |window: Window, how| {
            // SAFETY: a change of how a window of this thread's is shown.
            let _ = unsafe { ShowWindow(window.raw(), how) };
        };
        // SAFETY: a plain query.
        let visible = |window: Window| unsafe { IsWindowVisible(window.raw()) }.as_bool();
        let titles = ["one", "two", "three"].map(|n| format!("crossfx test {n}"));
        let made = titles
            .each_ref()
            .map(|title| made(events, title, (100.0, 100.0)));
        let all = titles
            .each_ref()
            .map(|title| adopt(title, main).expect("taken in"));
        if !(cloaked(main) && all.into_iter().all(cloaked)) {
            // They would be seen.
            return;
        }
        let [one, two, three] = all;
        for (window, owner) in [(one, main), (two, one), (three, two)] {
            set_owner(window, owner);
        }
        show(main, SW_SHOWNOACTIVATE);
        for window in all {
            show(window, SW_SHOWNOACTIVATE);
        }
        assert_eq!(all.map(visible), [true; 3]);
        for _ in 0..2 {
            show(main, SW_SHOWMINNOACTIVE);
            assert_eq!(all.map(visible), [false; 3], "with the main window");
            show(main, SW_SHOWNOACTIVATE);
            assert_eq!(all.map(visible), [true; 3], "and back with it");
        }
        // One goes meanwhile, and the ones over it are given another owner before.
        show(main, SW_SHOWMINNOACTIVE);
        set_owner(two, main);
        let [first, second, third] = made;
        drop(first);
        dispatch();
        assert!(!there(one) && !visible(two) && !visible(three));
        show(main, SW_SHOWNOACTIVATE);
        assert_eq!([two, three].map(visible), [true; 2]);
        show(main, SW_HIDE);
        drop((second, third));
        dispatch();
    }

    fn a_window_that_cannot_be_drawn_in_is_only_an_answer(events: &ActiveEventLoop, main: Window) {
        assert!(can_open(main), "without WGL there is nothing to try");
        let other = made(events, "crossfx test other", (100.0, 100.0));
        let other_own = Window::of(&other).expect("its handle");
        // SAFETY: the windows are this thread's and outlive their device contexts, the descriptor
        // is a local, and the context is made, used and deleted here.
        unsafe {
            let on_main = GetDC(Some(main.raw()));
            let wanted = PIXELFORMATDESCRIPTOR {
                nSize: size_of::<PIXELFORMATDESCRIPTOR>() as u16,
                nVersion: 1,
                dwFlags: PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER,
                iPixelType: PFD_TYPE_RGBA,
                cColorBits: 32,
                cAlphaBits: 8,
                ..PIXELFORMATDESCRIPTOR::default()
            };
            let format = ChoosePixelFormat(on_main, &raw const wanted);
            SetPixelFormat(on_main, format, &raw const wanted).expect("a format");
            let context = wglCreateContext(on_main).expect("a context");
            wglMakeCurrent(on_main, context).expect("current");

            assert!(can_open(main));
            assert_eq!(
                (wglGetCurrentContext(), wglGetCurrentDC()),
                (context, on_main)
            );

            // No format to give the new window: eframe would have none either.
            assert!(can_draw_in(main.raw(), other_own.raw()).is_err());
            assert_eq!(
                (wglGetCurrentContext(), wglGetCurrentDC()),
                (context, on_main)
            );

            // A window has one pixel format for life, so one that has another already will not take
            // the main one's.
            let on_other = GetDC(Some(other_own.raw()));
            let another = if format == 1 { 2 } else { 1 };
            SetPixelFormat(on_other, another, &raw const wanted).expect("another format");
            assert!(can_draw_in(other_own.raw(), main.raw()).is_err());
            assert_eq!(
                (wglGetCurrentContext(), wglGetCurrentDC()),
                (context, on_main)
            );
            ReleaseDC(Some(other_own.raw()), on_other);

            let _ = wglMakeCurrent(on_main, windows::Win32::Graphics::OpenGL::HGLRC::default());
            wglDeleteContext(context).expect("deleted");
            ReleaseDC(Some(main.raw()), on_main);
        }
        drop(other);
        dispatch();
    }

    /// On a desktop of the test's own, which nobody sees: windows are active there as they are on the
    /// user's, and take nothing from it.
    #[test]
    fn the_window_under_one_that_goes_is_active_before_it_does() {
        // A thread keeps its desktop for as long as it has windows.
        let test = std::thread::spawn(|| {
            // SAFETY: a name that outlives the call; the desktop is this thread's, which ends with
            // it, and is closed after its windows are gone.
            unsafe {
                let name = wide(format!("crossfx-test-{}", std::process::id()));
                let name = PCWSTR(name.as_ptr());
                let all = GENERIC_ALL.0;
                let desktop = CreateDesktopW(name, None, None, DESKTOP_CONTROL_FLAGS(0), all, None)
                    .expect("a desktop");
                SetThreadDesktop(desktop).expect("this thread's");
                the_activation_goes_to_the_window_under();
                let _ = CloseDesktop(desktop);
            }
        });
        test.join().expect("the test's thread");
    }

    fn the_activation_goes_to_the_window_under() {
        // The styles of winit's, `WS_POPUP` not among them.
        let make = |over: Option<Window>| {
            let style = WS_CAPTION | WS_SYSMENU | WS_CLIPSIBLINGS;
            let (none, class) = (PCWSTR::null(), w!("STATIC"));
            // SAFETY: a system class, no parent and no parameter: a window of this thread's.
            let window = unsafe {
                let ex = WS_EX_WINDOWEDGE;
                CreateWindowExW(ex, class, none, style, 0, 0, 90, 90, None, None, None, None)
            };
            let window = Window(window.expect("a window").0 as isize);
            if let Some(over) = over {
                set_owner(window, over);
            }
            // SAFETY: a window of this thread's.
            let _ = unsafe { ShowWindow(window.raw(), SW_SHOW) };
            assert_eq!(active(), window.raw(), "as it comes up");
            window
        };
        // SAFETY: a window of this thread's.
        let destroy = |window: Window| unsafe { DestroyWindow(window.raw()) }.expect("destroyed");
        let main = make(None);

        // Where Windows would turn by itself is not the same every time: it has to be done before.
        let go = |gone: &[Window], next: Window| {
            hand_on(gone, next);
            assert_eq!(active(), next.raw());
            destroy(gone[0]);
            assert!(!gone.iter().any(|&window| there(window)));
            assert_eq!(active(), next.raw());
        };

        // One after another.
        let settings = make(Some(main));
        let changes = make(Some(settings));
        go(&[changes], settings);
        go(&[settings], main);

        // Together: Windows destroys what the first one owns with it.
        let settings = make(Some(main));
        let changes = make(Some(settings));
        go(&[settings, changes], main);

        // The lower one alone: the user stays where they are.
        let settings = make(Some(main));
        let changes = make(Some(settings));
        set_owner(changes, main);
        hand_on(&[settings], main);
        assert_eq!(active(), changes.raw());
        go(&[settings], changes);

        // The user is in a window that has nothing to do with it, and is left there.
        let other = make(None);
        hand_on(&[changes], main);
        assert_eq!(active(), other.raw());
        for window in [other, changes, main] {
            destroy(window);
        }
    }

    fn active() -> HWND {
        // SAFETY: a plain query about this thread.
        unsafe { GetActiveWindow() }
    }

    #[test]
    fn a_dialog_goes_to_the_middle_of_the_window_and_stays_on_its_display() {
        let of = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        let work = of(0, 0, 1920, 1040);
        let size = SIZE { cx: 400, cy: 200 };
        let at = |over, size| {
            let at = middle(&over, size, &work);
            (at.x, at.y)
        };
        assert_eq!(at(of(100, 100, 1100, 700), size), (400, 300));
        assert_eq!(at(of(-900, 100, 100, 700), size), (0, 300));
        assert_eq!(at(of(1800, 900, 2800, 1500), size), (1520, 840));
        // Larger than the display: its top left corner is in sight.
        assert_eq!(at(work, SIZE { cx: 3000, cy: 2000 }), (0, 0));
    }

    #[test]
    fn a_window_that_grew_goes_up_by_what_is_out_of_sight_and_never_down() {
        let work = RECT {
            left: 0,
            top: 30,
            right: 1920,
            bottom: 1040,
        };
        let raised = |top, bottom| {
            let own = RECT {
                left: 10,
                top,
                right: 400,
                bottom,
            };
            raised(&own, &work)
        };
        assert_eq!(raised(700, 1110), 630);
        assert_eq!(raised(630, 1040), 630, "all of it is inside");
        assert_eq!(raised(100, 500), 100);
        assert_eq!(raised(100, 1500), 30, "taller than the display");
    }
}
