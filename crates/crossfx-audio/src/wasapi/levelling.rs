//! "Level": the real device's attenuation moved over to the virtual device ([`UiToAudio::LevelOutput`],
//! [`crossfx_core::quiet_output`]).
//!
//! What is heard is the virtual device's level, which the lane applies itself
//! ([`super::com::gain_of`]), and the real device's own, in decibels one added to the other.
//! Levelling raises the real device to its full level (0 dB, or its highest below that) and lowers
//! the virtual one by as much, so that Windows' slider tells how loud it is. This is the only place
//! where CrossFX writes a real device's volume, and only for the user's click; a mute is never
//! written. Nothing is put back later: on its way out CrossFX leaves the levels as they are.
//!
//! No moment may be louder than before by more than [`TOLERANCE`]:
//!
//! 1. The virtual device is lowered and read back, and the lane's gain set from it at once, without
//!    waiting for Windows' notification. Every notification, whenever it comes, only has the level
//!    read again as it stands.
//! 2. What the lane made at the old gain plays out ([`Pending::due`]). For this moment, a third of
//!    a second or so and longer over Bluetooth, the sound is quieter.
//! 3. The real device is raised, if by then both devices stand as step 1 left them and the lane's
//!    gain has followed, and read back. Its channels keep their distance from each other.
//!
//! A failure puts back what was there, the real device first; the virtual one is raised again only
//! once the real one is known to be down. A level somebody moved meanwhile is theirs and stays.
//! Nothing is begun, raised or put back while the original FxSound runs: it mirrors the virtual
//! device's level onto the real one. Nor is it begun while another program plays to the real device
//! itself: that would get louder by all the device is raised.
//!
//! The level left on the FxSound device is kept as CrossFX's own from step 1 on, so that 18.3's
//! rule ([`super::level`]) never takes it for the original's mirror: at 100 % over 20 %, the sum is
//! the real device's old level.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crossfx_core::DeviceDirection;
use crossfx_core::messages::AudioToUi;
use crossfx_core::quiet_output::{FULL_WITHIN, Levelled};
use crossfx_core::silent_output::Levels;

use super::{Engine, System, level};

/// How far what is heard may move, in decibels.
pub(super) const TOLERANCE: f32 = 1.0;

/// Two readings within this many decibels are one level.
const SAME: f32 = 0.1;

/// What plays out after the ring's own fill: the pass the lane's thread is in, the render buffer (up
/// to 100 ms after a late start) and the device's own.
const PLAYS_OUT: Duration = Duration::from_millis(250);

/// What a Bluetooth device holds beside that. Its volume is often its own, applied as it plays.
const BLUETOOTH_PLAYS_OUT: Duration = Duration::from_millis(350);

/// An endpoint's volume in full (`IAudioEndpointVolume`), in decibels.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EndpointLevel {
    pub(crate) muted: bool,
    /// The slider's position, 0.0–1.0.
    pub(crate) scalar: f32,
    pub(crate) master: f32,
    pub(crate) channels: Vec<f32>,
    /// The range it can be set to.
    pub(crate) lowest: f32,
    pub(crate) highest: f32,
}

impl EndpointLevel {
    /// Its loudest channel's level.
    fn loudest(&self) -> f32 {
        self.channels
            .iter()
            .copied()
            .reduce(f32::max)
            .unwrap_or(self.master)
    }

    fn channels_differ(&self) -> bool {
        let loudest = self.loudest();
        self.channels.iter().any(|level| loudest - level > SAME)
    }

    fn is_known(&self) -> bool {
        self.channels
            .iter()
            .chain([&self.scalar, &self.master, &self.lowest, &self.highest])
            .all(|value| value.is_finite())
    }

    /// What sets the device back to this level.
    fn write(&self) -> LevelWrite {
        if self.channels_differ() {
            LevelWrite::Channels(self.channels.clone())
        } else {
            LevelWrite::Master(self.master)
        }
    }

    fn is_silent(&self) -> bool {
        Levels::new(self.muted, self.scalar).is_none_or(|levels| levels.silent().is_some())
    }

    /// Whether `other` is this level, mute and all.
    fn same(&self, other: &Self) -> bool {
        self.muted == other.muted
            && (self.master - other.master).abs() <= SAME
            && self.channels.len() == other.channels.len()
            && self
                .channels
                .iter()
                .zip(&other.channels)
                .all(|(a, b)| (a - b).abs() <= SAME)
    }
}

/// A level to set, in decibels.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum LevelWrite {
    /// The whole device.
    Master(f32),
    /// Each channel, in their order.
    Channels(Vec<f32>),
}

/// The full level of a device whose highest is `highest`: never above 0 dB.
pub(crate) const fn full(highest: f32) -> f32 {
    highest.min(0.0)
}

/// What levelling writes.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Plan {
    /// The virtual device's level.
    pub(super) virtual_db: f32,
    pub(super) real: LevelWrite,
    /// By how much the real device is raised.
    pub(super) raise: f32,
}

/// The plan for a virtual and a real device at these levels.
pub(super) fn plan(virtual_device: &EndpointLevel, real: &EndpointLevel) -> Result<Plan, Levelled> {
    if !virtual_device.is_known() || !real.is_known() || real.is_silent() {
        return Err(Levelled::Failed);
    }
    let raise = full(real.highest) - real.loudest();
    if raise <= FULL_WITHIN {
        return Err(Levelled::Failed);
    }
    // The lane plays at unity at most, whatever the virtual device says above 0 dB.
    let virtual_db = full(virtual_device.master) - raise;
    if virtual_db <= virtual_device.lowest {
        return Err(Levelled::TooQuiet);
    }
    let real = if real.channels_differ() {
        LevelWrite::Channels(real.channels.iter().map(|level| level + raise).collect())
    } else {
        LevelWrite::Master(full(real.highest))
    };
    Ok(Plan {
        virtual_db,
        real,
        raise,
    })
}

/// Whether every channel of the real device, now at `now`, is heard within [`TOLERANCE`] of before,
/// the virtual device having gone down by `lowered`.
fn heard_as_before(before: &EndpointLevel, now: &EndpointLevel, lowered: f32) -> bool {
    let close = |before: f32, now: f32| (now - before - lowered).abs() <= TOLERANCE;
    now.is_known()
        && now.channels.len() == before.channels.len()
        && close(before.loudest(), now.loudest())
        && before
            .channels
            .iter()
            .zip(&now.channels)
            // A channel near the bottom of the device's range is not heard, and may not be exact.
            .all(|(old, new)| close(*old, *new) || *old <= before.lowest + TOLERANCE)
}

/// A levelling between its two writes.
pub(super) struct Pending {
    virtual_id: String,
    real_id: String,
    label: String,
    virtual_before: EndpointLevel,
    /// The virtual device as the first write left it.
    virtual_now: EndpointLevel,
    real_before: EndpointLevel,
    write: LevelWrite,
    /// When all that was made at the old gain has played.
    pub(super) due: Instant,
}

impl<S: System> Engine<S> {
    /// The user's click on "Level" for the real device `id`.
    pub(super) fn level_output(&mut self, id: &str, now: Instant) {
        if self.levelling.is_some() {
            return;
        }
        match self.lower_the_virtual_device(id, now) {
            Ok(pending) => self.levelling = Some(pending),
            Err(outcome) => {
                log::info!("output lane: {id} not levelled: {outcome:?}");
                let label = self.label_of(id);
                self.notify(AudioToUi::Levelled { label, outcome });
            }
        }
    }

    /// Steps 1 and 2 of the module docs.
    fn lower_the_virtual_device(&mut self, id: &str, now: Instant) -> Result<Pending, Levelled> {
        let running = self.lanes.output.stream.as_ref().filter(|stream| {
            stream.plan().render == id
                && self.real_output.as_ref().is_some_and(|real| real.is(id))
                && !stream.has_ended()
        });
        let Some(stream) = running else {
            return Err(Levelled::Failed);
        };
        let virtual_id = stream.plan().capture.clone();
        let queued = {
            let rate = stream.opened().format.rate.max(1);
            let fill = stream.shared().fill.load(Ordering::Relaxed).min(rate);
            Duration::from_secs_f64(f64::from(fill) / f64::from(rate))
        };
        if self.lanes.output.volume.is_none() || self.the_original_runs() {
            return Err(Levelled::Failed);
        }
        if !self.system.playing(id).is_empty() {
            return Err(Levelled::InUse);
        }
        let (Some(virtual_before), Some(real_before)) = (
            self.system.endpoint_level(&virtual_id),
            self.system.endpoint_level(id),
        ) else {
            return Err(Levelled::Failed);
        };
        let plan = plan(&virtual_before, &real_before)?;
        let written = self
            .system
            .set_endpoint_level(&virtual_id, &LevelWrite::Master(plan.virtual_db));
        let read = self.system.endpoint_level(&virtual_id);
        let outcome = match (written, &read) {
            (Err(error), _) => {
                log::warn!("output lane: the virtual device's level was refused: {error}");
                Levelled::Failed
            }
            (Ok(()), Some(read)) if (read.master - plan.virtual_db).abs() <= TOLERANCE => {
                if Levels::new(false, read.scalar).is_some_and(|levels| levels.silent().is_none()) {
                    Levelled::Done
                } else {
                    // Windows shows 0 % there, and the lane plays nothing.
                    Levelled::TooQuiet
                }
            }
            (Ok(()), _) => Levelled::Failed,
        };
        let (Levelled::Done, Some(virtual_now)) = (outcome, read) else {
            self.put_back(&virtual_id, &virtual_before);
            return Err(outcome);
        };
        self.keep_the_lane_s_level(&virtual_id, virtual_now.scalar);
        self.follow_volume(DeviceDirection::Output);
        let bluetooth = self
            .endpoints
            .iter()
            .any(|endpoint| endpoint.id == id && endpoint.is_bluetooth());
        let beside = if bluetooth {
            BLUETOOTH_PLAYS_OUT
        } else {
            Duration::ZERO
        };
        log::info!(
            "output lane: levelling, the virtual device {:.1} -> {:.1} dB, the real one to go up \
             by {:.1} dB",
            virtual_before.master,
            virtual_now.master,
            plan.raise
        );
        Ok(Pending {
            virtual_id,
            real_id: id.to_owned(),
            label: self.label_of(id),
            virtual_before,
            virtual_now,
            real_before,
            write: plan.real,
            due: now + queued + PLAYS_OUT + beside,
        })
    }

    /// The engine's beat: step 3 of the module docs, once it is due.
    pub(super) fn tend_levelling(&mut self, now: Instant) {
        let Some(pending) = self.levelling.take_if(|pending| now >= pending.due) else {
            return;
        };
        let outcome = self.raise_the_real_device(&pending);
        log::info!("output lane: {} levelled: {outcome:?}", pending.label);
        self.follow_volume(DeviceDirection::Output);
        self.real_levels_changed(now);
        self.virtual_levels_changed(now);
        self.notify(AudioToUi::Levelled {
            label: pending.label,
            outcome,
        });
    }

    fn raise_the_real_device(&mut self, pending: &Pending) -> Levelled {
        let in_use = !self.system.playing(&pending.real_id).is_empty();
        let real = self.system.endpoint_level(&pending.real_id);
        if in_use || !real.is_some_and(|real| real.same(&pending.real_before)) {
            self.put_the_virtual_device_back(pending);
            return if in_use {
                Levelled::InUse
            } else {
                Levelled::Failed
            };
        }
        // What the lane plays at now, whether or not Windows has told of the change.
        let gain = super::com::gain_of(false, 1.0, pending.virtual_now.master + SAME);
        self.follow_volume(DeviceDirection::Output);
        let followed = self
            .lanes
            .output
            .stream
            .as_ref()
            .is_some_and(|stream| stream.shared().gain() <= gain);
        // Looked at last: whoever moved the virtual device, the original above all, has the say.
        if !followed || !self.virtual_device_is_as_left(pending) || self.the_original_runs() {
            self.put_the_virtual_device_back(pending);
            return Levelled::Failed;
        }
        let written = self
            .system
            .set_endpoint_level(&pending.real_id, &pending.write);
        let lowered = full(pending.virtual_before.master) - pending.virtual_now.master;
        let read = self.system.endpoint_level(&pending.real_id);
        if written.is_ok()
            && read.is_some_and(|read| heard_as_before(&pending.real_before, &read, lowered))
        {
            return Levelled::Done;
        }
        log::warn!(
            "output lane: {} did not take its full level ({written:?}); put back",
            pending.label
        );
        if self.put_back(&pending.real_id, &pending.real_before) {
            self.put_the_virtual_device_back(pending);
        }
        Levelled::Failed
    }

    /// The lane's stream is about to stop, or has ended: a levelling between its writes is undone.
    pub(super) fn cut_levelling_short(&mut self) {
        if let Some(pending) = self.levelling.take() {
            self.put_the_virtual_device_back(&pending);
            self.notify(AudioToUi::Levelled {
                label: pending.label,
                outcome: Levelled::Failed,
            });
        }
    }

    fn the_original_runs(&mut self) -> bool {
        self.original.is_some() || self.system.original_fxsound().is_some()
    }

    fn virtual_device_is_as_left(&mut self, pending: &Pending) -> bool {
        self.system
            .endpoint_level(&pending.virtual_id)
            .is_some_and(|level| level.same(&pending.virtual_now))
    }

    /// Raise the virtual device to where it was, unless somebody has moved it since or the original
    /// FxSound runs. The original writes its mirror there, which the level of step 1 is not to hide
    /// from 18.3's rule: the one of before is kept again.
    fn put_the_virtual_device_back(&mut self, pending: &Pending) {
        if self.the_original_runs()
            || (self.virtual_device_is_as_left(pending)
                && self.put_back(&pending.virtual_id, &pending.virtual_before))
        {
            self.keep_the_lane_s_level(&pending.virtual_id, pending.virtual_before.scalar);
        }
    }

    /// Set the endpoint `id` back to `before`. Whether it is there then.
    fn put_back(&mut self, id: &str, before: &EndpointLevel) -> bool {
        let written = self.system.set_endpoint_level(id, &before.write());
        let back = self
            .system
            .endpoint_level(id)
            .is_some_and(|now| heard_as_before(before, &now, 0.0));
        if !back {
            log::warn!("output lane: {id} could not be put back ({written:?})");
        }
        back
    }

    /// 18.3: the level CrossFX leaves on the FxSound device. A cable has none kept.
    fn keep_the_lane_s_level(&mut self, virtual_id: &str, scalar: f32) {
        if let Some((entry, endpoint)) = self.level_lane.clone()
            && endpoint == virtual_id
            && level::applies_to(entry)
        {
            let name = self.friendly_name(virtual_id);
            self.keep_level(entry, scalar, name);
        }
    }
}
