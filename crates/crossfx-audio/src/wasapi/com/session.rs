//! Which session this CrossFX runs in, which session each process runs in, and the hand-over mutex
//! of a lane's virtual endpoint (the driver design §4.7, D17, K7): the Windows calls behind the
//! engine's console rule and the stand-aside for a program.
//!
//! - **The console rule.** A lane renders only while this process's session is the active console
//!   session (`ProcessIdToSessionId` of this process against `WTSGetActiveConsoleSessionId`).
//!   [`ConsoleWatch`] hears it change: a message-only window on a thread of its own,
//!   `crossfx-console`, registered with `WTSRegisterSessionNotification` — the one session handler
//!   of the engine — sends [`Event::Console`] for every `WM_WTSSESSION_CHANGE`; the engine reads
//!   the rule again then. The session's being locked and unlocked is an [`Event::Locked`] besides.
//! - **Processes' sessions.** `WTSEnumerateProcessesW` lists every running process's executable
//!   name and session ID without opening the process ([`processes`]), so an ordinary user's own
//!   processes are told from another user's of the same name; this process's own session comes
//!   from `ProcessIdToSessionId` of itself ([`own_session`]).
//! - **The hand-over mutex** `Global\CrossFX.Lane.<hash>`
//!   ([`super::super::coexist::lane_mutex_name`]): created with an explicit DACL — SYSTEM and the
//!   creating user full access, interactive users `SYNCHRONIZE` only — so that another session's
//!   CrossFX can wait on it and release it, but not change who may. Taken without waiting
//!   ([`take_lane_mutex`]); the engine waits for it on its beat, at most 2 s, and only ever as an
//!   aid: the console session's lane renders anyway once that is up, or at once when the mutex
//!   cannot be opened at all.
//! - **The process's own user** ([`own_user_sid`]): what the record's `DefaultsUser` is compared
//!   with (§4.5 rule 1).
//!
//! Nothing here changes system state but the mutex this process creates and holds.

use std::cell::RefCell;
use std::path::Path;
use std::thread::JoinHandle;

use crossbeam_channel::Sender;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, GetLastError, HANDLE, HLOCAL, HWND, LPARAM, LRESULT,
    LocalFree, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    TokenUser,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, ProcessIdToSessionId, WTS_CURRENT_SERVER_HANDLE, WTS_PROCESS_INFOW,
    WTSEnumerateProcessesW, WTSFreeMemory, WTSGetActiveConsoleSessionId,
    WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentProcess, GetCurrentProcessId, OpenMutexW, OpenProcessToken,
    ReleaseMutex, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_MESSAGE,
    MSG, PostMessageW, PostQuitMessage, RegisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE,
    WM_DESTROY, WM_WTSSESSION_CHANGE, WNDCLASSW, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
};
use windows_core::{PCWSTR, PWSTR, w};

use super::super::Event;
use super::super::coexist::{LaneLock, LockAttempt};

/// `text` as a NUL-terminated wide string.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Whether this process's session is the active console session now: the console rule (K7). No
/// console session at all (`0xFFFFFFFF`: a machine nobody sits at, mid-switch) is not this one.
pub(crate) fn is_console_session() -> bool {
    // SAFETY: no arguments; it reads the session the console is attached to.
    let console = unsafe { WTSGetActiveConsoleSessionId() };
    let mut own = 0_u32;
    // SAFETY: this process's own id and an out-pointer to a local.
    let read = unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &raw mut own) };
    match read {
        Ok(()) => console != u32::MAX && own == console,
        Err(error) => {
            log::warn!("this process's session cannot be read ({error}); taken as the console's");
            true
        }
    }
}

/// This process's session, `None` when it cannot be read: the session [`processes`]'s callers
/// keep processes in. `ProcessIdToSessionId` of this process's own id opens no other process.
pub(crate) fn own_session() -> Option<u32> {
    let mut session = 0_u32;
    // SAFETY: this process's own id and an out-pointer to a local; a failure is only an error.
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &raw mut session) }
        .ok()
        .map(|()| session)
}

/// One running process as `WTSEnumerateProcessesW` lists it: its executable's file name and the
/// session it runs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionProcess {
    pub(crate) pid: u32,
    pub(crate) exe: String,
    pub(crate) session: u32,
}

/// The running processes' executable file names and sessions, from `WTSEnumerateProcessesW`:
/// unlike a Toolhelp snapshot with `ProcessIdToSessionId` per process, this opens no process, so
/// an ordinary user's own processes are told from another user's of the same name (fast user
/// switching; `coexist`). `None` when the list cannot be read or names no process: the caller
/// treats every process of a requested name as running then (fail closed).
pub(crate) fn processes() -> Option<Vec<SessionProcess>> {
    let mut list: *mut WTS_PROCESS_INFOW = std::ptr::null_mut();
    let mut count = 0_u32;
    // SAFETY: out-pointers to locals; the list is the call's, freed once below.
    let listed = unsafe {
        WTSEnumerateProcessesW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            0,
            1,
            &raw mut list,
            &raw mut count,
        )
    };
    if let Err(error) = listed {
        log::debug!("the process list cannot be read ({error}); take every name as running");
        return None;
    }
    if list.is_null() {
        return None;
    }
    // SAFETY: `count` entries the call allocated, read before they are freed below.
    let entries = unsafe { std::slice::from_raw_parts(list, count as usize) };
    let mut processes = Vec::with_capacity(entries.len());
    for entry in entries {
        if entry.pProcessName.is_null() {
            continue;
        }
        // SAFETY: a NUL-terminated string the call allocated, valid until it is freed below.
        let path = unsafe { entry.pProcessName.to_string() }.unwrap_or_default();
        let Some(exe) = Path::new(&path).file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        processes.push(SessionProcess {
            pid: entry.ProcessId,
            exe: exe.to_owned(),
            session: entry.SessionId,
        });
    }
    // SAFETY: allocated by `WTSEnumerateProcessesW`, freed once.
    unsafe { WTSFreeMemory(list.cast()) };
    if processes.is_empty() {
        log::debug!("the process list names no process; take every name as running");
        return None;
    }
    Some(processes)
}

/// The SID of the account this process runs as (`S-1-5-21-…`), from its token: what the record's
/// `DefaultsUser` is compared with. `None` when the token cannot be read.
pub(crate) fn own_user_sid() -> Option<String> {
    let mut token = HANDLE::default();
    // SAFETY: the pseudo-handle of this process, and an out-pointer to a local.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) }.ok()?;
    let token = Owned(token);
    let mut needed = 0_u32;
    // SAFETY: a size query, no buffer: it fails with `ERROR_INSUFFICIENT_BUFFER`, the answer.
    let _ = unsafe { GetTokenInformation(token.0, TokenUser, None, 0, &raw mut needed) };
    // `TOKEN_USER` holds a pointer into the same buffer: allocated as `u64`s for its alignment.
    let mut buffer = vec![0_u64; (needed as usize).div_ceil(size_of::<u64>()).max(1)];
    // SAFETY: `buffer` is at least `needed` bytes long and outlives the call.
    unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            needed,
            &raw mut needed,
        )
    }
    .ok()?;
    // SAFETY: the call above filled the buffer with a `TOKEN_USER` and its SID, suitably aligned.
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    let mut text = PWSTR::null();
    // SAFETY: the SID lives in `buffer` for the call; the string is ours to free.
    unsafe { ConvertSidToStringSidW(user.User.Sid, &raw mut text) }.ok()?;
    // SAFETY: a NUL-terminated string the call allocated with `LocalAlloc`.
    let sid = unsafe { text.to_string() }.ok();
    // SAFETY: allocated by `ConvertSidToStringSidW`, freed once.
    unsafe { LocalFree(Some(HLOCAL(text.0.cast()))) };
    sid
}

/// A handle closed when dropped.
struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// The hand-over mutex, owned by this thread: released and closed when dropped. The engine takes
/// and drops it on its control thread, the thread that owns it.
struct LaneMutex {
    handle: Owned,
    name: String,
}

impl LaneLock for LaneMutex {}

impl Drop for LaneMutex {
    fn drop(&mut self) {
        // SAFETY: the handle is alive and this thread owns the mutex (`take_lane_mutex`).
        if let Err(error) = unsafe { ReleaseMutex(self.handle.0) } {
            log::warn!("{}: could not release it ({error})", self.name);
        }
    }
}

/// Take the mutex `name` without waiting: created with the DACL of the module docs when nobody has
/// it, opened for `SYNCHRONIZE` when it exists with a DACL that grants this account no more.
/// `user_sid` is this process's user, granted full access in the DACL; without it the creator's
/// owner rights stand in for it.
pub(crate) fn take_lane_mutex(name: &str, user_sid: Option<&str>) -> LockAttempt {
    let wide_name = wide(name);
    let sddl = format!(
        "D:P(A;;GA;;;SY)(A;;GA;;;{})(A;;0x00100000;;;IU)",
        user_sid.unwrap_or("OW")
    );
    let sddl = wide(&sddl);
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: a NUL-terminated SDDL string and an out-pointer to a local; freed below.
    let described = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(sddl.as_ptr()),
            SDDL_REVISION_1,
            &raw mut descriptor,
            None,
        )
    };
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    };
    // SAFETY: the name is NUL-terminated; the attributes and their descriptor outlive the call.
    let created = unsafe {
        CreateMutexW(
            described.is_ok().then_some(&raw const attributes),
            false,
            PCWSTR(wide_name.as_ptr()),
        )
    };
    if described.is_ok() {
        // SAFETY: allocated by the conversion above, freed once, after its last use.
        unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    }
    let handle = match created {
        Ok(handle) => handle,
        // It exists, and its DACL grants this account only what other sessions get.
        Err(error) if error.code() == ERROR_ACCESS_DENIED.to_hresult() => {
            // SAFETY: the name is NUL-terminated; a failure is an error, not a handle.
            match unsafe {
                OpenMutexW(
                    SYNCHRONIZATION_SYNCHRONIZE,
                    false,
                    PCWSTR(wide_name.as_ptr()),
                )
            } {
                Ok(handle) => handle,
                Err(_) => return LockAttempt::Denied,
            }
        }
        Err(error) => {
            log::warn!("{name}: cannot be created or opened ({error})");
            return LockAttempt::Denied;
        }
    };
    let handle = Owned(handle);
    // SAFETY: the handle is alive; a wait of no time.
    let waited = unsafe { WaitForSingleObject(handle.0, 0) };
    if waited == WAIT_OBJECT_0 || waited == WAIT_ABANDONED {
        LockAttempt::Taken(Box::new(LaneMutex {
            handle,
            name: name.to_owned(),
        }))
    } else if waited == WAIT_TIMEOUT {
        LockAttempt::Busy
    } else {
        // SAFETY: no arguments; the error of the wait that just failed.
        let error = unsafe { GetLastError() };
        log::warn!("{name}: cannot be waited on ({error:?})");
        LockAttempt::Denied
    }
}

thread_local! {
    /// Where the console window's messages are told, on its own thread.
    static CONSOLE_EVENTS: RefCell<Option<Sender<Event>>> = const { RefCell::new(None) };
}

/// The window procedure of the console watch: every session change is an [`Event::Console`].
extern "system" fn console_window(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_WTSSESSION_CHANGE => {
            CONSOLE_EVENTS.with(|events| {
                if let Some(events) = events.borrow().as_ref() {
                    match u32::try_from(w.0) {
                        Ok(WTS_SESSION_LOCK) => drop(events.send(Event::Locked(true))),
                        Ok(WTS_SESSION_UNLOCK) => drop(events.send(Event::Locked(false))),
                        _ => {}
                    }
                    let _ = events.send(Event::Console);
                }
            });
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: the window is this thread's; its registration ends with it.
            let _ = unsafe { WTSUnRegisterSessionNotification(window) };
            // SAFETY: no arguments; ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        // SAFETY: the arguments are the ones this procedure was called with.
        _ => unsafe { DefWindowProcW(window, message, w, l) },
    }
}

/// The engine's one session handler (K7): a message-only window on a thread of its own, closed
/// and joined when dropped.
pub(crate) struct ConsoleWatch {
    window: isize,
    thread: Option<JoinHandle<()>>,
}

impl ConsoleWatch {
    /// Start the watch, its changes sent to `events`; `None` when the window or its registration
    /// cannot be made — the engine then reads the console rule only at its start.
    pub(crate) fn start(events: Sender<Event>) -> Option<Self> {
        let (ready, made) = crossbeam_channel::bounded(1);
        let thread = std::thread::Builder::new()
            .name("crossfx-console".to_owned())
            .spawn(move || run_console_window(events, &ready))
            .ok()?;
        match made.recv().ok().flatten() {
            Some(window) => Some(Self {
                window,
                thread: Some(thread),
            }),
            None => {
                let _ = thread.join();
                None
            }
        }
    }
}

impl Drop for ConsoleWatch {
    fn drop(&mut self) {
        // SAFETY: the window is alive until its thread has handled this.
        let _ = unsafe {
            PostMessageW(
                Some(HWND(self.window as *mut _)),
                WM_CLOSE,
                WPARAM(0),
                LPARAM(0),
            )
        };
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The watch's thread: register the class, make the window, register it for session changes, say
/// where it is on `ready`, and pump its messages until it is closed.
fn run_console_window(events: Sender<Event>, ready: &Sender<Option<isize>>) {
    CONSOLE_EVENTS.with(|slot| *slot.borrow_mut() = Some(events));
    let class = w!("CrossFX.ConsoleWatch");
    // SAFETY: no arguments; this module's handle.
    let instance = unsafe { GetModuleHandleW(None) }.ok();
    let definition = WNDCLASSW {
        lpfnWndProc: Some(console_window),
        hInstance: instance.map(Into::into).unwrap_or_default(),
        lpszClassName: class,
        ..WNDCLASSW::default()
    };
    // SAFETY: the class's name and procedure live for the whole process. A second registration
    // (a second engine in one process) fails and leaves the first one's, the same.
    let _ = unsafe { RegisterClassW(&raw const definition) };
    // SAFETY: the class is registered; a message-only window has no parent but `HWND_MESSAGE`.
    let created = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("CrossFX console"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            instance.map(Into::into),
            None,
        )
    };
    let Ok(window) = created else {
        log::warn!("no session-change window: the console rule is read at the start only");
        let _ = ready.send(None);
        return;
    };
    // SAFETY: the window is this thread's.
    if let Err(error) = unsafe { WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION) } {
        log::warn!(
            "no session-change notifications ({error}): the console rule is read at the start only"
        );
        // SAFETY: the window is this thread's, destroyed once.
        let _ = unsafe { DestroyWindow(window) };
        let _ = ready.send(None);
        return;
    }
    let _ = ready.send(Some(window.0 as isize));
    let mut message = MSG::default();
    // SAFETY: a local message, the loop of this thread's own window.
    while unsafe { GetMessageW(&raw mut message, None, 0, 0) }.as_bool() {
        // SAFETY: a message `GetMessageW` filled; `WM_CLOSE` reaches `DefWindowProcW`, which
        // destroys the window, whose `WM_DESTROY` ends the loop.
        unsafe { DispatchMessageW(&raw const message) };
    }
}
