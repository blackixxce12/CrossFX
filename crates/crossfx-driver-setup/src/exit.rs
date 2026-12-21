//! The helper's exit codes (driver design rev 2 §3.2.6, rev 3 §3.2 items 1 and 3): what the setup
//! and the uninstallers map to their texts. Exit 14 is withdrawn (the owner's decision of
//! 2026-11-29, OD23) and stays unused; exit 9 is new in rev 3 (`remove` while only a program named
//! `FxSound.exe` runs).

use std::fmt;

/// One exit code of the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Exit {
    /// 0: changed (installed, updated, repaired or removed); `plan --summary`: would install a new
    /// device; `--dry-run`: would remove CrossFX's device.
    Changed,
    /// 2: nothing to do: CrossFX's device is current, there is no record, `--owned-only` found
    /// nothing of CrossFX's, or `rollback` found no run of that id.
    Nothing,
    /// 3: kept: the original FxSound is installed.
    FxsoundInstalled,
    /// 4: `--dry-run` only: `remove` had better keep CrossFX's device (the installers answer
    /// `forget`): another program has installed a driver on it since (R2b).
    SharedDevice,
    /// 5: nothing: an FxSound driver installed by another program is present and working.
    OtherWorking,
    /// 6: nothing: an FxSound driver installed by another program is present but not working.
    OtherNotWorking,
    /// 7: nothing: CrossFX's device is disabled (the user's choice).
    Disabled,
    /// 8: `plan --summary` only: would update or repair CrossFX's device.
    WouldUpdate,
    /// 9: `remove`/`forget` only: a program named `FxSound.exe` is running, but no FxSound product
    /// is registered; nothing changed, the record and the devnode stay.
    FxsoundRunning,
    /// 10: not elevated, or not in its place (and every other refusal of the hardening crate).
    Refused,
    /// 11: wrong architecture.
    WrongArch,
    /// 12: `install` only: a package file is absent or its hash differs.
    PackageDamaged,
    /// 13: the time limit was reached; the next run finishes or undoes it.
    TimeLimit,
    /// 15: CrossFX runs in a session nobody is at (another user's, or one switched away from):
    /// `remove` and `remove --dry-run` keep CrossFX's device (R2d). Not a refusal of the user's:
    /// the installers answer `forget`, which keeps the device, and the app never offers to remove
    /// it there.
    Unattended,
    /// 20: failed and rolled back.
    Failed,
    /// 21: the rollback is incomplete.
    RollbackIncomplete,
    /// 30: done, restart needed.
    RestartNeeded,
}

impl Exit {
    /// Every code, in the table's order.
    pub const ALL: [Self; 17] = [
        Self::Changed,
        Self::Nothing,
        Self::FxsoundInstalled,
        Self::SharedDevice,
        Self::OtherWorking,
        Self::OtherNotWorking,
        Self::Disabled,
        Self::WouldUpdate,
        Self::FxsoundRunning,
        Self::Refused,
        Self::WrongArch,
        Self::PackageDamaged,
        Self::TimeLimit,
        Self::Unattended,
        Self::Failed,
        Self::RollbackIncomplete,
        Self::RestartNeeded,
    ];

    /// The process exit code.
    #[must_use]
    pub const fn code(self) -> u8 {
        match self {
            Self::Changed => 0,
            Self::Nothing => 2,
            Self::FxsoundInstalled => 3,
            Self::SharedDevice => 4,
            Self::OtherWorking => 5,
            Self::OtherNotWorking => 6,
            Self::Disabled => 7,
            Self::WouldUpdate => 8,
            Self::FxsoundRunning => 9,
            Self::Refused => crossfx_hardening::EXIT_REFUSED,
            Self::WrongArch => 11,
            Self::PackageDamaged => 12,
            Self::TimeLimit => crossfx_hardening::EXIT_TIME_LIMIT,
            Self::Unattended => 15,
            Self::Failed => 20,
            Self::RollbackIncomplete => 21,
            Self::RestartNeeded => 30,
        }
    }

    /// The code a refusal of the hardening crate maps to: 13 for a time-out or a busy lock,
    /// 10 for everything else.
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
            Self::FxsoundInstalled => "kept: the original FxSound is installed",
            Self::SharedDevice => {
                "CrossFX's device should stay: another program has installed a driver on it since"
            }
            Self::OtherWorking => {
                "an FxSound driver installed by another program is present and working"
            }
            Self::OtherNotWorking => {
                "an FxSound driver installed by another program is present but not working"
            }
            Self::Disabled => "CrossFX's FxSound driver device is disabled; left so",
            Self::WouldUpdate => "would update or repair CrossFX's device",
            Self::FxsoundRunning => {
                "a program named FxSound.exe is running; close it and retry (nothing changed)"
            }
            Self::Refused => "not elevated, or not in its place",
            Self::WrongArch => "wrong architecture",
            Self::PackageDamaged => "a package file is absent or its hash differs",
            Self::TimeLimit => {
                "the time limit was reached; run the setup again to complete or undo it"
            }
            Self::Unattended => {
                "CrossFX runs in a session nobody is at; the device stays: forget keeps it"
            }
            Self::Failed => "failed and rolled back",
            Self::RollbackIncomplete => "failed; the rollback is incomplete",
            Self::RestartNeeded => "done; a restart is needed",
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
    fn t_u4_the_codes_are_the_tables_and_14_is_never_used() {
        let codes: Vec<u8> = Exit::ALL.iter().map(|e| e.code()).collect();
        assert_eq!(
            codes,
            [0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15, 20, 21, 30],
            "rev 2 §3.2.6 plus rev 3's exit 9"
        );
        assert!(!codes.contains(&14), "exit 14 is withdrawn (OD23)");
        assert_eq!(Exit::Unattended.code(), 15);
        // The failures the app reads back as `install_failed`, and the restart.
        let failures: Vec<u32> = [
            Exit::PackageDamaged,
            Exit::TimeLimit,
            Exit::Failed,
            Exit::RollbackIncomplete,
        ]
        .iter()
        .map(|e| u32::from(e.code()))
        .collect();
        assert_eq!(failures, crossfx_core::fxvad::OUTCOME_FAILURES);
        // What the installers record when the helper left no outcome (R2): its own "failed".
        assert_eq!(
            u32::from(Exit::Failed.code()),
            crossfx_core::fxvad::OUTCOME_INSTALLER_FAILED
        );
        assert_eq!(
            u32::from(Exit::RestartNeeded.code()),
            crossfx_core::fxvad::OUTCOME_RESTART_PENDING
        );
    }

    #[test]
    fn refusals_map_to_ten_or_thirteen() {
        use crossfx_hardening::{Refusal, lock::LockError};
        assert_eq!(Exit::of_refusal(&Refusal::NotElevated), Exit::Refused);
        assert_eq!(
            Exit::of_refusal(&Refusal::Lock(LockError::Busy)),
            Exit::TimeLimit
        );
        assert!(Exit::FxsoundRunning.to_string().starts_with("9 ("));
    }
}
