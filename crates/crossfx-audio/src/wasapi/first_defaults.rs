//! The default devices Windows gives a new FxSound endpoint (the driver design §4.5, D28, OD26).
//!
//! At its first installation Windows makes the driver's endpoint the default in **all three**
//! roles (#701's measurement), and the output lane claims only console and multimedia
//! (`defaults::Role::claimed_by`): a communications default left there routes calls through the
//! lane while CrossFX runs and into a device nothing plays once it stops. The setup's helper puts
//! back what it can after its settle window; what it cannot — the endpoint appearing only after the
//! restart, a restore that did not take, a role whose old device was gone or none, every `.msi`
//! install, a helper in another user's token, an install with no user account to name — it
//! records `DefaultsRestore = pending` beside `DefaultsBefore` and `DefaultsUser`, and two rules
//! here finish it, both under one exception: **nothing is put back while the original FxSound is
//! installed or runs** — its device and its defaults are the original's (K8).
//!
//! 1. **The start-time one-shot** ([`Engine::first_defaults`]). An endpoint that appears only after
//!    the restart is there before CrossFX starts, so no arrival ever reaches the engine. So, once,
//!    when the record says `pending`, the engine runs as the record's `DefaultsUser` (or, with none,
//!    in the active console session, after the previous console session's lane has let go of the
//!    record's endpoint — the hand-over mutex, at most `coexist::HAND_OVER_WAIT`), the record's
//!    devnode has an active render endpoint, and the done-mark `fxvad-defaults-done.toml` in
//!    CrossFX's local folder ([`DoneMark`]) does not name the record's `RecordId`: every role whose
//!    default **is that endpoint now** goes back to `DefaultsBefore`'s device for it when that is
//!    there, and otherwise to the **fallback target** — the one-shot's own `choose_device` call on
//!    the real devices only (every FxSound endpoint and both sides of every cable left out), with no
//!    current default and no previous names, so that it can never pick the FxSound endpoint that is
//!    the default just then; with nothing found the role is left and logged
//!    (`role_kept_on_fxvad`). Communications always; console and multimedia only where no lane of
//!    this run stands on that endpoint (the power on and a driver mode whose target it is: that
//!    lane claims them and hands them back on stop). Then the done-mark names the `RecordId`, so a
//!    later start — or a role the user has since moved — is never touched. A start that does not
//!    see the endpoint yet writes nothing, and the endpoint's arrival in this run, or the next
//!    start, evaluates it again.
//! 2. **The arrival rule** ([`Engine::fxsound_arrival`], used by `Engine::decide_default`): on the
//!    arrival in this run of an FxSound endpoint no lane stands on — the record's, or any while the
//!    effective mode is the cable — a role Windows gave it is Windows' placement, not the user's
//!    pick: communications goes back once (to `DefaultsBefore`'s device, else where it was), and
//!    console and multimedia too unless the lane stands on it, which adopts them.
//!
//! A communications default the user sets on an FxSound endpoint later is theirs and never moved.
//!
//! `DefaultsBefore` seeds what the lane remembers as the default from before CrossFX when the
//! settings remember nothing ([`Engine::seed_from_record`]; rev 2 §3.7), in the `DefaultsUser`
//! account only; a role recorded as none seeds nothing.

use std::path::PathBuf;
use std::time::Instant;

use crossfx_core::audio_mode::Entry;
use crossfx_core::fxvad::{self, DefaultsRestore};
use crossfx_core::{DeviceDirection, Settings};
use serde::{Deserialize, Serialize};

use super::coexist::{HAND_OVER_WAIT, LockAttempt};
use super::defaults::Role;
use super::endpoints::{self, VirtualKind};
use super::{Engine, System};
use crate::devices;

/// The done-mark's file name, in CrossFX's local folder.
const DONE_FILE: &str = "fxvad-defaults-done.toml";

/// Where the start-time one-shot stands in this run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OneShot {
    /// Not done yet: evaluated again at every read of the endpoints.
    Open,
    /// Waiting for the hand-over mutex of the record's endpoint until then.
    Waiting(Instant),
    /// Done, or not this engine's to do: nothing more in this run.
    Closed,
}

/// The core's role for one of the engine's.
const fn record_role(role: Role) -> fxvad::Role {
    match role {
        Role::Console => fxvad::Role::Console,
        Role::Multimedia => fxvad::Role::Multimedia,
        Role::Communications => fxvad::Role::Communications,
    }
}

impl<S: System> Engine<S> {
    /// Whether the original FxSound holds its device and defaults: installed (its UpgradeCode
    /// registered) or running.
    pub(super) fn original_holds(&self) -> bool {
        self.scan.install.original_installed || self.original.is_some()
    }

    /// The active render endpoint of the record's devnode, found by its parent (never by a kept
    /// id); `None` without a record or before the endpoint is there.
    pub(super) fn record_endpoint(&self) -> Option<String> {
        let record = self.scan.install.record.as_ref()?;
        let instance = record.keys.device_instance_id.trim();
        if instance.is_empty() {
            return None;
        }
        self.endpoints
            .iter()
            .find(|endpoint| {
                endpoint.direction == DeviceDirection::Output
                    && endpoint.virtual_kind() == Some(VirtualKind::FxSound)
                    && endpoint
                        .devnode()
                        .is_some_and(|id| id.eq_ignore_ascii_case(instance))
            })
            .map(|endpoint| endpoint.id.clone())
    }

    /// Whether the output lane stands on the FxSound endpoint `id` now: plays through it or holds
    /// its claim there.
    fn lane_on(&self, id: &str) -> bool {
        let lane = &self.lanes.output;
        lane.enabled
            && (lane.stream.is_some() || lane.claim.is_some())
            && lane
                .virtual_device
                .as_ref()
                .is_some_and(|device| device.render == id)
    }

    /// The arrival rule's endpoints (module docs, rule 2): `id` is an FxSound endpoint no lane
    /// stands on, the original FxSound neither installed nor running, and it is the record's
    /// devnode's or the effective mode is the cable.
    pub(super) fn fxsound_arrival(&self, id: &str) -> bool {
        self.is_driver(id)
            && !self.original_holds()
            && !self.lane_on(id)
            && (self.record_endpoint().as_deref() == Some(id)
                || self.mode.as_ref().and_then(|mode| mode.effective) == Some(Entry::Cable))
    }

    /// `DefaultsBefore`'s device for `role` when `on` is the record's endpoint and that device is
    /// a real one listed now: where a role Windows moved there goes back to first.
    pub(super) fn recorded_before(&self, role: Role, on: &str) -> Option<String> {
        if self.record_endpoint().as_deref() != Some(on) {
            return None;
        }
        let record = self.scan.install.record.as_ref()?;
        record
            .defaults_before
            .get(record_role(role))
            .map(str::trim)
            .filter(|id| !id.is_empty() && *id != on)
            .filter(|id| {
                self.endpoints.iter().any(|endpoint| {
                    endpoint.id == *id
                        && endpoint.direction == DeviceDirection::Output
                        && endpoint.virtual_kind() != Some(VirtualKind::FxSound)
                })
            })
            .map(str::to_owned)
    }

    /// The one-shot's fallback target (module docs): its own `choose_device` call on the real
    /// playback devices only, with no current default and no previous names, on the remembered
    /// output memory and ranking. `None` when there is none (`NoOutputDevices`).
    fn fallback_target(&self, endpoint: &str) -> Option<String> {
        let devices = self.offered_infos(|candidate| candidate.virtual_kind().is_none());
        devices::choose_device(
            &devices,
            DeviceDirection::Output,
            endpoint,
            None,
            &[],
            self.memory.get(DeviceDirection::Output),
            self.preference.get(DeviceDirection::Output),
        )
        .ok()
        .map(|selection| selection.target)
        .filter(|target| target != endpoint)
    }

    /// Whether a lane of this run stands on `endpoint` as far as the defaults go: the power is on,
    /// the speakers' lane is on and the effective mode is a driver mode whose target is it.
    fn lane_claims_on(&self, endpoint: &str) -> bool {
        let lane = &self.lanes.output;
        if !lane.enabled || !lane.want_default {
            return false;
        }
        let driver = matches!(
            self.mode.as_ref().and_then(|mode| mode.effective),
            Some(Entry::FxsoundCrossfx | Entry::FxsoundOther)
        );
        driver
            && endpoints::plan(&self.endpoints, self.output_kinds(), true, None, |_| false)
                .output
                .is_some_and(|device| device.render == endpoint)
    }

    /// The start-time one-shot (module docs, rule 1): evaluated after every read of the endpoints,
    /// on the beat while it waits for the hand-over, and on a session change, until it is done or is
    /// not this engine's.
    pub(super) fn first_defaults(&mut self, now: Instant) {
        // A wait for the hand-over lasts only while every condition holds: one that no longer does
        // (the endpoint gone, the original started) ends it, and the lane's rules run again.
        let waited = match self.one_shot {
            OneShot::Closed => return,
            OneShot::Waiting(until) => Some(until),
            OneShot::Open => None,
        };
        self.one_shot = OneShot::Open;
        let Some(record) = self.scan.install.record.clone() else {
            return;
        };
        if record.defaults_restore != Some(DefaultsRestore::Pending) || self.original_holds() {
            return;
        }
        let own_user = self.user_sid.clone();
        match record.defaults_user.as_deref() {
            Some(user) => {
                if !own_user
                    .as_deref()
                    .is_some_and(|own| own.eq_ignore_ascii_case(user.trim()))
                {
                    log::info!(
                        "the FxSound driver's defaults are left to the account that installed it"
                    );
                    self.one_shot = OneShot::Closed;
                    return;
                }
            }
            // No account could be named at install: the console session's user's engine.
            None if !self.console => return,
            None => {}
        }
        let Some(endpoint) = self.record_endpoint() else {
            // The driver is still loading: its arrival, or the next start, evaluates it again.
            return;
        };
        let record_id = record.keys.record_id.trim().to_owned();
        if self.system.defaults_done().as_deref().map(str::trim) == Some(record_id.as_str()) {
            self.one_shot = OneShot::Closed;
            return;
        }
        if record.defaults_user.is_none() {
            // After §4.7's hand-over: the previous console session's lane on the endpoint has
            // handed its claim back by the time its mutex is free.
            match self.system.lane_lock(&endpoint) {
                LockAttempt::Taken(_) => {}
                LockAttempt::Denied => {
                    log::warn!(
                        "lane_mutex_untrusted: the hand-over mutex of {endpoint} cannot be opened; \
                         the FxSound driver's defaults are looked at now"
                    );
                }
                LockAttempt::Busy => match waited {
                    Some(until) if now >= until => log::warn!(
                        "lane_mutex_untrusted: the hand-over mutex of {endpoint} is still held \
                         after {HAND_OVER_WAIT:?}; the FxSound driver's defaults are looked at now"
                    ),
                    Some(until) => {
                        self.one_shot = OneShot::Waiting(until);
                        return;
                    }
                    None => {
                        self.one_shot = OneShot::Waiting(now + HAND_OVER_WAIT);
                        return;
                    }
                },
            }
        }
        self.one_shot = OneShot::Closed;
        let lane_claims = self.lane_claims_on(&endpoint);
        let current = self.system.defaults(DeviceDirection::Output);
        *self.defaults.get_mut(DeviceDirection::Output) = current.clone();
        // A record without a user has its `DefaultsBefore` recorded as none: fallback only.
        let seeded = record.defaults_user.is_some();
        for role in Role::ALL {
            if current.get(role) != Some(endpoint.as_str()) {
                continue;
            }
            if role != Role::Communications && lane_claims {
                // The lane claims it, and hands it back to the real device on stop.
                continue;
            }
            let target = seeded
                .then(|| self.recorded_before(role, &endpoint))
                .flatten()
                .or_else(|| self.fallback_target(&endpoint));
            match target {
                Some(target) => {
                    log::info!(
                        "the FxSound driver's setup left the {role:?} default on {endpoint}; it \
                         goes back to {target}"
                    );
                    self.write_default(DeviceDirection::Output, &target, role);
                }
                None => log::warn!(
                    "role_kept_on_fxvad: the {role:?} default stays on {endpoint}: there is no \
                     other playback device"
                ),
            }
        }
        self.system.mark_defaults_done(&record_id);
    }

    /// Seed the default from before CrossFX from the record's `DefaultsBefore` when the settings
    /// remember none (module docs): once, after the app's first word, in the `DefaultsUser` account
    /// only, and only with a real device listed now.
    pub(super) fn seed_from_record(&mut self) {
        if std::mem::replace(&mut self.record_seeded, true) {
            return;
        }
        let Some(record) = self.scan.install.record.as_ref() else {
            return;
        };
        let Some(user) = record.defaults_user.as_deref() else {
            return;
        };
        if !self
            .user_sid
            .as_deref()
            .is_some_and(|own| own.eq_ignore_ascii_case(user.trim()))
            || !self.settings_default.output.is_empty()
        {
            return;
        }
        let before = &record.defaults_before;
        let Some(id) = [before.console.as_deref(), before.multimedia.as_deref()]
            .into_iter()
            .flatten()
            .map(str::trim)
            .find(|id| {
                !id.is_empty()
                    && !self.is_virtual(id)
                    && !self.is_driver(id)
                    && self.is_listed(DeviceDirection::Output, id)
            })
            .map(str::to_owned)
        else {
            return;
        };
        log::info!("output lane: the setup recorded {id} as the default from before CrossFX");
        self.seed_remembered_default(DeviceDirection::Output, id);
    }
}

/// The done-mark: the `RecordId` whose one-shot this account's CrossFX has made, in
/// `%LOCALAPPDATA%\CrossFX\fxvad-defaults-done.toml` (the engine cannot write the HKLM record).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DoneMark {
    /// `None` when Windows names no local folder: nothing is kept, and the one-shot is made at
    /// most once a run.
    path: Option<PathBuf>,
}

/// The file's contents.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct DoneContents {
    #[serde(skip_serializing_if = "Option::is_none")]
    record_id: Option<String>,
}

impl DoneMark {
    /// This user's, in CrossFX's local folder ([`Settings::local_dir`]).
    pub(crate) fn of_user() -> Self {
        Self {
            path: Settings::local_dir().map(|dir| dir.join(DONE_FILE)),
        }
    }

    /// One at `path`: a test's own file.
    #[cfg(test)]
    pub(crate) const fn at(path: PathBuf) -> Self {
        Self { path: Some(path) }
    }

    /// The `RecordId` it names; none for a file that is not there or cannot be read.
    pub(crate) fn read(&self) -> Option<String> {
        let text = std::fs::read_to_string(self.path.as_ref()?).ok()?;
        toml::from_str::<DoneContents>(&text)
            .map_err(|error| log::warn!("{DONE_FILE} is unreadable ({error}); taken as none"))
            .ok()?
            .record_id
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty())
    }

    /// Name `record_id`, replacing what the file held: written whole, to a temporary file renamed
    /// over it.
    pub(crate) fn write(&self, record_id: &str) {
        let Some(path) = self.path.as_ref() else {
            return;
        };
        let contents = DoneContents {
            record_id: Some(record_id.to_owned()),
        };
        let Ok(body) = toml::to_string(&contents) else {
            return;
        };
        let text = format!(
            "# The FxSound driver's install whose default devices CrossFX has put back once.\n# \
             Written by CrossFX itself.\n{body}"
        );
        let temporary = path.with_extension("toml.tmp");
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&temporary, text))
            .and_then(|()| std::fs::rename(&temporary, path));
        if let Err(error) = written {
            log::warn!("{}: {error}; the next start looks again", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::DoneMark;

    #[test]
    fn the_done_mark_names_the_record_id_it_was_written_with_and_nothing_else() {
        let dir = std::env::temp_dir().join(format!("crossfx-done-mark-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mark = DoneMark::at(dir.join("fxvad-defaults-done.toml"));
        assert_eq!(mark.read(), None, "no file: none");
        mark.write("{6f1f3a52-35a4-4e0e-9d39-0d3f7f2b9e11}");
        assert_eq!(
            mark.read().as_deref(),
            Some("{6f1f3a52-35a4-4e0e-9d39-0d3f7f2b9e11}")
        );
        mark.write("{00000000-0000-0000-0000-000000000002}");
        assert_eq!(
            mark.read().as_deref(),
            Some("{00000000-0000-0000-0000-000000000002}"),
            "replaced"
        );
        std::fs::write(dir.join("fxvad-defaults-done.toml"), "record_id = [").unwrap();
        assert_eq!(mark.read(), None, "a corrupt file is none, never an error");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
