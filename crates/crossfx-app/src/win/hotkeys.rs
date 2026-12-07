//! The Windows side of the global keyboard shortcuts ([`crate::hotkeys`]): `RegisterHotKey`, and
//! the keys a row of Settings ▸ General records.
//!
//! The chords belong to a thread of their own, `crossfx-hotkeys`, with a message loop and no
//! window: `WM_HOTKEY` reaches a thread that registered without one, and the GUI thread's loop
//! stops between two windows. Each press goes to the GUI thread over a channel that wakes it.
//! Windows releases a thread's chords when it ends, so nothing is left behind however CrossFX
//! goes.
//!
//! A recording row takes its keys from the window's own messages ([`message`], winit's message
//! hook), because a virtual-key code is what is registered and egui tells neither the numeric pad
//! from the digits nor the Win key from nothing. It is no keyboard hook: nothing outside
//! CrossFX's own window is ever seen that way. A chord another program registered never becomes a
//! message, so while a row records the keys a chord can have are also looked at with
//! `GetAsyncKeyState`; one that stays down with no message for `UNDELIVERED` is such a chord, and
//! trying to register it says who has it.

use std::cell::RefCell;
use std::ffi::c_void;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use crossfx_core::hotkeys::{Chord, HotkeyCommand, Modifiers, chord_keys};
use windows::Win32::Foundation::{ERROR_HOTKEY_ALREADY_REGISTERED, LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyNameTextW, GetKeyState, GetKeyboardLayout, HOT_KEY_MODIFIERS,
    MAPVK_VK_TO_CHAR, MAPVK_VK_TO_VSC, MAPVK_VSC_TO_VK, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, MOD_WIN, MapVirtualKeyExW, MapVirtualKeyW, RegisterHotKey, UnregisterHotKey,
    VK_CONTROL, VK_LWIN, VK_MENU, VK_PROCESSKEY, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_APP, WM_HOTKEY, WM_KEYDOWN,
    WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use crate::hotkeys::{Press, RegisterError, Registrar};
use crate::wake::WakingSender;

/// How long a key is down with no message of it before it counts as another program's chord: the
/// message of a key CrossFX does get is on its way for far less.
const UNDELIVERED: Duration = Duration::from_millis(40);

/// How long the GUI thread waits for the shortcuts' thread, which answers at once.
const PATIENCE: Duration = Duration::from_secs(2);

/// What the GUI thread asks of the shortcuts' thread.
enum Request {
    Register(HotkeyCommand, Chord, Sender<Result<(), RegisterError>>),
    Unregister(HotkeyCommand, Sender<()>),
    Stop,
}

/// [`Registrar`] for this session. Made and used on the GUI thread.
pub struct SystemHotkeys {
    thread: Option<(JoinHandle<()>, u32)>,
    requests: Sender<Request>,
}

impl SystemHotkeys {
    /// Start the thread; each press of a registered chord is sent on `pressed`. With no thread
    /// every chord is refused, and the log says why.
    #[must_use]
    pub fn start(pressed: WakingSender<HotkeyCommand>) -> Self {
        let (requests, asked) = unbounded();
        let (ready, id) = bounded(1);
        let thread = std::thread::Builder::new()
            .name("crossfx-hotkeys".to_owned())
            .spawn(move || serve(&asked, &pressed, &ready))
            .map_err(|err| log::warn!("no keyboard shortcuts: their thread did not start ({err})"))
            .ok()
            .and_then(|thread| Some((thread, id.recv().ok()?)));
        Self { thread, requests }
    }

    /// Hand `request` over and wake the thread for it.
    fn ask(&self, request: Request) -> bool {
        let Some((_, id)) = &self.thread else {
            return false;
        };
        // SAFETY: a plain post to a thread of ours whose queue exists (`serve`); it carries nothing.
        self.requests.send(request).is_ok()
            && unsafe { PostThreadMessageW(*id, WM_APP, WPARAM(0), LPARAM(0)) }.is_ok()
    }
}

impl Registrar for SystemHotkeys {
    fn register(&mut self, command: HotkeyCommand, chord: Chord) -> Result<(), RegisterError> {
        let (tx, answer) = bounded(1);
        if !self.ask(Request::Register(command, chord, tx)) {
            return Err(RegisterError::Refused);
        }
        answer
            .recv_timeout(PATIENCE)
            .unwrap_or(Err(RegisterError::Refused))
    }

    fn unregister(&mut self, command: HotkeyCommand) {
        let (tx, answer) = bounded(1);
        if self.ask(Request::Unregister(command, tx)) {
            let _ = answer.recv_timeout(PATIENCE);
        }
    }

    fn listen(&mut self, on: bool) {
        LISTENER.set(on.then(Listener::new));
    }

    fn presses(&mut self) -> Vec<Press> {
        LISTENER.with_borrow_mut(|listener| {
            listener.as_mut().map_or_else(Vec::new, |listener| {
                listener.look(Instant::now(), is_down);
                std::mem::take(&mut listener.presses)
            })
        })
    }

    fn name(&self, chord: Chord) -> String {
        key_name(chord.key()).map_or_else(|| chord.to_string(), |key| chord.named(&key))
    }
}

impl Drop for SystemHotkeys {
    fn drop(&mut self) {
        LISTENER.set(None);
        let asked = self.ask(Request::Stop);
        if let Some((thread, _)) = self.thread.take()
            && asked
            && thread.join().is_err()
        {
            log::warn!("the keyboard shortcuts' thread panicked");
        }
    }
}

/// A command's hotkey id: `RegisterHotKey` takes 0 to 0xBFFF.
const fn id(command: HotkeyCommand) -> i32 {
    command as i32 + 1
}

fn serve(requests: &Receiver<Request>, pressed: &WakingSender<HotkeyCommand>, ready: &Sender<u32>) {
    let mut msg = MSG::default();
    // SAFETY: the first look makes this thread's message queue, before anyone is told its id; `msg`
    // outlives the call.
    let this = unsafe {
        let _ = PeekMessageW(&raw mut msg, None, WM_APP, WM_APP, PM_NOREMOVE);
        GetCurrentThreadId()
    };
    if ready.send(this).is_err() {
        return;
    }
    // SAFETY: `msg` outlives the call. Zero is WM_QUIT, which nothing posts, and -1 an error.
    while unsafe { GetMessageW(&raw mut msg, None, 0, 0) }.0 > 0 {
        if msg.message == WM_HOTKEY {
            let command = HotkeyCommand::ALL
                .into_iter()
                .find(|command| usize::try_from(id(*command)) == Ok(msg.wParam.0));
            if command.is_some_and(|command| pressed.send(command).is_err()) {
                return;
            }
        }
        while let Ok(request) = requests.try_recv() {
            match request {
                Request::Register(command, chord, answer) => {
                    let _ = answer.send(register(command, chord));
                }
                Request::Unregister(command, answer) => {
                    // SAFETY: a plain call for an id this thread registered.
                    let _ = unsafe { UnregisterHotKey(None, id(command)) };
                    let _ = answer.send(());
                }
                Request::Stop => return,
            }
        }
    }
}

fn register(command: HotkeyCommand, chord: Chord) -> Result<(), RegisterError> {
    let held = chord.modifiers();
    let modifiers = [
        (held.ctrl, MOD_CONTROL),
        (held.alt, MOD_ALT),
        (held.shift, MOD_SHIFT),
        (held.win, MOD_WIN),
    ]
    .into_iter()
    .filter(|(held, _)| *held)
    .fold(MOD_NOREPEAT, |all: HOT_KEY_MODIFIERS, (_, one)| all | one);
    // SAFETY: a plain call, for this thread's queue.
    unsafe { RegisterHotKey(None, id(command), modifiers, u32::from(chord.key())) }.map_err(|err| {
        if super::is(&err, ERROR_HOTKEY_ALREADY_REGISTERED) {
            RegisterError::Taken
        } else {
            log::info!("Windows did not register {chord}: {err}");
            RegisterError::Refused
        }
    })
}

// ---- recording ------------------------------------------------------------------------------------

thread_local! {
    /// The GUI thread's, while a row records.
    static LISTENER: RefCell<Option<Listener>> = const { RefCell::new(None) };
}

/// The keys of a recording.
struct Listener {
    presses: Vec<Press>,
    /// Keys that are down and accounted for: down as the recording began, or delivered.
    known: Vec<u16>,
    /// A key that is down and was not delivered, and since when.
    suspect: Option<(u16, Instant)>,
}

impl Listener {
    fn new() -> Self {
        Self {
            presses: Vec::new(),
            known: chord_keys().filter(|key| is_down(*key)).collect(),
            suspect: None,
        }
    }

    /// A key went down in the window.
    fn delivered(&mut self, modifiers: Modifiers, key: u16, repeat: bool) {
        if !self.known.contains(&key) {
            self.known.push(key);
        }
        if !repeat {
            self.presses.push((modifiers, key));
        }
    }

    /// Look for a key held down that never reached the window.
    fn look(&mut self, now: Instant, down: impl Fn(u16) -> bool) {
        self.known.retain(|key| down(*key));
        let Some(key) = chord_keys().find(|key| down(*key) && !self.known.contains(key)) else {
            self.suspect = None;
            return;
        };
        match self.suspect {
            Some((suspect, since)) if suspect == key => {
                if now.duration_since(since) >= UNDELIVERED {
                    self.suspect = None;
                    self.delivered(modifiers(down), key, false);
                }
            }
            _ => self.suspect = Some((key, now)),
        }
    }
}

/// The modifiers held, as `down` tells.
fn modifiers(down: impl Fn(u16) -> bool) -> Modifiers {
    Modifiers {
        ctrl: down(VK_CONTROL.0),
        alt: down(VK_MENU.0),
        shift: down(VK_SHIFT.0),
        win: down(VK_LWIN.0) || down(VK_RWIN.0),
    }
}

/// Whether `key` is down now.
fn is_down(key: u16) -> bool {
    // SAFETY: a plain query.
    unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
}

/// winit's message hook (`main.rs`, `native_options`): while a row records, the keys that go down
/// in CrossFX's window are the row's, and nothing else of the window hears of them, so that Esc
/// does not close Settings nor Alt+F4 the window. True when the message was taken.
///
/// `msg` is the `MSG` winit has just taken from the GUI thread's queue.
#[must_use]
pub fn message(msg: *const c_void) -> bool {
    LISTENER.with_borrow_mut(|listener| {
        let Some(listener) = listener else {
            return false;
        };
        // SAFETY: winit passes a pointer to the `MSG` on its stack, which outlives the call.
        let msg = unsafe { &*msg.cast::<MSG>() };
        let Ok(mut key) = u16::try_from(msg.wParam.0) else {
            return false;
        };
        match msg.message {
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                // Bits 16-23 are the scan code, bit 30 whether the key was down already.
                let flags = msg.lParam.0;
                if key == VK_PROCESSKEY.0 {
                    let scan = u32::try_from((flags >> 16) & 0xFF).unwrap_or(0);
                    // SAFETY: a plain query. An input method took the key; this is which.
                    let pressed = unsafe { MapVirtualKeyW(scan, MAPVK_VSC_TO_VK) };
                    key = u16::try_from(pressed).unwrap_or(key);
                }
                // SAFETY: a plain query: the keys as they were when this message was made.
                let held = modifiers(|key| unsafe { GetKeyState(i32::from(key)) } < 0);
                listener.delivered(held, key, flags & (1 << 30) != 0);
                true
            }
            WM_KEYUP | WM_SYSKEYUP => {
                listener.known.retain(|known| *known != key);
                false
            }
            _ => false,
        }
    })
}

/// What the active keyboard layout calls `key`: a letter in the layout's own alphabet, and the
/// arrows, the navigation keys and the numeric pad by the names the layout has for them. `None` for
/// the keys every layout calls the same: the digits, whose layout name may be the sign typed
/// without Shift, and F1-F24.
fn key_name(key: u16) -> Option<String> {
    match key {
        0x41..=0x5A => {
            // SAFETY: plain queries. The low word is the character, the top bit a dead key.
            let typed = unsafe {
                MapVirtualKeyExW(u32::from(key), MAPVK_VK_TO_CHAR, Some(GetKeyboardLayout(0)))
            };
            char::from_u32(typed & 0xFFFF)
                .filter(|letter| letter.is_alphabetic())
                .map(|letter| letter.to_uppercase().collect())
        }
        0x21..=0x28 | 0x2D | 0x2E | 0x60..=0x6F => {
            // SAFETY: a plain query.
            let scan = unsafe { MapVirtualKeyW(u32::from(key), MAPVK_VK_TO_VSC) } & 0xFF;
            // Bit 24: an extended key, which tells the arrows from the numeric pad.
            let extended = u32::from(!(0x60..=0x6E).contains(&key));
            let mut name = [0_u16; 64];
            // SAFETY: the buffer outlives the call, which is given its length.
            let length = unsafe {
                GetKeyNameTextW(((scan << 16) | (extended << 24)).cast_signed(), &mut name)
            };
            let length = usize::try_from(length).ok().filter(|length| *length > 0)?;
            Some(as_a_name(&String::from_utf16_lossy(&name[..length])))
        }
        _ => None,
    }
}

/// Many layouts name their keys in capitals ("PAGE UP"): a name is written like one.
fn as_a_name(name: &str) -> String {
    if name.chars().any(char::is_lowercase) {
        return name.to_owned();
    }
    let mut within = false;
    let mut text = String::with_capacity(name.len());
    for letter in name.chars() {
        if within {
            text.extend(letter.to_lowercase());
        } else {
            text.push(letter);
        }
        within = letter.is_alphabetic();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No keyboard has F24 and no program asks for it with every modifier.
    fn unused() -> Chord {
        Chord::parse("Ctrl+Alt+Shift+Win+F24").expect("a chord")
    }

    fn system() -> SystemHotkeys {
        let (tx, _rx) = unbounded();
        SystemHotkeys::start(WakingSender::new(tx, crate::wake::Waker::new()))
    }

    #[test]
    fn a_chord_is_registered_once_and_released_by_hand_and_at_the_end() {
        let (mut first, mut second) = (system(), system());
        let command = HotkeyCommand::OnOff;
        assert_eq!(first.register(command, unused()), Ok(()));
        assert_eq!(
            second.register(command, unused()),
            Err(RegisterError::Taken)
        );
        first.unregister(command);
        assert_eq!(second.register(command, unused()), Ok(()));
        drop(second);
        assert_eq!(first.register(command, unused()), Ok(()));
    }

    #[test]
    fn a_key_held_down_without_a_message_is_another_programs_chord() {
        let (p, ctrl, alt) = (u16::from(b'P'), VK_CONTROL.0, VK_MENU.0);
        let mut listener = Listener {
            presses: Vec::new(),
            known: Vec::new(),
            suspect: None,
        };
        let start = Instant::now();
        let held = |key| [p, ctrl, alt].contains(&key);
        listener.look(start, held);
        listener.look(start + UNDELIVERED / 2, held);
        assert!(listener.presses.is_empty(), "its message may be on its way");
        listener.look(start + UNDELIVERED, held);
        let chord = Modifiers {
            ctrl: true,
            alt: true,
            ..Modifiers::default()
        };
        assert_eq!(listener.presses, [(chord, p)]);
        listener.look(start + UNDELIVERED * 5, held);
        assert_eq!(listener.presses.len(), 1, "once, however long it is held");

        // One that did arrive is not seen twice, and its repeats are no presses.
        listener.look(start + UNDELIVERED * 6, |_| false);
        listener.presses.clear();
        listener.delivered(chord, p, false);
        listener.delivered(chord, p, true);
        listener.look(start + UNDELIVERED * 7, held);
        listener.look(start + UNDELIVERED * 9, held);
        assert_eq!(listener.presses.len(), 1);
    }

    #[test]
    fn every_key_of_a_chord_has_a_name_to_show() {
        let system = system();
        for key in chord_keys() {
            let held = Modifiers {
                ctrl: true,
                shift: true,
                ..Modifiers::default()
            };
            let chord = Chord::new(held, key).expect("allowed with Ctrl and Shift");
            let name = system.name(chord);
            assert!(name.len() > "Ctrl+Shift+".len(), "{chord}: {name:?}");
        }
        assert_eq!(as_a_name("PAGE UP"), "Page Up");
        assert_eq!(as_a_name("ВЛЕВО"), "Влево");
        assert_eq!(as_a_name("Num 5"), "Num 5");
    }
}
