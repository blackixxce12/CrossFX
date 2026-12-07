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

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, bounded, unbounded};
use crossfx_core::hotkeys::{Chord, HotkeyCommand, Modifiers, chord_keys};
use windows::Win32::Foundation::{ERROR_HOTKEY_ALREADY_REGISTERED, LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyNameTextW, GetKeyState, GetKeyboardLayout, GetKeyboardLayoutList, HKL,
    HOT_KEY_MODIFIERS, MAPVK_VK_TO_VSC, MAPVK_VSC_TO_VK, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
    MOD_SHIFT, MOD_WIN, MapVirtualKeyExW, MapVirtualKeyW, RegisterHotKey, ToUnicodeEx,
    UnregisterHotKey, VIRTUAL_KEY, VK_CONTROL, VK_LCONTROL, VK_LWIN, VK_MENU, VK_PROCESSKEY,
    VK_RMENU, VK_RWIN, VK_SHIFT,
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
        let before = LISTENER.replace(on.then(Listener::new));
        HELD.set(match before {
            Some(listener) if !on => listener.known,
            _ => Vec::new(),
        });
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
        // SAFETY: a plain query: the GUI thread's layout, the one the user types with.
        let layout = unsafe { GetKeyboardLayout(0) };
        key_name(chord.key(), layout).map_or_else(|| chord.to_string(), |key| chord.named(&key))
    }

    fn types(&self, chord: Chord) -> Option<String> {
        let mut layouts = [HKL::default(); 32];
        // SAFETY: the buffer outlives the call, which is given its length.
        let count = unsafe { GetKeyboardLayoutList(Some(&mut layouts)) };
        types(
            chord,
            &layouts[..usize::try_from(count).ok()?.min(layouts.len())],
        )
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
    /// The keys that were still down as the last recording ended. They are the row's until they
    /// come up: Esc held a moment longer repeats, and would close Settings.
    static HELD: Cell<Vec<u16>> = const { Cell::new(Vec::new()) };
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
    // SAFETY: winit passes a pointer to the `MSG` on its stack, which outlives the call.
    let msg = unsafe { &*msg.cast::<MSG>() };
    let down = match msg.message {
        WM_KEYDOWN | WM_SYSKEYDOWN => true,
        WM_KEYUP | WM_SYSKEYUP => false,
        _ => return false,
    };
    let Ok(mut key) = u16::try_from(msg.wParam.0) else {
        return false;
    };
    // Bits 16-23 are the scan code, bit 30 whether the key was down already.
    let flags = msg.lParam.0;
    let repeat = flags & (1 << 30) != 0;
    if down && key == VK_PROCESSKEY.0 {
        let scan = u32::try_from((flags >> 16) & 0xFF).unwrap_or(0);
        // SAFETY: a plain query. An input method took the key; this is which.
        let pressed = unsafe { MapVirtualKeyW(scan, MAPVK_VSC_TO_VK) };
        key = u16::try_from(pressed).unwrap_or(key);
    }
    LISTENER.with_borrow_mut(|listener| {
        let Some(listener) = listener else {
            return is_held_over(key, down && repeat);
        };
        if down {
            // SAFETY: a plain query: the keys as they were when this message was made.
            let held = modifiers(|key| unsafe { GetKeyState(i32::from(key)) } < 0);
            listener.delivered(held, key, repeat);
        } else {
            listener.known.retain(|known| *known != key);
        }
        down
    })
}

/// Whether this message of `key`, with no row recording, is the `repeat` of a key still down from
/// the last recording ([`HELD`]).
fn is_held_over(key: u16, repeat: bool) -> bool {
    let mut held = HELD.take();
    let ours = held.contains(&key);
    if ours && !repeat {
        held.retain(|held| *held != key);
    }
    HELD.set(held);
    ours && repeat
}

/// What `key` types in `layout` with the keys of `held` down, a dead key's sign included.
fn typed(key: u16, held: &[VIRTUAL_KEY], layout: HKL) -> Option<String> {
    /// Leave the thread's keyboard state alone, a dead key waiting in it above all (Windows 10
    /// 1607).
    const LEAVE_THE_STATE: u32 = 1 << 2;
    let mut state = [0_u8; 256];
    for key in held {
        state[usize::from(key.0)] = 0x80;
    }
    let mut text = [0_u16; 8];
    // SAFETY: plain queries; the buffers outlive the second, which is given the text's length.
    let length = unsafe {
        let scan = MapVirtualKeyExW(u32::from(key), MAPVK_VK_TO_VSC, Some(layout));
        ToUnicodeEx(
            u32::from(key),
            scan,
            &state,
            &mut text,
            LEAVE_THE_STATE,
            Some(layout),
        )
    };
    // Negative for a dead key, whose sign is in the buffer all the same.
    let length = usize::try_from(length.unsigned_abs()).ok()?;
    let text = String::from_utf16_lossy(text.get(..length)?);
    (!text.is_empty() && !text.contains(|sign: char| sign.is_control() || sign.is_whitespace()))
        .then_some(text)
}

/// What `chord` takes from the user's typing: AltGr is Ctrl+Alt to Windows, so a shortcut of
/// Ctrl+Alt and a letter or a digit is also what AltGr and that key type in each of `layouts`.
fn types(chord: Chord, layouts: &[HKL]) -> Option<String> {
    let modifiers = chord.modifiers();
    if !modifiers.ctrl || !modifiers.alt || modifiers.win {
        return None;
    }
    let alt_gr = [VK_CONTROL, VK_LCONTROL, VK_MENU, VK_RMENU, VK_SHIFT];
    let held = if modifiers.shift {
        &alt_gr[..]
    } else {
        &alt_gr[..4]
    };
    let mut signs: Vec<String> = Vec::new();
    if matches!(chord.key(), 0x30..=0x39 | 0x41..=0x5A) {
        for layout in layouts {
            if let Some(sign) = typed(chord.key(), held, *layout)
                && !signs.contains(&sign)
            {
                signs.push(sign);
            }
        }
    }
    (!signs.is_empty()).then(|| signs.join(" "))
}

/// What `layout` calls `key`: a letter in the layout's own alphabet when that is Latin, Greek or
/// Cyrillic, which every font of the window has, and the arrows, the navigation keys and the numeric
/// pad by the active layout's names for them. `None` where the chord's own name is the one to show:
/// a letter of any other alphabet, the digits, whose layout name may be the sign typed without
/// Shift, and F1-F24.
fn key_name(key: u16, layout: HKL) -> Option<String> {
    match key {
        // Not `MAPVK_VK_TO_CHAR`, which answers A to Z in every layout.
        0x41..=0x5A => typed(key, &[], layout)
            .filter(|text| {
                text.chars()
                    .all(|letter| letter.is_alphabetic() && letter < '\u{530}')
            })
            .map(|text| text.to_uppercase()),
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
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;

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
    fn a_key_held_past_the_end_of_a_recording_is_still_the_rows() {
        let esc = VK_ESCAPE.0;
        let say = |message, repeat: bool| {
            let msg = MSG {
                message,
                wParam: WPARAM(esc.into()),
                lParam: LPARAM(isize::from(repeat) << 30),
                ..MSG::default()
            };
            super::message((&raw const msg).cast())
        };
        let mut system = system();
        assert!(!say(WM_KEYDOWN, false), "no row records");
        system.listen(true);
        assert!(say(WM_KEYDOWN, false));
        system.listen(false);
        assert!(say(WM_KEYDOWN, true) && say(WM_KEYDOWN, true), "still down");
        assert!(!say(WM_KEYUP, true));
        assert!(
            !say(WM_KEYDOWN, false) && !say(WM_KEYDOWN, true),
            "pressed anew"
        );
        // Its release went to another window: a new press is a new press.
        system.listen(true);
        assert!(say(WM_KEYDOWN, false));
        system.listen(false);
        assert!(!say(WM_KEYDOWN, false) && !say(WM_KEYDOWN, true));
    }

    /// This session's layout of `language`, if it has one: a test loads none.
    fn layout(language: u16) -> Option<HKL> {
        let mut layouts = [HKL::default(); 32];
        // SAFETY: the buffer outlives the call.
        let count = unsafe { GetKeyboardLayoutList(Some(&mut layouts)) };
        layouts
            .into_iter()
            .take(usize::try_from(count).expect("a count"))
            .find(|layout| layout.0 as usize == usize::from(language) * 0x1_0001)
    }

    #[test]
    fn a_letter_is_named_and_typed_as_the_layout_has_it() {
        let chord = |text| Chord::parse(text).expect("a chord");
        if let Some(russian) = layout(0x419) {
            assert_eq!(key_name(u16::from(b'A'), russian).as_deref(), Some("Ф"));
            assert_eq!(types(chord("Ctrl+Alt+8"), &[russian]).as_deref(), Some("₽"));
            assert_eq!(types(chord("Ctrl+Alt+A"), &[russian]), None);
            assert_eq!(types(chord("Ctrl+Alt+Win+8"), &[russian]), None);
            assert_eq!(types(chord("Ctrl+Shift+8"), &[russian]), None);
        }
        if let Some(american) = layout(0x409) {
            assert_eq!(key_name(u16::from(b'A'), american).as_deref(), Some("A"));
            for text in [
                "Ctrl+Alt+E",
                "Ctrl+Alt+Shift+E",
                "Ctrl+Alt+8",
                "Ctrl+Alt+F5",
            ] {
                assert_eq!(types(chord(text), &[american]), None, "{text}");
            }
        }
        if let Some(german) = layout(0x407) {
            assert_eq!(types(chord("Ctrl+Alt+E"), &[german]).as_deref(), Some("€"));
            assert_eq!(types(chord("Ctrl+Alt+7"), &[german]).as_deref(), Some("{"));
        }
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
