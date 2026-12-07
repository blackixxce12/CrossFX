//! A device that vanishes, at sleep or with its monitor, and comes back: the waits for it.
//!
//! That the lane goes back to such a device is the shared rules' ([`crate::devices::Away`]). Here is
//! when the lane waits for it rather than play elsewhere meanwhile: silent, on the target it had, its
//! claim kept, with no stream on another device, no default moved, nothing committed and nothing
//! reported.
//!
//! * Display audio, HDMI or `DisplayPort`, goes with its monitor, often a moment before Windows says
//!   the system is going to sleep: a lane on it waits [`RETURN_WAIT`] (a hold). Any other device
//!   went because someone pulled it, and the lane moves at once.
//! * After a wake every lane waits up to [`WAKE_WAIT`] for the device it was on before
//!   ([`Wake::waits_for`]): docks and monitors need that long. The wait is spent once: if the
//!   device did not come, a later wake does not wait for it again. A wake nobody was there for, for
//!   the system's nightly maintenance say, leaves the monitor off and spends nothing
//!   ([`Engine::settle_spent_waits`]).
//!
//! A device that is back but does not open silences nothing: the lane plays on where it was at once,
//! nothing is reported, and the device is tried again later ([`Engine::stays_after_refusal`]).
//!
//! The user's pick, a desktop pick the lane follows, another sound mode, "Try again", the power off
//! and the lane switched off end a wait at once ([`Engine::end_wait`]). A lane that would not play
//! anyway does not wait: the power off, the original FxSound running, a stand-aside, an endpoint
//! held in exclusive mode; and the console rule comes before any wait.

use std::time::{Duration, Instant};

use crossfx_core::DeviceDirection;

use super::endpoints::Endpoint;
use super::{Engine, RETURN_WAIT, System};
use crate::AudioError;
use crate::devices::{FormFactor, Selection};

/// How long a lane waits after a wake for the device it was on.
pub(super) const WAKE_WAIT: Duration = Duration::from_secs(5);

/// How long before the suspend was announced a device may have gone and still have gone with it.
const BEFORE_SLEEP: Duration = Duration::from_secs(10);

/// A device of a lane's that is not listed: the one it is on, or one it would go back to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Missing {
    id: String,
    /// Display audio: it goes with its monitor.
    display: bool,
    /// When it was found to have gone.
    at: Instant,
    /// The lane may still wait [`RETURN_WAIT`] for it.
    hold: bool,
    /// Whether a wait after a wake has been spent on it.
    waited: Waited,
}

/// Whether the one wait after a wake has been spent on a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Waited {
    No,
    /// After the last wake, if the user is there before the next sleep.
    Lately,
    Yes,
}

/// The wait after a wake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Wake {
    /// When the suspend was announced.
    slept: Instant,
    until: Instant,
}

impl Wake {
    pub(super) fn after(slept: Instant, now: Instant) -> Self {
        Self {
            slept,
            until: now + WAKE_WAIT,
        }
    }

    /// Whether `missing` went with the sleep: no more than [`BEFORE_SLEEP`] before it was announced,
    /// during it, or since — or, with its monitor, however long before: in Modern Standby the
    /// monitor goes minutes before the suspend.
    fn waits_for(self, missing: &Missing) -> bool {
        missing.waited == Waited::No && (missing.display || missing.at + BEFORE_SLEEP >= self.slept)
    }
}

/// Whether `endpoint` is display audio, over HDMI or `DisplayPort`: Windows has one form factor
/// for both, however the monitor is connected.
fn is_display(endpoint: &Endpoint) -> bool {
    endpoint.direction == DeviceDirection::Output && endpoint.form_factor() == FormFactor::Hdmi
}

impl<S: System> Engine<S> {
    /// After a read of the endpoints, `before` being the list it replaced: keep each lane's missing
    /// devices ([`Missing`]).
    pub(super) fn note_missing(&mut self, before: &[Endpoint], now: Instant) {
        for direction in DeviceDirection::ALL {
            let memory = self.memory.get(direction);
            let preference = self.preference.get(direction);
            let lane = self.lanes.get_mut(direction);
            let listed = |id: &str| self.endpoints.iter().any(|endpoint| endpoint.id == id);
            lane.missing.retain(|missing| !listed(&missing.id));
            if !lane.enabled {
                continue;
            }
            for endpoint in before {
                let the_lane_s =
                    endpoint.id == memory.most_recent_playback || preference.is_away(&endpoint.id);
                if !the_lane_s
                    || listed(&endpoint.id)
                    || lane.missing.iter().any(|missing| missing.id == endpoint.id)
                {
                    continue;
                }
                let display = is_display(endpoint);
                lane.missing.push(Missing {
                    id: endpoint.id.clone(),
                    display,
                    at: now,
                    hold: display,
                    waited: Waited::No,
                });
            }
        }
    }

    /// Whether a lane's rules wait for a device that went (module docs).
    pub(super) fn waits_for_a_device(&mut self, direction: DeviceDirection, now: Instant) -> bool {
        self.close_wake(direction, now);
        let lane = self.lanes.get(direction);
        if !lane.want_default
            || lane.aside.is_some()
            || lane.exclusive.is_some()
            || (direction == DeviceDirection::Output && self.original.is_some())
        {
            return false;
        }
        let memory = self.memory.get(direction);
        let current = memory.most_recent_playback.as_str();
        let awaited = self
            .preference
            .get(direction)
            .awaited(memory)
            .map(|away| away.name.as_str());
        // In the order the rules would take them.
        for id in awaited.chain((!current.is_empty()).then_some(current)) {
            if self.is_listed(direction, id) {
                return false;
            }
            let missing = lane.missing.iter().find(|missing| missing.id == id);
            let held = id == current
                && lane.claim.is_some()
                && missing.is_some_and(|missing| missing.hold && now < missing.at + RETURN_WAIT);
            let after_wake = lane
                .wake
                .is_some_and(|wake| missing.is_some_and(|missing| wake.waits_for(missing)));
            if held || after_wake {
                if !lane.waiting {
                    log::info!(
                        "{} lane: {id} went; the lane waits for it, silent",
                        direction.key()
                    );
                }
                return true;
            }
        }
        false
    }

    /// Whether a stream refused with `error` was on display audio that is listed and yet gone: for
    /// the first attempts the hold's silence, not an error to report.
    pub(super) fn is_dying(
        &self,
        direction: DeviceDirection,
        target: &str,
        error: &AudioError,
    ) -> bool {
        let lane = self.lanes.get(direction);
        *error == AudioError::DeviceNotPresent
            && lane.claim.is_some()
            && lane.attempts < 3
            && self
                .endpoints
                .iter()
                .any(|endpoint| endpoint.id == target && is_display(endpoint))
    }

    /// Let go of a wait after a wake that is up: it is spent on every device that did not come.
    pub(super) fn close_wake(&mut self, direction: DeviceDirection, now: Instant) {
        let lane = self.lanes.get_mut(direction);
        let Some(wake) = lane.wake.filter(|wake| now >= wake.until) else {
            return;
        };
        lane.wake = None;
        for missing in &mut lane.missing {
            if missing.waited == Waited::No && missing.at < wake.until {
                missing.waited = Waited::Lately;
            }
        }
    }

    /// The system goes to sleep: the waits after the last wake were spent if the user has touched
    /// the keyboard or the mouse since. Nobody there, the wake was Windows' own, with the monitor
    /// off, and the user's next one waits for it.
    pub(super) fn settle_spent_waits(&mut self, now: Instant) {
        let awake = self.woke.map(|woke| now.saturating_duration_since(woke));
        let unattended = awake.is_some_and(|awake| self.system.idle() > Some(awake));
        for (_, lane) in self.lanes.iter_mut() {
            for missing in &mut lane.missing {
                if missing.waited == Waited::Lately {
                    missing.waited = if unattended { Waited::No } else { Waited::Yes };
                }
            }
        }
    }

    /// Whether the lane, refused a stream by a device that came back, plays on where it was: the
    /// rules pass the device over from now on, for a while ([`crate::devices::Preference::refused`]).
    pub(super) fn stays_after_refusal(
        &mut self,
        direction: DeviceDirection,
        selection: &Selection,
        error: &AudioError,
        now: Instant,
    ) -> bool {
        let memory = self.memory.get(direction);
        if !self.is_listed(direction, &memory.most_recent_playback)
            || !self
                .preference
                .get_mut(direction)
                .refused(&selection.target, memory, now)
        {
            return false;
        }
        log::warn!(
            "{} lane: {} is back and does not open ({error}): the lane stays where it was",
            direction.key(),
            selection.target
        );
        true
    }

    /// The user acted on the lane: it waits for nothing any more.
    pub(super) fn end_wait(&mut self, direction: DeviceDirection) {
        let lane = self.lanes.get_mut(direction);
        lane.wake = None;
        lane.waiting = false;
        for missing in &mut lane.missing {
            missing.hold = false;
            missing.waited = Waited::Yes;
        }
    }
}
