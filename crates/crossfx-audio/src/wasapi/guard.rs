//! What the crash guard asks of the audio side (the driver design §4.8, D14, K10).
//!
//! The guard is `crossfx.exe --guard <pid>`, one per CrossFX instance on Windows, started as the
//! engine starts whatever the sound mode, `none` included (the application's `win::guard`). When
//! its parent ends without handing its defaults back — killed, or aborted by a panic — the
//! claimed-defaults record (`record`) still names the endpoint a lane held them on, and the
//! guard runs the start-up repair once, here: every default left on a virtual endpoint goes back
//! to the device the rules remember, the settings' remembered defaults among them, as the next
//! start of CrossFX would have done (`Engine::repair_once`). A real device the user had levelled, still
//! at the full level CrossFX gave it, is first lowered to what was heard (`levelling`). Nothing else of the engine
//! runs: no lane is attached, no stream opened, no default claimed.
//!
//! A clean exit hands every claim back and strikes it from the record, so a record with a claim
//! in it is what tells the guard there is something to repair; the user's own cable defaults the
//! record keeps besides are no claim.

use super::{AudioError, StartOptions, com, level, original, record};
use crate::per_direction::PerDirection;

/// Whether a run ended without handing back: CrossFX's record of the defaults it holds names an
/// endpoint for either lane, or a real device the user had levelled is up (`levelling`). Read only.
#[must_use]
pub fn record_holds_claims() -> bool {
    record::Record::of_user()
        .read()
        .claimed
        .iter()
        .any(|(_, endpoint)| endpoint.is_some())
        || level::LevelFile::of_user()
            .read()
            .levelled
            .is_some_and(|levelled| levelled.one_is_up())
}

/// Whether the original FxSound runs now: a process called `FxSound.exe`, in any case and any
/// folder (K8's one detection, `super::original`). Read only.
#[must_use]
pub fn original_fxsound_running() -> bool {
    original::find(&com::processes()).is_some()
}

/// Run the start-up repair of the defaults once (module docs), with the settings' `options` and
/// their remembered default of each direction (`remembered`, the device each lane's default was on
/// before CrossFX last took it; empty for none). Does nothing while the original FxSound runs: its
/// default is its own.
///
/// # Errors
/// [`AudioError::WindowsAudioUnavailable`] when the Windows audio service cannot be reached.
pub fn repair_after_crash(
    options: StartOptions,
    remembered: [String; 2],
) -> Result<(), AudioError> {
    let [output, input] = remembered;
    super::repair_once(options, PerDirection { output, input })
}
