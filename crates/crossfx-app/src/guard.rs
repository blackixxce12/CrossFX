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
//!      `taskkill /F` and Task Manager's "End task" give — that is the user's choice — nor 0 or any
//!      other code;
//!   2. the parent ran at least [`MIN_RUN`];
//!   3. the last such restart was more than [`RESTART_GAP`] ago, by the mark ([`Mark`],
//!      `guard-restart.toml` in `Settings::local_dir()`; absent or unreadable counts as long ago),
//!      which is written **before** the start, so that a restarted instance crashing at once cannot
//!      loop — and a mark that cannot be written is no restart;
//!   4. the guard's own exceptions: no session end (the guard leaves at `WM_QUERYENDSESSION`,
//!      `WM_ENDSESSION` and `WM_CLOSE`, so an install, upgrade, uninstall or Restart Manager
//!      shutdown never gets here), the original FxSound does not run, and no other CrossFX
//!      instance answers on the control pipe.
//!
//! The same three exceptions hold back the repair: the original's defaults are its own, and a
//! CrossFX that answers has its own lanes and its own start-up repair.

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
#[must_use]
pub const fn is_exception(code: u32) -> bool {
    code >> 30 == 0b11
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
}

/// The guard's decision on `facts` (module docs).
#[must_use]
pub fn decide(facts: &Facts) -> Plan {
    let free = !facts.session_ending && !facts.original_running && !facts.another_instance;
    Plan {
        repair: free && facts.record_holds_claims,
        restart: free
            && is_exception(facts.exit_code)
            && facts.ran_for >= MIN_RUN
            && !recent(facts.last_restart, facts.now),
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
pub fn conclude(
    facts: &Facts,
    mark: &Mark,
    repair: impl FnOnce(),
    start: impl FnOnce() -> std::io::Result<()>,
) -> Plan {
    let mut plan = decide(facts);
    log::info!(
        "guard: the parent ended with {:#010x} after {} s; repair {}, restart {}",
        facts.exit_code,
        facts.ran_for.as_secs(),
        plan.repair,
        plan.restart
    );
    if plan.repair {
        repair();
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
