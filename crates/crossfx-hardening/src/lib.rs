//! The hardening CrossFX's elevated helpers share (driver design rev 3 §3.2 item 7, K15; the APO
//! design §4.2): `crossfx-driver-setup.exe` links it in 1.1.0, `crossfx-apo-setup.exe` from 1.2.0.
//!
//! An elevated helper runs with an administrator's rights from a folder a standard user cannot
//! write, so everything a standard user *can* reach is a way in: the environment the elevation
//! inherits, the folder the image is started from, the DLL search, a named object, a registry key
//! left behind. This crate closes those once, for both helpers:
//!
//! - [`place`]: the helper runs only as `<Program Files>\CrossFX\<its name>`, the folder named by
//!   the known-folder API (never by the `ProgramFiles` variable), the image's path resolved through
//!   8.3 names, `\\?\` forms and reparse points, and compared as a whole path (exit 10);
//! - [`dll`]: `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)`, the helper's first call,
//!   before any delay-loaded import; the link flag and the delay-load list the build and CI's
//!   import-table check (T-B6) use;
//! - [`lock`]: the single-run lock in a private namespace bounded by `BUILTIN\Administrators`,
//!   which an unelevated process can neither create nor open, so it cannot be squatted; separate
//!   from the lanes' `Global\CrossFX.Lane.<hash>` hand-over mutex;
//! - [`journal`]: the write-ahead rules — intent written and read back before the step it
//!   announces, idempotent steps (the release build aborts on a panic), the protected key read back
//!   after its DACL is set, a record version never lowered;
//! - [`deadline`]: the bounded run time (exit 13);
//! - [`eligible`]: user-writable data only ever selects among what the helper found eligible;
//! - [`elevation`]: whether the process token is elevated (exit 10 for a mutating verb without).
//!
//! Windows only: on every other target this library is empty.
//!
//! The system calls sit behind small functions or traits, so that the rules are tested on facts
//! and fakes; the tests that use the real system only read (the known folder, the file system's
//! own resolution of a junction in a scratch folder) or run in a child process of their own (the
//! DLL search).

// Elsewhere the modules the docs above link to do not exist: the links stay, unresolved there.
#![cfg_attr(not(windows), allow(rustdoc::broken_intra_doc_links))]
#![cfg(windows)]
#![deny(unsafe_code)]

pub mod deadline;
pub mod dll;
pub mod elevation;
pub mod eligible;
pub mod journal;
pub mod lock;
pub mod place;

use std::fmt;

/// The helpers' exit code for "not elevated, or not in its place" (driver design rev 2 §3.2.6):
/// also every refusal of this crate's checks that is not a time-out.
pub const EXIT_REFUSED: u8 = 10;

/// The helpers' exit code for "the time limit was reached; the next run finishes or undoes it"
/// (rev 2 §3.2.6): also a single-run lock still held by another run when the time is up.
pub const EXIT_TIME_LIMIT: u8 = 13;

/// Why a helper refuses to go on, with its exit code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// A mutating verb without an elevated token.
    NotElevated,
    /// Not the installed image ([`place`]).
    Place(place::PlaceRefusal),
    /// The single-run lock ([`lock`]).
    Lock(lock::LockError),
    /// The run's time is up ([`deadline`]).
    TimedOut(deadline::TimedOut),
    /// A security setting the helper relies on could not be made (the DLL search, the journal's
    /// key): the call and its Windows error.
    System {
        /// What was being done.
        call: &'static str,
        /// The Windows error code.
        code: u32,
    },
}

impl Refusal {
    /// The helper's exit code for it: [`EXIT_TIME_LIMIT`] for a time-out or a lock another run
    /// still holds, [`EXIT_REFUSED`] for everything else.
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::TimedOut(_) | Self::Lock(lock::LockError::Busy) => EXIT_TIME_LIMIT,
            Self::NotElevated | Self::Place(_) | Self::Lock(_) | Self::System { .. } => {
                EXIT_REFUSED
            }
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotElevated => f.write_str("not elevated: this verb needs an administrator"),
            Self::Place(refusal) => write!(f, "not in its place: {refusal}"),
            Self::Lock(error) => write!(f, "single-run lock: {error}"),
            Self::TimedOut(timed_out) => write!(f, "{timed_out}"),
            Self::System { call, code } => write!(f, "{call} failed (Windows error {code})"),
        }
    }
}

impl std::error::Error for Refusal {}

impl From<place::PlaceRefusal> for Refusal {
    fn from(refusal: place::PlaceRefusal) -> Self {
        Self::Place(refusal)
    }
}

impl From<lock::LockError> for Refusal {
    fn from(error: lock::LockError) -> Self {
        Self::Lock(error)
    }
}

impl From<deadline::TimedOut> for Refusal {
    fn from(timed_out: deadline::TimedOut) -> Self {
        Self::TimedOut(timed_out)
    }
}

/// `text` as a NUL-terminated wide string.
pub(crate) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exit_codes_are_the_helpers_table() {
        // rev 2 §3.2.6: 10 "not elevated, or not in its place", 13 "the time limit was reached".
        assert_eq!(EXIT_REFUSED, 10);
        assert_eq!(EXIT_TIME_LIMIT, 13);
        // 13 is one of the failed-install outcomes the app reads back (`install_failed`).
        assert!(crossfx_core::fxvad::OUTCOME_FAILURES.contains(&u32::from(EXIT_TIME_LIMIT)));
        assert!(!crossfx_core::fxvad::OUTCOME_FAILURES.contains(&u32::from(EXIT_REFUSED)));
    }

    #[test]
    fn every_refusal_maps_to_ten_but_time_outs_and_a_busy_lock() {
        let place = Refusal::Place(place::PlaceRefusal::Network {
            path: r"\\server\share\x.exe".into(),
        });
        assert_eq!(place.exit_code(), 10);
        assert_eq!(Refusal::NotElevated.exit_code(), 10);
        assert_eq!(
            Refusal::Lock(lock::LockError::NotAdministrator).exit_code(),
            10
        );
        assert_eq!(
            Refusal::Lock(lock::LockError::Os { call: "x", code: 5 }).exit_code(),
            10
        );
        assert_eq!(Refusal::System { call: "x", code: 1 }.exit_code(), 10);
        assert_eq!(Refusal::Lock(lock::LockError::Busy).exit_code(), 13);
        let timed_out = Refusal::TimedOut(deadline::TimedOut {
            at: "E4".into(),
            limit: std::time::Duration::from_secs(180),
        });
        assert_eq!(timed_out.exit_code(), 13);
        assert!(timed_out.to_string().contains("E4"));
    }
}
