//! Links and folders, handed to the shell: `ShellExecuteW`, which is what `xdg-open` is on Linux.
//!
//! The shell runs whatever it is given — a program's path, a document's, a `file:` URL — so
//! nothing reaches it here that has not been checked to be what the caller says it is: an
//! `http`/`https` URL, or a directory that exists (`crate::platform`), or a page of Windows' own
//! settings (`device_page`).

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use crossfx_core::DeviceDirection;
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, w};

use super::wide;

/// `ShellExecuteW`'s own status: anything above 32 is success, the rest a reason.
fn shell_status(code: usize) -> Result<(), String> {
    match code {
        33.. => Ok(()),
        // The `SE_ERR_*` values the shell documents for this call.
        0 | 8 => Err("the system is out of memory".to_owned()),
        2 => Err("the file was not found".to_owned()),
        3 => Err("the path was not found".to_owned()),
        5 => Err("access was denied".to_owned()),
        26 => Err("a sharing violation occurred".to_owned()),
        27 | 31 => Err("nothing is set up to open it".to_owned()),
        28..=30 => Err("the program that opens it did not answer".to_owned()),
        other => Err(format!("the shell refused it (code {other})")),
    }
}

/// Open `target` with the verb `open`, as a double click in Explorer would.
///
/// The shell may hand the call to an extension that wants an apartment-threaded caller, so it is
/// made from one ([`apartment_threaded`]).
fn open(target: &std::ffi::OsStr) -> Result<(), String> {
    open_with(target, "")
}

/// [`open`], with `arguments` for a program.
fn open_with(target: &std::ffi::OsStr, arguments: &str) -> Result<(), String> {
    let target = wide(target);
    let arguments = (!arguments.is_empty()).then(|| wide(arguments));
    apartment_threaded(move || {
        // SAFETY: NUL-terminated strings that outlive the call; no window owns the error UI.
        let code = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(target.as_ptr()),
                arguments
                    .as_ref()
                    .map_or(PCWSTR::null(), |arguments| PCWSTR(arguments.as_ptr())),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        shell_status(code.0 as usize)
    })?
}

/// Run `f` on an apartment-threaded thread: this one, with COM set up that way for the call where
/// the thread has no apartment yet — the GUI thread is in one already, and stays as it is — or a
/// thread of its own where this one is in the multithreaded apartment, which cannot be made one.
/// A click on a toast is answered on such a thread (`crate::win::toast`).
fn apartment_threaded<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    // SAFETY: COM's own initialisation; balanced below only when it succeeded here.
    let apartment =
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    if apartment == RPC_E_CHANGED_MODE {
        return std::thread::Builder::new()
            .name("crossfx-shell".to_owned())
            .spawn(move || apartment_threaded(f))
            .map_err(|err| format!("no thread to ask the shell from: {err}"))?
            .join()
            .unwrap_or_else(|_| Err("the shell's thread panicked".to_owned()));
    }
    let done = f();
    if apartment.is_ok() {
        // SAFETY: balances the successful `CoInitializeEx` above, on the same thread.
        unsafe { CoUninitialize() };
    }
    Ok(done)
}

/// Open an `http`/`https` URL in the user's browser.
///
/// # Errors
///
/// What the shell said, when it could not open it.
pub fn open_url(url: &str) -> Result<(), String> {
    open(std::ffi::OsStr::new(url))
}

/// Show a directory in Explorer.
///
/// # Errors
///
/// What the shell said, when it could not open it.
pub fn open_folder(dir: &Path) -> Result<(), String> {
    open(dir.as_os_str())
}

/// Whether Windows' settings have a page for each audio device: from Windows 11 on.
#[must_use]
pub fn device_has_its_own_page() -> bool {
    static OWN: LazyLock<bool> =
        LazyLock::new(|| super::system::build().is_some_and(|build| build >= 22000));
    *OWN
}

/// The address of the page of the device with the endpoint ID `id` in Windows' settings; `None`
/// for anything that is no such ID, which holds braces, hexadecimal digits, dots and hyphens.
fn device_page(id: &str) -> Option<String> {
    (!id.is_empty()
        && id
            .chars()
            .all(|c| c.is_ascii_hexdigit() || matches!(c, '{' | '}' | '.' | '-')))
    .then(|| format!("ms-settings:sound-properties?endpointId={id}"))
}

/// What the Control Panel opens its list of devices with: playback, or recording.
const fn device_list(direction: DeviceDirection) -> &'static str {
    match direction {
        DeviceDirection::Output => "mmsys.cpl",
        DeviceDirection::Input => "mmsys.cpl,,1",
    }
}

/// Open Windows' settings at the device with the endpoint ID `id`, or the list of devices where
/// that page is not there or does not open.
///
/// # Errors
///
/// What the shell said of the list.
pub fn open_device_page(id: &str, direction: DeviceDirection) -> Result<(), String> {
    if let Some(page) = device_page(id).filter(|_| device_has_its_own_page()) {
        match open(std::ffi::OsStr::new(&page)) {
            Ok(()) => return Ok(()),
            Err(err) => log::info!("{page} did not open: {err}"),
        }
    }
    let mut folder = [0_u16; 260];
    // SAFETY: a buffer of this frame, its length with it.
    let length = unsafe { GetSystemDirectoryW(Some(&mut folder)) } as usize;
    let folder = folder
        .get(..length)
        .filter(|folder| !folder.is_empty())
        .ok_or("Windows' folder is not known")?;
    let control = PathBuf::from(String::from_utf16_lossy(folder)).join("control.exe");
    open_with(control.as_os_str(), device_list(direction))
}

/// How a helper process started by [`run_elevated_hidden`] or [`run_hidden`] ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessOutcome {
    /// The process ended with this exit code (as the process reported it, cast to `i32`).
    Exited(i32),
    /// The UAC prompt was cancelled (the shell's `ERROR_CANCELLED`).
    Cancelled,
    /// The process did not end within the time limit; the handle was closed (an elevated process
    /// keeps running under its own watchdog).
    Timeout,
}

/// Run `program` with `parameters` elevated (`runas`), hidden, with no owner window, and wait for
/// it at most `timeout` (bounded). `program` must already be a resolved existing path.
///
/// # Errors
///
/// The shell refused to start it for a reason other than a cancelled prompt.
pub fn run_elevated_hidden(
    program: &Path,
    parameters: &str,
    timeout: std::time::Duration,
) -> Result<ProcessOutcome, String> {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    use windows::core::{HSTRING, PCWSTR, w};

    let file = HSTRING::from(program.as_os_str());
    let parameters = HSTRING::from(parameters);
    let verb = w!("runas");
    let mut info = SHELLEXECUTEINFOW {
        cbSize: u32::try_from(std::mem::size_of::<SHELLEXECUTEINFOW>()).unwrap_or(0),
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        nShow: SW_HIDE.0,
        ..SHELLEXECUTEINFOW::default()
    };
    // SAFETY: `info` is a valid SHELLEXECUTEINFOW whose strings live through the call; the shell
    // fills its process handle, closed below.
    if let Err(error) = unsafe { ShellExecuteExW(&raw mut info) } {
        if is_cancelled_shell_code(error.code().0) {
            return Ok(ProcessOutcome::Cancelled);
        }
        return Err(format!("{error}"));
    }
    let process = info.hProcess;
    if process.is_invalid() {
        return Err("the shell started it without a process handle".to_owned());
    }
    // SAFETY: `process` is the handle the shell returned, alive until closed below.
    let waited = unsafe {
        WaitForSingleObject(
            process,
            u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX),
        )
    };
    if waited != WAIT_OBJECT_0 {
        // The elevated helper cannot be ended from here and may still be removing the device: the
        // runner keeps the process handle and waits for the process itself (its own watchdog
        // bounds it in normal operation) instead of reporting a timeout while it lives. The
        // window's timer says so meanwhile, keeping the run busy and the default handed back.
        log::warn!(
            "the elevated driver helper did not end within {timeout:?}; still waiting for it"
        );
        // SAFETY: `process` is the handle the shell returned, alive until closed below.
        let ended =
            unsafe { WaitForSingleObject(process, windows::Win32::System::Threading::INFINITE) };
        if ended != WAIT_OBJECT_0 {
            // SAFETY: the process handle, closed once.
            unsafe {
                let _ = CloseHandle(process);
            }
            return Err("waiting for the elevated helper failed".to_owned());
        }
    }
    let mut exit = 0_u32;
    // SAFETY: `process` is open and `exit` is a local out-pointer.
    let read = unsafe { GetExitCodeProcess(process, &raw mut exit) };
    // SAFETY: the process handle, closed once.
    unsafe {
        let _ = CloseHandle(process);
    }
    if read.is_err() {
        return Err("its exit code could not be read".to_owned());
    }
    Ok(ProcessOutcome::Exited(exit as i32))
}

/// Whether a shell error is the cancelled UAC prompt (`ERROR_CANCELLED`, 1223, or its
/// `HRESULT_FROM_WIN32` form).
fn is_cancelled_shell_code(code: i32) -> bool {
    use windows::Win32::Foundation::ERROR_CANCELLED;
    let raw = code.cast_unsigned();
    raw == ERROR_CANCELLED.0 || raw == (0x8007_0000 | ERROR_CANCELLED.0)
}

/// Run `program` with `parameters` unelevated, hidden, in `dir` (when given), and wait for it at
/// most `timeout`; on time-out the child is ended. `parameters` is split on whitespace.
///
/// # Errors
///
/// The process could not be started or ended.
pub fn run_hidden(
    program: &Path,
    parameters: &str,
    dir: Option<&Path>,
    timeout: std::time::Duration,
) -> Result<ProcessOutcome, String> {
    use std::os::windows::process::CommandExt as _;
    use windows::Win32::System::Threading::CREATE_NO_WINDOW;

    let mut command = std::process::Command::new(program);
    command.args(parameters.split_whitespace());
    if let Some(dir) = dir {
        command.current_dir(dir);
    }
    command.creation_flags(CREATE_NO_WINDOW.0);
    let mut child = command
        .spawn()
        .map_err(|err| format!("it could not be started: {err}"))?;
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return Ok(ProcessOutcome::Exited(status.code().unwrap_or(-1)));
            }
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let killed = child.kill();
                    let waited = child.wait();
                    return match (killed, waited) {
                        (Ok(()), Ok(_)) => Ok(ProcessOutcome::Timeout),
                        _ => Err("it did not end after the time limit".to_owned()),
                    };
                }
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            Err(err) => return Err(format!("waiting for it failed: {err}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_s_page_takes_an_endpoint_id_and_nothing_else() {
        let id = "{0.0.0.00000000}.{9444587a-6d9a-48ab-8b9a-7fe4c67d0647}";
        assert_eq!(
            device_page(id).as_deref(),
            Some(
                "ms-settings:sound-properties?endpointId={0.0.0.00000000}.\
                 {9444587a-6d9a-48ab-8b9a-7fe4c67d0647}"
            )
        );
        for other in ["", "alsa_output.pci", "{0}&x=1", r"..\calc.exe", "a b"] {
            assert_eq!(device_page(other), None, "{other}");
        }
        assert_eq!(device_list(DeviceDirection::Output), "mmsys.cpl");
        assert_eq!(device_list(DeviceDirection::Input), "mmsys.cpl,,1");
    }
    use windows::Win32::System::Com::{
        APTTYPE, APTTYPE_MAINSTA, APTTYPE_STA, APTTYPEQUALIFIER, COINIT_MULTITHREADED,
        CoGetApartmentType,
    };

    #[test]
    fn the_cancelled_prompt_is_recognised_in_both_its_codings() {
        // ERROR_CANCELLED as a plain Win32 code and as HRESULT_FROM_WIN32.
        assert!(is_cancelled_shell_code(1223));
        assert!(is_cancelled_shell_code(0x8007_04C7_u32 as i32));
        // Another HRESULT with the same low word is not the cancelled prompt.
        assert!(!is_cancelled_shell_code(0x8004_04C7_u32 as i32));
        assert!(!is_cancelled_shell_code(5));
        assert!(!is_cancelled_shell_code(0));
    }

    #[test]
    fn the_shells_codes_read_as_reasons_and_above_32_as_done() {
        assert_eq!(shell_status(42), Ok(()));
        assert_eq!(shell_status(33), Ok(()));
        assert_eq!(
            shell_status(31).expect_err("no association"),
            "nothing is set up to open it"
        );
        assert!(shell_status(2).is_err());
        assert!(shell_status(32).is_err(), "32 is not above 32");
    }

    /// The apartment the calling thread is in, and the thread.
    fn where_am_i() -> (Option<APTTYPE>, std::thread::ThreadId) {
        let (mut kind, mut qualifier) = (APTTYPE::default(), APTTYPEQUALIFIER::default());
        // SAFETY: out-pointers to locals.
        let kind = unsafe { CoGetApartmentType(&raw mut kind, &raw mut qualifier) }
            .ok()
            .map(|()| kind);
        (kind, std::thread::current().id())
    }

    /// Whether `kind` is a single-threaded apartment: the main one, if this is the process's
    /// first, or another.
    const fn single(kind: Option<APTTYPE>) -> bool {
        matches!(kind, Some(APTTYPE_STA | APTTYPE_MAINSTA))
    }

    #[test]
    fn the_shell_is_asked_from_an_apartment_threaded_thread_whatever_thread_asks() {
        // A thread with no apartment is made one for the call, on the spot.
        std::thread::spawn(|| {
            let caller = std::thread::current().id();
            let (kind, thread) = apartment_threaded(where_am_i).expect("ran");
            assert!(single(kind), "{kind:?}");
            assert_eq!(thread, caller);
        })
        .join()
        .expect("the thread");
        // A thread of the multithreaded apartment, as a toast's click is answered on, hands it on.
        std::thread::spawn(|| {
            // SAFETY: COM for this thread, balanced below.
            unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
                .ok()
                .expect("the multithreaded apartment");
            let caller = std::thread::current().id();
            let (kind, thread) = apartment_threaded(where_am_i).expect("ran");
            assert!(single(kind), "{kind:?}");
            assert_ne!(thread, caller);
            // SAFETY: balances the call above.
            unsafe { CoUninitialize() };
        })
        .join()
        .expect("the thread");
    }
}
