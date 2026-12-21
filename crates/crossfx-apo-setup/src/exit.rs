//! The helper's exit codes (APO design rev 4 R4-D41): what the app, the installers and the tests
//! map to their texts. `0` changed, `2` nothing to do, `3` pending removal (phase 1 cleared the
//! endpoint lists, phase 2 waits for a Windows restart; installers must keep the helper and DLL
//! loadable until the scheduled finalizer finishes), `10` refused (not elevated, wrong place,
//! unsupported host, missing console user SID, bad arguments), `11` wrong architecture or the DLL
//! missing/invalid, `12` journal tampered/unrecoverable (register/repair and `--record-id` refuse
//! without writes; full remove/unhook rescan), `13` time limit (hardening), `20` failed.

use std::fmt;

/// One exit code of the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Exit {
    /// 0: changed (registered, repaired, removed, unhooked, rolled back, or a pending cleanup
    /// finalized); `plan`/`status`/`--version` succeeded.
    Changed,
    /// 2: nothing to do (already registered and unchanged, nothing registered, a no-op
    /// `register --from-installer`, or a rollback with nothing of that run in the journal).
    Nothing,
    /// 3: pending removal: phase 1 cleared the endpoint lists, but COM/AudioEngine, context keys,
    /// the journal and `EngineState` wait for an Audiosrv restart (or the scheduled finalizer
    /// after Windows restarts). Distinct from 0/2 so installers never delete the helper and DLL
    /// while the registration is still loadable; a later `remove`/`unhook --restart-audio` or the
    /// finalizer completes phase 2.
    PendingRemoval,
    /// 10: refused: not elevated, not `<ProgramFiles>\CrossFX\crossfx-apo-setup.exe`, Windows 10 /
    /// ARM64 / SAC enforcing (explicit register/repair), console user SID missing for registration,
    /// or bad arguments (including `--dll`).
    Refused,
    /// 11: the APO DLL is missing or its PE machine is not the native machine.
    WrongArchOrDll,
    /// 12: the admin-only journal value is tampered or of an unknown format: refused without
    /// writes (full `remove`/`unhook` rescan instead).
    JournalTampered,
    /// 13: the time limit was reached, or the single-run lock is held by another run.
    TimeLimit,
    /// 20: failed (rolled back what it could; `EngineState.LastError`/`LastOutcome` carry the
    /// short step code and outcome).
    Failed,
}

impl Exit {
    /// Every code, in the table's order.
    pub const ALL: [Self; 8] = [
        Self::Changed,
        Self::Nothing,
        Self::PendingRemoval,
        Self::Refused,
        Self::WrongArchOrDll,
        Self::JournalTampered,
        Self::TimeLimit,
        Self::Failed,
    ];

    /// The process exit code.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            Self::Changed => 0,
            Self::Nothing => 2,
            Self::PendingRemoval => 3,
            Self::Refused => crossfx_hardening::EXIT_REFUSED,
            Self::WrongArchOrDll => 11,
            Self::JournalTampered => 12,
            Self::TimeLimit => crossfx_hardening::EXIT_TIME_LIMIT,
            Self::Failed => 20,
        }
    }

    /// The code a refusal of the hardening crate maps to: 13 for a time-out or a busy lock, 10
    /// for everything else.
    #[must_use]
    pub fn of_refusal(refusal: &crossfx_hardening::Refusal) -> Self {
        if refusal.exit_code() == crossfx_hardening::EXIT_TIME_LIMIT {
            Self::TimeLimit
        } else {
            Self::Refused
        }
    }

    /// One line for the log: what the code means.
    #[must_use]
    pub const fn meaning(self) -> &'static str {
        match self {
            Self::Changed => "changed",
            Self::Nothing => "nothing to do",
            Self::PendingRemoval => {
                "pending removal: the endpoint lists are clear; the rest finishes after a Windows restart"
            }
            Self::Refused => {
                "refused (not elevated, not in place, unsupported host, console user SID missing, \
                 or bad arguments)"
            }
            Self::WrongArchOrDll => {
                "the APO DLL is missing or its architecture is not this machine's"
            }
            Self::JournalTampered => "the journal is tampered or of an unknown format",
            Self::TimeLimit => "the time limit was reached or another run holds the lock",
            Self::Failed => "failed (rolled back what it could)",
        }
    }
}

impl fmt::Display for Exit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.code(), self.meaning())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_codes_are_the_rev4_table() {
        let codes: Vec<u8> = Exit::ALL.iter().map(|e| e.code()).collect();
        assert_eq!(codes, [0, 2, 3, 10, 11, 12, 13, 20]);
        assert_eq!(Exit::PendingRemoval.code(), 3);
    }

    #[test]
    fn refusal_maps_by_the_hardening_exit_code() {
        use crossfx_hardening::{Refusal, lock::LockError};
        assert_eq!(Exit::of_refusal(&Refusal::NotElevated), Exit::Refused);
        assert_eq!(
            Exit::of_refusal(&Refusal::Lock(LockError::Busy)),
            Exit::TimeLimit
        );
        assert!(Exit::Failed.to_string().starts_with("20 ("));
    }
}
