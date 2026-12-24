//! The crash guard's process (the driver design §4.8, D14, D30; K10): `crossfx.exe --guard <pid>`.
//!
//! The release profile aborts on a panic (`panic = "abort"`), and a process can be killed, so no
//! `Drop` of CrossFX's can be counted on to hand the default devices back. The guard can: every
//! CrossFX instance starts one as its engine starts ([`spawn_for_this_instance`]), whatever the
//! sound mode, `none` included, and the guard waits on its parent's handle. When the parent ends
//! it takes the exit code and acts on [`crate::guard::decide`]: the start-up repair of the
//! defaults once, where the claimed-defaults record still holds a claim, and — after an exception
//! exit, under the owner's conditions — one start of CrossFX again, hidden, as
//! `crossfx.exe --hide --after-crash`, the image its parent ran (read from the parent's handle,
//! never from the environment), as the same user in the same session: the guard's own token and
//! session, unelevated as the parent was. Then it exits.
//!
//! **It is told when the user quits.** A crash on the way out of a deliberate quit — a panic in a
//! teardown aborts with `0xC0000409` — must not bring back the program the user has just ended.
//! The guard makes an event named for its parent ([`guard::quit_event_name`], in the session's own
//! namespace) as it starts, open to this user's account alone, and CrossFX sets it as it begins to
//! quit ([`tell_the_guard_of_the_quit`]): the tray's Exit, `--quit`, Ctrl+C or the console closing.
//! It holds the restart back and leaves the repair alone ([`crate::guard`], rule 5). An event the
//! guard did not make first, or cannot make, is not trusted: it goes by the exit code alone.
//!
//! **It can be closed.** It keeps a hidden top-level window and leaves at `WM_QUERYENDSESSION`,
//! `WM_ENDSESSION` and `WM_CLOSE`, doing nothing: the session's end, an installer's or Restart
//! Manager's shutdown, a plain `taskkill`. A windowless guard would make every installer report
//! CrossFX as impossible to close.
//!
//! Its start never depends on anything of the engine's — not the mode, not the console rule — and
//! starts nothing of the crash-test build's (the driver design §4.8, T-M8a: that build's timer runs
//! only in the main application instance, never under `--guard`). It inherits no handle of
//! CrossFX's, nor does the instance it restarts (`spawn_detached`), and it logs to `guard.log`
//! in CrossFX's local folder ([`init_log`]).
//!
//! **One repair at a time.** The uninstallers run the same repair once, as `crossfx.exe
//! --uninstalling` ([`run_uninstalling`], [`guard::UNINSTALLING_FLAG`]), right after they have
//! closed CrossFX — whose guard, unless it was closed with it, may be repairing the very same files
//! then. Both take one lock for the user's account first ([`guard::repair_lock_name`], a named
//! mutex open to that account alone): `--uninstalling` waits for it at most
//! [`guard::UNINSTALLING_LOCK_WAIT`] and leaves the repair to the guard that holds it past that;
//! the guard waits at most [`guard::GUARD_LOCK_WAIT`], longer than `--uninstalling` can run, and
//! then repairs without it. The guard answers its window's messages as it waits, so that a
//! session's end or an installer's request to close it ends the wait, and the guard leaves with
//! nothing done. One after the other, the second repair finds the first one's record: a levelled
//! device the first lowered is down by its record and stays, a default it gave back is no claim any
//! more.
//!
//! **A kill by name ends it too.** The guard runs the same image as CrossFX, as CrossFX's child:
//! `taskkill /F /IM crossfx.exe` ends both, and Task Manager's "End task" on CrossFX's group very
//! probably does as well (not yet checked live: T-M8 gains an "End task" variant, W9). Then nothing
//! gives the defaults back until CrossFX's next start, whose start-up repair does (the
//! claimed-defaults record names them). A kill of the main instance by its pid — what T-M8's
//! `C2-kill.cmd` must do (W9) — leaves the guard to repair. If "End task" turns out to end the
//! group, the design's §4.8 needs a note for starting the guard outside CrossFX's process tree
//! (review pc2).

use std::ffi::OsString;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, FILETIME, GetLastError, HANDLE, HWND, LPARAM, LRESULT,
    WAIT_ABANDONED, WAIT_EVENT, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
};
use windows::Win32::Security::SECURITY_ATTRIBUTES;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, CreateProcessW, DETACHED_PROCESS, EVENT_MODIFY_STATE,
    GetCurrentProcess, GetExitCodeProcess, GetProcessTimes, OpenEventW, OpenProcess,
    PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW,
    ReleaseMutex, STARTUPINFOW, SetEvent, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, QS_ALLINPUT,
    RegisterClassW, WINDOW_EX_STYLE, WM_CLOSE, WM_ENDSESSION, WM_QUERYENDSESSION, WNDCLASSW,
    WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{PCWSTR, PWSTR, w};

use super::user::{self, SecurityDescriptor};
use super::wide;
use crate::guard::{self, Facts, GUARD_FLAG, Mark, restart_args};
use crossfx_audio::wasapi_guard::Repaired;

/// The session is ending, or the guard was asked to close: set by its window, read by its wait.
static LEAVING: AtomicBool = AtomicBool::new(false);

/// `CREATE_NO_WINDOW`: no console for a process started with no console of its own to share.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Start this instance's guard: `crossfx.exe --guard <this pid>`, detached, with no console and no
/// standard streams. Once per CrossFX instance, as its engine starts (the driver design §4.8); a
/// guard that cannot be started is logged, and CrossFX runs on without one.
pub fn spawn_for_this_instance() {
    let image = match std::env::current_exe() {
        Ok(image) => image,
        Err(error) => {
            log::warn!("no crash guard: this program's own path cannot be read ({error})");
            return;
        }
    };
    let pid = std::process::id().to_string();
    match spawn_detached(&image, &[GUARD_FLAG, &pid]) {
        Ok(child) => log::info!("crash guard started (process {child})"),
        Err(error) => log::warn!("no crash guard: {error}"),
    }
}

/// Start `image` with `args`, detached and with no console, **inheriting no handle at all**
/// (`bInheritHandles = FALSE`; review pc5): `std::process::Command` always lets a child inherit
/// every inheritable handle, so the standard streams a script or CI leg redirected for CrossFX
/// would stay open in the guard for CrossFX's whole life, and in the instance it restarts after a
/// crash — a reader waiting for their end would wait for ever. The child's pid.
///
/// # Errors
/// When the process cannot be created.
fn spawn_detached(image: &std::path::Path, args: &[&str]) -> std::io::Result<u32> {
    let mut line: Vec<u16> = guard::command_line(image, args)
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let application: Vec<u16> = image
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let startup = STARTUPINFOW {
        cb: u32::try_from(std::mem::size_of::<STARTUPINFOW>()).unwrap_or(u32::MAX),
        ..STARTUPINFOW::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: both strings are NUL-terminated locals that outlive the call, the command line
    // writable as `CreateProcessW` requires; `startup` and `info` are locals.
    unsafe {
        CreateProcessW(
            PCWSTR(application.as_ptr()),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            false,
            DETACHED_PROCESS | PROCESS_CREATION_FLAGS(CREATE_NO_WINDOW),
            None,
            PCWSTR::null(),
            &raw const startup,
            &raw mut info,
        )
    }
    .map_err(|error| std::io::Error::from_raw_os_error(error.code().0 & 0xFFFF))?;
    // SAFETY: the two handles are this call's, closed once; the process runs on without them.
    unsafe {
        let _ = CloseHandle(info.hThread);
        let _ = CloseHandle(info.hProcess);
    }
    Ok(info.dwProcessId)
}

/// The guard's logger (module docs): its lines go to `guard.log` in CrossFX's local folder
/// ([`guard::open_log`]), as the guard has no console and no stream anyone reads; with no folder or
/// no file, nowhere.
pub fn init_log() {
    let mut builder = env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or(crate::DEFAULT_LOG_FILTER),
    );
    if let Some(file) =
        crossfx_core::Settings::local_dir().and_then(|dir| guard::open_log(&dir).ok())
    {
        builder.target(env_logger::Target::Pipe(Box::new(file)));
    }
    builder.init();
    log::info!(
        "guard {} of CrossFX {}",
        std::process::id(),
        env!("CARGO_PKG_VERSION")
    );
}

/// The parent, as the guard holds it: a handle to wait on and to read the exit code, the times and
/// the image from.
struct Parent(OwnedHandle);

impl Parent {
    fn open(pid: u32) -> Option<Self> {
        // SAFETY: no handle is inherited; a failure is an error, not a handle.
        let handle = unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                false,
                pid,
            )
        }
        .ok()?;
        // SAFETY: a fresh handle that nothing else owns.
        Some(Self(unsafe { OwnedHandle::from_raw_handle(handle.0) }))
    }

    fn raw(&self) -> HANDLE {
        HANDLE(self.0.as_raw_handle())
    }

    /// The image the parent runs: what is started again.
    fn image(&self) -> Option<PathBuf> {
        let mut path = [0_u16; 1024];
        let mut length = u32::try_from(path.len()).unwrap_or(u32::MAX);
        // SAFETY: `path` is a local buffer of `length` characters, which the call fills and
        // updates; the handle is ours.
        unsafe {
            QueryFullProcessImageNameW(
                self.raw(),
                PROCESS_NAME_WIN32,
                PWSTR(path.as_mut_ptr()),
                &raw mut length,
            )
        }
        .ok()?;
        let name = path.get(..usize::try_from(length).ok()?)?;
        Some(PathBuf::from(OsString::from(String::from_utf16_lossy(
            name,
        ))))
    }

    /// The exit code, once the parent has ended.
    fn exit_code(&self) -> Option<u32> {
        let mut code = 0_u32;
        // SAFETY: the handle is ours; the out-pointer is a local.
        unsafe { GetExitCodeProcess(self.raw(), &raw mut code) }.ok()?;
        Some(code)
    }

    /// How long the parent ran: its exit time less its creation time.
    fn ran_for(&self) -> Duration {
        let (mut created, mut exited, mut kernel, mut user) = (
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
            FILETIME::default(),
        );
        // SAFETY: the handle is ours; the out-pointers are locals.
        let read = unsafe {
            GetProcessTimes(
                self.raw(),
                &raw mut created,
                &raw mut exited,
                &raw mut kernel,
                &raw mut user,
            )
        };
        if read.is_err() {
            return Duration::ZERO;
        }
        let ticks =
            |time: FILETIME| u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
        Duration::from_nanos(
            ticks(exited)
                .saturating_sub(ticks(created))
                .saturating_mul(100),
        )
    }
}

/// The guard's end of the quit event (module docs). Public so that the application's own tests can
/// play the guard of their process.
pub struct QuitEvent(OwnedHandle);

impl QuitEvent {
    /// The event of the guard of `parent`, which nothing is signalled on yet. `None`, with a line in
    /// the log, where it cannot be made or where something else made it first: its state would
    /// then be that other's word, not CrossFX's.
    #[must_use]
    pub fn make(parent: u32) -> Option<Self> {
        let security = match user::sid().and_then(|sid| SecurityDescriptor::only(&sid)) {
            Ok(security) => security,
            Err(error) => {
                log::warn!("guard: no event for the quit ({error}); the exit code alone decides");
                return None;
            }
        };
        let attributes = SECURITY_ATTRIBUTES {
            nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(u32::MAX),
            lpSecurityDescriptor: security.as_ptr(),
            bInheritHandle: false.into(),
        };
        let name = wide(guard::quit_event_name(parent));
        // SAFETY: the name is NUL-terminated, and it, the attributes and the descriptor they point
        // to outlive the call; a failure is an error, not a handle.
        let created = unsafe {
            CreateEventW(
                Some(&raw const attributes),
                true,
                false,
                PCWSTR(name.as_ptr()),
            )
        };
        // SAFETY: this thread's last error, read before anything else can change it.
        let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let handle = match created {
            // SAFETY: a fresh handle that nothing else owns.
            Ok(handle) => unsafe { OwnedHandle::from_raw_handle(handle.0) },
            Err(error) => {
                log::warn!("guard: no event for the quit ({error}); the exit code alone decides");
                return None;
            }
        };
        if existed {
            log::warn!(
                "guard: the event for the quit was made by another; the exit code alone decides"
            );
            return None;
        }
        Some(Self(handle))
    }

    /// Whether the application has said that the user is quitting.
    #[must_use]
    pub fn is_set(&self) -> bool {
        // SAFETY: the handle is ours and open; a wait of no time.
        let waited = unsafe { WaitForSingleObject(HANDLE(self.0.as_raw_handle()), 0) };
        waited == WAIT_OBJECT_0
    }
}

/// Tell this instance's guard that the user has chosen to quit (module docs): CrossFX calls it as
/// it begins to quit, as many times as it likes. Nothing happens, and nothing is said, where the
/// guard could not be started or has gone.
pub fn tell_the_guard_of_the_quit() {
    if !tell_the_guard_of(std::process::id()) {
        log::debug!("no crash guard to tell of the quit");
    }
}

/// Set the quit event of the guard of `parent`; whether there was one to set.
fn tell_the_guard_of(parent: u32) -> bool {
    let name = wide(guard::quit_event_name(parent));
    // SAFETY: the name is NUL-terminated and outlives the call; a failure is an error, not a
    // handle.
    let Ok(handle) = (unsafe { OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(name.as_ptr())) })
    else {
        return false;
    };
    // SAFETY: a fresh handle that nothing else owns, closed when it goes.
    let handle = unsafe { OwnedHandle::from_raw_handle(handle.0) };
    // SAFETY: the handle is ours and open.
    unsafe { SetEvent(HANDLE(handle.as_raw_handle())) }.is_ok()
}

/// The guard's window: it only says that the guard is to leave.
unsafe extern "system" fn guard_window(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        // The session ends, or an installer or Restart Manager closes CrossFX: the guard leaves,
        // doing nothing, and never holds the session up.
        WM_QUERYENDSESSION => {
            LEAVING.store(true, Ordering::SeqCst);
            LRESULT(1)
        }
        WM_ENDSESSION | WM_CLOSE => {
            LEAVING.store(true, Ordering::SeqCst);
            LRESULT(0)
        }
        // SAFETY: the default procedure, for the window's own message.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// The guard's hidden top-level window, on this thread: `false` when it cannot be made (the guard
/// then still guards, and an installer may have to close it by force).
fn make_window() -> bool {
    let class_name = w!("CrossFXGuard");
    // SAFETY: this module's own handle.
    let instance = unsafe { GetModuleHandleW(None) }.ok();
    let class = WNDCLASSW {
        lpfnWndProc: Some(guard_window),
        hInstance: instance.map(Into::into).unwrap_or_default(),
        lpszClassName: class_name,
        ..WNDCLASSW::default()
    };
    // SAFETY: `class` outlives the call.
    unsafe { RegisterClassW(&raw const class) };
    // SAFETY: the class is registered. Top-level, so that the session's end is sent to it; never
    // shown, a tool window, which no taskbar and no Alt+Tab lists; titled as neither CrossFX's
    // window nor the original FxSound's.
    let created = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(WS_EX_TOOLWINDOW.0),
            class_name,
            w!("CrossFX guard"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            instance.map(Into::into),
            None,
        )
    };
    match created {
        Ok(_) => true,
        Err(error) => {
            log::warn!("guard: no window ({error}); an installer may have to end it by force");
            false
        }
    }
}

/// Wait for the parent to end, answering this thread's window meanwhile: `true` once it has,
/// `false` when the guard is to leave first.
fn wait_for(parent: &Parent) -> bool {
    loop {
        if LEAVING.load(Ordering::SeqCst) {
            return false;
        }
        // SAFETY: one handle we own, for the length of the call.
        let woke: WAIT_EVENT = unsafe {
            MsgWaitForMultipleObjectsEx(
                Some(&[parent.raw()]),
                u32::MAX,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            )
        };
        if woke == WAIT_OBJECT_0 {
            // A session end that came with it is answered first.
            super::dispatch_pending_messages();
            return !LEAVING.load(Ordering::SeqCst);
        }
        if woke.0 == WAIT_OBJECT_0.0 + 1 {
            super::dispatch_pending_messages();
        } else {
            log::warn!(
                "guard: the wait for CrossFX failed: {}",
                std::io::Error::last_os_error()
            );
            return false;
        }
    }
}

/// Be the guard of process `pid` (module docs); the process's exit code.
#[must_use]
pub fn run(pid: u32) -> i32 {
    let Some(parent) = Parent::open(pid) else {
        log::warn!("guard: process {pid} cannot be opened; nothing to guard");
        return 0;
    };
    let image = parent.image();
    let quit = QuitEvent::make(pid);
    make_window();
    if !wait_for(&parent) {
        log::info!("guard: asked to leave; nothing done");
        return 0;
    }
    let Some(exit_code) = parent.exit_code() else {
        log::warn!("guard: the parent's exit code cannot be read; nothing done");
        return 0;
    };
    let mark = Mark::of_user();
    let facts = Facts {
        exit_code,
        ran_for: parent.ran_for(),
        session_ending: LEAVING.load(Ordering::SeqCst),
        original_running: crossfx_audio::wasapi_guard::original_fxsound_running(),
        another_instance: super::pipe::default_path().is_ok_and(|path| super::pipe::exists(&path)),
        quit_asked: quit.as_ref().is_some_and(QuitEvent::is_set),
        record_holds_claims: crossfx_audio::wasapi_guard::record_holds_claims(),
        last_restart: mark.read(),
        now: SystemTime::now(),
    };
    guard::conclude(
        &facts,
        &mark,
        || {
            let render = crossfx_audio::disengage_apo_all_registered();
            let capture = crossfx_audio::disengage_capture_all_registered();
            render && capture
        },
        repair,
        // A session end that came while the repair ran (with no message pumped) is answered, and
        // holds the restart back.
        || {
            super::dispatch_pending_messages();
            LEAVING.load(Ordering::SeqCst)
        },
        || {
            let image = image
                .clone()
                .ok_or_else(|| std::io::Error::other("the parent's image cannot be read"))?;
            spawn_detached(&image, &restart_args()).map(drop)
        },
    );
    0
}

/// The guard's repair after a crash: the repair's lock first ([`RepairLock`]), which `--uninstalling`
/// may hold for a moment as an uninstaller closes CrossFX; past [`guard::GUARD_LOCK_WAIT`], or with
/// no lock to be had, the guard repairs without it, as it did before the lock. The wait answers the
/// guard's window ([`RepairLock::take`]): a session that ends meanwhile, or an installer that
/// closes the guard, ends the wait, and the guard leaves with nothing done.
fn repair() {
    let _lock = match RepairLock::take(guard::GUARD_LOCK_WAIT) {
        Locking::Held(lock) => Some(lock),
        Locking::Busy => {
            log::warn!("guard: another repair still holds the lock; repairing without it");
            None
        }
        Locking::Unavailable(error) => {
            log::warn!("guard: no lock for the repair ({error}); repairing without it");
            None
        }
        Locking::Leaving => {
            log::info!("guard: asked to leave while it waited for the repair's lock; nothing done");
            return;
        }
    };
    repair_with_settings("guard", true);
}

/// The start-up repair of the defaults, once, with the settings' remembered defaults and rankings:
/// a levelled device left raised goes down where it is still where CrossFX left it, and every
/// default a lane held goes back (`crossfx_audio::wasapi_guard::repair_after_crash`). `who` begins
/// the log's lines, and the last line says what the repair came to ([`repaired_line`]).
///
/// `move_aside` is whether a settings file that does not load is moved aside as it is at every
/// start (`Settings::load`): not by `--uninstalling`, which runs with more rights than the files
/// are written with and only reads them (`Settings::load_unmoved`; review u-4).
fn repair_with_settings(who: &str, move_aside: bool) {
    let settings = if move_aside {
        crossfx_core::Settings::load()
    } else {
        crossfx_core::Settings::load_unmoved()
    };
    let options = crate::app::engine_start_options(&settings, settings.effective_language());
    let remembered = [
        settings.remembered_default_output.clone(),
        settings.remembered_default_input.clone(),
    ];
    match crossfx_audio::wasapi_guard::repair_after_crash(options, remembered) {
        Ok(repaired) => log::info!("{who}: {}", repaired_line(&repaired)),
        Err(error) => log::warn!("{who}: the defaults cannot be given back: {error}"),
    }
}

/// What the repair's last line says of what it came to: only what is so (review u-3) — not that
/// the defaults are given back where nothing was, or where the original FxSound kept it from
/// reading anything. What is still held or raised is named by the endpoint ID its record keeps,
/// so a disconnected device is not left to "the lines above" that never mention it.
fn repaired_line(repaired: &Repaired) -> String {
    match repaired {
        Repaired::OriginalRuns => {
            "the original FxSound runs; its defaults are its own, and nothing was done".to_owned()
        }
        Repaired::EndpointsUnreadable => {
            "the audio devices cannot be read; nothing was given back or lowered".to_owned()
        }
        Repaired::NothingRecorded => {
            "no default is recorded as claimed and no device as left raised; nothing to repair"
                .to_owned()
        }
        Repaired::Settled => {
            "the defaults a lane held and the devices left raised are settled; the lines above \
             say which"
                .to_owned()
        }
        Repaired::Unsettled { defaults, raised } => {
            let mut still = Vec::new();
            for (direction, id) in defaults {
                still.push(format!(
                    "the {} default is still claimed on {id}",
                    direction.key()
                ));
            }
            for device in raised {
                still.push(format!(
                    "device {} is still recorded as raised (stands at {:.1} dB, heard at {:.1} dB)",
                    device.id, device.stands_db, device.heard_db
                ));
            }
            if still.is_empty() {
                "the repair is done, but something is still held (a default with nowhere to go \
                 back to, or a device that could not be lowered); the lines above say which"
                    .to_owned()
            } else {
                format!(
                    "the repair is done, but something is still held: {}",
                    still.join("; ")
                )
            }
        }
    }
}

/// The lock one repair of the user's files holds at a time ([`guard::repair_lock_name`]): a named
/// mutex open to this user's account alone, owned by the thread that took it, released and closed
/// when dropped.
struct RepairLock(OwnedHandle);

/// What came of asking for the repair's lock.
enum Locking {
    /// Taken (or left abandoned by a repair that was killed, which is taken too).
    Held(RepairLock),
    /// Another repair held it all the wait long.
    Busy,
    /// It could not be made, opened or waited on: what stood in the way.
    Unavailable(String),
    /// The wait was ended before the lock was had: the session began to end, or the window was
    /// asked to close ([`LEAVING`]).
    Leaving,
}

impl RepairLock {
    /// The repair's lock, waited for at most `wait`, answering this thread's windows meanwhile
    /// ([`Self::take_named`]): the guard's own window hears the session's end and an installer's
    /// request to close ([`LEAVING`]).
    fn take(wait: Duration) -> Locking {
        match user::sid() {
            Ok(sid) => Self::take_named(&guard::repair_lock_name(&sid), &sid, wait, &|| {
                LEAVING.load(Ordering::SeqCst)
            }),
            Err(error) => Locking::Unavailable(error.to_string()),
        }
    }

    /// The lock `name`, open to `sid` alone, waited for at most `wait`. The wait pumps this
    /// thread's messages (`MsgWaitForMultipleObjectsEx`, as the guard's wait for its parent does),
    /// so that a window of the thread's — the guard's — answers `WM_QUERYENDSESSION` and `WM_CLOSE`
    /// at once rather than after the wait; it ends, `Leaving`, as soon as `leaving` says so once a
    /// message has been dispatched (review u-5). (The tests' locks have names of their own, never
    /// the user's.)
    fn take_named(name: &str, sid: &str, wait: Duration, leaving: &dyn Fn() -> bool) -> Locking {
        let security = match SecurityDescriptor::only(sid) {
            Ok(security) => security,
            Err(error) => return Locking::Unavailable(error.to_string()),
        };
        let attributes = SECURITY_ATTRIBUTES {
            nLength: u32::try_from(size_of::<SECURITY_ATTRIBUTES>()).unwrap_or(u32::MAX),
            lpSecurityDescriptor: security.as_ptr(),
            bInheritHandle: false.into(),
        };
        let name = wide(name);
        // SAFETY: the name is NUL-terminated, and it, the attributes and the descriptor they point
        // to outlive the call; a failure is an error, not a handle. An existing mutex is opened
        // (the other repair's), with the access its descriptor grants this account.
        let created =
            unsafe { CreateMutexW(Some(&raw const attributes), false, PCWSTR(name.as_ptr())) };
        let handle = match created {
            // SAFETY: a fresh handle that nothing else owns.
            Ok(handle) => unsafe { OwnedHandle::from_raw_handle(handle.0) },
            Err(error) => return Locking::Unavailable(error.to_string()),
        };
        let deadline = Instant::now() + wait;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            // SAFETY: one handle we own, for the length of the call.
            let woke = unsafe {
                MsgWaitForMultipleObjectsEx(
                    Some(&[HANDLE(handle.as_raw_handle())]),
                    super::millis(Some(left)),
                    QS_ALLINPUT,
                    MWMO_INPUTAVAILABLE,
                )
            };
            if woke == WAIT_OBJECT_0 || woke == WAIT_ABANDONED {
                return Locking::Held(Self(handle));
            }
            if woke == WAIT_TIMEOUT {
                return Locking::Busy;
            }
            if woke.0 != WAIT_OBJECT_0.0 + 1 {
                return Locking::Unavailable(std::io::Error::last_os_error().to_string());
            }
            // A message: answered, and then the wait goes on for what is left of it.
            super::dispatch_pending_messages();
            if leaving() {
                return Locking::Leaving;
            }
            if Instant::now() >= deadline {
                // The time ran out as the message came: one last look at the lock, with no more
                // messages to wake the wait for ever.
                // SAFETY: the handle is ours and open; a wait of no time.
                let last = unsafe { WaitForSingleObject(HANDLE(handle.as_raw_handle()), 0) };
                return if last == WAIT_OBJECT_0 || last == WAIT_ABANDONED {
                    Locking::Held(Self(handle))
                } else {
                    Locking::Busy
                };
            }
        }
    }
}

impl Drop for RepairLock {
    fn drop(&mut self) {
        // SAFETY: the handle is open, and this thread owns the mutex (`RepairLock::take`, on the
        // thread that drops it).
        let _ = unsafe { ReleaseMutex(HANDLE(self.0.as_raw_handle())) };
    }
}

/// Be `crossfx.exe --uninstalling` ([`guard::UNINSTALLING_FLAG`]): the repair once, for the user
/// who uninstalls, before the uninstaller removes anything; the process's exit code, always 0. Its
/// lines go to the standard error stream, which both uninstallers write into their logs (the setup
/// program's `ExecAndCaptureOutput`, the `.msi`'s `WixQuietExec`); none to `guard.log`, which the
/// uninstall deletes.
#[must_use]
pub fn run_uninstalling() -> i32 {
    let _ = env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or(crate::DEFAULT_LOG_FILTER),
    )
    .try_init();
    // Neither uninstaller limits its wait: whatever this run is doing, it ends at the limit.
    std::thread::spawn(|| {
        std::thread::sleep(guard::UNINSTALLING_LIMIT);
        log::warn!(
            "uninstalling: still at work after {} s; ended, nothing more done",
            guard::UNINSTALLING_LIMIT.as_secs()
        );
        // SAFETY: this process's own pseudo-handle; nothing is left to tear down, and the files
        // this run writes are written whole or not at all (a scratch file, then a rename).
        let _ = unsafe { TerminateProcess(GetCurrentProcess(), 0) };
    });
    log::info!("uninstalling: CrossFX {}", env!("CARGO_PKG_VERSION"));
    if super::pipe::default_path().is_ok_and(|path| super::pipe::exists(&path)) {
        log::info!("uninstalling: CrossFX runs for this user and lowers its own; nothing done");
        return 0;
    }
    let _lock = match RepairLock::take(guard::UNINSTALLING_LOCK_WAIT) {
        Locking::Held(lock) => Some(lock),
        Locking::Busy => {
            log::info!("uninstalling: the crash guard is repairing the same files; nothing done");
            return 0;
        }
        Locking::Unavailable(error) => {
            log::warn!("uninstalling: no lock for the repair ({error}); repairing without it");
            None
        }
        // This process has no window, so nothing tells it to leave; but a `Leaving` is a reason to
        // leave and not to repair, whatever asked.
        Locking::Leaving => {
            log::info!("uninstalling: asked to leave while it waited for the lock; nothing done");
            return 0;
        }
    };
    repair_with_settings("uninstalling", false);
    // The names CrossFX gave the virtual cable go back to what they were; the helper does the same
    // after this for those only an administrator may change.
    crossfx_audio::restore_cable_names();
    0
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crossfx_audio::wasapi_guard::RaisedDevice;
    use crossfx_core::DeviceDirection;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_APP,
    };

    use super::*;

    // Parents that no process is: a Windows process id is far below these, so that no running
    // guard has an event of these names, and each test has its own.
    const NOBODY_A: u32 = 0xFFFF_FF01;
    const NOBODY_B: u32 = 0xFFFF_FF02;
    const NOBODY_C: u32 = 0xFFFF_FF03;

    #[test]
    fn the_application_s_word_reaches_the_guard_s_event() {
        // No guard: nothing to tell, and nothing happens.
        assert!(!tell_the_guard_of(NOBODY_A));
        let event = QuitEvent::make(NOBODY_A).expect("the event of a guard");
        assert!(!event.is_set(), "not before the user quits");
        assert!(tell_the_guard_of(NOBODY_A));
        assert!(event.is_set());
        // Said again at the next tick of the quit: still set, still fine.
        assert!(tell_the_guard_of(NOBODY_A));
        assert!(event.is_set());
        // A guard that has gone leaves no event behind to be set.
        drop(event);
        assert!(!tell_the_guard_of(NOBODY_A));
    }

    #[test]
    fn each_parent_has_its_own_event() {
        let first = QuitEvent::make(NOBODY_B).expect("the event of a guard");
        let second = QuitEvent::make(NOBODY_C).expect("the event of another guard");
        assert!(tell_the_guard_of(NOBODY_B));
        assert!(first.is_set());
        assert!(!second.is_set(), "the other parent's guard hears nothing");
    }

    /// The repair's lock (`--uninstalling` against the guard): one holder at a time, the other
    /// told it is busy once its wait is over, and free again once the holder has let it go — or has
    /// gone without letting it go (a repair killed at its limit), which counts as let go.
    #[test]
    fn one_repair_holds_the_lock_at_a_time() {
        let sid = user::sid().expect("this user's SID");
        let name = format!(
            "Global\\CrossFX-repair-test-{}-{}",
            std::process::id(),
            line!()
        );
        let take = |wait: u64| {
            let (name, sid) = (name.clone(), sid.clone());
            std::thread::spawn(move || {
                matches!(
                    RepairLock::take_named(&name, &sid, Duration::from_millis(wait), &|| false),
                    Locking::Held(_)
                )
            })
            .join()
            .expect("the thread")
        };
        let Locking::Held(held) = RepairLock::take_named(&name, &sid, Duration::ZERO, &|| false)
        else {
            panic!("the first repair takes the lock");
        };
        assert!(!take(50), "the second waits, and is told it is busy");
        drop(held);
        assert!(take(50), "free once it is let go");
        // A holder whose thread ends with the lock held leaves it abandoned: taken all the same.
        let (left_name, left_sid) = (name.clone(), sid.clone());
        std::thread::spawn(move || {
            let lock = RepairLock::take_named(&left_name, &left_sid, Duration::ZERO, &|| false);
            std::mem::forget(lock);
        })
        .join()
        .expect("the thread");
        assert!(take(50), "an abandoned lock is taken");
    }

    /// The wait for the lock answers the thread's messages (review u-5): a session that ends while
    /// the guard waits ends the wait at once, not 30 s later; and the holder's letting go ends it
    /// with the lock taken.
    #[test]
    fn a_wait_for_the_lock_ends_with_the_session_or_with_the_holder() {
        let sid = user::sid().expect("this user's SID");
        let name = format!(
            "Global\\CrossFX-repair-test-{}-{}",
            std::process::id(),
            line!()
        );
        let Locking::Held(held) = RepairLock::take_named(&name, &sid, Duration::ZERO, &|| false)
        else {
            panic!("the first repair takes the lock");
        };
        // A waiter: its queue made first, so that a message can be posted to its thread; it waits
        // 30 s at most, and is asked whether the session ends as each message is answered.
        let wait_for_the_lock = |ends: Arc<AtomicBool>| {
            let (name, sid) = (name.clone(), sid.clone());
            let (ready, thread) = std::sync::mpsc::channel();
            let waiter = std::thread::spawn(move || {
                let mut message = MSG::default();
                // SAFETY: a local out-parameter; no message is removed, the queue is only made.
                let _ = unsafe { PeekMessageW(&raw mut message, None, 0, 0, PM_NOREMOVE) };
                // SAFETY: a plain query of this thread's id.
                ready.send(unsafe { GetCurrentThreadId() }).expect("the id");
                let started = Instant::now();
                let locking = RepairLock::take_named(&name, &sid, Duration::from_secs(30), &|| {
                    ends.load(Ordering::SeqCst)
                });
                (locking, started.elapsed())
            });
            (waiter, thread.recv().expect("the waiter's thread"))
        };

        // The session ends: a message wakes the wait, and it is told so.
        let ends = Arc::new(AtomicBool::new(false));
        let (waiter, thread) = wait_for_the_lock(ends.clone());
        std::thread::sleep(Duration::from_millis(100));
        ends.store(true, Ordering::SeqCst);
        // SAFETY: a plain post to a thread of this process, whose queue exists.
        unsafe { PostThreadMessageW(thread, WM_APP, WPARAM(0), LPARAM(0)) }.expect("the post");
        let (locking, took) = waiter.join().expect("the waiter");
        assert!(matches!(locking, Locking::Leaving), "told to leave");
        assert!(
            took < Duration::from_secs(10),
            "at once, not at 30 s: {took:?}"
        );

        // The holder lets go: the wait ends with the lock, though no message came.
        let (waiter, _) = wait_for_the_lock(Arc::new(AtomicBool::new(false)));
        std::thread::sleep(Duration::from_millis(100));
        drop(held);
        let (locking, took) = waiter.join().expect("the waiter");
        assert!(
            matches!(locking, Locking::Held(_)),
            "the lock is the waiter's"
        );
        assert!(took < Duration::from_secs(10), "at once: {took:?}");
    }

    /// The repair's last line says only what is so (review u-3): where the original FxSound ran, the
    /// devices could not be read or nothing was recorded, no defaults are said to be given back.
    #[test]
    fn the_repair_s_last_line_claims_no_more_than_was_done() {
        let all = [
            Repaired::OriginalRuns,
            Repaired::EndpointsUnreadable,
            Repaired::NothingRecorded,
            Repaired::Settled,
            Repaired::Unsettled {
                defaults: Vec::new(),
                raised: Vec::new(),
            },
        ];
        let lines: Vec<String> = all.iter().map(repaired_line).collect();
        for (position, line) in lines.iter().enumerate() {
            assert!(!line.is_empty());
            assert!(
                !lines[..position].contains(line),
                "each outcome has a line of its own: {line}"
            );
        }
        for nothing_done in [
            Repaired::OriginalRuns,
            Repaired::EndpointsUnreadable,
            Repaired::NothingRecorded,
        ] {
            let line = repaired_line(&nothing_done);
            assert!(
                line.contains("nothing") && !line.contains("settled"),
                "no work is claimed: {line}"
            );
        }
    }

    /// What the repair left still held or raised is named in its last line, so a disconnected
    /// device's record is not hidden behind "the lines above say which".
    #[test]
    fn an_unsettled_repair_names_each_default_and_device_still_held() {
        let line = repaired_line(&Repaired::Unsettled {
            defaults: vec![(DeviceDirection::Output, "{out}".to_owned())],
            raised: vec![RaisedDevice {
                id: "{up}".to_owned(),
                stands_db: 0.0,
                heard_db: -8.0,
            }],
        });
        assert!(
            line.contains("the output default is still claimed on {out}"),
            "{line}"
        );
        assert!(
            line.contains(
                "device {up} is still recorded as raised (stands at 0.0 dB, heard at -8.0 dB)"
            ),
            "{line}"
        );
    }

    #[test]
    fn an_event_that_another_made_first_is_not_the_guard_s() {
        let parent = NOBODY_A - 0x10;
        let name = wide(guard::quit_event_name(parent));
        // SAFETY: a NUL-terminated name that outlives the call, no attributes.
        let squatter = unsafe { CreateEventW(None, true, false, PCWSTR(name.as_ptr())) }
            .expect("a squatter's event");
        // SAFETY: a fresh handle that nothing else owns.
        let _squatter = unsafe { OwnedHandle::from_raw_handle(squatter.0) };
        assert!(
            QuitEvent::make(parent).is_none(),
            "the exit code alone decides, as without the event"
        );
    }
}
