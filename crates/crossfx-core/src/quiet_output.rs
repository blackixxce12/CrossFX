//! A real device whose own level is low, so that everything is quieter than Windows shows.
//!
//! While CrossFX plays from a virtual device to a real one, Windows' slider moves the virtual one,
//! and what is heard is that level and the real device's own together ([`crate::silent_output`]
//! tells why). With the slider at 100 % and the speakers at 20 % everything is quiet, and only
//! Windows' sound settings say why. CrossFX says so, and offers to level the two: the user's click
//! moves the real device's attenuation over to the virtual device (the Windows engine's
//! `levelling`). From then on CrossFX keeps that device's volume in line with the slider, until the
//! user stops it. It never writes another real device's.
//!
//! [`Watch`] decides, on the engine's control thread. Low is a slider below [`LOW_BELOW`] with more
//! than [`FULL_WITHIN`] decibels left to raise it by; a device that is muted or at 0 % is the other
//! notice's. It is told:
//!
//! * of a device the lane changed to and found so: [`CHOSEN`] later, sound or not;
//! * of one it found so when it first started: once a sound has lasted for [`SOUND`];
//! * of one turned down while the lane played there, which somebody did on purpose: at the first
//!   sound that starts [`AFTER`] or more later, once that has lasted for [`SOUND`].
//!
//! [`Telling`] says it, in the application, by the rules of the 0 % notice: once, remembered in
//! [`crate::Settings::device_notices`] by the device's label. "Leave it" is remembered by the
//! device's ID in [`crate::Settings::quiet_devices`]. A level of [`LOW_BELOW`] or more forgets both.

use std::time::{Duration, Instant};

use crate::device_notices;
use crate::silent_output::{LOUD, Levels, RealOutput, SETTLE};

/// The slider's position, in per cent, from which on a device is not low.
pub const LOW_BELOW: u8 = 50;

/// A device within this many decibels of the highest level it may be set to is at its full level,
/// whatever its slider says: there is nothing to level.
pub const FULL_WITHIN: f32 = 1.0;

/// How long a sound has to last.
pub const SOUND: Duration = Duration::from_secs(3);

/// A sound is over once nothing was heard for this long.
pub const PAUSE: Duration = Duration::from_secs(1);

/// How long after the lane changed to a low device it is told of: a headset just connected gets its
/// level back in this time.
pub const CHOSEN: Duration = Duration::from_secs(1);

/// How long a device turned down while the lane played there is left alone.
pub const AFTER: Duration = Duration::from_secs(60);

/// The id of this notice's entries in [`crate::Settings::device_notices`].
pub const NOTICE: &str = "quiet";

/// Where a real device's own level stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Standing {
    /// Not known, or muted or at 0 %.
    #[default]
    Unknown,
    /// Low (module docs).
    Low,
    /// [`LOW_BELOW`] or more, muted or not, or at its full level.
    Enough,
}

impl Standing {
    /// A device at `levels` that could be raised by `room` decibels.
    #[must_use]
    pub fn of(levels: Option<Levels>, room: Option<f32>) -> Self {
        let (Some(levels), Some(room)) = (levels, room.filter(|room| room.is_finite())) else {
            return Self::Unknown;
        };
        if levels.percent >= LOW_BELOW {
            Self::Enough
        } else if levels.silent().is_some() {
            Self::Unknown
        } else if room <= FULL_WITHIN {
            Self::Enough
        } else {
            Self::Low
        }
    }
}

/// What the engine says of the real device's level, with [`RealOutput`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Quiet {
    /// The device is low now: what Settings and `--status` say.
    pub low: bool,
    /// CrossFX cannot level it: a Bluetooth headset sets its volume itself, by a curve Windows does
    /// not know. Windows' settings are offered instead.
    pub by_hand: bool,
    /// The user had it levelled: CrossFX keeps its volume in line with Windows' slider.
    pub kept: bool,
    /// Whether more than [`FULL_WITHIN`] decibels are left to raise it by, at whatever slider:
    /// there is something to level. `None` when that cannot be read.
    pub room: Option<bool>,
    /// Windows' default is not the device the lane plays from: what is heard does not go through
    /// CrossFX.
    pub bypassed: bool,
    /// There is something to tell of it, and whether the lane found the device so. One somebody
    /// turned down is never a desktop notification.
    pub tell: Option<Found>,
    /// The device is not low, and the lane's first [`SETTLE`] there is over: what was told or
    /// answered of it is forgotten.
    pub enough: bool,
}

/// Whether the lane found the device low, or somebody turned it down while the lane played there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    ByTheLane,
    TurnedDown,
}

#[derive(Debug, Clone, Copy)]
struct Low {
    since: Instant,
    found: Found,
}

/// The output lane's real device, over all of the lane's streams (module docs).
#[derive(Debug, Clone, Default)]
pub struct Watch {
    /// The device the lane plays to, or played to last.
    device: String,
    /// When the lane's stream there started.
    started: Option<Instant>,
    settled: bool,
    /// The lane changed to the device from another one.
    chosen: bool,
    standing: Standing,
    /// Since when it is low. A mute, or a level that cannot be read, does not end it.
    low: Option<Low>,
    /// The virtual device is known to be neither muted nor at 0 %.
    open: bool,
    /// When the sound that plays now started, and the last beat that heard it.
    sound: Option<(Instant, Instant)>,
    telling: bool,
}

impl Watch {
    /// The lane's stream starts at `now` to the real device `device`, from a virtual device at
    /// `virtual_device`.
    pub fn lane(
        &mut self,
        now: Instant,
        device: &str,
        standing: Standing,
        virtual_device: Option<Levels>,
    ) {
        if self.device == device {
            self.chosen = false;
        } else {
            *self = Self {
                chosen: !self.device.is_empty(),
                device: device.to_owned(),
                ..Self::default()
            };
        }
        self.started = Some(now);
        self.settled = false;
        self.sound = None;
        self.virtual_device(virtual_device);
        self.real(now, standing);
    }

    /// The real device stands so from `now` on.
    pub fn real(&mut self, now: Instant, standing: Standing) {
        self.settle(now);
        self.standing = standing;
        match standing {
            Standing::Unknown => {}
            Standing::Enough => {
                self.low = None;
                self.telling = false;
            }
            Standing::Low => {
                let found = if self.settled {
                    Found::TurnedDown
                } else {
                    Found::ByTheLane
                };
                self.low.get_or_insert(Low { since: now, found });
            }
        }
    }

    /// The virtual device's levels are `levels` now.
    pub fn virtual_device(&mut self, levels: Option<Levels>) {
        self.open = levels.is_some_and(|levels| levels.silent().is_none());
    }

    /// The engine's beat: `peak` is the loudest sample written to the real device since the last.
    pub fn beat(&mut self, now: Instant, peak: f32) {
        self.settle(now);
        self.sound = match self.sound {
            Some((start, last)) if now.saturating_duration_since(last) < PAUSE => {
                Some((start, if peak > LOUD { now } else { last }))
            }
            _ => (peak > LOUD).then_some((now, now)),
        };
        let Some(low) = self
            .low
            .filter(|_| self.open && self.standing == Standing::Low)
        else {
            return;
        };
        let lasts = self.sound.is_some_and(|(start, _)| {
            now.saturating_duration_since(start.max(low.since)) >= SOUND
                && (low.found == Found::ByTheLane || start >= low.since + AFTER)
        });
        let chosen = self.chosen
            && low.found == Found::ByTheLane
            && self.started.is_some_and(|at| now >= at + CHOSEN);
        self.telling |= lasts || chosen;
    }

    /// What there is to say now.
    #[must_use]
    pub fn quiet(&self) -> Quiet {
        let low = self.standing == Standing::Low;
        Quiet {
            low,
            by_hand: false,
            kept: false,
            room: None,
            bypassed: false,
            tell: self
                .low
                .filter(|_| low && self.telling)
                .map(|low| low.found),
            enough: self.settled && self.standing == Standing::Enough,
        }
    }

    fn settle(&mut self, now: Instant) {
        self.settled |= self.started.is_some_and(|at| now >= at + SETTLE);
    }
}

/// What the application does about a low device now ([`Telling::next`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Tell {
    /// The notice that stands in the window: the device's label and its level in per cent.
    pub notice: Option<(String, u8)>,
    /// Show the notice's text as a desktop notification, now and once.
    pub desktop: bool,
    /// One of the two lists changed: save the settings.
    pub save: bool,
}

/// Tells of a low device, once (module docs). One for the application's run.
#[derive(Debug, Clone, Default)]
pub struct Telling {
    /// The device the window's notice stands for.
    standing: Option<String>,
}

impl Telling {
    /// What to do now, as [`crate::silent_output::Telling::next`] does for a silence, with
    /// `notices` the settings' [`crate::Settings::device_notices`] and `left` their
    /// [`crate::Settings::quiet_devices`].
    pub fn next(
        &mut self,
        output: Option<&RealOutput>,
        window_in_sight: bool,
        desktop: bool,
        notices: &mut Vec<String>,
        left: &mut Vec<String>,
    ) -> Tell {
        let mut tell = Tell::default();
        let Some(output) = output else {
            self.standing = None;
            return tell;
        };
        if output.quiet.enough {
            let answered = left.len();
            left.retain(|device| *device != output.device);
            tell.save =
                device_notices::remove(notices, NOTICE, &output.label) || left.len() != answered;
        }
        let (Some(found), Some(levels)) = (output.quiet.tell, output.levels) else {
            self.standing = None;
            return tell;
        };
        if left.contains(&output.device) {
            self.standing = None;
            return tell;
        }
        let told = device_notices::contains(notices, NOTICE, &output.label);
        if self.standing.as_deref() != Some(output.device.as_str()) {
            self.standing = None;
            if told {
                return tell;
            }
            self.standing = Some(output.device.clone());
        }
        tell.notice = Some((output.label.clone(), levels.percent));
        if !told && (window_in_sight || (found == Found::ByTheLane && desktop)) {
            tell.desktop = !window_in_sight;
            tell.save |= device_notices::add(notices, NOTICE, &output.label);
        }
        tell
    }

    /// The user closed the notice, or answered it.
    pub fn dismissed(&mut self) {
        self.standing = None;
    }
}

/// How "Level", or "Stop" for a levelled device, ended ([`crate::messages::AudioToUi::Levelled`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Levelled {
    /// What is heard is as it was, and the real device is at its full level.
    Done,
    /// The virtual device cannot be set as low as that takes. Nothing was changed.
    TooQuiet,
    /// Another program plays to the real device itself and would get louder. Nothing was changed.
    InUse,
    /// A device refused or somebody moved a level meanwhile.
    Failed,
    /// The real device is at what is heard, the virtual one at 100 %, and CrossFX writes neither.
    Stopped,
    /// A device refused. What is heard is as it was, and the device is still levelled.
    NotStopped,
}

#[cfg(test)]
mod tests;
