//! The click Windows delivers and egui never hears of.
//!
//! winit keeps the last position a window's mouse had and reports a `WM_MOUSEMOVE` to the same
//! position as no move at all (`winit-0.30.13/src/platform_impl/windows/event_loop.rs:1692-1707`);
//! a `WM_MOUSELEAVE` does not make it forget that position (`:1712-1725`). egui-winit does forget
//! its own on the leave, and drops a button pressed while it has none
//! (`egui-winit-0.38.0/src/lib.rs:418-419`, `:887`). So after Alt+Tab away from the window and
//! back with the mouse at rest, the leave came, the move Windows makes up on the return is
//! swallowed, and every click does nothing until the mouse has moved.
//!
//! The cure is on this side of both: winit's message hook sees the button first, and when egui may
//! have no position, the window is told of a move by one pixel and back before it gets the button
//! ([`message`]). Two moves in a row to different places since the last leave prove that winit has
//! reported one, and then nothing is done: an ordinary click costs a look at the state.

use std::cell::RefCell;
use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetMessageExtraInfo, MSG, SendMessageW, WM_LBUTTONDOWN, WM_MBUTTONDOWN,
    WM_MOUSEMOVE, WM_NCLBUTTONDOWN, WM_RBUTTONDOWN, WM_XBUTTONDOWN,
};

/// `WM_MOUSELEAVE`, of `Win32_UI_Controls`.
const WM_MOUSELEAVE: u32 = 0x02A3;

/// A place in a window's client area, in its pixels.
type Place = (i16, i16);

/// What the hook makes of one message of the GUI thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Seen {
    /// The mouse left the window, or Windows goes into a loop of its own (the window dragged by
    /// its title bar), in which it may leave with the hook seeing nothing of it.
    Left,
    Moved(Place),
    /// A mouse button went down with no other held: nothing is being dragged.
    Pressed,
    Other,
}

/// What egui knows of the mouse's position, as far as the messages prove it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Known {
    /// No move since the mouse left.
    #[default]
    Nothing,
    /// Moves to this one place only, which may be the place winit had last and kept to itself.
    At(Place),
    /// A move winit must have reported.
    Position,
}

/// The mouse over the window the last message was for.
#[derive(Debug, Default)]
struct Pointer {
    window: isize,
    known: Known,
    /// The thread's active window when the last message was taken.
    active: isize,
}

impl Pointer {
    /// Follow one message for `window`, with `active` the thread's active window now. True when
    /// the window has to be told where the mouse is before it gets the message.
    ///
    /// A press that has itself made the window active is left alone: it arrives as it always
    /// did.
    fn needs_move(&mut self, window: isize, active: isize, seen: Seen) -> bool {
        let was_active = std::mem::replace(&mut self.active, active) == window;
        if seen == Seen::Other {
            return false;
        }
        if self.window != window {
            self.window = window;
            self.known = Known::Nothing;
        }
        match (seen, self.known) {
            (Seen::Left, _) => self.known = Known::Nothing,
            (Seen::Moved(place), Known::Nothing) => self.known = Known::At(place),
            (Seen::Moved(place), Known::At(before)) if place != before => {
                self.known = Known::Position;
            }
            (Seen::Pressed, Known::Nothing | Known::At(_)) if was_active => {
                self.known = Known::Position;
                return true;
            }
            _ => {}
        }
        false
    }
}

thread_local! {
    /// Of the GUI thread, the only one with a hook.
    static POINTER: RefCell<Pointer> = RefCell::default();
}

/// Where a mouse message is, from its `lParam`.
fn place(lparam: LPARAM) -> Place {
    // Two signed words, one above the other.
    let bits = lparam.0.cast_unsigned();
    let word = |shift: u32| ((bits >> shift) as u16).cast_signed();
    (word(0), word(16))
}

/// `place` as a mouse message's `lParam`.
fn lparam((x, y): Place) -> LPARAM {
    let word = |value: i16| u32::from(value.cast_unsigned());
    LPARAM((word(x) | (word(y) << 16)) as isize)
}

/// What the message is to [`Pointer`].
///
/// `touch` is whether Windows made the mouse message up for a finger or a pen.
fn seen(message: u32, wparam: usize, lparam: LPARAM, touch: bool) -> Seen {
    /// The buttons of a mouse message's `wParam`: `MK_LBUTTON`, `MK_RBUTTON`, `MK_MBUTTON`,
    /// `MK_XBUTTON1`, `MK_XBUTTON2`.
    const BUTTONS: usize = 0x01 | 0x02 | 0x10 | 0x20 | 0x40;
    match message {
        WM_MOUSELEAVE | WM_NCLBUTTONDOWN => Seen::Left,
        WM_MOUSEMOVE => Seen::Moved(place(lparam)),
        // The button that went down is itself among those held.
        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
            if !touch && (wparam & BUTTONS).count_ones() <= 1 =>
        {
            Seen::Pressed
        }
        _ => Seen::Other,
    }
}

/// The pixel next to `place` in a client area `width` wide, or `None` when there is none or
/// `place` is outside: a move out there would be a leave to winit.
fn neighbour((x, y): Place, width: i32, height: i32) -> Option<Place> {
    let inside =
        (0..width).contains(&i32::from(x)) && (0..height).contains(&i32::from(y)) && width > 1;
    let right = i32::from(x) + 1 < width;
    inside.then(|| if right { (x + 1, y) } else { (x - 1, y) })
}

/// Tell `window` that the mouse moved by a pixel and back to `place`.
fn move_and_back(window: HWND, place: Place) {
    let mut area = RECT::default();
    // SAFETY: plain calls with a window of this thread. `SendMessageW` runs its window procedure
    // here and now, as dispatching the message in hand does next.
    unsafe {
        if GetClientRect(window, &raw mut area).is_err() {
            return;
        }
        let Some(beside) = neighbour(place, area.right, area.bottom) else {
            return;
        };
        for place in [beside, place] {
            SendMessageW(window, WM_MOUSEMOVE, Some(WPARAM(0)), Some(lparam(place)));
        }
    }
}

/// The part of winit's message hook that brings back the lost click (`main.rs`,
/// `native_options`). It never takes the message.
///
/// `msg` is the `MSG` winit has just taken from the GUI thread's queue.
pub fn message(msg: *const c_void) {
    /// The mark of a mouse message made up for a finger or a pen, in its extra information.
    const TOUCH: isize = 0xFF51_5700;
    const TOUCH_MASK: isize = 0xFFFF_FF00;
    // SAFETY: winit passes a pointer to the `MSG` on its stack, which outlives the call; the rest
    // are plain queries about this thread.
    let (msg, active, extra) = unsafe {
        (
            &*msg.cast::<MSG>(),
            GetActiveWindow(),
            GetMessageExtraInfo().0,
        )
    };
    let seen = seen(
        msg.message,
        msg.wParam.0,
        msg.lParam,
        extra & TOUCH_MASK == TOUCH,
    );
    let window = msg.hwnd.0 as isize;
    let needs_move =
        POINTER.with_borrow_mut(|pointer| pointer.needs_move(window, active.0 as isize, seen));
    if needs_move {
        move_and_back(msg.hwnd, place(msg.lParam));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_WNDPROC, SetWindowLongPtrW,
        WINDOW_EX_STYLE, WM_LBUTTONUP, WM_POINTERDOWN, WM_POINTERUP, WS_POPUP,
    };
    use windows::core::w;

    const OURS: isize = 7;
    const OTHER: isize = 8;
    const P: Seen = Seen::Moved((40, 50));
    const Q: Seen = Seen::Moved((41, 50));

    /// Whether each of `messages` needs the move first, our window being active throughout.
    fn run(messages: &[Seen]) -> Vec<bool> {
        let mut pointer = Pointer {
            active: OURS,
            ..Pointer::default()
        };
        messages
            .iter()
            .map(|seen| pointer.needs_move(OURS, OURS, *seen))
            .collect()
    }

    #[test]
    fn a_press_where_the_mouse_stood_before_alt_tab_gets_its_move() {
        // The move Windows makes up on the return, to the old place: winit keeps it to itself.
        assert_eq!(
            run(&[P, Q, Seen::Left, Q, Seen::Pressed]),
            [false, false, false, false, true]
        );
        // The same move made up again and again proves nothing more.
        assert_eq!(run(&[Q, Seen::Left, Q, Q, Q, Seen::Pressed])[5], true);
        // Nor does it take any move at all.
        assert_eq!(run(&[P, Q, Seen::Left, Seen::Pressed])[3], true);
    }

    #[test]
    fn a_mouse_that_moved_is_left_alone() {
        let messages = [Seen::Left, P, Q, Seen::Pressed, Seen::Pressed, P];
        assert_eq!(run(&messages), [false; 6]);
    }

    #[test]
    fn a_double_click_gets_one_move_and_only_before_its_first_press() {
        assert_eq!(
            run(&[Seen::Left, P, Seen::Pressed, Seen::Other, Seen::Pressed]),
            [false, false, true, false, false]
        );
    }

    #[test]
    fn a_press_that_makes_the_window_active_arrives_as_it_always_did() {
        let mut pointer = Pointer::default();
        assert!(!pointer.needs_move(OURS, OTHER, Seen::Left));
        assert!(!pointer.needs_move(OURS, OTHER, P));
        // Windows makes the window active while it hands over this very message.
        assert!(!pointer.needs_move(OURS, OURS, Seen::Pressed));
        // The next one finds it active.
        assert!(pointer.needs_move(OURS, OURS, Seen::Pressed));
    }

    #[test]
    fn any_message_after_alt_tab_shows_the_window_active() {
        let mut pointer = Pointer::default();
        assert!(!pointer.needs_move(OURS, OTHER, Seen::Left));
        // A paint, a key let go, one of the thread's own.
        assert!(!pointer.needs_move(0, OURS, Seen::Other));
        assert!(pointer.needs_move(OURS, OURS, Seen::Pressed));
    }

    #[test]
    fn a_new_window_starts_with_nothing_known() {
        let mut pointer = Pointer::default();
        for seen in [P, Q] {
            assert!(!pointer.needs_move(OTHER, OURS, seen));
        }
        assert!(!pointer.needs_move(OURS, OURS, Q));
        assert_eq!(pointer.known, Known::At((41, 50)));
    }

    #[test]
    fn messages_are_read_for_what_they_are() {
        let at = lparam((-3, 700));
        assert_eq!(place(at), (-3, 700));
        assert_eq!(seen(WM_MOUSEMOVE, 1, at, false), Seen::Moved((-3, 700)));
        assert_eq!(seen(WM_MOUSELEAVE, 0, at, false), Seen::Left);
        // The title bar's drag: Windows runs a loop of its own until the button is let go.
        assert_eq!(seen(WM_NCLBUTTONDOWN, 2, at, false), Seen::Left);
        assert_eq!(seen(WM_LBUTTONDOWN, 0x01, at, false), Seen::Pressed);
        // Ctrl and Shift are in the same word and are no buttons.
        assert_eq!(seen(WM_RBUTTONDOWN, 0x02 | 0x0C, at, false), Seen::Pressed);
        // The extra buttons say which of them it was in the upper word.
        assert_eq!(seen(WM_XBUTTONDOWN, 0x0001_0020, at, false), Seen::Pressed);
        // A second button during a drag; a finger or a pen; a release.
        assert_eq!(seen(WM_RBUTTONDOWN, 0x03, at, false), Seen::Other);
        assert_eq!(seen(WM_LBUTTONDOWN, 0x01, at, true), Seen::Other);
        for message in [WM_LBUTTONUP, WM_POINTERDOWN, WM_POINTERUP] {
            assert_eq!(seen(message, 0, at, false), Seen::Other);
        }
    }

    #[test]
    fn the_pixel_beside_is_always_inside() {
        assert_eq!(neighbour((0, 0), 960, 600), Some((1, 0)));
        assert_eq!(neighbour((959, 599), 960, 600), Some((958, 599)));
        for outside in [(-1, 0), (960, 0), (0, 600), (0, -1)] {
            assert_eq!(neighbour(outside, 960, 600), None);
        }
        assert_eq!(neighbour((0, 0), 1, 600), None);
        assert_eq!(neighbour((0, 0), 0, 0), None);
    }

    thread_local! {
        static MOVES: RefCell<Vec<Place>> = RefCell::default();
    }

    /// A window that writes down the moves it is told of.
    unsafe extern "system" fn note_moves(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if message == WM_MOUSEMOVE {
            MOVES.with_borrow_mut(|moves| moves.push(place(lparam)));
            return LRESULT(0);
        }
        // SAFETY: the message as it came.
        unsafe { DefWindowProcW(window, message, wparam, lparam) }
    }

    #[test]
    fn the_window_is_told_of_a_pixel_and_back() {
        // SAFETY: a window of this thread that is never shown, with a window procedure that lives
        // as long as the program.
        unsafe {
            let window = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                0,
                0,
                100,
                60,
                None,
                None,
                None,
                None,
            )
            .expect("a hidden window");
            SetWindowLongPtrW(window, GWLP_WNDPROC, note_moves as *const () as isize);
            move_and_back(window, (30, 20));
            move_and_back(window, (99, 59));
            move_and_back(window, (100, 59));
            DestroyWindow(window).expect("the window of this thread");
        }
        assert_eq!(MOVES.take(), [(31, 20), (30, 20), (98, 59), (99, 59)]);
    }
}
