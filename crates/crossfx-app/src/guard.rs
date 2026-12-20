//! The crash guard's decisions (the driver design §4.8, D14 and D30; K10): pure, beside the mark
//! file they read and write. The Windows process that acts on them is `crate::win::guard`.
//!
//! Every CrossFX instance on Windows starts one guard, `crossfx.exe --guard <pid>`, as its engine
//! starts, whatever the sound mode — `none` included — and the guard lives as long as its parent.
//! When the parent's handle signals, the guard takes its exit code and decides two things:
//!
//! - **The repair** (D14): only where the claimed-defaults record still names an endpoint a lane
//!   held a default on — what a run that ended without handing back leaves; a clean exit has
//!   struck every claim out. The defaults then go back as the next start would give them back.
//! - **The restart** (D30, item 3.15's 18.4; the owner's «Да, включить»), whether or not the record
//!   was empty: `crossfx.exe --hide --after-crash` once, when **all** of these hold —
//!   1. the exit code is an exception: an NTSTATUS of error severity (both top bits set), such as
//!      `0xC0000409` (Rust's `abort` through `__fastfail`) or `0xC0000005`; never code 1, which
//!      `taskkill /F` and Task Manager's "End task" give — that is the user's choice — nor
//!      [`HUNG_CLOSED`] or [`TERMINATED`], the user's choice too, nor 0 or any other code;
//!   2. the parent ran at least [`MIN_RUN`];
//!   3. the last such restart was more than [`RESTART_GAP`] ago, by the mark ([`Mark`],
//!      `guard-restart.toml` in `Settings::local_dir()`; absent or unreadable counts as long ago),
//!      which is written **before** the start, so that a restarted instance crashing at once cannot
//!      loop — and a mark that cannot be written is no restart;
//!   4. the guard's own exceptions: no session end (the guard leaves at `WM_QUERYENDSESSION`,
//!      `WM_ENDSESSION` and `WM_CLOSE`, so an install, upgrade, uninstall or Restart Manager
//!      shutdown never gets here), the original FxSound does not run, and no other CrossFX
//!      instance answers on the control pipe;
//!   5. the user did not choose Exit: CrossFX tells its guard when it begins to quit (the tray's
//!      Exit, `--quit`, a console's Ctrl+C or close) through an event only this user can reach
//!      ([`quit_event_name`]), so that a crash on the way out — a panic in a teardown aborts with
//!      `0xC0000409` — does not bring back the program the user has just ended.
//!
//! The first three exceptions of rule 4 hold back the repair: the original's defaults are its own,
//! and a CrossFX that answers has its own lanes and its own start-up repair. Rule 5 holds back the
//! restart alone: a CrossFX that crashed on its way out may well have left a default behind.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The command line's flag that makes `crossfx.exe` a guard: `--guard <pid>`, hidden from help.
pub const GUARD_FLAG: &str = "--guard";

/// What the guard starts CrossFX again with: hidden, as "Run at startup" starts it, and marked as
/// the restart after a crash (the restarted instance's notice N11 is the application's, W7).
/// (A function, not a table of constants: the translations test reads every table of strings as
/// keys.)
#[must_use]
pub const fn restart_args() -> [&'static str; 2] {
    ["--hide", "--after-crash"]
}

/// The least the parent must have run for a crash to restart it (rule 2).
pub const MIN_RUN: Duration = Duration::from_secs(60);

/// How long after one restart the next one waits (rule 3).
pub const RESTART_GAP: Duration = Duration::from_secs(10 * 60);

/// The mark's file name, in CrossFX's local folder.
pub const MARK_FILE: &str = "guard-restart.toml";

/// The guard's log, in CrossFX's local folder: its decision, its repair and its warnings, which no
/// console or captured stream ever sees (the guard has none). Appended to by every guard, so that a
/// restarted instance's guard keeps the crashed one's lines, and started afresh — the old one kept
/// once as [`GUARD_LOG_OLD`] — once it has grown past [`GUARD_LOG_CAP`].
pub const GUARD_LOG: &str = "guard.log";

/// Where [`GUARD_LOG`] goes once it has grown past [`GUARD_LOG_CAP`].
pub const GUARD_LOG_OLD: &str = "guard.old.log";

/// How large [`GUARD_LOG`] may grow before the next guard starts it afresh: a guard writes a few
/// lines a run.
pub const GUARD_LOG_CAP: u64 = 64 * 1024;

/// Open the guard's log in `dir` for appending (module docs, [`GUARD_LOG`]): a log past the cap is
/// moved to [`GUARD_LOG_OLD`] first, replacing the one there.
///
/// # Errors
/// When the folder cannot be made or the file cannot be opened.
pub fn open_log(dir: &std::path::Path) -> std::io::Result<std::fs::File> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(GUARD_LOG);
    if std::fs::metadata(&path).is_ok_and(|meta| meta.len() > GUARD_LOG_CAP) {
        let _ = std::fs::rename(&path, dir.join(GUARD_LOG_OLD));
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
}

/// Append `line` and its line end to `log` (a file from [`open_log`]) in a single write. The
/// guard and the application (N11's line) append to one log, as several threads of the tests'
/// headless applications do, and an append-only handle adds each write whole at the end of the
/// file: a line written in one call cannot interleave with another's, where `writeln!` on an
/// unbuffered file writes it in pieces (the line, each argument, the line end) that can. The
/// guard's own logger writes each record whole too (`env_logger`'s pipe target: one `write_all`
/// per record).
///
/// # Errors
/// When the write fails.
pub fn append_line(log: &mut impl std::io::Write, line: &str) -> std::io::Result<()> {
    let mut whole = String::with_capacity(line.len() + 1);
    whole.push_str(line);
    whole.push('\n');
    log.write_all(whole.as_bytes())
}

/// The command line `CreateProcessW` is given to start `image` with `args`: the image quoted, as
/// Windows parses its first token, and each argument quoted where it holds a space or a tab (the
/// guard's own arguments never do: flags and a pid). A path cannot hold `"`.
#[must_use]
pub fn command_line(image: &std::path::Path, args: &[&str]) -> String {
    let mut line = format!("\"{}\"", image.display());
    for arg in args {
        line.push(' ');
        if arg.is_empty() || arg.contains([' ', '\t']) {
            line.push('"');
            line.push_str(arg);
            line.push('"');
        } else {
            line.push_str(arg);
        }
    }
    line
}

/// The parent's pid when `args` (the whole command line, the program first) is exactly a guard's:
/// `crossfx.exe --guard <pid>`. Anything else is an ordinary start, which the command line's own
/// parser reads (and refuses an unknown `--guard` on).
#[must_use]
pub fn guard_pid(args: &[OsString]) -> Option<u32> {
    match args {
        [_, flag, pid] if flag == GUARD_FLAG => pid.to_str()?.parse().ok().filter(|&pid| pid != 0),
        _ => None,
    }
}

/// Whether `code` is an exception exit: an NTSTATUS of error severity (rule 1).
///
/// Two codes with both top bits set are no exception but another program ending CrossFX on the
/// user's word: [`HUNG_CLOSED`] and [`TERMINATED`].
#[must_use]
pub const fn is_exception(code: u32) -> bool {
    code >> 30 == 0b11 && code != HUNG_CLOSED && code != TERMINATED
}

/// `0xCFFFFFFF`: Windows ends a hung window's program with it when the user closes it from the
/// "not responding" dialog.
pub const HUNG_CLOSED: u32 = 0xCFFF_FFFF;

/// `0xFFFFFFFF` (-1): `Stop-Process` and .NET's `Process.Kill` end a program with it.
pub const TERMINATED: u32 = u32::MAX;

/// The name of the event through which the application tells the guard of `parent` that the user
/// has chosen to quit (rule 5): `Local\CrossFX-guard-quit-<pid>`, in the session's own namespace.
/// The guard makes it, with a descriptor that lets only the user's own account in
/// (`crate::win::guard`), as it starts; the application sets it as it begins to quit.
#[must_use]
pub fn quit_event_name(parent: u32) -> String {
    format!("Local\\CrossFX-guard-quit-{parent}")
}

/// The command line's flag with which the uninstallers run the repair once before they remove
/// anything: `crossfx.exe --uninstalling`, alone, hidden from help as `--guard` is (the owner's
/// «Деинсталлятор должен сам опускать устройство», 1.1.5).
///
/// A run that ended without lowering a real device the user had levelled — a power cut, a kill
/// that took the guard with it — leaves it raised to the full level CrossFX gave it, and only the
/// next start of CrossFX lowered it; after an uninstall there is none. So the setup program's
/// uninstaller (`CurUninstallStepChanged`, after it has closed CrossFX and before the driver step)
/// and the `.msi` (`UninstallRepair`, before `FxvadRemove` and `RemoveFiles`, as the user who
/// uninstalls) run this, which does what the guard does after a crash: the start-up repair once
/// (`crossfx_audio::wasapi_guard::repair_after_crash`, with the user's settings). A levelled device
/// still where CrossFX left it goes down to where it was heard; one the user has moved since is the
/// user's and stays; every default the claimed-defaults record names as CrossFX's goes back. With
/// no window, no control pipe, no single instance and no guard of its own, and nothing while a
/// CrossFX of this user answers on its pipe (it lowers its own as it closes) or while the original
/// FxSound runs; it always exits with 0 and ends itself after [`UNINSTALLING_LIMIT`], as neither
/// uninstaller limits how long it waits.
pub const UNINSTALLING_FLAG: &str = "--uninstalling";

/// The longest `--uninstalling` runs before it ends itself, whatever it is doing.
pub const UNINSTALLING_LIMIT: Duration = Duration::from_secs(15);

/// How long `--uninstalling` waits for the repair's lock ([`repair_lock_name`]) that a guard holds:
/// the guard of the CrossFX the uninstaller has just closed, repairing the same files. Past it, the
/// guard is doing the same repair, and `--uninstalling` leaves it to the guard.
pub const UNINSTALLING_LOCK_WAIT: Duration = Duration::from_secs(8);

/// How long a guard waits for the repair's lock that `--uninstalling` or another guard holds (the
/// former ends itself within [`UNINSTALLING_LIMIT`]). Past it, the guard repairs without it, as it
/// did before the lock.
pub const GUARD_LOCK_WAIT: Duration = Duration::from_secs(30);

/// Whether `args` (the whole command line, the program first) is exactly the uninstallers' line:
/// `crossfx.exe --uninstalling`. Anything else is an ordinary start, which the command line's own
/// parser reads (and refuses an unknown `--uninstalling` on).
#[must_use]
pub fn uninstalling(args: &[OsString]) -> bool {
    matches!(args, [_, flag] if flag == UNINSTALLING_FLAG)
}

/// The name of the lock that one repair of the user's files holds at a time: the guard's after a
/// crash and `--uninstalling`'s, which would otherwise read and write `fxsound-level.toml` and
/// `claimed-defaults.toml` together when an uninstaller closes a CrossFX whose guard then repairs.
/// `Global\CrossFX-repair-<SID>`: one for the user's account across sessions, whatever session an
/// uninstaller's process is given; made with a descriptor that lets only that account in.
#[must_use]
pub fn repair_lock_name(sid: &str) -> String {
    format!("Global\\CrossFX-repair-{sid}")
}

/// What the guard knows when its parent has ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// The parent's exit code (`GetExitCodeProcess`).
    pub exit_code: u32,
    /// How long the parent ran: its exit time less its creation time (`GetProcessTimes`).
    pub ran_for: Duration,
    /// The session is ending, or the guard was asked to close.
    pub session_ending: bool,
    /// The original FxSound runs.
    pub original_running: bool,
    /// Another CrossFX instance answers on the control pipe.
    pub another_instance: bool,
    /// The user chose to quit before the parent ended: the application set the guard's quit event
    /// ([`quit_event_name`]). Holds the restart back, not the repair.
    pub quit_asked: bool,
    /// The claimed-defaults record names an endpoint for either lane.
    pub record_holds_claims: bool,
    /// The last restart, as the mark says; `None` for no mark, or one that cannot be read.
    pub last_restart: Option<SystemTime>,
    /// Now.
    pub now: SystemTime,
}

/// What the guard does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Plan {
    /// Give back the defaults the record says a lane held.
    pub repair: bool,
    /// Start CrossFX again, once.
    pub restart: bool,
    /// Write a disengaged APO blob to every registered endpoint, whenever the guard is free (not
    /// another CrossFX instance or the original FxSound running), independent of the claimed-defaults
    /// record (rev 4 R4-D40, TECH-12).
    pub disengage_apo: bool,
}

/// The guard's decision on `facts` (module docs).
#[must_use]
pub fn decide(facts: &Facts) -> Plan {
    let free = !facts.session_ending && !facts.original_running && !facts.another_instance;
    Plan {
        repair: free && facts.record_holds_claims,
        restart: free
            && !facts.quit_asked
            && is_exception(facts.exit_code)
            && facts.ran_for >= MIN_RUN
            && !recent(facts.last_restart, facts.now),
        disengage_apo: free,
    }
}

/// Whether a restart at `last` was within [`RESTART_GAP`] of `now`. A mark further than that in
/// the future — the clock put back, or a mark not of this machine's making — says nothing, as an
/// unreadable one does: it never holds every later restart back.
#[must_use]
pub fn recent(last: Option<SystemTime>, now: SystemTime) -> bool {
    last.is_some_and(|last| {
        let apart = now
            .duration_since(last)
            .unwrap_or_else(|ahead| ahead.duration());
        apart <= RESTART_GAP
    })
}

/// Carry `facts`' plan out: the repair first, then — the mark written before — the restart. What
/// was done: a restart whose mark could not be written is not made, and one that `start` could not
/// make is logged.
///
/// `leaving` is asked after the repair and before the mark: whether the session began to end, or
/// the guard was asked to close, while the repair ran (the guard pumps its window's messages
/// there). Then there is no restart and no mark — a restart into an ending session would only be
/// ended with it, and its mark would hold back a real crash's restart after the next sign-in.
pub fn conclude(
    facts: &Facts,
    mark: &Mark,
    disengage_apo: impl FnOnce() -> bool,
    repair: impl FnOnce(),
    leaving: impl FnOnce() -> bool,
    start: impl FnOnce() -> std::io::Result<()>,
) -> Plan {
    let mut plan = decide(facts);
    log::info!(
        "guard: the parent ended with {:#010x} after {} s; disengage_apo {}, repair {}, restart {}",
        facts.exit_code,
        facts.ran_for.as_secs(),
        plan.disengage_apo,
        plan.repair,
        plan.restart
    );
    if facts.quit_asked && is_exception(facts.exit_code) {
        log::info!("guard: the user had chosen to quit: no restart");
    }
    if plan.disengage_apo {
        if disengage_apo() {
            log::info!("guard: APO disengaged on every registered endpoint");
        } else {
            log::warn!(
                "guard: the APO could not be disengaged on every registered endpoint; the lease remains the backstop"
            );
        }
    }
    if plan.repair {
        repair();
    }
    if plan.restart && leaving() {
        log::info!("guard: the session ends (or the guard is closed): no restart");
        plan.restart = false;
    }
    if plan.restart {
        if let Err(error) = mark.write(facts.now) {
            log::warn!("guard: the restart's mark cannot be written ({error}): no restart");
            plan.restart = false;
        } else if let Err(error) = start() {
            log::warn!("guard: CrossFX could not be started again: {error}");
        } else {
            log::info!("guard: CrossFX started again after an unexpected stop");
        }
    }
    plan
}

/// The mark of the last restart after a crash: `guard-restart.toml` in CrossFX's local folder,
/// holding the UTC time of that restart.
///
/// ```toml
/// restarted = "2026-11-30T12:00:00.0000000Z"
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    /// `None` when Windows names no local application data folder: then no mark can be kept, and
    /// no restart is made.
    path: Option<PathBuf>,
}

impl Mark {
    /// The user's mark, in `%LOCALAPPDATA%\CrossFX` (`Settings::local_dir`): the folder the shell
    /// names, not the environment.
    #[must_use]
    pub fn of_user() -> Self {
        Self {
            path: crossfx_core::Settings::local_dir().map(|dir| dir.join(MARK_FILE)),
        }
    }

    /// A mark at `path`: a test's own.
    #[must_use]
    pub const fn at(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    /// Where it is kept.
    #[must_use]
    pub fn path(&self) -> Option<&std::path::Path> {
        self.path.as_deref()
    }

    /// The last restart; `None` for none, or a mark that cannot be read.
    #[must_use]
    pub fn read(&self) -> Option<SystemTime> {
        let text = std::fs::read_to_string(self.path.as_ref()?).ok()?;
        parse_mark(&text)
    }

    /// Keep `at` as the last restart, replacing the mark whole.
    ///
    /// # Errors
    /// When there is no folder for it, or it cannot be written.
    pub fn write(&self, at: SystemTime) -> std::io::Result<()> {
        let path = self
            .path
            .as_ref()
            .ok_or_else(|| std::io::Error::other("no local application data folder"))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let temporary = path.with_extension("toml.tmp");
        std::fs::write(&temporary, render_mark(at))?;
        std::fs::rename(&temporary, path)
    }
}

/// 100 ns ticks from 1601-01-01 to 1970-01-01: a FILETIME's epoch.
const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;

/// `at` as a FILETIME.
fn filetime(at: SystemTime) -> u64 {
    let since = at.duration_since(UNIX_EPOCH).unwrap_or_default();
    let ticks = since.as_secs() * 10_000_000 + u64::from(since.subsec_nanos() / 100);
    UNIX_EPOCH_TICKS.saturating_add(ticks)
}

/// The mark's text for a restart at `at`.
#[must_use]
pub fn render_mark(at: SystemTime) -> String {
    format!(
        "# The last time CrossFX's guard started CrossFX again after an unexpected stop: the next\n\
         # such restart waits 10 minutes from it. Written by CrossFX itself.\n\
         restarted = \"{}\"\n",
        crossfx_core::fxvad::filetime_to_iso(filetime(at))
    )
}

/// The restart a mark's `text` names; `None` for any other text.
#[must_use]
pub fn parse_mark(text: &str) -> Option<SystemTime> {
    let table: toml::Table = text.parse().ok()?;
    let ticks = crossfx_core::fxvad::iso_to_filetime(table.get("restarted")?.as_str()?)?;
    let since = ticks.checked_sub(UNIX_EPOCH_TICKS)?;
    UNIX_EPOCH.checked_add(Duration::from_nanos(since.checked_mul(100)?))
}

#[cfg(test)]
mod tests;
