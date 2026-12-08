//! A real device that plays nothing because Windows has it muted or at 0 %.
//!
//! While CrossFX plays from a virtual device (FxSound LLC's driver or a cable) to a real one, the
//! virtual device is Windows' default, and Windows' slider and the volume keys move that one. A
//! real device left muted or at 0 %, as the original FxSound may leave it, then stays silent
//! whatever the user does with the usual slider. CrossFX says so, and changes nothing: it never
//! writes a real device's mute, and its volume only when the user has a low one levelled
//! ([`crate::quiet_output`]).
//!
//! Two pure state machines, each given its time and its facts:
//!
//! * [`Watch`] decides, on the engine's control thread. It hears the two devices' [`Levels`] as
//!   they change and, on every beat, the loudest sample the lane wrote since the last one. A
//!   silence is there once the real device is known to be silent, the virtual one is known not to
//!   be (that is the user's own choice), and [`LOUD_SECONDS`] of the last [`WINDOW_SECONDS`]
//!   seconds held something above [`LOUD`], every one of them silent in this sense. Nothing is
//!   counted in the lane's first [`SETTLE`] on the device: drivers and other programs set levels
//!   back then.
//! * [`Telling`] says it, in the application: once per silence, and remembered in
//!   [`crate::Settings::device_notices`], so that a user who keeps a device muted on purpose
//!   hears of it once and not at every start.

use std::time::{Duration, Instant};

use crate::device_notices;

/// How long after the lane started on a device nothing is judged.
pub const SETTLE: Duration = Duration::from_secs(5);

/// What the lane writes is there to be heard above this peak: -60 dBFS.
pub const LOUD: f32 = 0.001;

/// How many seconds have to hold something [`LOUD`]...
pub const LOUD_SECONDS: usize = 3;

/// ...of this many last ones.
pub const WINDOW_SECONDS: u64 = 10;

/// The id of this notice's entries in [`crate::Settings::device_notices`].
pub const NOTICE: &str = "silent";

/// A playback device's mute and slider, as Windows shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Levels {
    /// Muted.
    pub muted: bool,
    /// The slider's position in whole per cent.
    pub percent: u8,
}

impl Levels {
    /// The levels of a device that is `muted` or not, its slider at `scalar` (0 to 1): `None`
    /// for a position that is no number.
    #[must_use]
    pub fn new(muted: bool, scalar: f32) -> Option<Self> {
        // Windows shows the position rounded: below half a per cent it reads 0 %.
        (!scalar.is_nan()).then(|| Self {
            muted,
            percent: (scalar.clamp(0.0, 1.0) * 100.0).round() as u8,
        })
    }

    /// Why nothing is heard of the device, if so: its mute before its slider.
    #[must_use]
    pub fn silent(self) -> Option<Why> {
        if self.muted {
            Some(Why::Muted)
        } else if self.percent == 0 {
            Some(Why::Zero)
        } else {
            None
        }
    }
}

/// Why a device is silent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Muted, whatever its slider says.
    Muted,
    /// Its slider is at 0 %, and it is not muted.
    Zero,
}

/// A silence there is something to say about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Silence {
    /// Why, as it stands now.
    pub why: Why,
    /// The device was silent when the lane came to it: it was once the lane's first [`SETTLE`]
    /// there was over, and has been since. Otherwise somebody silenced it while the lane played
    /// there, with this stream or the ones before it, which is their own act and never a desktop
    /// notification.
    pub found: bool,
}

/// The real device the output lane plays to, as the engine tells the application
/// ([`crate::messages::AudioToUi::RealOutput`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RealOutput {
    /// Its name among the devices ([`crate::AudioDevice`]): on Windows the endpoint's
    /// ID, which its page in Windows' settings is opened with.
    pub device: String,
    /// The name it is shown by.
    pub label: String,
    /// Its mute and slider; `None` when they are not known.
    pub levels: Option<Levels>,
    /// The silence to tell of.
    pub silence: Option<Silence>,
    /// The device is neither muted nor at 0 %, and the lane's first [`SETTLE`] there is over: what
    /// ends a silence told of earlier, in this run or before it.
    pub audible: bool,
    /// Whether its own level is low.
    pub quiet: crate::quiet_output::Quiet,
}

/// The seconds counted since both devices stand as a silence needs them.
#[derive(Debug, Clone)]
struct Counting {
    /// The first beat with the devices so: what its peak told was partly from before.
    since: Instant,
    last_beat: Instant,
    /// The second the last beats were in held something [`LOUD`].
    loud: bool,
    /// The earlier seconds that did, ascending. Whole ones: the devices stood so throughout.
    seconds: Vec<u64>,
}

/// The output lane on one real device: decides whether there is a silence to tell of (module
/// docs). Made as the lane's stream starts and dropped with it.
#[derive(Debug, Clone)]
pub struct Watch {
    /// When the lane's first [`SETTLE`] on the device is over.
    settled_at: Instant,
    settled: bool,
    real: Option<Levels>,
    virtual_device: Option<Levels>,
    found: bool,
    /// Somebody silenced the real device while the lane played there, and it has not been known
    /// to be heard since.
    by_somebody: bool,
    /// Seconds are being counted.
    counting: Option<Counting>,
    /// A silence was found, and the real device has been silent since.
    standing: bool,
}

impl Watch {
    /// The lane starts at `now` on a real device, from a virtual one, at these levels.
    /// `by_somebody`: the lane's stream before this one played to the same device and left it
    /// [`Watch::silenced_by_somebody`].
    #[must_use]
    pub fn new(
        now: Instant,
        real: Option<Levels>,
        virtual_device: Option<Levels>,
        by_somebody: bool,
    ) -> Self {
        Self {
            settled_at: now + SETTLE,
            settled: false,
            real,
            virtual_device,
            found: false,
            by_somebody: by_somebody && !real.is_some_and(|levels| levels.silent().is_none()),
            counting: None,
            standing: false,
        }
    }

    /// The real device's levels are `levels` from `now` on; `None` when they cannot be read.
    pub fn real(&mut self, now: Instant, levels: Option<Levels>) {
        self.settle(now);
        self.real = levels;
        if self.real.and_then(Levels::silent).is_none() {
            self.found = false;
            self.standing = false;
            self.by_somebody &= self.real.is_none();
        } else {
            self.by_somebody |= self.settled && !self.found;
        }
        self.recount();
    }

    /// The virtual device's levels are `levels` from `now` on; `None` when they cannot be read.
    pub fn virtual_device(&mut self, now: Instant, levels: Option<Levels>) {
        self.settle(now);
        self.virtual_device = levels;
        self.recount();
    }

    /// The engine's beat: `peak` is the loudest sample written to the real device since the last.
    pub fn beat(&mut self, now: Instant, peak: f32) {
        self.settle(now);
        if !self.settled || !self.holds() {
            return;
        }
        let Some(counting) = self.counting.as_mut() else {
            self.counting = Some(Counting {
                since: now,
                last_beat: now,
                loud: false,
                seconds: Vec::with_capacity(WINDOW_SECONDS as usize + 1),
            });
            return;
        };
        let second = |at: Instant| at.saturating_duration_since(counting.since).as_secs();
        let (last, this) = (second(counting.last_beat), second(now));
        counting.last_beat = now;
        counting.loud |= peak > LOUD;
        if this > last {
            if std::mem::take(&mut counting.loud) {
                counting.seconds.push(last);
            }
            counting
                .seconds
                .retain(|loud| loud + WINDOW_SECONDS >= this);
            self.standing |= counting.seconds.len() >= LOUD_SECONDS;
        }
    }

    /// The real device's levels.
    #[must_use]
    pub fn levels(&self) -> Option<Levels> {
        self.real
    }

    /// Whether somebody silenced the device while the lane played there: what the lane's next
    /// stream there has to know ([`Watch::new`]).
    #[must_use]
    pub fn silenced_by_somebody(&self) -> bool {
        self.by_somebody
    }

    /// The silence to tell of.
    #[must_use]
    pub fn silence(&self) -> Option<Silence> {
        let why = self.real.and_then(Levels::silent)?;
        self.standing.then_some(Silence {
            why,
            found: self.found,
        })
    }

    /// Whether the device is neither muted nor at 0 %, past the lane's first [`SETTLE`] there.
    #[must_use]
    pub fn audible(&self) -> bool {
        self.settled && self.real.is_some_and(|levels| levels.silent().is_none())
    }

    /// The levels at the end of the lane's first [`SETTLE`] are what it found, unless somebody
    /// made them so before its stream started anew.
    fn settle(&mut self, now: Instant) {
        if !self.settled && now >= self.settled_at {
            self.settled = true;
            self.found = !self.by_somebody && self.real.and_then(Levels::silent).is_some();
        }
    }

    /// Whether the two devices stand as a silence needs them, both known.
    fn holds(&self) -> bool {
        self.real.is_some_and(|levels| levels.silent().is_some())
            && self
                .virtual_device
                .is_some_and(|levels| levels.silent().is_none())
    }

    /// The devices no longer stand as a silence needs them: what was counted is void.
    fn recount(&mut self) {
        if !self.holds() {
            self.counting = None;
        }
    }
}

/// What the application does about the real device now ([`Telling::next`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Tell {
    /// The notice that stands in the window, for the device labelled so; `None`: none.
    pub notice: Option<(Why, String)>,
    /// Show the notice's text as a desktop notification, now and once.
    pub desktop: bool,
    /// [`crate::Settings::device_notices`] changed: save it.
    pub save: bool,
}

/// Tells of a silence, once (module docs). One for the application's run.
#[derive(Debug, Clone, Default)]
pub struct Telling {
    /// The device whose silence the window's notice stands for.
    standing: Option<String>,
}

impl Telling {
    /// What to do now that the real device is `output` (`None`: the lane does not play) and the
    /// window is in sight or not, with `notices` the settings' list. Called for every
    /// [`crate::messages::AudioToUi::RealOutput`] and when the window comes into sight.
    /// `desktop`: a desktop notification would be shown ("Hide notifications" is off).
    ///
    /// A silence counts as told once the window in sight shows its notice or the desktop does. With
    /// the window hidden, one somebody made, and any at all without the `desktop`, waits in the
    /// window, untold, and is gone with the silence if nobody looks.
    pub fn next(
        &mut self,
        output: Option<&RealOutput>,
        window_in_sight: bool,
        desktop: bool,
        notices: &mut Vec<String>,
    ) -> Tell {
        let mut tell = Tell::default();
        let Some(output) = output else {
            self.standing = None;
            return tell;
        };
        if output.audible {
            tell.save = device_notices::remove(notices, NOTICE, &output.label);
        }
        let Some(silence) = output.silence else {
            self.standing = None;
            return tell;
        };
        let told = device_notices::contains(notices, NOTICE, &output.label);
        if self.standing.as_deref() != Some(output.device.as_str()) {
            self.standing = None;
            if told {
                return tell;
            }
            self.standing = Some(output.device.clone());
        }
        tell.notice = Some((silence.why, output.label.clone()));
        if !told && (window_in_sight || (silence.found && desktop)) {
            tell.desktop = !window_in_sight;
            tell.save |= device_notices::add(notices, NOTICE, &output.label);
        }
        tell
    }

    /// The user closed the window's notice: it stays away for as long as this silence does, and
    /// the next one is told again only once the device has been heard in between.
    pub fn dismissed(&mut self) {
        self.standing = None;
    }
}

#[cfg(test)]
mod tests;
