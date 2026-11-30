//! The default devices at the first installation (driver design rev 3 §3.2 item 9, D28): what E0
//! records and what E6 restores.
//!
//! **Stage 4 of wave 2 leaves this as the safe interim; stage 5 (W2's first defaults) fills it.**
//! Until then the helper reads no role and moves none: it records `DefaultsBefore` as none for all
//! three roles, `DefaultsUser` as none and `DefaultsRestore = pending` — exactly the record the
//! design prescribes where no user account can be named (scope fix round 3, V2-2). The engine's
//! start-time one-shot (wave 1, §4.5 rule 1) then puts every role still on the FxSound endpoint back
//! to its fallback target in the console session's engine and seeds nothing, so no role,
//! communications included, stays on the FxSound endpoint, and nothing is applied to a wrong
//! account.

use crossfx_core::fxvad::{DefaultsBefore, DefaultsRestore, RecordData};

use crate::os::Os;

/// What E0 records about the defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtE0 {
    /// `DefaultsBefore`.
    pub before: DefaultsBefore,
    /// `DefaultsUser`.
    pub user: Option<String>,
    /// `DefaultsRestore` as E0b writes it: `pending` until E6 says otherwise.
    pub restore: DefaultsRestore,
}

/// E0: the defaults to record (the interim of the module docs).
pub fn at_e0(_os: &mut impl Os) -> AtE0 {
    AtE0 {
        before: DefaultsBefore::default(),
        user: None,
        restore: DefaultsRestore::Pending,
    }
}

/// After E5, the settle window and the restore; the `DefaultsRestore` E6 writes. The interim
/// restores nothing and leaves the record `pending`.
pub fn after_install(_os: &mut impl Os, _record: &RecordData, _reboot: bool) -> DefaultsRestore {
    DefaultsRestore::Pending
}
