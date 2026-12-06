//! The test binary's crash report: when the crate's own tests die of an access violation or
//! another fatal exception, the run says where, instead of cargo's bare `exit code: 0xc0000005`.
//!
//! Test builds only (`win/mod.rs` declares this module under `cfg(test)`): nothing here is in
//! `crossfx.exe`. An initializer in `.CRT$XCU` installs, before libtest's `main` starts a single
//! test, a vectored handler for the fatal codes below and an unhandled-exception filter. Each
//! writes the exception — its code and address, the module holding the address and the offset
//! into it, the thread's id and name (libtest names every test's thread after the test), the
//! access and the address it was refused, and a backtrace — straight to the process's standard
//! error handle, which libtest does not capture, and to
//! `<target dir>/test-tmp/crossfx-app-crash-<pid>.txt`. Both then hand the exception on
//! (`EXCEPTION_CONTINUE_SEARCH`), so the process dies just as it did without them, and the test
//! run still fails.
//!
//! The vectored handler sees an exception first, before any frame's handler that might catch it,
//! so it also reports one the program survives: such a line says `first chance`. The filter sees
//! only what nothing caught, and says `unhandled`. The report is the diagnostic of the rare
//! crash of this binary in 1.1.0's work (review finding `lib-test-binary-access-violation`); it
//! stays, so that the next rare crash, here or on CI's runner, names itself in the log.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use windows::Win32::Foundation::{HMODULE, NTSTATUS};
use windows::Win32::Storage::FileSystem::WriteFile;
use windows::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE};
use windows::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, EXCEPTION_POINTERS, SetUnhandledExceptionFilter,
};
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleFileNameW, GetModuleHandleExW,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::core::PCWSTR;

/// `EXCEPTION_CONTINUE_SEARCH`: the exception goes on to the next handler, and in the end kills
/// the process as before.
const CONTINUE_SEARCH: i32 = 0;

/// The codes reported: the ones a test run dies of. A breakpoint, a C++ exception or a debugger's
/// message are not among them.
const FATAL: [(i32, &str); 7] = [
    (0xC000_0005_u32 as i32, "STATUS_ACCESS_VIOLATION"),
    (0xC000_0006_u32 as i32, "STATUS_IN_PAGE_ERROR"),
    (0xC000_001D_u32 as i32, "STATUS_ILLEGAL_INSTRUCTION"),
    (0xC000_0094_u32 as i32, "STATUS_INTEGER_DIVIDE_BY_ZERO"),
    (0xC000_0096_u32 as i32, "STATUS_PRIVILEGED_INSTRUCTION"),
    (0xC000_0374_u32 as i32, "STATUS_HEAP_CORRUPTION"),
    (0xC000_0409_u32 as i32, "STATUS_STACK_BUFFER_OVERRUN"),
];

/// Whether the initializer ran, for the test below.
static INSTALLED: AtomicBool = AtomicBool::new(false);
/// How many reports were written: a run that throws and catches the same exception in a loop
/// says so a few times, then no more.
static REPORTS: AtomicU32 = AtomicU32::new(0);
const MAX_REPORTS: u32 = 8;
/// The file the reports go to, decided before any test runs.
static FILE: OnceLock<PathBuf> = OnceLock::new();

/// Run by the C runtime before `main`, as every `.CRT$XCU` entry is.
#[used]
#[unsafe(link_section = ".CRT$XCU")]
static INSTALL: extern "C" fn() = install;

extern "C" fn install() {
    // The test binary lies under `<target dir>/<profile>/` (`deps/`, or `build/<crate>/<hash>/out/`
    // with a separate build directory): the report goes to `<target dir>/test-tmp`, or to the
    // system's temporary folder for a binary found anywhere else.
    let target = std::env::current_exe().ok().and_then(|exe| {
        exe.ancestors()
            .find(|dir| {
                dir.file_name()
                    .is_some_and(|name| name == "debug" || name == "release")
            })
            .and_then(|profile| profile.parent())
            .map(|target| target.join("test-tmp"))
    });
    let folder = target.unwrap_or_else(std::env::temp_dir);
    let _ = FILE.set(folder.join(format!("crossfx-app-crash-{}.txt", std::process::id())));
    // SAFETY: both take a function pointer that lives as long as the process.
    unsafe {
        AddVectoredExceptionHandler(1, Some(first_chance));
        SetUnhandledExceptionFilter(Some(unhandled));
    }
    INSTALLED.store(true, Ordering::Relaxed);
}

unsafe extern "system" fn first_chance(pointers: *mut EXCEPTION_POINTERS) -> i32 {
    // SAFETY: Windows passes valid exception pointers for the length of the call.
    unsafe { report(pointers, "first chance") };
    CONTINUE_SEARCH
}

unsafe extern "system" fn unhandled(pointers: *const EXCEPTION_POINTERS) -> i32 {
    // SAFETY: as above.
    unsafe { report(pointers, "unhandled") };
    CONTINUE_SEARCH
}

thread_local! {
    /// Set while this thread writes a report: a fault inside the report is not reported again.
    static REPORTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Writes the report of one exception, if it is a fatal one.
///
/// # Safety
///
/// `pointers` is null or valid exception pointers, as Windows hands a handler.
unsafe fn report(pointers: *const EXCEPTION_POINTERS, when: &str) {
    // SAFETY: as the caller promises.
    let Some(record) =
        (unsafe { pointers.as_ref() }).and_then(|p| unsafe { p.ExceptionRecord.as_ref() })
    else {
        return;
    };
    let code = record.ExceptionCode;
    let Some(&(_, name)) = FATAL.iter().find(|(fatal, _)| NTSTATUS(*fatal) == code) else {
        return;
    };
    if REPORTING.with(|r| r.replace(true)) {
        return;
    }
    if REPORTS.fetch_add(1, Ordering::Relaxed) < MAX_REPORTS {
        let address = record.ExceptionAddress as usize;
        let (module, offset) = module_of(address);
        let access = if code.0 == FATAL[0].0 && record.NumberParameters >= 2 {
            let kind = match record.ExceptionInformation[0] {
                0 => "read",
                1 => "write",
                8 => "execute (DEP)",
                _ => "unknown access",
            };
            format!("{kind} of {:#018x}", record.ExceptionInformation[1])
        } else {
            String::from("-")
        };
        // SAFETY: no arguments.
        let thread_id = unsafe { GetCurrentThreadId() };
        let thread = std::thread::current();
        let mut text = String::new();
        let _ = write!(
            text,
            "\nCROSSFX-CRASH {when}: {name} ({:#010x}) at {address:#018x} = {module}+{offset:#x}; \
             access: {access}; thread {thread_id} {:?}\n",
            code.0 as u32,
            thread.name().unwrap_or("<unnamed>"),
        );
        // The first line goes out before the backtrace, which can take a while or fail.
        emit(text.as_bytes());
        let backtrace = std::backtrace::Backtrace::force_capture();
        let mut trace = String::new();
        let _ = writeln!(
            trace,
            "CROSSFX-CRASH backtrace of thread {thread_id}:\n{backtrace}"
        );
        emit(trace.as_bytes());
        if let Some(path) = FILE.get() {
            let _ = std::fs::create_dir_all(path.parent().unwrap_or(path));
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
            {
                let _ = file.write_all(text.as_bytes());
                let _ = file.write_all(trace.as_bytes());
            }
        }
    }
    REPORTING.with(|r| r.set(false));
}

/// Writes straight to the process's standard error handle, past libtest's capture of `eprint!`.
fn emit(bytes: &[u8]) {
    // SAFETY: a handle the process holds for its life, or an error; a buffer that outlives the call.
    unsafe {
        if let Ok(handle) = GetStdHandle(STD_ERROR_HANDLE)
            && !handle.is_invalid()
        {
            let _ = WriteFile(handle, Some(bytes), None, None);
        }
    }
}

/// The file of the module that holds `address`, and the offset of `address` into it.
fn module_of(address: usize) -> (String, usize) {
    let mut module = HMODULE::default();
    // SAFETY: with `FROM_ADDRESS` the name is read as an address; `UNCHANGED_REFCOUNT` leaves
    // nothing to free; an out-pointer to a local.
    let found = unsafe {
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            PCWSTR(address as *const u16),
            &raw mut module,
        )
    };
    if found.is_err() || module.is_invalid() {
        return (String::from("<no module>"), address);
    }
    let mut name = [0_u16; 1024];
    // SAFETY: a module the process has loaded, and a buffer on the stack.
    let length = unsafe { GetModuleFileNameW(Some(module), &mut name) } as usize;
    let name = String::from_utf16_lossy(&name[..length.min(name.len())]);
    (name, address.wrapping_sub(module.0 as usize))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_crash_report_is_installed_before_any_test_runs() {
        assert!(
            INSTALLED.load(Ordering::Relaxed),
            "the .CRT$XCU initializer ran before libtest's main"
        );
        assert!(
            FILE.get().is_some_and(
                |path| path.ends_with(format!("crossfx-app-crash-{}.txt", std::process::id()))
            ),
            "{:?}",
            FILE.get()
        );
    }

    #[test]
    fn the_module_of_an_address_in_this_binary_is_this_binary() {
        let (module, offset) = module_of(module_of as *const () as usize);
        let exe = std::env::current_exe().expect("the test binary's path");
        assert!(
            module.eq_ignore_ascii_case(&exe.to_string_lossy()),
            "{module} is not {}",
            exe.display()
        );
        assert!(offset > 0);
        assert_eq!(module_of(0).0, "<no module>");
    }

    /// Set in the child run below: only there does [`a_test_that_faults_when_asked`] fault.
    const FAULT_NOW: &str = "CROSSFX_TEST_CRASH_REPORT_FAULT";

    /// Does nothing in an ordinary run; in the child of the test below it reads address 8.
    #[test]
    fn a_test_that_faults_when_asked() {
        if std::env::var_os(FAULT_NOW).is_some() {
            // SAFETY: none: the read faults on purpose, in a child process that is meant to die.
            let value = unsafe { std::ptr::read_volatile(std::ptr::without_provenance::<u64>(8)) };
            std::hint::black_box(value);
        }
    }

    #[test]
    fn a_fault_in_a_test_is_reported_with_its_place_its_test_and_its_access_and_still_kills_the_run()
     {
        let name = "win::crash_report::tests::a_test_that_faults_when_asked";
        let child = std::process::Command::new(std::env::current_exe().expect("the test binary"))
            .args(["--exact", name, "--test-threads=1"])
            .env(FAULT_NOW, "1")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the child run starts");
        // The child's file: this run's, with the child's process id.
        let file = FILE
            .get()
            .expect("the report's file")
            .with_file_name(format!("crossfx-app-crash-{}.txt", child.id()));
        let output = child.wait_with_output().expect("the child run ends");
        let written = std::fs::read_to_string(&file);
        let _ = std::fs::remove_file(&file);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            output.status.code().map(|code| code as u32),
            Some(0xC000_0005),
            "the run still dies of the fault: {stderr}"
        );
        let line = stderr
            .lines()
            .find(|line| line.starts_with("CROSSFX-CRASH unhandled: STATUS_ACCESS_VIOLATION"))
            .unwrap_or_else(|| panic!("no report of the fault: {stderr}"));
        assert!(
            line.contains("crossfx_app-"),
            "the module is this binary: {line}"
        );
        assert!(
            line.contains("access: read of 0x0000000000000008"),
            "{line}"
        );
        assert!(
            line.contains(&format!("\"{name}\"")),
            "the test is named: {line}"
        );
        assert!(
            stderr.contains("CROSSFX-CRASH first chance: STATUS_ACCESS_VIOLATION"),
            "{stderr}"
        );
        assert!(
            stderr.contains("a_test_that_faults_when_asked"),
            "the backtrace: {stderr}"
        );
        let written = written.unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        assert!(
            written.contains(line),
            "the file has the report too: {written}"
        );
    }
}
