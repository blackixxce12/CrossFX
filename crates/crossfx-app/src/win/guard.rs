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
//! **It can be closed.** It keeps a hidden top-level window and leaves at `WM_QUERYENDSESSION`,
//! `WM_ENDSESSION` and `WM_CLOSE`, doing nothing: the session's end, an installer's or Restart
//! Manager's shutdown, a plain `taskkill`. A windowless guard would make every installer report
//! CrossFX as impossible to close.
//!
//! Its start never depends on anything of the engine's — not the mode, not the console rule — and
//! starts nothing of the crash-test build's (the driver design §4.8, T-M8a: that build's timer runs
//! only in the main application instance, never under `--guard`). It inherits no handle of
//! CrossFX's, nor does the instance it restarts ([`spawn_detached`]), and it logs to `guard.log`
//! in CrossFX's local folder ([`init_log`]).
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
use std::time::{Duration, SystemTime};

use windows::Win32::Foundation::{
    CloseHandle, FILETIME, HANDLE, HWND, LPARAM, LRESULT, WAIT_EVENT, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CreateProcessW, DETACHED_PROCESS, GetExitCodeProcess, GetProcessTimes, OpenProcess,
    PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW,
    STARTUPINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, QS_ALLINPUT,
    RegisterClassW, WINDOW_EX_STYLE, WM_CLOSE, WM_ENDSESSION, WM_QUERYENDSESSION, WNDCLASSW,
    WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{PCWSTR, PWSTR, w};

use crate::guard::{self, Facts, GUARD_FLAG, Mark, restart_args};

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
        record_holds_claims: crossfx_audio::wasapi_guard::record_holds_claims(),
        last_restart: mark.read(),
        now: SystemTime::now(),
    };
    guard::conclude(
        &facts,
        &mark,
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

/// The start-up repair of the defaults, once, with the settings' remembered defaults and rankings.
fn repair() {
    let settings = crossfx_core::Settings::load();
    let options = crate::app::engine_start_options(&settings, settings.effective_language());
    let remembered = [
        settings.remembered_default_output.clone(),
        settings.remembered_default_input.clone(),
    ];
    match crossfx_audio::wasapi_guard::repair_after_crash(options, remembered) {
        Ok(()) => log::info!("guard: the defaults a lane held are given back"),
        Err(error) => log::warn!("guard: the defaults cannot be given back: {error}"),
    }
}
