//! The crash-test build (the driver design §4.8, "The live check T-M8a"; D30, the owner's ДР-6 (б),
//! OD30; T-C15, T-B10, T-R10): a build that crashes on purpose, so that the crash guard's restart
//! after a crash (item 3.15's 18.4) can be checked on a GitHub runner (the leg T-C15) and once
//! live on the owner's PC (T-M8a). It is never released.
//!
//! **What it is.** The cargo feature `crash-test` of `crossfx-app`, Windows only — on Linux it
//! compiles to nothing. With it, the main application instance (the tray app with its engine),
//! started **without** `--after-crash`, starts one timer thread that panics [`DELAY`] after `main`
//! started, with [`MESSAGE`]. The panic goes through the panic hook like any other; the release
//! profile's `panic = "abort"` then ends the process through `__fastfail`, exit code `0xC0000409`,
//! which 18.4 counts as a crash (code 1 would be `taskkill`). A build with unwinding panics (a
//! debug build) is ended the same way after the hook has run ([`std::process::abort`]).
//!
//! **Where the timer is never started** (scope fix round 5, R4-1; round 2, V1-4): under `--guard`
//! (the guard is the same image and must outlive its parent to repair and restart it), under
//! `--after-crash` (the restarted instance runs until it is ended), and in any call that is not
//! the main instance — `--self-test`, `--version`, `--help`, a `--status` or `--watch` answered
//! by or forwarded to a running instance, a line that only hands its command over the control
//! pipe, or one answered from the files on disk without an instance. [`arms`] is that decision;
//! `main` asks it once, after the command line is parsed and the single-instance check has kept
//! this process, and nowhere else.
//!
//! **How it stays out of releases** (T-B10, T-R10):
//! - `--version` and the About line say [`VERSION_NOTE`] ([`CLI_VERSION`], [`display_version`]);
//!   `packaging/windows/build-windows.ps1 -CrashTest` stamps the installer `<version>-crashtest`
//!   and names its one file `crossfx-<version>-crashtest-windows-x64-setup.exe`, which goes only
//!   into the driver gate's kit artefact;
//! - the feature compiles in a marker string, the name of the build's flag in capitals, which no
//!   other build has; `packaging/windows/payload-checks.ps1` (`$CrashTestMarker`) scans every
//!   Windows payload a release can carry for it — the stage the setup program is built from, the
//!   `.msi`'s administrative image, the `.zip` — and fails the job on a hit;
//! - under `CROSSFX_RELEASE_BUILD=1`, which the release workflow sets on every job,
//!   `build-windows.ps1` refuses `-CrashTest` and this crate's build script refuses the feature.
//!
//! The marker is written out only inside the feature's code: a build without the feature must not
//! hold its bytes anywhere (`CHANGELOG.md`, compiled in, included), which T-B10 checks on every
//! build and `tests/crash_test_build.rs` checks on the files compiled in.

use std::time::Duration;

/// How long after `main` started the crash-test build panics: past 18.4's least run of 60 s
/// (`crate::guard::MIN_RUN`), as the guard reads it from the process's own times.
pub const DELAY: Duration = Duration::from_secs(61);

/// The deliberate panic's message, which `last-panic.txt` and the logs show.
pub const MESSAGE: &str = "crash-test build: deliberate panic";

/// What `--version` and the About line add in the crash-test build.
pub const VERSION_NOTE: &str = "crash-test build, not for release";

/// Whether this binary is the crash-test build: the feature, on Windows.
pub const ENABLED: bool = cfg!(all(windows, feature = "crash-test"));

/// `crossfx --version`'s version: the package's, and in the crash-test build with
/// [`VERSION_NOTE`] after it (`crossfx 1.1.0 (crash-test build, not for release)`).
#[cfg(not(all(windows, feature = "crash-test")))]
pub const CLI_VERSION: &str = env!("CARGO_PKG_VERSION");
/// `crossfx --version`'s version: the package's, and in the crash-test build with
/// [`VERSION_NOTE`] after it (`crossfx 1.1.0 (crash-test build, not for release)`).
#[cfg(all(windows, feature = "crash-test"))]
pub const CLI_VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION"),
    " (crash-test build, not for release)"
);

/// The version the About line shows: [`CLI_VERSION`].
#[must_use]
pub fn display_version() -> String {
    CLI_VERSION.to_owned()
}

/// How this process was started, as far as the crash-test timer cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// `crossfx.exe --guard <pid>`: the crash guard of a running instance.
    Guard,
    /// `--self-test`, `--version` or `--help`: answered and gone before any instance.
    Report,
    /// Another instance runs: the line was forwarded to it, or `--watch` follows it.
    Forwarded,
    /// No instance runs and the line is answered without one (`--status`, `--watch` and `--quit`
    /// say so, `--list-apps` reads the store on disk, a lone `--forget-device`).
    AnsweredWithoutAnInstance,
    /// The main application instance: this process kept the single-instance channel and starts
    /// the engine, the tray and the window. `after_crash` is `--after-crash`.
    Main {
        /// Started by the crash guard after a crash (`--hide --after-crash`).
        after_crash: bool,
    },
}

/// Whether the crash-test build starts its timer in a process started so (R4-1): only in the main
/// application instance, and never in the one the guard restarted after a crash.
#[must_use]
pub const fn arms(start: Start) -> bool {
    matches!(start, Start::Main { after_crash: false })
}

/// The crash-test build's marker (T-B10): compiled into this build only.
#[cfg(all(windows, feature = "crash-test"))]
const MARKER: &str = "CROSSFX_CRASH_TEST_BUILD";

/// Starts the timer that ends this process [`DELAY`] after `started` with a panic ([`MESSAGE`]).
/// Only for a start [`arms`] says yes to; `main` calls it at most once.
#[cfg(all(windows, feature = "crash-test"))]
pub fn arm(started: std::time::Instant) {
    // Read through `black_box`, so that the marker's bytes stay in the binary whatever the
    // optimiser makes of the log line (T-B10 looks for them).
    let marker = std::hint::black_box(MARKER);
    log::warn!(
        "{marker}: {VERSION_NOTE}; it panics {} s after its start",
        DELAY.as_secs()
    );
    let spawned = std::thread::Builder::new()
        .name("crash-test".into())
        .spawn(move || {
            std::thread::sleep(DELAY.saturating_sub(started.elapsed()));
            log::warn!("{marker}: {MESSAGE}");
            // The hook runs either way; with `panic = "abort"` (every release-profile build) the
            // panic ends the process itself, and with unwinding the abort below does, so the exit
            // code is `__fastfail`'s 0xC0000409 in both.
            let _ = std::panic::catch_unwind(|| panic!("{MESSAGE}"));
            std::process::abort();
        });
    if let Err(err) = spawned {
        log::error!("{marker}: the crash-test timer did not start: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R4-1 and V1-4: the main instance alone, and not after a crash.
    #[test]
    fn only_the_main_instance_started_without_after_crash_arms_the_timer() {
        assert!(arms(Start::Main { after_crash: false }));
        for start in [
            Start::Main { after_crash: true },
            Start::Guard,
            Start::Report,
            Start::Forwarded,
            Start::AnsweredWithoutAnInstance,
        ] {
            assert!(!arms(start), "{start:?}");
        }
    }

    /// 18.4 restarts only a parent that ran at least a minute; the deliberate crash comes after.
    #[test]
    fn the_crash_comes_after_the_least_run_a_restart_needs() {
        assert!(DELAY > crate::guard::MIN_RUN);
        assert_eq!(DELAY, Duration::from_secs(61));
    }

    /// The version a build shows: the package's, and in the crash-test build (Windows; on Linux
    /// the feature is nothing) with the note. A test build is the default build: no feature, the
    /// package's own version, no note.
    #[test]
    fn the_version_says_whether_this_is_the_crash_test_build() {
        let version = env!("CARGO_PKG_VERSION");
        let crash_test = format!("{version} ({VERSION_NOTE})");
        let want = if ENABLED {
            crash_test.as_str()
        } else {
            version
        };
        assert_eq!(CLI_VERSION, want);
        assert_eq!(display_version(), want);
    }

    /// The default build, which every test run but CI's crash-test leg is, is not the crash-test
    /// build.
    #[cfg(not(feature = "crash-test"))]
    #[test]
    fn a_build_without_the_feature_says_its_plain_version() {
        assert_eq!(CLI_VERSION, env!("CARGO_PKG_VERSION"));
    }
}
