//! The panic file (the driver design §4.8, D30; item 18.4): what the last panic said, kept for
//! whoever looks into a crash.
//!
//! The release profile aborts on a panic (`panic = "abort"`), so a panic in any thread ends
//! CrossFX at once, and on Windows nothing of it is seen: a GUI program has no console, and the
//! crash guard's restart (`crate::guard`) brings CrossFX back hidden with notice N11. So, on
//! Windows, a hook ([`install`]) writes the panic's message, its `file:line`, the thread's name,
//! CrossFX's version and the UTC time into [`FILE_NAME`] in CrossFX's local folder
//! (`Settings::local_dir()`, `%LOCALAPPDATA%\CrossFX`) **before** the abort, replacing the one
//! there, at most [`CAP`] bytes, and then lets the default hook run as before.
//!
//! **Nothing is sent anywhere.** In 1.1.0 the file is read by the owner's diagnostics script and
//! named in the README's "Reporting a problem"; 1.2.0's «Сохранить диагностику» puts it into its
//! report. Notice N11 does not name it. Linux keeps the default hook alone (OD28): its panics
//! reach the journal or the terminal that started CrossFX.
//!
//! The text is CrossFX's own: the panic's message, which is a program's, not the user's, and never
//! a device's name unless a message chose to carry one.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The file's name, in CrossFX's local folder: the running instance's panics (the primary one,
/// never a command-line client's or the self-test's, whose panics would replace the record of the
/// instance's crash: fix round 1 of wave 4, pb14).
pub const FILE_NAME: &str = "last-panic.txt";

/// The crash guard's own file, beside it: a panic of the guard is its own record and never
/// replaces the instance's, which the guard's restart and notice N11 are about.
pub const GUARD_FILE_NAME: &str = "last-panic-guard.txt";

/// The most the file holds: a message longer than this is cut, on a character boundary, and says
/// so.
pub const CAP: usize = 16 * 1024;

/// What one panic says, gathered by the hook: plain data, so that the file's text is tested
/// without panicking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Panic {
    /// The panic's message: its payload as text, or a word that it had none.
    pub message: String,
    /// Where it was raised, `file:line:column`; `None` where the runtime gave no place.
    pub place: Option<String>,
    /// The thread's name, or `None` for an unnamed one.
    pub thread: Option<String>,
    /// CrossFX's version, as `--version` says it.
    pub version: String,
    /// When, as a UTC FILETIME (100 ns since 1601), written the way CrossFX's record writes times.
    pub time: u64,
}

impl Panic {
    /// The panic `info` reports, on the current thread, now.
    #[must_use]
    pub fn of(info: &std::panic::PanicHookInfo<'_>) -> Self {
        let payload = info.payload();
        let message = payload
            .downcast_ref::<&str>()
            .map(|text| (*text).to_owned())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(a panic without a message)".to_owned());
        Self {
            message,
            place: info
                .location()
                .map(|at| format!("{}:{}:{}", at.file(), at.line(), at.column())),
            thread: std::thread::current().name().map(str::to_owned),
            version: crate::crash_test::CLI_VERSION.to_owned(),
            time: filetime_now(),
        }
    }

    /// The file's text: five labelled lines, the message last, as a whole at most [`CAP`] bytes.
    #[must_use]
    pub fn text(&self) -> String {
        let mut text = String::new();
        let _ = writeln!(text, "CrossFX {}", self.version);
        let _ = writeln!(
            text,
            "time: {}",
            crossfx_core::fxvad::filetime_to_iso(self.time)
        );
        let _ = writeln!(
            text,
            "thread: {}",
            self.thread.as_deref().unwrap_or("(unnamed)")
        );
        let _ = writeln!(
            text,
            "place: {}",
            self.place.as_deref().unwrap_or("(unknown)")
        );
        let _ = writeln!(text, "message: {}", self.message);
        cap(text)
    }
}

/// What is cut from a text longer than [`CAP`]: the end of it, with this line in its place.
const CUT: &str = "\n(cut: the message was longer than the file keeps)\n";

/// `text`, cut to [`CAP`] bytes on a character boundary where it is longer.
fn cap(mut text: String) -> String {
    if text.len() <= CAP {
        return text;
    }
    let mut end = CAP - CUT.len();
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text.push_str(CUT);
    text
}

/// The file in `dir`.
#[must_use]
pub fn path_in(dir: &Path) -> PathBuf {
    dir.join(FILE_NAME)
}

/// Write `panic` into `dir`'s file, replacing the one there; the folder is made if it is missing.
///
/// # Errors
/// When the folder cannot be made or the file cannot be written.
pub fn write(dir: &Path, panic: &Panic) -> std::io::Result<()> {
    write_named(dir, FILE_NAME, panic)
}

/// [`write`] into the file `name` in `dir`.
fn write_named(dir: &Path, name: &str, panic: &Panic) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(name), panic.text())
}

/// Install the hook (module docs) in the running instance, once it is the primary one: every
/// panic of this process writes [`FILE_NAME`] into `dir`, then the hook that was there before —
/// the default one, which prints the panic — runs as it would have. A file that cannot be written
/// costs the file only.
pub fn install(dir: Option<PathBuf>) {
    install_for(dir, FILE_NAME, |_| true);
}

/// The crash guard's hook: [`install`] into [`GUARD_FILE_NAME`].
pub fn install_for_the_guard(dir: Option<PathBuf>) {
    install_for(dir, GUARD_FILE_NAME, |_| true);
}

/// [`install`] into `name` for the panics `keep` accepts: the tests' own thread only, since the
/// hook is the whole test binary's while they run.
fn install_for(dir: Option<PathBuf>, name: &'static str, keep: fn(&Panic) -> bool) {
    let Some(dir) = dir else {
        return;
    };
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let panic = Panic::of(info);
        if keep(&panic) {
            let _ = write_named(&dir, name, &panic);
        }
        previous(info);
    }));
}

/// Now, as a UTC FILETIME.
fn filetime_now() -> u64 {
    /// 100 ns ticks from 1601-01-01 to 1970-01-01.
    const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
    let since = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    let ticks = since.as_secs() * 10_000_000 + u64::from(since.subsec_nanos() / 100);
    UNIX_EPOCH_TICKS + ticks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panic(message: &str) -> Panic {
        Panic {
            message: message.to_owned(),
            place: Some(r"crates\crossfx-app\src\crash_test.rs:42:9".to_owned()),
            thread: Some("crossfx-crash-test".to_owned()),
            version: "1.1.0".to_owned(),
            // 2026-11-30T12:00:00Z.
            time: 134_405_136_000_000_000,
        }
    }

    #[test]
    fn the_file_holds_the_message_the_place_the_thread_the_version_and_the_time() {
        let dir = tempfile::tempdir().expect("tempdir");
        write(dir.path(), &panic("crash-test build: deliberate panic")).expect("written");
        let text = std::fs::read_to_string(dir.path().join(FILE_NAME)).expect("read");
        assert_eq!(
            text,
            "CrossFX 1.1.0\n\
             time: 2026-11-30T12:00:00.0000000Z\n\
             thread: crossfx-crash-test\n\
             place: crates\\crossfx-app\\src\\crash_test.rs:42:9\n\
             message: crash-test build: deliberate panic\n"
        );
    }

    #[test]
    fn an_unnamed_thread_and_an_unknown_place_say_so() {
        let mut panic = panic("index out of bounds");
        panic.thread = None;
        panic.place = None;
        let text = panic.text();
        assert!(text.contains("thread: (unnamed)\n"), "{text}");
        assert!(text.contains("place: (unknown)\n"), "{text}");
    }

    #[test]
    fn a_long_message_is_cut_to_sixteen_kibibytes_on_a_character_boundary() {
        // Cyrillic is two bytes a letter: a cut in the middle of one would not be text.
        let long = "ж".repeat(CAP);
        let text = panic(&long).text();
        assert!(text.len() <= CAP, "{}", text.len());
        assert!(text.ends_with(CUT), "says it was cut");
        assert!(text.starts_with("CrossFX 1.1.0\n"));
        // A message that fits is never cut.
        let short = panic("short").text();
        assert!(!short.contains("(cut:"));
    }

    #[test]
    fn a_later_panic_replaces_the_file_and_a_missing_folder_is_made() {
        let dir = tempfile::tempdir().expect("tempdir");
        let local = dir.path().join("CrossFX");
        write(&local, &panic(&"first ".repeat(1000))).expect("first");
        write(&local, &panic("second")).expect("second");
        let text = std::fs::read_to_string(path_in(&local)).expect("read");
        assert!(text.ends_with("message: second\n"), "{text}");
        assert!(!text.contains("first"), "replaced, not appended");
    }

    #[test]
    fn the_hook_writes_the_file_and_the_hook_before_it_still_runs() {
        // A panic caught on a thread of its own: the process-wide hook is this test's while it
        // runs, so the tests of this binary that panic on purpose are serialised behind it.
        let _serial = HOOK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = tempfile::tempdir().expect("tempdir");
        let before_ran = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let saved = std::panic::take_hook();
        let flag = std::sync::Arc::clone(&before_ran);
        std::panic::set_hook(Box::new(move |_| {
            if std::thread::current()
                .name()
                .is_some_and(|name| name.starts_with("panic-file-"))
            {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }));
        install_for(Some(dir.path().to_path_buf()), FILE_NAME, |panic| {
            panic.thread.as_deref() == Some("panic-file-test")
        });
        let joined = std::thread::Builder::new()
            .name("panic-file-test".to_owned())
            .spawn(|| panic!("a test panic: {}", 7))
            .expect("thread")
            .join();
        std::panic::set_hook(saved);
        assert!(joined.is_err(), "the thread panicked");
        assert!(
            before_ran.load(std::sync::atomic::Ordering::SeqCst),
            "the hook before it ran"
        );
        let text = std::fs::read_to_string(path_in(dir.path())).expect("written");
        assert!(text.contains("message: a test panic: 7\n"), "{text}");
        assert!(text.contains("thread: panic-file-test\n"), "{text}");
        assert!(text.contains("src"), "a place: {text}");
        assert!(
            text.starts_with(&format!("CrossFX {}\n", crate::crash_test::CLI_VERSION)),
            "{text}"
        );
    }

    #[test]
    fn the_guards_panics_go_to_a_file_of_their_own_and_leave_the_instances_alone() {
        // pb14: the guard's panic never replaces the record of the crash it restarted after.
        let _serial = HOOK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = tempfile::tempdir().expect("tempdir");
        write(dir.path(), &panic("the instance's crash")).expect("the instance's");
        let saved = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        install_for(Some(dir.path().to_path_buf()), GUARD_FILE_NAME, |panic| {
            panic.thread.as_deref() == Some("panic-file-guard")
        });
        let joined = std::thread::Builder::new()
            .name("panic-file-guard".to_owned())
            .spawn(|| panic!("the guard's own"))
            .expect("thread")
            .join();
        std::panic::set_hook(saved);
        assert!(joined.is_err());
        let instance = std::fs::read_to_string(path_in(dir.path())).expect("kept");
        assert!(
            instance.ends_with("message: the instance's crash\n"),
            "{instance}"
        );
        let guard = std::fs::read_to_string(dir.path().join(GUARD_FILE_NAME)).expect("written");
        assert!(guard.ends_with("message: the guard's own\n"), "{guard}");
        assert_ne!(FILE_NAME, GUARD_FILE_NAME);
    }

    #[test]
    fn without_a_local_folder_nothing_is_installed() {
        let _serial = HOOK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let saved = std::panic::take_hook();
        let ran = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&ran);
        std::panic::set_hook(Box::new(move |_| {
            if std::thread::current()
                .name()
                .is_some_and(|name| name.starts_with("panic-file-"))
            {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }));
        install(None);
        let joined = std::thread::Builder::new()
            .name("panic-file-none".to_owned())
            .spawn(|| panic!("no folder"))
            .expect("thread")
            .join();
        std::panic::set_hook(saved);
        assert!(joined.is_err());
        assert!(
            ran.load(std::sync::atomic::Ordering::SeqCst),
            "the hook kept"
        );
    }

    /// The process-wide panic hook, one test at a time.
    static HOOK: std::sync::Mutex<()> = std::sync::Mutex::new(());
}
