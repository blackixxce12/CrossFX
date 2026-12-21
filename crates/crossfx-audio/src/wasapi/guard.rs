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

use crossfx_core::DeviceDirection;

use super::{AudioError, RepairRun, StartOptions, com, level, original, record};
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

/// A levelled real device the repair did not lower, as its record still has it: standing louder
/// than it was heard.
#[derive(Debug, Clone, PartialEq)]
pub struct RaisedDevice {
    /// The device's endpoint ID.
    pub id: String,
    /// Where the device stands, as CrossFX last set or saw it, in decibels from its full level.
    pub stands_db: f32,
    /// How loud it was heard when the output lane last played there, in decibels from its full
    /// level.
    pub heard_db: f32,
}

/// What the start-up repair of the defaults came to ([`repair_after_crash`]): for the line the
/// guard, or `crossfx.exe --uninstalling`, writes in its log.
#[derive(Debug, Clone, PartialEq)]
pub enum Repaired {
    /// The original FxSound runs: its defaults are its own, and nothing was touched.
    OriginalRuns,
    /// The endpoints cannot be read: nothing could be given back, nothing lowered.
    EndpointsUnreadable,
    /// The record named no endpoint and no levelled device left up (`record_holds_claims`): of
    /// what a run leaves behind, nothing was recorded to give back or to lower. (A default the
    /// repair itself found left on an FxSound endpoint by no program is given back all the same,
    /// and the engine's own line says so.)
    NothingRecorded,
    /// The record named an endpoint or a levelled device left up, and names none now: given back
    /// or lowered, or struck from the record as out of date (the engine's own lines say which).
    Settled,
    /// The record still names an endpoint or a levelled device left up after the repair: a default
    /// with nowhere to go back to yet, or a device that could not be lowered (the engine's own
    /// lines say which), each named as the record keeps it.
    Unsettled {
        /// Each claimed default still in the record, by its direction and endpoint ID.
        defaults: Vec<(DeviceDirection, String)>,
        /// Each levelled device the record still has raised, with the levels kept.
        raised: Vec<RaisedDevice>,
    },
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
) -> Result<Repaired, AudioError> {
    let [output, input] = remembered;
    let held = record_holds_claims();
    Ok(
        match super::repair_once(options, PerDirection { output, input })? {
            RepairRun::OriginalRuns => Repaired::OriginalRuns,
            RepairRun::EndpointsUnreadable => Repaired::EndpointsUnreadable,
            RepairRun::Went if !held => Repaired::NothingRecorded,
            RepairRun::Went if record_holds_claims() => {
                let (defaults, raised) = still_held();
                Repaired::Unsettled { defaults, raised }
            }
            RepairRun::Went => Repaired::Settled,
        },
    )
}

/// What the records still say the repair did not settle: each claimed default by its direction
/// and endpoint ID, and each levelled device still standing louder than it was heard, with the
/// levels kept.
fn still_held() -> (Vec<(DeviceDirection, String)>, Vec<RaisedDevice>) {
    stayed(
        &record::Record::of_user().read(),
        &level::LevelFile::of_user().read(),
    )
}

/// [`still_held`] from the records read already.
fn stayed(
    kept: &record::Kept,
    levels: &level::Levels,
) -> (Vec<(DeviceDirection, String)>, Vec<RaisedDevice>) {
    let defaults = DeviceDirection::ALL
        .into_iter()
        .filter_map(|direction| {
            kept.claimed
                .get(direction)
                .clone()
                .map(|id| (direction, id))
        })
        .collect();
    let raised = levels
        .levelled
        .iter()
        .flat_map(|levelled| &levelled.devices)
        .filter(|device| device.stands > device.level + level::MOVED)
        .map(|device| RaisedDevice {
            id: device.id.clone(),
            stands_db: device.stands,
            heard_db: device.level,
        })
        .collect();
    (defaults, raised)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_still_held_names_each_claimed_default_and_each_raised_device() {
        let kept = record::Kept {
            claimed: PerDirection {
                output: Some("{out}".to_owned()),
                input: None,
            },
            users: PerDirection::default(),
        };
        let levels = level::Levels {
            levelled: Some(level::Levelled {
                devices: vec![
                    level::Device {
                        id: "{down}".to_owned(),
                        level: -8.0,
                        stands: -8.0,
                        balance: Vec::new(),
                    },
                    level::Device {
                        id: "{up}".to_owned(),
                        level: -8.0,
                        stands: 0.0,
                        balance: Vec::new(),
                    },
                ],
                sliders: Vec::new(),
            }),
            ..level::Levels::default()
        };
        assert_eq!(
            stayed(&kept, &levels),
            (
                vec![(DeviceDirection::Output, "{out}".to_owned())],
                vec![RaisedDevice {
                    id: "{up}".to_owned(),
                    stands_db: 0.0,
                    heard_db: -8.0,
                }]
            ),
            "a default still claimed and a device still raised, but not one already down"
        );
    }
}
