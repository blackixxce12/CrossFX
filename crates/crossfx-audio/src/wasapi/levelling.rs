//! "Level": the real device's attenuation moved over to the virtual device ([`UiToAudio::LevelOutput`],
//! [`crossfx_core::quiet_output`]).
//!
//! What is heard is the virtual device's level, which the lane applies itself
//! ([`super::com::gain_of`]), and the real device's own, in decibels one added to the other.
//! Levelling raises the real device to its full level (0 dB, or its highest below that) and lowers
//! the virtual one by as much, so that Windows' slider tells how loud it is. This is the only place
//! where CrossFX writes a real device's volume, and only for the user's click; a mute is never
//! written. Nothing is put back later: on its way out CrossFX leaves the levels as they are. Sound
//! that goes to the real device without the virtual one then — once CrossFX is closed or has
//! crashed, or from a program that plays straight there — is louder by all the device was raised,
//! and the texts warn of it before and after the click.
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
//! itself, or while that cannot be told: that would get louder by all the device is raised.
//!
//! # Bluetooth
//!
//! A headset that applies its volume itself is sent a position, and attenuates by a curve of its own:
//! the decibels Windows reports are not what is heard, and levelling by them could leave it many
//! decibels louder. Such a device is never levelled ([`crossfx_core::quiet_output::Quiet::by_hand`]).
//!
//! # Another device, real or virtual
//!
//! The attenuation then stands on one virtual device alone. Two ways lead a lane to a levelled device
//! without it: from another virtual device — another sound mode, the cable the lane fell back to, an
//! FxSound endpoint Windows made anew —, at 100 % as a rule; and from another real device, for whose
//! sake the user has turned Windows' slider up since: headphones levelled from 20 %, unplugged and
//! plugged in again, would play at what the laptop's speakers needed. So the virtual device's last
//! level is kept for each levelled device ([`level::Levelled`]), from the lanes that played there
//! alone. A lane that starts to one, unless the last lane had the same two devices, has the virtual
//! device lowered to that level first; it is never raised. One that does not take it, or cannot be
//! read, is not followed above that level until its own has been at or below it ([`LaneGain`]), and
//! until then each start tries again.
//!
//! A stream that starts while its virtual device's level cannot be read plays at the last one known,
//! and the level is read again on the engine's beat.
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

use super::stream::StreamPlan;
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

/// The most levelled devices kept ([`level::Levelled::devices`]).
const MOST_DEVICES: usize = 64;

/// How many beats a level that could not be read at a stream's start is read again on: ten seconds.
/// Windows' notifications have it read after that.
const READ_AGAIN: u32 = 50;

/// What the output lane's gain is held to, beside its virtual device's level (module docs, "Another
/// device, real or virtual").
#[derive(Debug, Clone, Default)]
pub(super) struct LaneGain {
    /// The gain is not to go above this until the device's own has been at or below it.
    held: Option<f32>,
    /// The beats left to read the level again on.
    again: u32,
    /// The virtual and the real endpoint the lane last played from and to, or is about to, and at
    /// what gain.
    last: Option<(String, String, f32)>,
}

impl LaneGain {
    /// The virtual device's level asks for `gain`: what the lane plays at.
    pub(super) fn read(&mut self, gain: f32) -> f32 {
        self.again = 0;
        match self.held {
            Some(held) if gain > held => held,
            // A mute says nothing of the level under it.
            held => {
                self.held = held.filter(|_| gain <= 0.0);
                gain
            }
        }
    }
}

/// The gain of a virtual device at `level` decibels.
fn gain_at(level: f32) -> f32 {
    super::com::gain_of(false, 1.0, level)
}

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
    /// The device applies it itself, rather than Windows, or will not say.
    pub(crate) own: bool,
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
        let began = Instant::now();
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
        if self.lanes.output.volume.is_none()
            || self.lane_gain.held.is_some()
            || self.the_original_runs()
        {
            return Err(Levelled::Failed);
        }
        match self.system.is_played_to(id) {
            Some(false) => {}
            Some(true) => return Err(Levelled::InUse),
            None => return Err(Levelled::Failed),
        }
        let bluetooth = self.is_bluetooth(id);
        let (Some(virtual_before), Some(real_before)) = (
            self.system.endpoint_level(&virtual_id),
            self.system.endpoint_level(id),
        ) else {
            return Err(Levelled::Failed);
        };
        if bluetooth && real_before.own {
            return Err(Levelled::Failed);
        }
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
        if !self.lane_has_followed(&virtual_now) {
            // Its level could not be read: what the lane makes is still as loud as before.
            if self.put_back(&virtual_id, &virtual_before) {
                self.keep_the_lane_s_level(&virtual_id, virtual_before.scalar);
            }
            return Err(Levelled::Failed);
        }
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
            // From when the gain was set, however long the calls before it took.
            due: now + began.elapsed() + queued + PLAYS_OUT + beside,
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
        let in_use = self.system.is_played_to(&pending.real_id);
        let real = self.system.endpoint_level(&pending.real_id);
        if in_use != Some(false) || !real.is_some_and(|real| real.same(&pending.real_before)) {
            self.put_the_virtual_device_back(pending);
            return if in_use == Some(true) {
                Levelled::InUse
            } else {
                Levelled::Failed
            };
        }
        // What the lane has played at until now, before its gain is read again: one that came down
        // only with that would have louder sound still to play.
        let followed = self.lane_has_followed(&pending.virtual_now);
        self.follow_volume(DeviceDirection::Output);
        let followed = followed && self.lane_has_followed(&pending.virtual_now);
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
            self.keep_levelled(pending);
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

    /// Whether the lane plays no louder than its virtual device at `level` has it.
    fn lane_has_followed(&self, level: &EndpointLevel) -> bool {
        let stream = self.lanes.output.stream.as_ref();
        stream.is_some_and(|stream| stream.shared().gain() <= gain_at(level.master + SAME))
    }

    pub(super) fn is_bluetooth(&self, id: &str) -> bool {
        self.endpoints
            .iter()
            .any(|endpoint| endpoint.id == id && endpoint.is_bluetooth())
    }

    // ---- another device, real or virtual (module docs) ---------------------------------------

    /// The device of `pending` has been levelled.
    fn keep_levelled(&mut self, pending: &Pending) {
        let mut kept = self.levels.levelled.clone().unwrap_or_default();
        kept.devices
            .retain(|(device, _)| *device != pending.real_id);
        let level = full(pending.virtual_now.master);
        kept.devices.push((pending.real_id.clone(), level));
        let over = kept.devices.len().saturating_sub(MOST_DEVICES);
        kept.devices.drain(..over);
        kept.endpoint.clone_from(&pending.virtual_id);
        kept.real.clone_from(&pending.real_id);
        self.keep(kept);
    }

    fn keep(&mut self, kept: level::Levelled) {
        if self.levels.levelled.as_ref() != Some(&kept) {
            self.levels.levelled = Some(kept);
            self.system.keep_fxsound_levels(&self.levels);
        }
    }

    /// The output lane's stream stops: the level of its virtual device is the one its real device is
    /// to be played at again, if that has been levelled. Not while the lane is held below it, nor
    /// while the original FxSound runs, which may have written it.
    pub(super) fn remember_lane_level(&mut self) {
        let Some(stream) = self.lanes.output.stream.as_ref() else {
            return;
        };
        let plan = stream.plan();
        let (endpoint, real) = (plan.capture.clone(), plan.render.clone());
        let gain = stream.shared().gain();
        self.lane_gain.last = Some((endpoint.clone(), real.clone(), gain));
        let Some(mut kept) = self.levels.levelled.clone() else {
            return;
        };
        if self.lane_gain.held.is_some() || self.the_original_runs() {
            return;
        }
        let Some(at) = kept.devices.iter().position(|(device, _)| *device == real) else {
            return;
        };
        let level = self
            .system
            .endpoint_level(&endpoint)
            .map(|level| level.master)
            // A device that is gone: what the lane played at, unless it was muted.
            .or_else(|| (gain > 0.0).then(|| 20.0 * gain.log10()))
            .filter(|level| level.is_finite());
        if let Some(level) = level {
            kept.devices[at].1 = full(level);
            // A hold let go of since the start.
            (kept.endpoint, kept.real) = (endpoint, real);
            self.keep(kept);
        }
    }

    /// The output lane is about to start on `plan`'s devices.
    pub(super) fn carry_level(&mut self, plan: &StreamPlan) {
        self.lane_gain.held = None;
        let Some(mut kept) = self.levels.levelled.clone() else {
            return;
        };
        if kept.last_was(&plan.capture, &plan.render) {
            return;
        }
        // Kept as the stream starts, not as it stops: after a crash the next start is to know of it.
        let last = kept.level(&plan.render);
        kept.endpoint.clone_from(&plan.capture);
        kept.real.clone_from(&plan.render);
        let Some(last) = last else {
            self.keep(kept);
            return;
        };
        let low = |level: &EndpointLevel| level.master <= last + TOLERANCE;
        let mut now = self.system.endpoint_level(&plan.capture);
        if let Some(level) = now.as_ref().filter(|level| !low(level))
            && !self.the_original_runs()
        {
            let write = LevelWrite::Master(last.max(level.lowest));
            let written = self.system.set_endpoint_level(&plan.capture, &write);
            log::info!(
                "output lane: the virtual device's level carried over, {:.1} -> {:.1} dB \
                 ({written:?})",
                level.master,
                last
            );
            now = self.system.endpoint_level(&plan.capture);
            if let Some(level) = now.as_ref().filter(|level| low(level)) {
                self.keep_the_lane_s_level(&plan.capture, level.scalar);
            }
        }
        if let Some(level) = now.filter(low) {
            let gain = super::com::gain_of(level.muted, level.scalar, level.master);
            self.lane_gain.last = Some((plan.capture.clone(), plan.render.clone(), gain));
            self.keep(kept);
        } else {
            self.lane_gain.held = Some(gain_at(last));
        }
    }

    /// The gain the output lane starts at on `plan`'s devices, its virtual device's level asking for
    /// `read`, or not to be read.
    pub(super) fn first_gain(&mut self, plan: &StreamPlan, read: Option<f32>) -> f32 {
        if let Some(gain) = read {
            return self.lane_gain.read(gain);
        }
        self.lane_gain.again = READ_AGAIN;
        let kept = self.levels.levelled.as_ref();
        let kept = kept.and_then(|kept| kept.level(&plan.render));
        // What it played at to another real device says nothing for a levelled one.
        let last = self.lane_gain.last.as_ref().filter(|(endpoint, real, _)| {
            *endpoint == plan.capture && (kept.is_none() || *real == plan.render)
        });
        let gain = self
            .lane_gain
            .held
            .or(last.map(|(_, _, gain)| *gain))
            .or(kept.map(gain_at))
            .unwrap_or(1.0);
        log::warn!(
            "output lane: the virtual device's level cannot be read; starting at {:.0} %",
            gain * 100.0
        );
        gain
    }

    /// The engine's beat: the level that could not be read as the stream started is read again.
    pub(super) fn read_lane_gain_again(&mut self) {
        let Some(stream) = self.lanes.output.stream.as_ref() else {
            return;
        };
        if self.lane_gain.again == 0 {
            return;
        }
        self.lane_gain.again -= 1;
        if self.lanes.output.volume.is_none() {
            let capture = stream.plan().capture.clone();
            self.lanes.output.volume = self.system.watch_volume(&capture, DeviceDirection::Output);
        }
        self.follow_volume(DeviceDirection::Output);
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
