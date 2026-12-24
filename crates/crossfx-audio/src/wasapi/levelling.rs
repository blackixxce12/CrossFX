//! "Level": a real device whose volume CrossFX keeps in line with Windows' slider
//! ([`UiToAudio::LevelOutput`], [`crossfx_core::quiet_output`]).
//!
//! What is heard is the virtual device's level, which the lane applies itself
//! ([`super::com::gain_of`]), and the real device's own, in decibels one added to the other. The
//! user's click on "Level" moves the real device's attenuation over to the virtual one: the real
//! device goes to its full level (0 dB, or its highest below that), and Windows' slider tells how
//! loud it is. From then on the device is *levelled* ([`level::Device`]), until
//! [`UiToAudio::StopLevelling`]: it is up only while the lane plays there. These are the only real
//! devices whose volume CrossFX writes (18.3's one exception, the owner's decision of 2026-12-08). A
//! mute is never written: a device left while Windows' slider is muted gets the level under the mute.
//!
//! No moment may be louder than before by more than [`TOLERANCE`].
//!
//! # The click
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
//! Nothing is begun, raised or put back while the original FxSound runs: it mirrors one device's
//! level onto the other. Nor is it begun while another program plays to the real device itself, or
//! while that cannot be told: that would get louder by all the device is raised.
//!
//! # Leaving ([`Engine::leave_levelled`])
//!
//! Before the default is handed back or the stream ended for another device, the levelled device is
//! lowered to what was heard and read back, and the lane's gain makes up for it while the stream
//! plays on. So at every stop but the ones that start again on the same device, for the original
//! FxSound too. Where the device refuses, the default goes back all the same. A levelled device that
//! was not there to be lowered, unplugged while it played, is lowered as soon as it is listed again;
//! so is one a run before this one left up, by the crash guard (`guard`) or at the next start. Only
//! a device that stands where CrossFX left it is touched: one somebody moved is theirs. One that was
//! away, and that nothing played to without CrossFX since ([`LaneGain::through`]), was moved by its
//! driver, and is lowered too.
//!
//! Windows' default may go to the levelled device itself while the lane plays there: the user or a
//! program picks it, or the virtual device is gone. The device is then lowered as soon as that is
//! heard of, the lane makes up for it, and it stays down while the default is there
//! ([`Engine::default_goes_to`]).
//!
//! A device whose range ends above what was heard goes as low as it can, and is louder then.
//!
//! The record the guard goes by is kept up to date on the engine's beat, once in [`KEEP_EVERY`] at
//! most, and at every stop. Where it cannot be written no device is raised.
//!
//! # Coming ([`Engine::come_to`])
//!
//! A lane that starts to a levelled device takes the loudness from the real device as it stands: what
//! the user set in Windows meanwhile counts. One that stands where CrossFX left it, up or down, is
//! taken at the level it was heard at, so that nothing creeps from start to start. One nothing played
//! to without CrossFX since is never taken louder than that, wherever it stands. The virtual device
//! is set to that and read back. Then the real device goes up: before the stream starts, if Windows'
//! default is the virtual device already and no other program plays to the real one. Otherwise what
//! plays there now would get louder. Then the real device stays where it is for now, and the lane
//! makes up for the difference ([`LaneGain::make_up`]), which sounds the same. It goes up in the
//! first silence in which nobody else plays there, with the lane's gain down first as in the click's
//! steps 2 and 3. Until then, the slider turned up further than the lane can make up for raises the
//! real device by the rest, and a real device moved by hand moves the slider along. Moved by hand to
//! its full level it is up, and turned down after that it stays there.
//!
//! A virtual device that does not take its level, or cannot be read, has the real one stay down: the
//! two then are as before "Level". Only if that one cannot be lowered either is the lane not
//! followed above the level ([`LaneGain::held`]).
//!
//! A stream that starts while its virtual device's level cannot be read plays at the last one known,
//! and the level is read again on the engine's beat.
//!
//! # The devices that are not levelled
//!
//! They have one level of the virtual device among them, as ever. A levelled device moves that slider
//! to its own, so where it stood is kept first ([`level::Slider`]), and a lane that comes to one that
//! is not levelled lowers the slider to it again, if it stands higher. A virtual device that refuses
//! has the lane held to that level. The device "Stop" was pressed for has the slider that gave it,
//! 100 %, kept apart from the others'.
//!
//! The slider is never raised, but for what CrossFX itself had lowered it by for the device before
//! ([`level::Slider::lowered`]): a device that had it higher gets that back, and no more than that, if
//! nobody has moved the slider since. A levelled device's own level counts as such only while nobody
//! has listened to it, for [`LISTENED`] beats: a start passed by.
//!
//! Where the slider stands lower, it is still the levelled device's and not the user's choice for this
//! one: a start may only pass by on its way to the device the settings name. So what was kept stays
//! kept, until the user moves the slider here, which then is the slider of all of them. A device that
//! was listened to at that level, for [`LISTENED`] beats, keeps it as its own ([`level::Slider::heard`]):
//! nothing makes it louder later.
//!
//! # The original FxSound
//!
//! As it starts it may write the full level of the real device onto the virtual one. A jump up of the
//! slider therefore has the original looked for before the lane follows it, and the device is lowered
//! by the record, which knows no level from while the original ran.
//!
//! # Bluetooth
//!
//! A headset that applies its volume itself is sent a position, and attenuates by a curve of its own:
//! the decibels Windows reports are not what is heard, and levelling by them could leave it many
//! decibels louder. Such a device is never levelled ([`crossfx_core::quiet_output::Quiet::by_hand`]).
//!
//! # 18.3
//!
//! The level left on the FxSound device is kept as CrossFX's own at once, so that 18.3's rule
//! ([`super::level`]) never takes it for the original's mirror: at 100 % over 20 %, the sum is the
//! real device's old level.

use std::collections::HashSet;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crossfx_core::DeviceDirection;
use crossfx_core::messages::AudioToUi;
use crossfx_core::quiet_output::{FULL_WITHIN, Levelled};
use crossfx_core::silent_output::{LOUD, Levels};

use super::defaults::Role;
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

/// The most virtual devices kept ([`level::Levelled::sliders`]): Windows makes one anew now and then.
const MOST_SLIDERS: usize = 16;

/// How often the record of a levelled device follows the sliders.
const KEEP_EVERY: Duration = Duration::from_secs(1);

/// For how many of the engine's beats the lane has to be silent before the real device goes up, and
/// how many it waits once it could not.
const SILENT_BEATS: i32 = 3;
const NOT_NOW: i32 = -15;

/// How long a levelled device lowered for another program that played straight to it stays down at
/// least: a call that pauses its stream a moment does not have it go up and down.
const STRAIGHT_HOLD: Duration = Duration::from_secs(30);

/// How often, between two beats, the loop asks whether another program plays straight to a
/// levelled device CrossFX has raised ([`Engine::looks_straight`]): a call is heard too loud for
/// about this long (the wait ends on the system timer, so it can be some 15 ms longer).
pub(super) const STRAIGHT_LOOK: Duration = Duration::from_millis(50);

/// For how many beats sound has to be heard of a device before its slider is what the user is used to
/// there: three seconds, as [`crossfx_core::quiet_output::SOUND`].
const LISTENED: u32 = 15;

/// The level kept for a device at the bottom of its slider.
const BOTTOM: f32 = -96.0;

/// From here down a virtual device at 0 % will do.
const INAUDIBLE: f32 = -60.0;

/// How many beats a level that could not be read at a stream's start is read again on: ten seconds.
/// Windows' notifications have it read after that.
const READ_AGAIN: u32 = 50;

/// What becomes of a real device the lane makes up for ([`LaneGain::make_up`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Raising {
    /// It is up, or stays where it is.
    #[default]
    No,
    /// It goes up once the lane is silent.
    InSilence,
    /// The lane's gain is down: it goes up once what was made before has played.
    At(Instant),
}

/// What the output lane's gain depends on beside its virtual device's level (module docs, "Coming").
#[derive(Debug, Clone, Default)]
pub(super) struct LaneGain {
    /// The gain is not to go above this until the device's own has been at or below it.
    held: Option<f32>,
    /// The levelled real device is not up: the lane plays this many decibels above its virtual
    /// device's level, and at unity at most.
    make_up: Option<f32>,
    raising: Raising,
    /// The virtual and the levelled real endpoint the lane has come to and not left.
    on: Option<(String, String)>,
    /// Where that real device stood last, in decibels from its full level.
    stood: f32,
    /// What the lane itself takes off the sound, in decibels, and the virtual device's level CrossFX
    /// left with it. The two devices at the bottom of their ranges do not tell it any more. It holds
    /// while the virtual device stands there.
    part: Option<(f32, f32)>,
    /// The running stream's real device has been left: what it plays at says nothing any more.
    left: bool,
    /// The beats the lane has been silent for.
    silent: i32,
    /// The lane is on a device that is not levelled: where CrossFX found or left the slider for it
    /// ([`EndpointLevel::slider`]), and the beats sound was heard on since.
    found: Option<f32>,
    listened: u32,
    /// A level moved since the record was kept, and when it was.
    moved: bool,
    kept_at: Option<Instant>,
    /// The beats left to read the level again on.
    again: u32,
    /// The virtual endpoint the lane last played from, and the gain that one asked for.
    last: Option<(String, f32)>,
    /// The levelled devices the lane played to while Windows' default was its virtual device, and
    /// that nothing has been given to play on without CrossFX since.
    through: HashSet<String>,
    /// The levelled devices that were not there to be lowered.
    gone: HashSet<String>,
    /// The record could not be written the last time.
    unkept: bool,
    /// When the levelled device was last lowered for another program that played straight to it
    /// ([`Engine::played_straight_while_up`]).
    straight: Option<Instant>,
    /// CrossFX raised the levelled device the lane is on, and has not lowered it since.
    raised: bool,
    /// The raised levelled device whose sessions are watched ([`Engine::raised_levelled`]).
    watched: Option<String>,
}

impl LaneGain {
    /// The virtual device's level asks for `gain`: what the lane plays at.
    pub(super) fn read(&mut self, gain: f32) -> f32 {
        self.again = 0;
        let gain = self.made_up(gain);
        match self.held {
            Some(held) if gain > held => held,
            // A mute says nothing of the level under it.
            held => {
                self.held = held.filter(|_| gain <= 0.0);
                gain
            }
        }
    }

    fn made_up(&self, gain: f32) -> f32 {
        self.make_up
            .map_or(gain, |by| (gain * 10.0_f32.powf(by / 20.0)).clamp(0.0, 1.0))
    }

    /// By how many decibels `gain` asks for more than the lane can make up for.
    fn over(&self, gain: f32) -> Option<f32> {
        let over = 20.0 * gain.log10() + self.make_up?;
        (over > SAME).then_some(over)
    }

    /// The engine's beat: the loudest sample since the last one.
    pub(super) fn heard(&mut self, peak: f32) {
        if peak > LOUD {
            self.silent = self.silent.min(0);
            self.listened = self.listened.saturating_add(1);
            // The record is to say so.
            self.moved |= self.listened == LISTENED;
        } else {
            self.silent = self.silent.saturating_add(1);
        }
    }

    /// The lane is on no levelled device.
    fn leave(&mut self) {
        (self.on, self.make_up, self.raising) = (None, None, Raising::No);
        self.part = None;
        self.raised = false;
    }

    /// The real device stands `stood` decibels from its full level, and the lane makes up for it.
    /// One that is up has nothing to wait for: turned down after that, it stays there.
    fn make_up_for(&mut self, stood: f32) {
        if (stood - self.stood).abs() > SAME {
            self.part = None;
        }
        self.stood = stood;
        self.make_up = (stood < -SAME).then_some(-stood);
        if self.make_up.is_none() {
            self.raising = Raising::No;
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
    pub(crate) fn loudest(&self) -> f32 {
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

    pub(crate) fn is_known(&self) -> bool {
        self.channels
            .iter()
            .chain([&self.scalar, &self.master, &self.lowest, &self.highest])
            .all(|value| value.is_finite())
    }

    /// Its level from its full one.
    fn below(&self) -> f32 {
        self.loudest() - full(self.highest)
    }

    /// Whether it cannot be set any lower.
    fn is_lowest(&self) -> bool {
        self.loudest() <= self.lowest + TOLERANCE
    }

    /// Its level as Windows' slider for it shows it.
    fn slider(&self) -> f32 {
        if self.scalar <= 0.0 {
            BOTTOM
        } else {
            full(self.master)
        }
    }

    /// Its channels' distance to the loudest; the `kept` one for a channel that is at the bottom
    /// because of it. One the user turned off is there without it.
    fn balance(&self, kept: &[f32]) -> Vec<f32> {
        let bottom = self.lowest + SAME;
        let loudest = self.loudest();
        let same = kept.len() == self.channels.len();
        let distance = |(at, level): (usize, &f32)| match kept.get(at).filter(|_| same) {
            Some(kept) if *level <= bottom && loudest + kept <= bottom => *kept,
            _ => level - loudest,
        };
        self.channels.iter().enumerate().map(distance).collect()
    }

    /// What sets its loudest channel to `below` its full level, the others at `balance`.
    fn at(&self, below: f32, balance: &[f32]) -> LevelWrite {
        let loudest = (full(self.highest) + below).clamp(self.lowest, self.highest);
        if balance.iter().any(|distance| *distance < -SAME) {
            let channel = |distance: &f32| (loudest + distance.min(0.0)).max(self.lowest);
            LevelWrite::Channels(balance.iter().map(channel).collect())
        } else {
            LevelWrite::Master(loudest)
        }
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
        let queued = self.queued();
        if self.lanes.output.volume.is_none()
            || self.lane_gain.held.is_some()
            || self.lane_gain.make_up.is_some()
            || self.the_original_runs()
        {
            return Err(Levelled::Failed);
        }
        match self.plays_straight_to(id) {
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
        if !self.is_levelled(id) {
            // A slider moved a moment ago, before it is moved from here.
            self.remember_slider(&virtual_id, id);
        }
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
        let in_use = self.plays_straight_to(&pending.real_id);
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
        // Kept before the device goes up: after a crash it is known to be.
        let before = self.levels.levelled.clone();
        if !self.keep_levelled(pending) {
            self.keep(before);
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
            self.lane_gain.leave();
            self.lane_gain.on = Some((pending.virtual_id.clone(), pending.real_id.clone()));
            self.lane_gain.stood = 0.0;
            self.lane_gain.raised = true;
            return Levelled::Done;
        }
        log::warn!(
            "output lane: {} did not take its full level ({written:?}); put back",
            pending.label
        );
        // One that stays up is levelled after all: it is to be lowered when the lane leaves it.
        if self.put_back(&pending.real_id, &pending.real_before) {
            self.keep(before);
            self.put_the_virtual_device_back(pending);
        } else {
            self.remember_lane_level();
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

    // ---- the levelled devices (module docs) --------------------------------------------------

    /// The device of `pending` is levelled. Whether that is kept.
    fn keep_levelled(&mut self, pending: &Pending) -> bool {
        self.keep_slider(&pending.virtual_id, &pending.virtual_before);
        if let Some(mut slider) = self.slider(&pending.virtual_id) {
            slider.stopped.retain(|(id, _)| *id != pending.real_id);
            slider.heard.retain(|(id, _)| *id != pending.real_id);
            slider.lowered = None;
            self.store_slider(slider);
        }
        self.store(level::Device {
            id: pending.real_id.clone(),
            level: full(pending.virtual_now.master),
            stands: 0.0,
            balance: pending.real_before.balance(&[]),
        })
    }

    fn levelled_device(&self, id: &str) -> Option<level::Device> {
        self.levels.levelled.as_ref()?.device(id).cloned()
    }

    /// Whether the lane makes up for a levelled device that is not up.
    pub(super) const fn lane_makes_up(&self) -> bool {
        self.lane_gain.make_up.is_some()
    }

    /// Whether CrossFX keeps the volume of the real device `id`.
    pub(super) fn is_levelled(&self, id: &str) -> bool {
        let kept = self.levels.levelled.as_ref();
        kept.is_some_and(|kept| kept.device(id).is_some())
    }

    /// Keep `device`. Whether it is kept.
    fn store(&mut self, device: level::Device) -> bool {
        let mut kept = self.levels.levelled.clone().unwrap_or_default();
        if let Some(old) = kept.devices.iter_mut().find(|old| old.id == device.id) {
            *old = device;
        } else {
            kept.devices.push(device);
            let over = kept.devices.len().saturating_sub(MOST_DEVICES);
            kept.devices.drain(..over);
        }
        self.keep(Some(kept))
    }

    fn keep(&mut self, kept: Option<level::Levelled>) -> bool {
        let kept = kept.filter(|kept| !kept.is_empty());
        if self.levels.levelled != kept || self.lane_gain.unkept {
            self.levels.levelled = kept;
            self.write_levels();
        }
        !self.lane_gain.unkept
    }

    /// Write the record.
    pub(super) fn write_levels(&mut self) {
        self.lane_gain.unkept = !self.system.keep_fxsound_levels(&self.levels);
    }

    // ---- the slider of the devices that are not levelled (module docs) -----------------------

    fn slider(&self, id: &str) -> Option<level::Slider> {
        self.levels.levelled.as_ref()?.slider(id).cloned()
    }

    /// The virtual device `id`, at `now`, is to take a levelled device's level.
    fn keep_slider(&mut self, id: &str, now: &EndpointLevel) {
        let mut kept = self.levels.levelled.clone().unwrap_or_default();
        if kept.slider(id).is_some() {
            return;
        }
        kept.sliders.push(level::Slider {
            id: id.to_owned(),
            level: now.slider(),
            ..level::Slider::default()
        });
        let over = kept.sliders.len().saturating_sub(MOST_SLIDERS);
        kept.sliders.drain(..over);
        self.keep(Some(kept));
    }

    fn store_slider(&mut self, slider: level::Slider) {
        let mut kept = self.levels.levelled.clone().unwrap_or_default();
        if let Some(old) = kept.sliders.iter_mut().find(|old| old.id == slider.id) {
            *old = slider;
            self.keep(Some(kept));
        }
    }

    /// The virtual device `id` stands where the devices that are not levelled have it.
    fn forget_slider(&mut self, id: &str) {
        if let Some(mut kept) = self.levels.levelled.clone() {
            kept.sliders.retain(|slider| slider.id != id);
            self.keep(Some(kept));
        }
    }

    /// Undo what CrossFX lowered the virtual device `id` by for the device before, up to `level` and no
    /// further than it stood. Without a level only see whether it still stands there.
    fn undo_lowering(&mut self, id: &str, level: Option<f32>) {
        let slider = self.slider(id);
        let Some((mut slider, (from, to))) = slider.and_then(|it| it.lowered.map(|by| (it, by)))
        else {
            return;
        };
        let Some(now) = self.level_of(id).map(|now| now.slider()) else {
            return;
        };
        if (now - to).abs() > SAME {
            // Somebody else has moved it.
            slider.lowered = None;
        } else if let Some(level) = level
            .map(|level| level.min(from))
            .filter(|it| *it > now + SAME)
            && self.set_virtual_device(id, level)
        {
            let now = self.level_of(id).map(|now| now.slider());
            slider.lowered = now.filter(|now| *now < from - SAME).map(|now| (from, now));
        }
        self.store_slider(slider);
    }

    /// CrossFX has set the virtual device `id`, which stood at `before`, for the device the lane comes to.
    fn note_lowering(&mut self, id: &str, before: f32) {
        let now = self.level_of(id).map(|now| now.slider());
        let (Some(mut slider), Some(now)) = (self.slider(id), now) else {
            return;
        };
        if now < before - SAME {
            let from = slider.lowered.map_or(before, |(from, _)| from.max(before));
            slider.lowered = Some((from, now));
        } else if now > before + SAME {
            slider.lowered = None;
        }
        self.store_slider(slider);
    }

    /// The lane is about to start to `render`, which is not levelled.
    fn give_the_slider_back(&mut self, capture: &str, render: &str) {
        (self.lane_gain.found, self.lane_gain.listened) = (None, 0);
        let Some(slider) = self.slider(capture) else {
            return;
        };
        let own = slider.own(render);
        let level = own.unwrap_or(slider.level);
        self.undo_lowering(capture, Some(level));
        let before = self.level_of(capture).map(|now| now.slider());
        let there = before
            .is_some_and(|now| now <= level + SAME || self.set_virtual_device(capture, level));
        if !there {
            self.lane_gain.held = Some(gain_at(level));
            return;
        }
        if let Some(before) = before {
            self.note_lowering(capture, before);
        }
        let Some(mut slider) = self.slider(capture) else {
            return;
        };
        let found = self.level_of(capture).map(|now| now.slider());
        self.lane_gain.found = found;
        if own.is_some() || found.is_none_or(|found| found < slider.level - SAME) {
            return;
        }
        // The slider is the kept one again: only a device it is too loud for needs more, and one it was
        // lowered from just now.
        let was_higher = slider.lowered.is_some();
        slider.stopped.retain(|(_, own)| {
            *own < slider.level - SAME || (was_higher && *own > slider.level + SAME)
        });
        slider
            .heard
            .retain(|(_, heard)| *heard < slider.level - SAME);
        if slider.heard.is_empty() && slider.stopped.is_empty() {
            self.forget_slider(capture);
        } else {
            self.store_slider(slider);
        }
    }

    /// The lane plays from `capture` to `render`, which is not levelled, at its slider's level.
    fn remember_slider(&mut self, capture: &str, render: &str) {
        // A slider CrossFX has in hand says nothing.
        let Some(mut slider) = self.slider(capture).filter(|_| self.levelling.is_none()) else {
            return;
        };
        let now = self.level_of(capture).map(|now| now.slider());
        let Some(now) = now.filter(|_| !self.the_original_runs()) else {
            return;
        };
        let by_hand = self
            .lane_gain
            .found
            .is_none_or(|found| (now - found).abs() > SAME);
        let listened = self.lane_gain.listened >= LISTENED;
        if !by_hand && !listened {
            return;
        }
        if by_hand {
            (self.lane_gain.found, self.lane_gain.listened) = (Some(now), 0);
        }
        if let Some((_, level)) = slider.stopped.iter_mut().find(|(id, _)| id == render) {
            *level = now;
            if by_hand {
                slider.lowered = None;
            }
        } else if by_hand {
            self.forget_slider(capture);
            return;
        } else if now < slider.level - SAME {
            slider.heard.retain(|(id, _)| id != render);
            slider.heard.push((render.to_owned(), now));
            let over = slider.heard.len().saturating_sub(MOST_SLIDERS);
            slider.heard.drain(..over);
        }
        self.store_slider(slider);
    }

    // ------------------------------------------------------------------------------------------

    fn level_of(&mut self, id: &str) -> Option<EndpointLevel> {
        let level = self.system.endpoint_level(id);
        level.filter(EndpointLevel::is_known)
    }

    /// The output lane's stream stops, or a slider has moved: what is heard of its levelled device
    /// is what that is to be lowered to. Not while the lane is held below it, nor while the original
    /// FxSound runs, which may have written either device.
    pub(super) fn remember_lane_level(&mut self) {
        let stream = self.lanes.output.stream.as_ref();
        let Some(stream) = stream.filter(|_| !self.lane_gain.left) else {
            return;
        };
        let plan = stream.plan();
        let (endpoint, real) = (plan.capture.clone(), plan.render.clone());
        let gain = stream.shared().gain();
        let made_up = gain_at(-self.lane_gain.make_up.unwrap_or(0.0));
        self.lane_gain.last = Some((endpoint.clone(), gain * made_up));
        self.lane_gain.moved = false;
        if self.lane_gain.held.is_some() {
            return;
        }
        let Some(mut device) = self.levelled_device(&real) else {
            self.remember_slider(&endpoint, &real);
            return;
        };
        if self.lane_gain.listened >= LISTENED
            && let Some(mut slider) = self.slider(&endpoint)
            && slider.lowered.take().is_some()
        {
            self.store_slider(slider);
        }
        if self.system.defaults(DeviceDirection::Output).main() == Some(endpoint.as_str()) {
            self.lane_gain.through.insert(real.clone());
        }
        let virtual_now = self.level_of(&endpoint);
        let real_now = self.level_of(&real);
        // Looked at after the levels: what it wrote is not among them.
        if self.the_original_runs() {
            return;
        }
        let make_up = match (self.lane_gain.raising, &real_now) {
            // On its way up: heard a moment ago, and in a moment again.
            (Raising::At(_), Some(real)) => -real.below(),
            _ => self.lane_gain.make_up.unwrap_or(0.0),
        };
        let lane = match virtual_now {
            Some(level) if level.scalar <= 0.0 => BOTTOM,
            Some(level) => (full(level.master) + make_up).min(0.0),
            // A device that is gone: what the lane played at, unless it was muted.
            None if gain > 0.0 => 20.0 * gain.log10(),
            None => return,
        };
        if let Some(real_now) = real_now {
            device.stands = real_now.below();
            device.balance = real_now.balance(&device.balance);
        }
        device.level = (lane + device.stands).max(BOTTOM);
        self.store(device);
    }

    /// The sound no longer goes to the levelled devices through CrossFX, but to `staying`: each is
    /// lowered to what was heard, where it stands as CrossFX left it.
    pub(super) fn leave_levelled(&mut self, staying: Option<&str>) {
        let kept = self.levels.levelled.clone().unwrap_or_default();
        for device in kept.devices {
            if Some(device.id.as_str()) == staying {
                continue;
            }
            if !self.is_listed(DeviceDirection::Output, &device.id) {
                self.lane_gain.gone.insert(device.id);
                continue;
            }
            let as_left = self.stands_as_left(&device);
            self.lane_gain.gone.remove(&device.id);
            if !as_left {
                continue;
            }
            self.lower(&device.id);
            let stands = self.levelled_device(&device.id).map(|now| now.stands);
            if let (Some(stands), Some(stream)) = (stands, self.lanes.output.stream.as_ref())
                && stream.plan().render == device.id
                && !self.lane_gain.left
            {
                // The default is still on the virtual device: what plays until it has moved is as
                // loud as it was.
                if stream.shared().gain() > 0.0 && self.lane_gain.held.is_none() {
                    stream.shared().set_gain(gain_at(device.level - stands));
                }
            }
        }
        let stream = self.lanes.output.stream.as_ref();
        self.lane_gain.left |=
            stream.is_some_and(|stream| Some(stream.plan().render.as_str()) != staying);
        let on = self.lane_gain.on.as_ref();
        if on.is_some_and(|(_, real)| Some(real.as_str()) != staying) {
            self.lane_gain.leave();
        }
    }

    /// The real device the output lane plays to, or is about to play to again.
    pub(super) fn lane_stays_on(&self) -> Option<String> {
        let stream = self.lanes.output.stream.as_ref();
        stream
            .map(|stream| stream.plan().render.clone())
            .or_else(|| self.lane_gain.on.as_ref().map(|(_, real)| real.clone()))
    }

    /// Whether `device` stands where CrossFX left it, or where its driver put it while it was away.
    fn stands_as_left(&mut self, device: &level::Device) -> bool {
        let away =
            self.lane_gain.gone.contains(&device.id) && self.lane_gain.through.contains(&device.id);
        self.level_of(&device.id)
            .is_some_and(|now| away || (now.below() - device.stands).abs() <= level::MOVED)
    }

    /// The defaults go back to the real devices: what they are set to from now on is the user's.
    pub(super) fn sound_goes_straight(&mut self) {
        let mut through = std::mem::take(&mut self.lane_gain.through);
        through.retain(|id| !self.is_listed(DeviceDirection::Output, id));
        self.lane_gain.through = through;
    }

    /// Somebody else, or Windows, gave the default of a playback role to `id`: what is played goes
    /// there without the lane (module docs, "Leaving").
    pub(super) fn default_goes_to(&mut self, id: &str) {
        let Some(device) = self.levelled_device(id) else {
            return;
        };
        let stream = self.lanes.output.stream.as_ref();
        let playing = stream.is_some_and(|stream| stream.plan().render == id);
        if !playing || self.lane_gain.left {
            if self.stands_as_left(&device) {
                self.lower(id);
            }
        } else if self.lane_gain.held.is_some() {
            if self.lower(id) {
                // The two are as before "Level".
                self.lane_gain.held = None;
            }
        } else if let Some((capture, _)) = self.lane_gain.on.clone() {
            self.remember_lane_level();
            self.lower(id);
            self.make_up_with_the_slider(&capture, id);
        }
        self.lane_gain.through.remove(id);
        self.follow_volume(DeviceDirection::Output);
    }

    /// The levelled device `render` has been lowered under the running lane, which makes up for it.
    fn make_up_with_the_slider(&mut self, capture: &str, render: &str) {
        let Some(device) = self.levelled_device(render) else {
            return;
        };
        let lane = (device.level - device.stands).min(0.0);
        if let Some(stream) = self.lanes.output.stream.as_ref()
            && stream.shared().gain() > 0.0
        {
            stream.shared().set_gain(gain_at(lane));
        }
        // A device moved by hand while it was up is heard below the slider: that goes along.
        if self.set_virtual_device(capture, device.level.min(0.0)) {
            self.wait_for_a_silence(capture, render);
        } else if let Some(now) = self.level_of(capture) {
            self.lane_gain.make_up_for(device.stands);
            self.lane_gain.make_up = Some(lane - full(now.master)).filter(|by| *by > SAME);
            self.lane_gain.raising = Raising::No;
        }
        self.lane_gain.silent = 0;
    }

    /// Lower the levelled device `id` to its level, if it stands above that. Whether it is as low
    /// then.
    pub(super) fn lower(&mut self, id: &str) -> bool {
        let (Some(mut device), Some(mut now)) = (self.levelled_device(id), self.level_of(id))
        else {
            return false;
        };
        if self
            .lane_gain
            .on
            .as_ref()
            .is_some_and(|(_, render)| render == id)
        {
            self.lane_gain.raised = false;
        }
        let wanted = full(now.highest) + device.level;
        let as_low =
            |now: &EndpointLevel| now.loudest() <= wanted + TOLERANCE || now.below() <= INAUDIBLE;
        device.balance = now.balance(&device.balance);
        if now.loudest() > wanted.max(now.lowest) + SAME {
            let written = self
                .system
                .set_endpoint_level(id, &now.at(device.level, &device.balance));
            let Some(read) = self.level_of(id) else {
                return false;
            };
            let label = self.label_of(id);
            if as_low(&read) {
                log::info!("output lane: {label} lowered to what was heard, {wanted:.1} dB");
            } else if read.is_lowest() {
                log::warn!(
                    "output lane: {label} goes no lower than {:.1} dB; {wanted:.1} dB was heard",
                    read.loudest()
                );
            } else {
                log::warn!("output lane: {label} could not be lowered ({written:?})");
            }
            now = read;
        }
        device.stands = now.below();
        self.store(device);
        as_low(&now)
    }

    /// Raise the levelled device `id` to its full level. Whether it is there then.
    fn raise(&mut self, id: &str) -> bool {
        let (Some(mut device), Some(before)) = (self.levelled_device(id), self.level_of(id)) else {
            return false;
        };
        if self.the_original_runs() {
            return false;
        }
        let kept = device.clone();
        device.balance = before.balance(&device.balance);
        device.stands = 0.0;
        let write = before.at(0.0, &device.balance);
        if !self.store(device.clone()) {
            // After a crash nobody would know that it is up.
            log::warn!("output lane: {id} stays down: its level could not be kept");
            self.store(kept);
            return false;
        }
        let written = self.system.set_endpoint_level(id, &write);
        let up = self
            .level_of(id)
            .filter(|now| written.is_ok() && now.below().abs() <= TOLERANCE);
        if let Some(now) = up {
            device.stands = now.below();
            self.store(device);
            self.lane_gain.raised = true;
            return true;
        }
        log::warn!("output lane: {id} did not take its full level ({written:?}); put back");
        self.put_back(id, &before);
        if let Some(now) = self.level_of(id) {
            device.stands = now.below();
            self.store(device);
        }
        false
    }

    /// Whether the real device `render` may go up: what is played goes to `capture`, and nobody
    /// plays to the real device itself.
    fn may_raise(&mut self, capture: &str, render: &str) -> bool {
        self.system.defaults(DeviceDirection::Output).main() == Some(capture)
            && self.plays_straight_to(render) == Some(false)
    }

    /// Whether somebody plays to the real device `id` itself, or would: Windows' default of a
    /// playback role is there. `None` where that cannot be told.
    fn plays_straight_to(&mut self, id: &str) -> Option<bool> {
        let defaults = self.system.defaults(DeviceDirection::Output);
        let mut roles = Role::ALL.into_iter().filter(|role| role.is_pick());
        if roles.any(|role| defaults.get(role) == Some(id)) {
            return Some(true);
        }
        self.system.is_played_to(id)
    }

    /// Set the virtual device `id` to `level` decibels. Whether it is there then; if not, it is put
    /// back.
    fn set_virtual_device(&mut self, id: &str, level: f32) -> bool {
        let Some(before) = self.level_of(id) else {
            return false;
        };
        if self.the_original_runs() {
            return false;
        }
        let level = level.min(full(before.highest));
        if (full(before.master) - level).abs() <= SAME {
            return true;
        }
        let write = LevelWrite::Master(level.clamp(before.lowest, before.highest));
        let written = self.system.set_endpoint_level(id, &write);
        let there = self.level_of(id).filter(|now| {
            if now.scalar <= 0.0 {
                level <= INAUDIBLE
            } else {
                (full(now.master) - level).abs() <= TOLERANCE
            }
        });
        log::info!(
            "output lane: the virtual device's level {:.1} -> {level:.1} dB ({written:?})",
            before.master
        );
        if let Some(now) = there {
            self.keep_the_lane_s_level(id, now.scalar);
            return true;
        }
        self.put_back(id, &before);
        false
    }

    /// The output lane is about to start on `plan`'s devices (module docs, "Coming").
    pub(super) fn come_to(&mut self, plan: &StreamPlan) {
        let (capture, render) = (plan.capture.as_str(), plan.render.as_str());
        let pair = (plan.capture.clone(), plan.render.clone());
        self.lane_gain.held = None;
        self.lane_gain.left = false;
        self.lane_gain.gone.remove(render);
        let Some(mut device) = self.levelled_device(render) else {
            self.lane_gain.leave();
            self.give_the_slider_back(capture, render);
            return;
        };
        let real = self.level_of(render);
        let moved = real
            .as_ref()
            .filter(|real| (real.below() - device.stands).abs() > level::MOVED);
        if moved.is_none() && self.lane_gain.on.as_ref() == Some(&pair) {
            // The same stream over again: both sliders are the user's, as they stand.
            return;
        }
        self.lane_gain.leave();
        if real.as_ref().is_some_and(|real| real.own) && self.is_bluetooth(render) {
            self.give_the_slider_back(capture, render);
            return;
        }
        if let Some(moved) = moved {
            let stands = if moved.scalar <= 0.0 {
                BOTTOM
            } else {
                moved.below()
            };
            device.level = if self.lane_gain.through.contains(render) {
                // Not by anybody who listened to it: no louder than the slider had it.
                device.level.min(stands)
            } else {
                stands
            };
            device.stands = moved.below();
            self.store(device.clone());
        }
        self.undo_lowering(capture, None);
        self.lane_gain.listened = 0;
        let before = self.level_of(capture);
        if let Some(before) = &before {
            self.keep_slider(capture, before);
        }
        let set = self.set_virtual_device(capture, device.level.min(0.0));
        if let Some(before) = before.filter(|_| set) {
            self.note_lowering(capture, before.slider());
        }
        if !set {
            let low = self
                .level_of(capture)
                .is_some_and(|now| now.master <= device.level + TOLERANCE);
            if !self.lower(render) && !low {
                let stands = self.levelled_device(render).map_or(0.0, |now| now.stands);
                self.lane_gain.held = Some(gain_at((device.level - stands).min(0.0)));
            }
            return;
        }
        self.lane_gain.on = Some(pair);
        self.lane_gain.silent = 0;
        let Some(real) = real else {
            // Taken to be up.
            self.lane_gain.make_up_for(0.0);
            return;
        };
        if self.may_raise(capture, render) && (real.below() >= -SAME || self.raise(render)) {
            // Up already counts as raised: the device is watched however it came to stand there.
            self.lane_gain.raised = true;
            self.lane_gain.make_up_for(real.below().max(0.0));
            return;
        }
        self.lower(render);
        self.wait_for_a_silence(capture, render);
    }

    /// The real device `render` has been lowered to what is heard, and `capture` set to that: the
    /// lane makes up for it, and it goes up in a silence.
    fn wait_for_a_silence(&mut self, capture: &str, render: &str) {
        self.make_up_as_it_stands(render);
        if self.lane_gain.make_up.is_none() {
            return;
        }
        self.lane_gain.raising = Raising::InSilence;
        // Both at the bottom: whoever turns the real device up from there says how loud it is.
        if let (Some(slider), Some(real)) = (self.level_of(capture), self.level_of(render))
            && slider.slider() <= INAUDIBLE
            && real.is_lowest()
        {
            self.lane_gain.part = Some((full(slider.master), 0.0));
        }
    }

    /// The engine's beat: the record follows the sliders, and a levelled device that is not up goes
    /// up in a silence.
    pub(super) fn tend_levelled(&mut self, now: Instant) {
        let due = self
            .lane_gain
            .kept_at
            .is_none_or(|at| now >= at + KEEP_EVERY);
        if self.lane_gain.moved && due {
            self.lane_gain.kept_at = Some(now);
            self.remember_lane_level();
        }
        let Some((capture, render)) = self.lane_gain.on.clone() else {
            return;
        };
        if self.lanes.output.stream.is_none()
            || self.played_straight_while_up(&capture, &render, now, false)
        {
            return;
        }
        match self.lane_gain.raising {
            Raising::InSilence if self.lane_gain.silent >= SILENT_BEATS => {
                let held = self
                    .lane_gain
                    .straight
                    .is_some_and(|at| now < at + STRAIGHT_HOLD);
                let up_to_it =
                    !held && self.may_raise(&capture, &render) && !self.the_original_runs();
                if up_to_it {
                    self.lane_gain.make_up = None;
                    self.follow_volume(DeviceDirection::Output);
                }
                if up_to_it && self.lane_is_at(&capture) {
                    let beside = if self.is_bluetooth(&render) {
                        BLUETOOTH_PLAYS_OUT
                    } else {
                        Duration::ZERO
                    };
                    self.lane_gain.raising = Raising::At(now + self.queued() + PLAYS_OUT + beside);
                } else {
                    self.not_now(&render);
                }
            }
            Raising::At(due) if now >= due => {
                if self.lane_is_at(&capture) && self.may_raise(&capture, &render) {
                    self.lane_gain.raising = Raising::No;
                    self.raise(&render);
                    // One that did not take it stays as it is until the lane comes again.
                    self.make_up_as_it_stands(&render);
                    self.follow_volume(DeviceDirection::Output);
                } else {
                    self.not_now(&render);
                }
                self.real_levels_changed(now);
            }
            _ => {}
        }
    }

    /// Whether another program plays straight to the levelled device `render` while CrossFX has it
    /// raised above its level — a call program on Windows' communications default, which the lane
    /// leaves on the real device — and it has been given back for that: lowered first, then the lane
    /// makes up, as when a playback default goes there ([`Self::default_goes_to`]). Asked on every
    /// beat, so heard a beat late at most. It goes up again only in a silence nobody plays to it in,
    /// and not within [`STRAIGHT_HOLD`]. `opened`: another process has just opened a session there
    /// ([`Self::session_opened_on`]), which goes down at once, before that session plays. Any
    /// session counts, one that never plays too (a device probe, a loopback capture): the device
    /// then stays down for the hold, which is quieter, never louder.
    fn played_straight_while_up(
        &mut self,
        capture: &str,
        render: &str,
        now: Instant,
        opened: bool,
    ) -> bool {
        let up = self
            .levelled_device(render)
            .is_some_and(|device| device.stands > device.level + SAME);
        let tried = self
            .lane_gain
            .straight
            .is_some_and(|at| now < at + KEEP_EVERY);
        if !up
            || !self.lane_gain.raised
            || self.lane_gain.make_up.is_some()
            || tried
            || self.lane_gain.held.is_some()
            || self.lane_gain.left
            || (!opened && self.system.is_played_to(render) != Some(true))
        {
            return false;
        }
        let label = self.label_of(render);
        let what = if opened {
            "opens a session on"
        } else {
            "plays straight to"
        };
        log::info!("output lane: another program {what} {label}: it goes down");
        self.lane_gain.straight = Some(now);
        self.remember_lane_level();
        self.lower(render);
        self.make_up_with_the_slider(capture, render);
        self.follow_volume(DeviceDirection::Output);
        true
    }

    /// The levelled device CrossFX has raised and the lane plays to, while
    /// [`Self::played_straight_while_up`] may lower it: its sessions are watched, and the loop looks
    /// at it between two beats ([`Self::looks_straight`]).
    pub(super) fn raised_levelled(&self) -> Option<String> {
        let (_, render) = self.lane_gain.on.as_ref()?;
        let up = self
            .levelled_device(render)
            .is_some_and(|device| device.stands > device.level + SAME);
        (up && self.lane_gain.raised
            && self.lane_gain.make_up.is_none()
            && self.lanes.output.stream.is_some())
        .then(|| render.clone())
    }

    /// Whether the loop wakes every [`STRAIGHT_LOOK`] between two beats too, for
    /// [`Self::look_straight`] alone: only while a levelled device stands raised.
    pub(crate) fn looks_straight(&self) -> bool {
        self.raised_levelled().is_some()
    }

    /// Between two beats: whether another program plays straight to the raised levelled device, and
    /// nothing else ([`Self::played_straight_while_up`]).
    pub(crate) fn look_straight(&mut self, now: Instant) {
        if let Some((capture, render)) = self.lane_gain.on.clone()
            && self.lanes.output.stream.is_some()
        {
            self.played_straight_while_up(&capture, &render, now, false);
        }
    }

    /// Whether the sessions watched are not those [`Self::raised_levelled`] asks for.
    pub(super) fn straight_watch_stale(&self) -> bool {
        self.raised_levelled() != self.lane_gain.watched
    }

    /// The raised levelled device whose sessions are now watched, if any.
    pub(super) fn straight_watched(&mut self, id: Option<String>) {
        self.lane_gain.watched = id;
    }

    /// Another process opened a session on `endpoint` ([`Event::Session`](super::Event::Session)):
    /// the raised levelled device goes down at once, before that session plays.
    pub(super) fn session_opened_on(&mut self, endpoint: &str, now: Instant) {
        if let Some((capture, render)) = self.lane_gain.on.clone()
            && render == endpoint
            && self.lanes.output.stream.is_some()
        {
            self.played_straight_while_up(&capture, &render, now, true);
        }
    }

    /// The lane makes up for the real device `render` as it stands; one not to be read may be up.
    fn make_up_as_it_stands(&mut self, render: &str) {
        let stands = self.level_of(render).map_or(0.0, |now| now.below());
        self.lane_gain.make_up_for(stands);
    }

    /// The real device stays where it is for some more seconds.
    fn not_now(&mut self, render: &str) {
        self.lane_gain.raising = Raising::InSilence;
        if self.level_of(render).is_some() {
            if self.lane_gain.make_up.is_none() {
                self.lane_gain.make_up_for(self.lane_gain.stood);
            }
            // One moved a moment ago, before Windows' notification is here, is not put back.
            self.real_device_moved();
            self.make_up_as_it_stands(render);
        } else {
            // It may be up.
            self.lane_gain.make_up = None;
        }
        self.lane_gain.silent = NOT_NOW;
        self.follow_volume(DeviceDirection::Output);
    }

    /// Whether the lane plays no louder than its virtual device `capture` has it.
    fn lane_is_at(&mut self, capture: &str) -> bool {
        self.level_of(capture)
            .is_some_and(|level| self.lane_has_followed(&level))
    }

    /// How long what the lane's ring holds plays.
    fn queued(&self) -> Duration {
        self.lanes
            .output
            .stream
            .as_ref()
            .map_or(Duration::ZERO, |stream| {
                let rate = stream.opened().format.rate.max(1);
                let fill = stream.shared().fill.load(Ordering::Relaxed).min(rate);
                Duration::from_secs_f64(f64::from(fill) / f64::from(rate))
            })
    }

    /// Whether the slider went up by much at once on a levelled device: the original FxSound may have
    /// started (module docs).
    pub(super) fn slider_jumped(&self) -> bool {
        let lane = &self.lanes.output;
        let asked = lane.volume.as_ref().and_then(|volume| volume.gain());
        let (Some(asked), Some(stream)) = (asked, lane.stream.as_ref()) else {
            return false;
        };
        self.lane_gain.on.is_some()
            && self.is_driver(&stream.plan().capture)
            && self.lane_gain.made_up(asked) > stream.shared().gain() * 1.5
    }

    /// The virtual device asks for `gain`, and the lane plays at `now`: what it is to play at, if it
    /// follows.
    pub(super) fn gain_for(&mut self, gain: f32, now: f32) -> Option<f32> {
        if self.original.is_some()
            && self.lane_gain.on.is_some()
            && self.lane_gain.made_up(gain) > now
        {
            return None;
        }
        self.raise_by_the_rest(gain);
        Some(self.lane_gain.read(gain))
    }

    /// Where `gain` is more than the lane can make up for, the real device goes up by the rest.
    fn raise_by_the_rest(&mut self, gain: f32) {
        self.lane_gain.moved = true;
        let (Some(over), Some((_, render))) =
            (self.lane_gain.over(gain), self.lane_gain.on.clone())
        else {
            return;
        };
        if self.lane_gain.unkept {
            return;
        }
        let (Some(device), Some(real)) = (self.levelled_device(&render), self.level_of(&render))
        else {
            return;
        };
        let write = real.at(
            (real.below() + over).min(0.0),
            &real.balance(&device.balance),
        );
        let written = self.system.set_endpoint_level(&render, &write);
        let Some(now) = self.level_of(&render) else {
            return;
        };
        if written.is_err() {
            log::warn!("output lane: {render} does not follow the slider ({written:?})");
        }
        self.lane_gain.make_up_for(now.below());
    }

    /// The real device's volume has changed. One the lane makes up for, moved by somebody else, has
    /// the slider move along.
    pub(super) fn real_device_moved(&mut self) {
        self.lane_gain.moved = true;
        let (Some(make_up), Some((capture, render))) =
            (self.lane_gain.make_up, self.lane_gain.on.clone())
        else {
            return;
        };
        let (Some(real), Some(level)) = (self.level_of(&render), self.level_of(&capture)) else {
            return;
        };
        let stands = real.below();
        if (stands - self.lane_gain.stood).abs() <= SAME {
            return;
        }
        let part = self.lane_gain.part.take();
        let part = part.filter(|(left, _)| (full(level.master) - left).abs() <= SAME);
        let lane = part.map_or((full(level.master) + make_up).min(0.0), |(_, lane)| lane);
        let heard = if real.scalar <= 0.0 {
            BOTTOM
        } else {
            (stands + lane).clamp(BOTTOM, 0.0)
        };
        self.lane_gain.stood = stands;
        if self.set_virtual_device(&capture, heard) {
            self.lane_gain.make_up_for(stands);
            let left = self.level_of(&capture);
            self.lane_gain.part = left.map(|left| (full(left.master), lane));
            self.follow_volume(DeviceDirection::Output);
        }
    }

    /// The user ends it for the real device `id` ([`UiToAudio::StopLevelling`]).
    pub(super) fn stop_levelling(&mut self, id: &str, now: Instant) {
        let outcome = self.end_levelling(id);
        log::info!("output lane: {id} no longer to be levelled: {outcome:?}");
        self.follow_volume(DeviceDirection::Output);
        self.real_levels_changed(now);
        self.virtual_levels_changed(now);
        let label = self.label_of(id);
        self.notify(AudioToUi::Levelled { label, outcome });
    }

    /// The real device goes down to what is heard, and only then the virtual one to 100 %.
    fn end_levelling(&mut self, id: &str) -> Levelled {
        let running = self.lanes.output.stream.as_ref().filter(|stream| {
            stream.plan().render == id && !stream.has_ended() && self.is_levelled(id)
        });
        let Some(capture) = running.map(|stream| stream.plan().capture.clone()) else {
            return Levelled::NotStopped;
        };
        if self.levelling.is_some() || self.the_original_runs() {
            return Levelled::NotStopped;
        }
        if self.lane_gain.held.is_some() {
            return Levelled::NotStopped;
        }
        // Without a pair, the two devices are as before "Level" already.
        if self.lane_gain.on.is_some() {
            self.remember_lane_level();
            let as_low = self.lower(id);
            let (Some(device), Some(real)) = (self.levelled_device(id), self.level_of(id)) else {
                return Levelled::NotStopped;
            };
            self.lane_gain.make_up_for(real.below());
            // What a device with a short range cannot go down by stays on the slider.
            let rest = if as_low {
                Some(0.0)
            } else {
                real.is_lowest()
                    .then(|| (device.level - real.below()).min(0.0))
            };
            if !rest.is_some_and(|rest| self.set_virtual_device(&capture, rest)) {
                if self.lane_gain.make_up.is_some() {
                    // Down, and the lane makes up for it: as loud as it was.
                    self.lane_gain.raising = Raising::InSilence;
                }
                return Levelled::NotStopped;
            }
        }
        self.lane_gain.leave();
        let now = self.level_of(&capture);
        let mut kept = self.levels.levelled.clone().unwrap_or_default();
        kept.devices.retain(|device| device.id != id);
        if let Some(slider) = kept.sliders.iter_mut().find(|slider| slider.id == capture) {
            slider.stopped.retain(|(stopped, _)| stopped != id);
            let stopped = now.as_ref().map(|now| (id.to_owned(), now.slider()));
            slider.stopped.extend(stopped);
            let over = slider.stopped.len().saturating_sub(MOST_SLIDERS);
            slider.stopped.drain(..over);
            slider.heard.retain(|(heard, _)| heard != id);
            slider.lowered = None;
        }
        (self.lane_gain.found, self.lane_gain.listened) = (now.map(|now| now.slider()), 0);
        if kept.devices.is_empty() {
            // One at 100 % has nothing to be lowered to.
            kept.sliders.retain(|slider| {
                let lower = |(_, own): &(String, f32)| *own < -SAME;
                slider.level < -SAME || !slider.heard.is_empty() || slider.stopped.iter().any(lower)
            });
        }
        self.keep(Some(kept));
        Levelled::Stopped
    }

    /// The gain the output lane starts at on `plan`'s devices, its virtual device's level asking for
    /// `read`, or not to be read.
    pub(super) fn first_gain(&mut self, plan: &StreamPlan, read: Option<f32>) -> f32 {
        if let Some(gain) = read {
            return self.lane_gain.read(gain);
        }
        self.lane_gain.again = READ_AGAIN;
        let kept = self.levelled_device(&plan.render);
        let kept = kept.map(|device| self.lane_gain.made_up(gain_at(device.level)));
        // What it played at to another real device says nothing for a levelled one.
        let last = self.lane_gain.last.as_ref();
        let last = last.filter(|(endpoint, _)| *endpoint == plan.capture);
        let gain = self
            .lane_gain
            .held
            .or(kept)
            .or(last.map(|(_, gain)| *gain))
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
