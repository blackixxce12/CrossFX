//! The test binary's crash report: when the crate's own tests die of an access violation or
//! another fatal exception, the run says where, instead of cargo's bare `exit code: 0xc0000005`.
//!
//! Test builds only (`win/mod.rs` declares this module under `cfg(test)`): nothing here is in
//! `crossfx.exe`. An initializer in `.CRT$XCU` installs, before libtest's `main` starts a single
//! test, a vectored handler for the fatal codes below and an unhandled-exception filter. Both
//! then hand the exception on (`EXCEPTION_CONTINUE_SEARCH`), so the process dies just as it did
//! without them, and the test run still fails.
//!
//! The two do different work, because they run in different places:
//!
//! - The **unhandled-exception filter** sees only what nothing caught: the process is dying, so
//!   it takes its time. It writes the whole report — the code and the address, the module
//!   holding the address and the offset into it, the thread's id and name (libtest names every
//!   test's thread after the test), the access and the address it was refused, and a backtrace —
//!   to the process's standard error handle, which libtest does not capture, and to
//!   `<target dir>/test-tmp/crossfx-app-crash-<pid>.txt`. Its line says `unhandled`.
//! - The **vectored handler** sees every exception with a fatal code first, before any frame's
//!   handler that might catch it, so it also sees the ones the program survives (a system DLL
//!   that probes memory and catches the fault, for one). It must therefore do nothing that can
//!   hurt a run that goes on: one line, built on the stack, written to standard error. No heap
//!   (the heap may be what is corrupt), no backtrace, no lock of the loader or of std, no file.
//!   Its line says `first chance` and holds the code, the address, the access and the thread's
//!   id; it exists for a crash whose unhandled filter never runs.
//!
//! Each of the two has its own cap on the reports it writes, so that exceptions the program
//! survived cannot use up the allowance of the one that kills it.
//!
//! The report is the diagnostic of the rare crash of this binary in 1.1.0's work (review finding
//! `lib-test-binary-access-violation`); it stays, so that the next rare crash, here or on CI's
//! runner, names itself in the log.

use std::fmt::{self, Write as _};
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use windows::Win32::Foundation::{HMODULE, NTSTATUS};
use windows::Win32::Storage::FileSystem::WriteFile;
use windows::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE};
use windows::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, EXCEPTION_POINTERS, EXCEPTION_RECORD, SetUnhandledExceptionFilter,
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
/// How many first-chance lines were written: a run that throws and catches fatal exceptions in a
/// loop says so a few times, then no more.
static FIRST_CHANCE_REPORTS: AtomicU32 = AtomicU32::new(0);
/// How many full reports of an unhandled exception were written. Its own count, not the first
/// chance's: what the program survived must never use up the report of what killed it.
static UNHANDLED_REPORTS: AtomicU32 = AtomicU32::new(0);
/// The most reports of either kind.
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
    unsafe { report_first_chance(pointers) };
    CONTINUE_SEARCH
}

unsafe extern "system" fn unhandled(pointers: *const EXCEPTION_POINTERS) -> i32 {
    // SAFETY: as above.
    unsafe { report_unhandled(pointers) };
    CONTINUE_SEARCH
}

thread_local! {
    /// Set while this thread writes a report: a fault inside the report is not reported again.
    static REPORTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The record of a fatal exception, and the name of its code; `None` for any other exception.
///
/// # Safety
///
/// `pointers` is null or valid exception pointers, as Windows hands a handler.
unsafe fn fatal<'a>(
    pointers: *const EXCEPTION_POINTERS,
) -> Option<(&'a EXCEPTION_RECORD, &'static str)> {
    // SAFETY: as the caller promises.
    let record =
        (unsafe { pointers.as_ref() }).and_then(|p| unsafe { p.ExceptionRecord.as_ref() })?;
    let &(_, name) = FATAL
        .iter()
        .find(|(code, _)| NTSTATUS(*code) == record.ExceptionCode)?;
    Some((record, name))
}

/// What an exception was doing, for its report: the kind of access an access violation was
/// refused and the address it was refused; a dash for any other exception. Formats without
/// touching the heap.
struct Access<'a>(&'a EXCEPTION_RECORD);

impl fmt::Display for Access<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let record = self.0;
        if record.ExceptionCode.0 == FATAL[0].0 && record.NumberParameters >= 2 {
            let kind = match record.ExceptionInformation[0] {
                0 => "read",
                1 => "write",
                8 => "execute (DEP)",
                _ => "unknown access",
            };
            write!(f, "{kind} of {:#018x}", record.ExceptionInformation[1])
        } else {
            f.write_str("-")
        }
    }
}

/// A line built on the stack, for the report that must not touch the heap. Text past the end is
/// cut off.
struct Line {
    bytes: [u8; 320],
    len: usize,
}

impl Line {
    fn new() -> Self {
        Self {
            bytes: [0; 320],
            len: 0,
        }
    }

    fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

impl fmt::Write for Line {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        let take = text.len().min(self.bytes.len() - self.len);
        self.bytes[self.len..self.len + take].copy_from_slice(&text.as_bytes()[..take]);
        self.len += take;
        Ok(())
    }
}

/// The vectored handler's report of one exception, if it is a fatal one: one line, nothing else
/// (see the module's documentation for why). Allocates nothing, takes no lock and opens no file.
///
/// # Safety
///
/// `pointers` is null or valid exception pointers, as Windows hands a handler.
unsafe fn report_first_chance(pointers: *const EXCEPTION_POINTERS) {
    // SAFETY: as the caller promises.
    let Some((record, name)) = (unsafe { fatal(pointers) }) else {
        return;
    };
    if REPORTING.with(|r| r.replace(true)) {
        return;
    }
    if FIRST_CHANCE_REPORTS.fetch_add(1, Ordering::Relaxed) < MAX_REPORTS {
        // SAFETY: no arguments.
        let thread_id = unsafe { GetCurrentThreadId() };
        let mut line = Line::new();
        let _ = writeln!(
            line,
            "\nCROSSFX-CRASH first chance: {name} ({:#010x}) at {:#018x}; access: {}; \
             thread {thread_id}",
            record.ExceptionCode.0 as u32,
            record.ExceptionAddress as usize,
            Access(record),
        );
        emit(line.as_bytes());
    }
    REPORTING.with(|r| r.set(false));
}

/// The unhandled-exception filter's report of one exception, if it is a fatal one: the whole
/// report, on standard error and in the file.
///
/// # Safety
///
/// `pointers` is null or valid exception pointers, as Windows hands a filter.
unsafe fn report_unhandled(pointers: *const EXCEPTION_POINTERS) {
    // SAFETY: as the caller promises.
    let Some((record, name)) = (unsafe { fatal(pointers) }) else {
        return;
    };
    if REPORTING.with(|r| r.replace(true)) {
        return;
    }
    if UNHANDLED_REPORTS.fetch_add(1, Ordering::Relaxed) < MAX_REPORTS {
        let address = record.ExceptionAddress as usize;
        let (module, offset) = module_of(address);
        // SAFETY: no arguments.
        let thread_id = unsafe { GetCurrentThreadId() };
        let thread = std::thread::current();
        let mut text = String::new();
        let _ = write!(
            text,
            "\nCROSSFX-CRASH unhandled: {name} ({:#010x}) at {address:#018x} = {module}+{offset:#x}; \
             access: {}; thread {thread_id} {:?}\n",
            record.ExceptionCode.0 as u32,
            Access(record),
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
    use windows::Win32::System::Diagnostics::Debug::RaiseException;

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

    /// Set in the child runs below, to the scenario [`a_test_that_faults_when_asked`] plays.
    const SCENARIO: &str = "CROSSFX_TEST_CRASH_REPORT_SCENARIO";

    /// What [`raise_handled`] raises, as the one exception parameter, so that [`swallow`] knows
    /// its own exceptions from a real fault.
    const SWALLOW: usize = 0x5A17_C0DE;

    /// More handled exceptions than the cap of either kind of report.
    const HANDLED: u32 = 12;

    /// A vectored handler of the child runs, after the report's own: it handles the exceptions
    /// [`raise_handled`] raises, as a system DLL that catches its own memory probe's fault does,
    /// and passes on everything else.
    unsafe extern "system" fn swallow(pointers: *mut EXCEPTION_POINTERS) -> i32 {
        // SAFETY: Windows passes valid exception pointers for the length of the call.
        let record =
            unsafe { pointers.as_ref() }.and_then(|p| unsafe { p.ExceptionRecord.as_ref() });
        match record {
            Some(r)
                if r.ExceptionCode.0 == FATAL[0].0
                    && r.NumberParameters == 1
                    && r.ExceptionInformation[0] == SWALLOW =>
            {
                -1 // EXCEPTION_CONTINUE_EXECUTION
            }
            _ => CONTINUE_SEARCH,
        }
    }

    /// Raises `times` access violations that a handler handles: fatal codes the program survives.
    fn raise_handled(times: u32) {
        // SAFETY: a function pointer that lives as long as the process.
        unsafe { AddVectoredExceptionHandler(0, Some(swallow)) };
        for _ in 0..times {
            // SAFETY: a continuable exception that `swallow` continues from.
            unsafe { RaiseException(0xC000_0005, 0, Some(&[SWALLOW])) };
        }
    }

    /// Reads address 8.
    fn fault() {
        // SAFETY: none: the read faults on purpose, in a child process that is meant to die.
        let value = unsafe { std::ptr::read_volatile(std::ptr::without_provenance::<u64>(8)) };
        std::hint::black_box(value);
    }

    /// Does nothing in an ordinary run; in the children of the tests below it plays the scenario
    /// the variable [`SCENARIO`] names.
    #[test]
    fn a_test_that_faults_when_asked() {
        match std::env::var(SCENARIO).as_deref() {
            Ok("fault") => fault(),
            Ok("handled") => raise_handled(HANDLED),
            Ok("handled-then-fault") => {
                raise_handled(HANDLED);
                fault();
            }
            _ => {}
        }
    }

    const FAULTING_TEST: &str = "win::crash_report::tests::a_test_that_faults_when_asked";

    /// What a child run of [`a_test_that_faults_when_asked`] left: its exit, its standard error
    /// and the report file of its process id (removed again).
    struct Child {
        output: std::process::Output,
        stderr: String,
        file: PathBuf,
        written: std::io::Result<String>,
    }

    impl Child {
        /// How many of the child's lines start with `prefix`.
        fn lines_starting(&self, prefix: &str) -> usize {
            self.stderr
                .lines()
                .filter(|line| line.starts_with(prefix))
                .count()
        }

        /// The child's one line that starts with `prefix`.
        fn line(&self, prefix: &str) -> &str {
            self.stderr
                .lines()
                .find(|line| line.starts_with(prefix))
                .unwrap_or_else(|| panic!("no line starting {prefix:?}: {}", self.stderr))
        }
    }

    /// Runs this binary on the one test above, with `scenario` in its environment.
    fn run_child(scenario: &str) -> Child {
        let child = std::process::Command::new(std::env::current_exe().expect("the test binary"))
            .args(["--exact", FAULTING_TEST, "--test-threads=1"])
            .env(SCENARIO, scenario)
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
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        Child {
            output,
            stderr,
            file,
            written,
        }
    }

    #[test]
    fn a_fault_in_a_test_is_reported_with_its_place_its_test_and_its_access_and_still_kills_the_run()
     {
        let run = run_child("fault");
        let stderr = &run.stderr;
        assert_eq!(
            run.output.status.code().map(|code| code as u32),
            Some(0xC000_0005),
            "the run still dies of the fault: {stderr}"
        );
        let line = run.line("CROSSFX-CRASH unhandled: STATUS_ACCESS_VIOLATION");
        assert!(
            line.contains("crossfx_app-"),
            "the module is this binary: {line}"
        );
        assert!(
            line.contains("access: read of 0x0000000000000008"),
            "{line}"
        );
        assert!(
            line.contains(&format!("\"{FAULTING_TEST}\"")),
            "the test is named: {line}"
        );
        let first = run.line("CROSSFX-CRASH first chance: STATUS_ACCESS_VIOLATION");
        assert!(
            first.contains("access: read of 0x0000000000000008"),
            "{first}"
        );
        assert!(
            stderr.contains("a_test_that_faults_when_asked"),
            "the backtrace: {stderr}"
        );
        let written = run
            .written
            .as_ref()
            .unwrap_or_else(|e| panic!("{}: {e}", run.file.display()));
        assert!(
            written.contains(line),
            "the file has the report too: {written}"
        );
    }

    /// The vectored handler runs for every fatal exception, also for one that a handler further
    /// on handles and the program lives on from. There it does only what cannot hurt: one line.
    /// No backtrace (it allocates, symbolizes and takes locks) and no file (it allocates), and
    /// no more lines than the cap.
    #[test]
    fn an_exception_the_program_handles_costs_one_line_and_no_backtrace_and_no_file() {
        let run = run_child("handled");
        let stderr = &run.stderr;
        assert!(
            run.output.status.success(),
            "the handled exceptions pass: {stderr}"
        );
        assert_eq!(
            run.lines_starting("CROSSFX-CRASH first chance: STATUS_ACCESS_VIOLATION"),
            MAX_REPORTS as usize,
            "{HANDLED} exceptions, and the cap of lines: {stderr}"
        );
        assert!(
            !stderr.contains("CROSSFX-CRASH backtrace"),
            "no backtrace: {stderr}"
        );
        assert_eq!(
            run.lines_starting("CROSSFX-CRASH unhandled"),
            0,
            "nothing was unhandled: {stderr}"
        );
        assert!(
            run.written.is_err() && !run.file.exists(),
            "a handled exception writes no file: {:?}",
            run.written
        );
    }

    /// The handled exceptions of a run must not use up the report of the fault that kills it.
    #[test]
    fn handled_exceptions_do_not_use_up_the_report_of_the_fault_that_kills_the_run() {
        let run = run_child("handled-then-fault");
        let stderr = &run.stderr;
        assert_eq!(
            run.output.status.code().map(|code| code as u32),
            Some(0xC000_0005),
            "the run still dies of the fault: {stderr}"
        );
        assert_eq!(
            run.lines_starting("CROSSFX-CRASH first chance"),
            MAX_REPORTS as usize,
            "the handled exceptions used up the first-chance lines, and no more: {stderr}"
        );
        let line = run.line("CROSSFX-CRASH unhandled: STATUS_ACCESS_VIOLATION");
        assert!(
            line.contains("access: read of 0x0000000000000008")
                && line.contains(&format!("\"{FAULTING_TEST}\"")),
            "{line}"
        );
        assert_eq!(
            run.lines_starting("CROSSFX-CRASH backtrace"),
            1,
            "one backtrace, the fatal one's: {stderr}"
        );
        let written = run
            .written
            .as_ref()
            .unwrap_or_else(|e| panic!("{}: {e}", run.file.display()));
        assert!(written.contains(line), "{written}");
        assert!(
            !written.contains("first chance"),
            "only the fatal exception is in the file: {written}"
        );
    }
}
