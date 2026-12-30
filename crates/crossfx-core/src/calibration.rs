//! Output calibration (AGENTS.md 3.13): what CrossFX keeps for each real output device, and what
//! of it the music lane plays.
//!
//! The parts, each switched on its own, for one device and port:
//!
//! * **The headphone profile**: up to [`MOST_FILTERS`] peak and shelf filters and a preamp, read
//!   from a file the user chose (AutoEq's "EqualizerAPO ParametricEq") or from the headphone list
//!   (`crate::opra`). Played first inside the music chain, in front of the presets
//!   (`crossfx_dsp::correction`).
//! * **The speakers**: the front pair swapped, a channel's polarity inverted, a channel turned down.
//!   Played last, behind the volume (`crossfx_dsp::speakers`).
//! * **The hearing check** (1.3.0): what each ear of the person needs, seven gains a side, played
//!   behind the volume and in front of the test sounds (`crossfx_dsp::side_eq`).
//! * **Tuning by ear** (1.3.5): what somebody found wrong in the sweep, and the tonal balance they
//!   chose over their own music. Filters like a profile's, kept apart from it and played right behind
//!   it (`crossfx_dsp::correction`). The two are switched on and taken out separately.
//! * **The full-range response** (1.3.0): a few wide filters for each front speaker, found with a
//!   calibrated microphone, played behind the speakers part (`crossfx_dsp::side_eq`).
//!
//! The settings keep one [`OutputCalibration`] per device and port in `output_calibrations`. A file
//! from 1.1.2 or older has none and reads as before; this version writes the key only when there is
//! an entry, and 1.1.2 keeps a key it does not know (`Settings::extra`).
//!
//! **A damaged part is off, never partly used.** An entry is read without ever failing: a key of the
//! wrong type stays in the entry's own `extra`, written back as it was read, and the part it belongs
//! to does not play ([`OutputCalibration::spec`]). A profile with one bad filter is a wrong profile,
//! so the whole profile is off; the speakers part likewise.
//!
//! What the lane receives is a [`CalibrationSpec`]: fixed arrays, `Copy`, no heap, so it can travel
//! through a triple buffer to the audio thread.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};

/// The most entries `output_calibrations` keeps (design §5.5). The rest is dropped on load, with a
/// line in the log.
pub const MOST_ENTRIES: usize = 64;

/// The most filters one profile has (design §3.2). A file with more is refused by the importer.
pub const MOST_FILTERS: usize = 20;

/// A filter's centre or corner frequency, in Hz.
pub const FC_HZ: std::ops::RangeInclusive<f32> = 10.0..=24_000.0;
/// A filter's gain, in dB.
pub const GAIN_DB: std::ops::RangeInclusive<f32> = -30.0..=20.0;
/// A filter's Q.
pub const Q: std::ops::RangeInclusive<f32> = 0.1..=20.0;
/// The preamp a profile file may ask for, in dB.
pub const PREAMP_DB: std::ops::RangeInclusive<f32> = -30.0..=20.0;
/// The lowest preamp a profile may need to raise no frequency above its input: one that needs
/// less is refused (design §3.2): no headphone needs it.
pub const LOWEST_NEEDED_PREAMP_DB: f32 = -15.0;

/// The most filters the tonal balance has, and the most the sweep has: together they fill one
/// [`ProfileSpec`], which is how they are played.
pub const MOST_TONE_FILTERS: usize = 12;
pub const MOST_SWEEP_FILTERS: usize = 8;
const _: () = assert!(MOST_TONE_FILTERS + MOST_SWEEP_FILTERS <= MOST_FILTERS);
/// The gain of a filter of either, dB.
pub const TUNING_GAIN_DB: std::ops::RangeInclusive<f32> = -15.0..=12.0;
/// How loud a preview may say a tuning is, dB against none: it raises nothing above its input.
pub const TUNING_LOUDNESS_DB: std::ops::RangeInclusive<f32> = -60.0..=0.0;

/// How far the front pair may be turned down, in dB (design §3.3). Cuts only.
pub const FRONT_LEVEL_DB: std::ops::RangeInclusive<f32> = -6.0..=0.0;
/// How far any other channel may be turned down, in dB.
pub const OTHER_LEVEL_DB: std::ops::RangeInclusive<f32> = -12.0..=0.0;

/// Manual speaker delay (K3): a position's delay, ms, within `0..=20`.
pub const DELAY_MS: std::ops::RangeInclusive<f32> = 0.0..=20.0;
/// The most room cuts (K5): peaks below 300 Hz.
pub const MOST_ROOM_CUTS: usize = 6;
/// A room cut's centre frequency, Hz.
pub const ROOM_FC_HZ: std::ops::RangeInclusive<f32> = 30.0..=300.0;
/// A room cut's gain, dB. Cuts only.
pub const ROOM_GAIN_DB: std::ops::RangeInclusive<f32> = -12.0..=0.0;
/// A room cut's Q.
pub const ROOM_Q: std::ops::RangeInclusive<f32> = 0.5..=8.0;

/// The frequencies of the hearing check, Hz: its tones, and the centres of its gains.
pub const HEARING_HZ: [f32; HEARING_BANDS] =
    [500.0, 1000.0, 2000.0, 3000.0, 4000.0, 6000.0, 8000.0];
/// How many frequencies the hearing check has.
pub const HEARING_BANDS: usize = 7;
/// The gains the hearing check may give, dB. Raises only: what is raised is taken off again by the
/// stage's preamp, so no frequency gets louder than it came.
pub const HEARING_GAIN_DB: std::ops::RangeInclusive<f32> = 0.0..=6.0;
/// The Q of the hearing check's peaks.
pub const HEARING_Q: f32 = 1.4;
/// Where a threshold of the hearing check may stand, dB against the loudest tone it plays.
pub const HEARING_THRESHOLD_DB: std::ops::RangeInclusive<f32> = -70.0..=0.0;
/// What the settings keep for a frequency that was not heard even at the loudest tone: above every
/// threshold there is, and a plain number, which every TOML reader takes.
pub const HEARING_NOT_HEARD: f32 = 1.0;
/// What the full-range response may have done to a tone of the hearing check, dB: all its filters
/// at one frequency.
pub const HEARING_PATH_DB: std::ops::RangeInclusive<f32> = MOST_RESPONSE_FILTERS as f32
    * *RESPONSE_GAIN_DB.start()
    ..=MOST_RESPONSE_FILTERS as f32 * *RESPONSE_GAIN_DB.end();

/// The most filters of the full-range response, per side.
pub const MOST_RESPONSE_FILTERS: usize = 6;
/// The centre frequencies its filters may have, Hz: above the room bass cuts.
pub const RESPONSE_FC_HZ: std::ops::RangeInclusive<f32> = 350.0..=10_000.0;
/// The gains its filters may have, dB.
pub const RESPONSE_GAIN_DB: std::ops::RangeInclusive<f32> = -6.0..=3.0;
/// The Q its filters may have: wide ones only.
pub const RESPONSE_Q: std::ops::RangeInclusive<f32> = 0.5..=2.0;

/// The kind of a profile's filter: the three the importer reads (design §5.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterKind {
    /// A peak (`PK`, `PEQ`).
    Peak,
    /// A low shelf with Q (`LSC`, `LS`, `LSQ`).
    LowShelf,
    /// A high shelf with Q (`HSC`, `HS`, `HSQ`).
    HighShelf,
}

impl FilterKind {
    /// The name the settings write it with.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Peak => "PK",
            Self::LowShelf => "LSC",
            Self::HighShelf => "HSC",
        }
    }

    /// The kind of an Equalizer APO filter type, any case. `None` for every other type.
    #[must_use]
    pub fn parse(code: &str) -> Option<Self> {
        match code.to_ascii_uppercase().as_str() {
            "PK" | "PEQ" => Some(Self::Peak),
            "LSC" | "LS" | "LSQ" => Some(Self::LowShelf),
            "HSC" | "HS" | "HSQ" => Some(Self::HighShelf),
            _ => None,
        }
    }
}

/// One filter of a profile.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProfileFilter {
    pub kind: FilterKind,
    /// Centre or corner frequency, Hz, within [`FC_HZ`].
    pub fc: f32,
    /// Gain, dB, within [`GAIN_DB`].
    pub gain_db: f32,
    /// Q, within [`Q`].
    pub q: f32,
}

impl ProfileFilter {
    /// A filter that changes nothing: what fills the unused places of a [`ProfileSpec`].
    pub const NONE: Self = Self {
        kind: FilterKind::Peak,
        fc: 1000.0,
        gain_db: 0.0,
        q: 1.0,
    };

    /// Whether every value is finite and in its range.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        FC_HZ.contains(&self.fc) && GAIN_DB.contains(&self.gain_db) && Q.contains(&self.q)
    }

    /// Read the settings' form, `"PK 250 -1.8 0.6"`: kind, Fc, gain, Q, separated by blanks.
    /// `None` for anything else, a value out of range included: refused, not clamped.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut words = text.split_whitespace();
        let kind = FilterKind::parse(words.next()?)?;
        let mut number = || words.next()?.parse::<f32>().ok();
        let filter = Self {
            kind,
            fc: number()?,
            gain_db: number()?,
            q: number()?,
        };
        (words.next().is_none() && filter.is_valid()).then_some(filter)
    }

    /// The settings' form ([`Self::parse`] reads it back to the same values).
    #[must_use]
    pub fn text(&self) -> String {
        format!(
            "{} {} {} {}",
            self.kind.code(),
            self.fc,
            self.gain_db,
            self.q
        )
    }
}

/// A channel's position, by which the speakers part is kept (design §3.4): never by index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    Mono,
    FrontLeft,
    FrontRight,
    FrontCentre,
    Lfe,
    SideLeft,
    SideRight,
    RearLeft,
    RearRight,
    RearCentre,
    FrontLeftCentre,
    FrontRightCentre,
    TopCentre,
}

/// How many [`Position`]s there are: the length of a [`SpeakerSpec`]'s arrays.
pub const POSITIONS: usize = 13;

impl Position {
    /// Every position, in the order of [`Self::index`].
    pub const ALL: [Self; POSITIONS] = [
        Self::Mono,
        Self::FrontLeft,
        Self::FrontRight,
        Self::FrontCentre,
        Self::Lfe,
        Self::SideLeft,
        Self::SideRight,
        Self::RearLeft,
        Self::RearRight,
        Self::RearCentre,
        Self::FrontLeftCentre,
        Self::FrontRightCentre,
        Self::TopCentre,
    ];

    /// PipeWire's name for it (`audio.position`), which is also the settings' key.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Mono => "MONO",
            Self::FrontLeft => "FL",
            Self::FrontRight => "FR",
            Self::FrontCentre => "FC",
            Self::Lfe => "LFE",
            Self::SideLeft => "SL",
            Self::SideRight => "SR",
            Self::RearLeft => "RL",
            Self::RearRight => "RR",
            Self::RearCentre => "RC",
            Self::FrontLeftCentre => "FLC",
            Self::FrontRightCentre => "FRC",
            Self::TopCentre => "TC",
        }
    }

    /// The position of a name, any case.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|position| position.name().eq_ignore_ascii_case(name.trim()))
    }

    /// Its place in a [`SpeakerSpec`]'s arrays.
    #[must_use]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// How far a channel at this position may be turned down ([`FRONT_LEVEL_DB`] for the front
    /// pair, [`OTHER_LEVEL_DB`] for the others).
    #[must_use]
    pub const fn level_range(self) -> std::ops::RangeInclusive<f32> {
        match self {
            Self::FrontLeft | Self::FrontRight => FRONT_LEVEL_DB,
            _ => OTHER_LEVEL_DB,
        }
    }
}

/// A usable profile, as the lane receives it: no heap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProfileSpec {
    /// The filters; only the first [`Self::len`] count.
    pub filters: [ProfileFilter; MOST_FILTERS],
    pub len: u8,
    /// The file's preamp, dB. The lane plays `min(this, −peak, 0)` (design §3.2).
    pub preamp_db: f32,
}

impl ProfileSpec {
    /// The filters in use.
    #[must_use]
    pub fn filters(&self) -> &[ProfileFilter] {
        &self.filters[..usize::from(self.len).min(MOST_FILTERS)]
    }

    /// A profile of these filters and preamp, or `None` when there are more than
    /// [`MOST_FILTERS`], one is out of range, or the preamp is.
    #[must_use]
    pub fn new(filters: &[ProfileFilter], preamp_db: f32) -> Option<Self> {
        if filters.len() > MOST_FILTERS
            || !filters.iter().all(ProfileFilter::is_valid)
            || !PREAMP_DB.contains(&preamp_db)
        {
            return None;
        }
        let mut spec = Self {
            filters: [ProfileFilter::NONE; MOST_FILTERS],
            len: u8::try_from(filters.len()).ok()?,
            preamp_db,
        };
        spec.filters[..filters.len()].copy_from_slice(filters);
        Some(spec)
    }
}

/// A usable speakers part, as the lane receives it: by [`Position::index`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpeakerSpec {
    /// Swap the front pair.
    pub swap_front: bool,
    /// Invert the polarity of the channel at each position.
    pub invert: [bool; POSITIONS],
    /// The level of the channel at each position, dB, within [`Position::level_range`].
    pub levels_db: [f32; POSITIONS],
}

impl SpeakerSpec {
    /// Nothing swapped, inverted or turned down.
    pub const NEUTRAL: Self = Self {
        swap_front: false,
        invert: [false; POSITIONS],
        levels_db: [0.0; POSITIONS],
    };

    /// Whether it changes nothing.
    #[must_use]
    pub fn is_neutral(&self) -> bool {
        *self == Self::NEUTRAL
    }
}

/// One room-bass cut (K5): a peaking biquad of the room stage, cuts only.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoomCut {
    /// Centre frequency, Hz, within [`ROOM_FC_HZ`].
    pub fc: f32,
    /// Gain, dB, within [`ROOM_GAIN_DB`] and never positive.
    pub gain_db: f32,
    /// Q, within [`ROOM_Q`].
    pub q: f32,
}

impl RoomCut {
    /// A cut that changes nothing: what fills the unused places of a [`RoomSpec`].
    pub const NONE: Self = Self {
        fc: 100.0,
        gain_db: 0.0,
        q: 1.0,
    };

    /// Whether every value is finite and in its range, and the gain is a cut.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        ROOM_FC_HZ.contains(&self.fc)
            && ROOM_GAIN_DB.contains(&self.gain_db)
            && self.gain_db <= 0.0
            && ROOM_Q.contains(&self.q)
    }

    /// Read the settings' form, `"PK 63 -4.5 5.2"`: a peak filter's Fc, gain and Q, separated by
    /// blanks. `None` for anything else, a value out of range or a boost included.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut words = text.split_whitespace();
        if !words.next()?.eq_ignore_ascii_case("PK") {
            return None;
        }
        let mut number = || words.next()?.parse::<f32>().ok();
        let cut = Self {
            fc: number()?,
            gain_db: number()?,
            q: number()?,
        };
        (words.next().is_none() && cut.is_valid()).then_some(cut)
    }

    /// The settings' form ([`Self::parse`] reads it back to the same values).
    #[must_use]
    pub fn text(&self) -> String {
        format!("PK {} {} {}", self.fc, self.gain_db, self.q)
    }
}

/// A usable room-bass part, as the lane receives it: no heap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoomSpec {
    /// The cuts; only the first [`Self::len`] count.
    pub cuts: [RoomCut; MOST_ROOM_CUTS],
    pub len: u8,
}

impl RoomSpec {
    /// No cuts at all.
    pub const NONE: Self = Self {
        cuts: [RoomCut::NONE; MOST_ROOM_CUTS],
        len: 0,
    };

    /// The cuts in use.
    #[must_use]
    pub fn cuts(&self) -> &[RoomCut] {
        &self.cuts[..usize::from(self.len).min(MOST_ROOM_CUTS)]
    }

    /// A room part of these cuts, or `None` when there are more than [`MOST_ROOM_CUTS`] or one
    /// is out of range.
    #[must_use]
    pub fn new(cuts: &[RoomCut]) -> Option<Self> {
        if cuts.len() > MOST_ROOM_CUTS || !cuts.iter().all(RoomCut::is_valid) {
            return None;
        }
        let mut spec = Self::NONE;
        spec.cuts[..cuts.len()].copy_from_slice(cuts);
        spec.len = u8::try_from(cuts.len()).ok()?;
        Some(spec)
    }

    /// Whether it changes nothing: no cut, or every cut at 0 dB.
    #[must_use]
    pub fn is_neutral(&self) -> bool {
        self.cuts().iter().all(|cut| cut.gain_db == 0.0)
    }
}

/// The speakers' delays (K3), by [`Position::index`], in milliseconds as typed in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimingSpec {
    /// Every position's delay, ms, within [`DELAY_MS`]; 0 for none.
    pub delays_ms: [f32; POSITIONS],
}

impl TimingSpec {
    /// Every channel at 0 ms.
    pub const NEUTRAL: Self = Self {
        delays_ms: [0.0; POSITIONS],
    };

    /// Whether every position is at 0 ms. (The engine subtracts the earliest layout position's
    /// delay, so the same delay on every channel of a layout is normalised to none there.)
    #[must_use]
    pub fn is_neutral(&self) -> bool {
        self.delays_ms.iter().all(|&delay| delay == 0.0)
    }
}

/// What the hearing check found each ear needs, as the lane receives it: the gain of a peak at
/// every frequency of [`HEARING_HZ`], with [`HEARING_Q`].
#[derive(Clone, Copy, PartialEq)]
pub struct HearingSpec {
    /// The left side's gains, dB, within [`HEARING_GAIN_DB`].
    pub left_db: [f32; HEARING_BANDS],
    /// The right side's.
    pub right_db: [f32; HEARING_BANDS],
}

/// Without the gains: see [`OutputCalibration`]'s.
impl std::fmt::Debug for HearingSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HearingSpec").finish_non_exhaustive()
    }
}

impl HearingSpec {
    /// These gains, or `None` when one is out of [`HEARING_GAIN_DB`].
    #[must_use]
    pub fn new(left_db: [f32; HEARING_BANDS], right_db: [f32; HEARING_BANDS]) -> Option<Self> {
        (left_db.iter().chain(&right_db))
            .all(|gain| HEARING_GAIN_DB.contains(gain))
            .then_some(Self { left_db, right_db })
    }

    /// Whether it changes nothing: every gain at 0 dB.
    #[must_use]
    pub fn is_neutral(&self) -> bool {
        (self.left_db.iter().chain(&self.right_db)).all(|&gain| gain == 0.0)
    }
}

/// One wide peak filter of the full-range response.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResponseFilter {
    /// Centre frequency, Hz, within [`RESPONSE_FC_HZ`].
    pub fc: f32,
    /// Gain, dB, within [`RESPONSE_GAIN_DB`].
    pub gain_db: f32,
    /// Q, within [`RESPONSE_Q`].
    pub q: f32,
}

impl ResponseFilter {
    /// A filter that changes nothing: what fills the unused places of a [`ResponseSpec`].
    pub const NONE: Self = Self {
        fc: 1000.0,
        gain_db: 0.0,
        q: 1.0,
    };

    /// Whether every value is finite and in its range.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        RESPONSE_FC_HZ.contains(&self.fc)
            && RESPONSE_GAIN_DB.contains(&self.gain_db)
            && RESPONSE_Q.contains(&self.q)
    }

    /// Read the settings' form, `"PK 2000 -2.5 1"`, as [`RoomCut::parse`] reads a cut's. `None` for
    /// anything else, a value out of range included.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut words = text.split_whitespace();
        if !words.next()?.eq_ignore_ascii_case("PK") {
            return None;
        }
        let mut number = || words.next()?.parse::<f32>().ok();
        let filter = Self {
            fc: number()?,
            gain_db: number()?,
            q: number()?,
        };
        (words.next().is_none() && filter.is_valid()).then_some(filter)
    }

    /// The settings' form ([`Self::parse`] reads it back to the same values).
    #[must_use]
    pub fn text(&self) -> String {
        format!("PK {} {} {}", self.fc, self.gain_db, self.q)
    }
}

/// A usable full-range response, as the lane receives it: the filters of the front left and the
/// front right speaker, no heap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResponseSpec {
    /// The left speaker's filters; only the first [`Self::len_l`] count.
    pub left: [ResponseFilter; MOST_RESPONSE_FILTERS],
    /// The right speaker's; only the first [`Self::len_r`] count.
    pub right: [ResponseFilter; MOST_RESPONSE_FILTERS],
    pub len_l: u8,
    pub len_r: u8,
}

impl ResponseSpec {
    /// No filters at all.
    pub const NONE: Self = Self {
        left: [ResponseFilter::NONE; MOST_RESPONSE_FILTERS],
        right: [ResponseFilter::NONE; MOST_RESPONSE_FILTERS],
        len_l: 0,
        len_r: 0,
    };

    /// The left speaker's filters in use.
    #[must_use]
    pub fn left(&self) -> &[ResponseFilter] {
        &self.left[..usize::from(self.len_l).min(MOST_RESPONSE_FILTERS)]
    }

    /// The right speaker's filters in use.
    #[must_use]
    pub fn right(&self) -> &[ResponseFilter] {
        &self.right[..usize::from(self.len_r).min(MOST_RESPONSE_FILTERS)]
    }

    /// A response of these filters, or `None` when a side has more than
    /// [`MOST_RESPONSE_FILTERS`] or one is out of range.
    #[must_use]
    pub fn new(left: &[ResponseFilter], right: &[ResponseFilter]) -> Option<Self> {
        let mut spec = Self::NONE;
        for (from, to, len) in [
            (left, &mut spec.left, &mut spec.len_l),
            (right, &mut spec.right, &mut spec.len_r),
        ] {
            if !from.iter().all(ResponseFilter::is_valid) {
                return None;
            }
            to.get_mut(..from.len())?.copy_from_slice(from);
            *len = u8::try_from(from.len()).ok()?;
        }
        Some(spec)
    }

    /// Whether it changes nothing: no filter, or every one at 0 dB.
    #[must_use]
    pub fn is_neutral(&self) -> bool {
        (self.left().iter().chain(self.right())).all(|filter| filter.gain_db == 0.0)
    }
}

/// What the output lane plays for the device it is on (design §3.7): written by the engine's
/// control side, read once a block by the lane. The default plays nothing and, with nothing to
/// fade out of, touches no sample.
#[derive(Clone, Copy, PartialEq, Default)]
pub struct CalibrationSpec {
    /// The profile, when one is switched on and usable.
    pub profile: Option<ProfileSpec>,
    /// The speakers part, when it is switched on, usable and changes something.
    pub speakers: Option<SpeakerSpec>,
    /// The speakers' delays (K3), when switched on, usable and not the same on every channel.
    pub timing: Option<TimingSpec>,
    /// The room bass cuts (K5), when switched on, usable and lowering something.
    pub room: Option<RoomSpec>,
    /// The hearing check's gains, when switched on, usable and raising something.
    pub hearing: Option<HearingSpec>,
    /// The full-range response, when switched on, usable and changing something.
    pub response: Option<ResponseSpec>,
    /// The sweep's filters and the tonal balance's behind them, when either is switched on, usable
    /// and changing something. Played as a second profile, right behind the first.
    pub tuning: Option<ProfileSpec>,
    /// How loud a preview of the tuning is on the music that plays, its preamp included, dB within
    /// [`TUNING_LOUDNESS_DB`]: only the window that listens to the music knows. `None` for what
    /// pink noise says of it, as for every tuning that is saved.
    pub tuning_loudness_db: Option<f32>,
    /// "Hold to compare": the profile rests, level-matched, without its filters.
    pub compare: bool,
    /// "Hold to compare" on the hearing check's page: its gains rest, level-matched.
    pub compare_hearing: bool,
    /// "Hold to compare" on the pages of the tuning by ear: its filters rest, level-matched.
    pub compare_tuning: bool,
    /// The calibration window previews this: a speaker's level may rise in a 20 ms glide rather
    /// than at most 3 dB a second.
    pub preview: bool,
}

/// Of the tuning by ear only whether there is one: see [`OutputCalibration`]'s. The headphone
/// profile, of the same type, is a published measurement and stays.
impl std::fmt::Debug for CalibrationSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CalibrationSpec")
            .field("profile", &self.profile)
            .field("speakers", &self.speakers)
            .field("timing", &self.timing)
            .field("room", &self.room)
            .field("hearing", &self.hearing)
            .field("response", &self.response)
            .field("tuning", &self.tuning.is_some())
            .field("tuning_loudness_db", &self.tuning_loudness_db.is_some())
            .field("compare", &self.compare)
            .field("compare_hearing", &self.compare_hearing)
            .field("compare_tuning", &self.compare_tuning)
            .field("preview", &self.preview)
            .finish()
    }
}

/// What "Hold to compare" rests while it is held, level-matched
/// ([`crate::messages::UiToAudio::PreviewOutputCalibration`]). The default rests nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Compare {
    /// The headphone profile ([`CalibrationSpec::compare`]).
    pub profile: bool,
    /// The hearing check's gains ([`CalibrationSpec::compare_hearing`]).
    pub hearing: bool,
    /// The tuning by ear ([`CalibrationSpec::compare_tuning`]).
    pub tuning: bool,
}

/// What of the calibration the output lane plays, as the engine reports it in its status
/// (`AudioStatus::calibration`), for `--status` (design §5.6).
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Playing {
    /// The entry's place in the table the engine was last given; `None` for no entry, and while
    /// the calibration window previews one.
    pub entry: Option<u16>,
    /// A profile is switched on and usable.
    pub profile: bool,
    /// The speakers part is switched on, usable and changes something.
    pub speakers: bool,
    /// The delay lines are delaying at least one channel.
    pub timing: bool,
    /// The room stage is lowering at least one cut.
    pub room: bool,
    /// The hearing check's gains play. That they do is all that is ever reported: the gains and the
    /// thresholds say something of the person's health, and stay in the settings.
    pub hearing: bool,
    /// The full-range response plays.
    pub response: bool,
    /// The tuning by ear plays: the sweep's part, the tonal balance, or both.
    pub tuning: bool,
    /// What the delays add to what is heard: max − min delay after normalisation, ms.
    pub added_latency_ms: f32,
    /// The calibration window previews an entry.
    pub preview: bool,
    /// "Hold to compare" rests the profile.
    pub compare: bool,
    /// The output lane's channels as the calibration names them: what the channel check lists.
    pub layout: Layout,
}

/// One device's calibration, as `settings.toml` keeps it (design §5.5):
///
/// ```toml
/// [[output_calibrations]]
/// device = "{0.0.0.00000000}.{...}"
/// port = "analog-output-headphones"   # Linux: the card's route; left out when empty
/// name = "Headphones (USB)"
/// profile = "Example Headphones"
/// profile_by = "Somebody"             # from the headphone list only
/// profile_source = "OPRA"
/// profile_on = true
/// preamp_db = -5.2
/// filters = ["LSC 90 4.5 0.7", "PK 250 -1.8 0.6"]
/// speakers_on = true
/// swap_front = false
/// invert = ["FR"]
/// levels_db = { FL = -1.5 }
/// hearing_on = true
/// hearing_left_db = [0.0, 0.0, 0.0, 1.5, 3.0, 4.5, 4.0]    # HEARING_HZ, low to high
/// hearing_left_at = [-52.0, -55.0, -58.0, -45.0, -40.0, -30.0, 1.0]    # 1.0: not heard
/// hearing_left_path_db = [0.0, 0.1, -2.5, -0.8, -0.3, 0.0, 0.0]    # the response, at the check
/// response_on = true
/// response_left = ["PK 2000 -2.5 1"]
/// sweep_on = true
/// sweep_filters = ["PK 6200 -3 5"]
/// tone_on = true
/// tone_filters = ["LSC 45 1.5 0.7", "PK 1600 -0.8 1.1"]
/// ```
///
/// Read without ever failing (see the module documentation); a key of the wrong type, and every
/// key this version does not know, stays in [`Self::extra`] and is written back as it was read.
#[derive(Clone, PartialEq, Default, Serialize)]
pub struct OutputCalibration {
    /// The real device: Windows' endpoint ID, PipeWire's `node.name`.
    pub device: String,
    /// The port: the name of the card's active route (Linux); empty for none and on Windows.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub port: String,
    /// The device's name when it was calibrated, for the list of other devices.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// The profile's name: the file's name without its `ParametricEq` ending.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub profile: String,
    /// Who made the profile, and the collection it was found in, for one from the headphone list
    /// (`crate::opra`): its licence asks for both to be named. Empty for one from a file.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub profile_by: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub profile_source: String,
    /// Whether the profile plays.
    #[serde(skip_serializing_if = "is_false")]
    pub profile_on: bool,
    /// The file's preamp, dB.
    #[serde(skip_serializing_if = "is_zero")]
    pub preamp_db: f32,
    /// The filters, in the form [`ProfileFilter::parse`] reads.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<String>,
    /// Whether the speakers part plays.
    #[serde(skip_serializing_if = "is_false")]
    pub speakers_on: bool,
    /// Swap the front pair.
    #[serde(skip_serializing_if = "is_false")]
    pub swap_front: bool,
    /// The positions whose polarity is inverted ([`Position::name`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub invert: Vec<String>,
    /// The level of a position, dB, cuts only.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub levels_db: BTreeMap<String, f32>,
    /// Whether the speakers' delays play (K3).
    #[serde(skip_serializing_if = "is_false")]
    pub timing_on: bool,
    /// The delay of a position, ms, within [`DELAY_MS`].
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub delays_ms: BTreeMap<String, f32>,
    /// Whether the room bass cuts play (K5).
    #[serde(skip_serializing_if = "is_false")]
    pub room_on: bool,
    /// The room cuts, in the form [`RoomCut::parse`] reads.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub room_cuts: Vec<String>,
    /// Whether the hearing check's gains play.
    #[serde(skip_serializing_if = "is_false")]
    pub hearing_on: bool,
    /// The left side's gains at [`HEARING_HZ`], dB; empty for none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hearing_left_db: Vec<f32>,
    /// The right side's.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hearing_right_db: Vec<f32>,
    /// The thresholds the left side's gains were worked out from, dB against the loudest tone
    /// ([`HEARING_THRESHOLD_DB`], or [`HEARING_NOT_HEARD`]), so that they can be worked out again
    /// when the headphone profile changes. Never played, reported or logged.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hearing_left_at: Vec<f32>,
    /// The right side's.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hearing_right_at: Vec<f32>,
    /// What the full-range response did to the left side's tones when the check was made, dB
    /// ([`HEARING_PATH_DB`]); empty on both sides for nothing. The thresholds were found through it,
    /// so the gains are worked out again by what it does now and did not then.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hearing_left_path_db: Vec<f32>,
    /// The right side's.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub hearing_right_path_db: Vec<f32>,
    /// The check was made with both ears at once (loudspeakers).
    #[serde(skip_serializing_if = "is_false")]
    pub hearing_both: bool,
    /// Whether the full-range response plays.
    #[serde(skip_serializing_if = "is_false")]
    pub response_on: bool,
    /// The front left speaker's filters, in the form [`ResponseFilter::parse`] reads.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub response_left: Vec<String>,
    /// The front right speaker's.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub response_right: Vec<String>,
    /// Whether what was marked in the sweep plays.
    #[serde(skip_serializing_if = "is_false")]
    pub sweep_on: bool,
    /// Its filters, one a mark, in the form [`ProfileFilter::parse`] reads.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sweep_filters: Vec<String>,
    /// Whether the tonal balance plays.
    #[serde(skip_serializing_if = "is_false")]
    pub tone_on: bool,
    /// Its filters, likewise.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tone_filters: Vec<String>,
    /// The preamp a preview asks for, dB, at most 0: what is compared plays equally loud. Never
    /// saved: the filters' own headroom is worked out where they are designed.
    #[serde(skip)]
    pub tuning_preamp_db: f32,
    /// How loud a preview says its tuning is ([`CalibrationSpec::tuning_loudness_db`]). Never saved
    /// either: it holds for the music that plays.
    #[serde(skip)]
    pub tuning_loudness_db: Option<f32>,
    /// Every key this version does not know or could not read, kept and written back (later
    /// versions' distances, design §5.5, among them).
    #[serde(flatten)]
    pub extra: toml::Table,
}

/// Everything but what the hearing check and the tuning by ear found: that says something of the
/// person, and what is printed can end in a log. A key that could not be read may be one of its, so of those only the
/// names are shown.
impl std::fmt::Debug for OutputCalibration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutputCalibration")
            .field("device", &self.device)
            .field("port", &self.port)
            .field("name", &self.name)
            .field("profile", &self.profile)
            .field("profile_on", &self.profile_on)
            .field("preamp_db", &self.preamp_db)
            .field("filters", &self.filters)
            .field("speakers_on", &self.speakers_on)
            .field("swap_front", &self.swap_front)
            .field("invert", &self.invert)
            .field("levels_db", &self.levels_db)
            .field("timing_on", &self.timing_on)
            .field("delays_ms", &self.delays_ms)
            .field("room_on", &self.room_on)
            .field("room_cuts", &self.room_cuts)
            .field("hearing_on", &self.hearing_on)
            .field("hearing_both", &self.hearing_both)
            .field("response_on", &self.response_on)
            .field("response_left", &self.response_left)
            .field("response_right", &self.response_right)
            .field("sweep_on", &self.sweep_on)
            .field("tone_on", &self.tone_on)
            .field("extra", &self.extra.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_false(value: &bool) -> bool {
    !*value
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(value: &f32) -> bool {
    *value == 0.0
}

/// The keys of the profile part, whose presence in `extra` means the part could not be read.
const PROFILE_KEYS: [&str; 3] = ["profile_on", "preamp_db", "filters"];
/// The keys of the speakers part, likewise.
const SPEAKER_KEYS: [&str; 4] = ["speakers_on", "swap_front", "invert", "levels_db"];
/// The keys of the delays part, likewise.
const TIMING_KEYS: [&str; 2] = ["timing_on", "delays_ms"];
/// The keys of the room part, likewise.
const ROOM_KEYS: [&str; 2] = ["room_on", "room_cuts"];
/// The keys of the hearing check's part, likewise.
const HEARING_KEYS: [&str; 8] = [
    "hearing_on",
    "hearing_left_db",
    "hearing_right_db",
    "hearing_left_at",
    "hearing_right_at",
    "hearing_left_path_db",
    "hearing_right_path_db",
    "hearing_both",
];
/// The keys of the full-range response, likewise.
const RESPONSE_KEYS: [&str; 3] = ["response_on", "response_left", "response_right"];
/// The keys of the sweep's part and of the tonal balance's, likewise: a part of the two that could
/// not be read is off, and the other plays.
const SWEEP_KEYS: [&str; 2] = ["sweep_on", "sweep_filters"];
const TONE_KEYS: [&str; 2] = ["tone_on", "tone_filters"];

impl<'de> Deserialize<'de> for OutputCalibration {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let table = toml::Table::deserialize(deserializer)?;
        Ok(Self::from_table(table))
    }
}

impl OutputCalibration {
    /// An entry for `device` and `port` with nothing in it.
    #[must_use]
    pub fn new(device: &str, port: &str) -> Self {
        Self {
            device: device.to_owned(),
            port: port.to_owned(),
            ..Self::default()
        }
    }

    /// Read an entry from its table without ever failing: a key of the wrong type stays in
    /// [`Self::extra`].
    #[must_use]
    pub fn from_table(mut table: toml::Table) -> Self {
        fn take<T>(
            table: &mut toml::Table,
            key: &str,
            read: impl Fn(&toml::Value) -> Option<T>,
        ) -> Option<T> {
            let value = read(table.get(key)?)?;
            table.remove(key);
            Some(value)
        }
        let text = |value: &toml::Value| value.as_str().map(str::to_owned);
        let number = |value: &toml::Value| match value {
            toml::Value::Float(number) => Some(*number as f32),
            toml::Value::Integer(number) => Some(*number as f32),
            _ => None,
        };
        let texts = |value: &toml::Value| {
            value
                .as_array()?
                .iter()
                .map(|item| item.as_str().map(str::to_owned))
                .collect::<Option<Vec<_>>>()
        };
        let mut entry = Self::default();
        if let Some(value) = take(&mut table, "device", text) {
            entry.device = value;
        }
        if let Some(value) = take(&mut table, "port", text) {
            entry.port = value;
        }
        if let Some(value) = take(&mut table, "name", text) {
            entry.name = value;
        }
        if let Some(value) = take(&mut table, "profile", text) {
            entry.profile = value;
        }
        if let Some(value) = take(&mut table, "profile_by", text) {
            entry.profile_by = value;
        }
        if let Some(value) = take(&mut table, "profile_source", text) {
            entry.profile_source = value;
        }
        if let Some(value) = take(&mut table, "profile_on", toml::Value::as_bool) {
            entry.profile_on = value;
        }
        if let Some(value) = take(&mut table, "preamp_db", number) {
            entry.preamp_db = value;
        }
        if let Some(value) = take(&mut table, "filters", texts) {
            entry.filters = value;
        }
        if let Some(value) = take(&mut table, "speakers_on", toml::Value::as_bool) {
            entry.speakers_on = value;
        }
        if let Some(value) = take(&mut table, "swap_front", toml::Value::as_bool) {
            entry.swap_front = value;
        }
        if let Some(value) = take(&mut table, "invert", texts) {
            entry.invert = value;
        }
        let levels = |value: &toml::Value| {
            value
                .as_table()?
                .iter()
                .map(|(key, level)| Some((key.clone(), number(level)?)))
                .collect::<Option<BTreeMap<_, _>>>()
        };
        if let Some(value) = take(&mut table, "levels_db", levels) {
            entry.levels_db = value;
        }
        if let Some(value) = take(&mut table, "timing_on", toml::Value::as_bool) {
            entry.timing_on = value;
        }
        if let Some(value) = take(&mut table, "delays_ms", levels) {
            entry.delays_ms = value;
        }
        if let Some(value) = take(&mut table, "room_on", toml::Value::as_bool) {
            entry.room_on = value;
        }
        if let Some(value) = take(&mut table, "room_cuts", texts) {
            entry.room_cuts = value;
        }
        let numbers = |value: &toml::Value| {
            (value.as_array()?.iter().map(number)).collect::<Option<Vec<_>>>()
        };
        for (key, slot) in [
            ("hearing_left_db", &mut entry.hearing_left_db),
            ("hearing_right_db", &mut entry.hearing_right_db),
            ("hearing_left_at", &mut entry.hearing_left_at),
            ("hearing_right_at", &mut entry.hearing_right_at),
            ("hearing_left_path_db", &mut entry.hearing_left_path_db),
            ("hearing_right_path_db", &mut entry.hearing_right_path_db),
        ] {
            if let Some(value) = take(&mut table, key, numbers) {
                *slot = value;
            }
        }
        for (key, slot) in [
            ("response_left", &mut entry.response_left),
            ("response_right", &mut entry.response_right),
            ("sweep_filters", &mut entry.sweep_filters),
            ("tone_filters", &mut entry.tone_filters),
        ] {
            if let Some(value) = take(&mut table, key, texts) {
                *slot = value;
            }
        }
        for (key, slot) in [
            ("hearing_on", &mut entry.hearing_on),
            ("hearing_both", &mut entry.hearing_both),
            ("response_on", &mut entry.response_on),
            ("sweep_on", &mut entry.sweep_on),
            ("tone_on", &mut entry.tone_on),
        ] {
            if let Some(value) = take(&mut table, key, toml::Value::as_bool) {
                *slot = value;
            }
        }
        entry.extra = table;
        entry
    }

    /// Whether this is the entry for `device` on `port`.
    #[must_use]
    pub fn is_for(&self, device: &str, port: &str) -> bool {
        self.device == device && self.port == port
    }

    /// Whether it holds anything to play or to keep: a profile, or a speakers part that changes
    /// something, or keys of a later version.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.filters.is_empty()
            && self.profile.is_empty()
            && self.profile_by.is_empty()
            && self.profile_source.is_empty()
            && !self.swap_front
            && self.invert.is_empty()
            && self.levels_db.is_empty()
            && self.delays_ms.is_empty()
            && self.room_cuts.is_empty()
            && self.hearing_left_db.is_empty()
            && self.hearing_right_db.is_empty()
            && self.hearing_left_at.is_empty()
            && self.hearing_right_at.is_empty()
            && self.hearing_left_path_db.is_empty()
            && self.hearing_right_path_db.is_empty()
            && self.response_left.is_empty()
            && self.response_right.is_empty()
            && self.sweep_filters.is_empty()
            && self.tone_filters.is_empty()
            && self.extra.is_empty()
    }

    /// The profile part as it may play, `Ok(None)` when it is switched off or there is none, and
    /// `Err` with the reason when it is damaged.
    ///
    /// # Errors
    /// The reason the part cannot play, for the log and the self-test.
    pub fn profile_spec(&self) -> Result<Option<ProfileSpec>, String> {
        if let Some(key) = PROFILE_KEYS
            .iter()
            .find(|key| self.extra.contains_key(**key))
        {
            return Err(format!("`{key}` could not be read"));
        }
        if !self.profile_on {
            return Ok(None);
        }
        if self.filters.is_empty() {
            return Err("the profile has no filters".to_owned());
        }
        if self.filters.len() > MOST_FILTERS {
            return Err(format!("more than {MOST_FILTERS} filters"));
        }
        let mut filters = Vec::with_capacity(self.filters.len());
        for text in &self.filters {
            filters.push(
                ProfileFilter::parse(text)
                    .ok_or_else(|| format!("filter `{text}` is not valid"))?,
            );
        }
        ProfileSpec::new(&filters, self.preamp_db)
            .map(Some)
            .ok_or_else(|| format!("preamp {} dB is out of range", self.preamp_db))
    }

    /// The speakers part as it may play, `Ok(None)` when it is switched off or changes nothing,
    /// and `Err` with the reason when it is damaged.
    ///
    /// # Errors
    /// The reason the part cannot play.
    pub fn speaker_spec(&self) -> Result<Option<SpeakerSpec>, String> {
        if let Some(key) = SPEAKER_KEYS
            .iter()
            .find(|key| self.extra.contains_key(**key))
        {
            return Err(format!("`{key}` could not be read"));
        }
        if !self.speakers_on {
            return Ok(None);
        }
        let mut spec = SpeakerSpec {
            swap_front: self.swap_front,
            ..SpeakerSpec::NEUTRAL
        };
        for name in &self.invert {
            let position =
                Position::parse(name).ok_or_else(|| format!("unknown position `{name}`"))?;
            spec.invert[position.index()] = true;
        }
        for (name, &level) in &self.levels_db {
            let position =
                Position::parse(name).ok_or_else(|| format!("unknown position `{name}`"))?;
            if !position.level_range().contains(&level) {
                return Err(format!("level {level} dB of {name} is out of range"));
            }
            spec.levels_db[position.index()] = level;
        }
        Ok((!spec.is_neutral()).then_some(spec))
    }

    /// The delays part as it may play, `Ok(None)` when it is switched off, changes nothing, and
    /// `Err` with the reason when it is damaged.
    ///
    /// # Errors
    /// The reason the part cannot play.
    pub fn timing_spec(&self) -> Result<Option<TimingSpec>, String> {
        if let Some(key) = TIMING_KEYS
            .iter()
            .find(|key| self.extra.contains_key(**key))
        {
            return Err(format!("`{key}` could not be read"));
        }
        if !self.timing_on {
            return Ok(None);
        }
        let mut spec = TimingSpec::NEUTRAL;
        for (name, &delay) in &self.delays_ms {
            let position =
                Position::parse(name).ok_or_else(|| format!("unknown position `{name}`"))?;
            if !DELAY_MS.contains(&delay) {
                return Err(format!("delay {delay} ms of {name} is out of range"));
            }
            spec.delays_ms[position.index()] = delay;
        }
        Ok((!spec.is_neutral()).then_some(spec))
    }

    /// The room part as it may play, `Ok(None)` when it is switched off or lowers nothing, and
    /// `Err` with the reason when it is damaged.
    ///
    /// # Errors
    /// The reason the part cannot play.
    pub fn room_spec(&self) -> Result<Option<RoomSpec>, String> {
        if let Some(key) = ROOM_KEYS.iter().find(|key| self.extra.contains_key(**key)) {
            return Err(format!("`{key}` could not be read"));
        }
        if !self.room_on || self.room_cuts.is_empty() {
            return Ok(None);
        }
        if self.room_cuts.len() > MOST_ROOM_CUTS {
            return Err(format!("more than {MOST_ROOM_CUTS} room cuts"));
        }
        let mut cuts = Vec::with_capacity(self.room_cuts.len());
        for text in &self.room_cuts {
            cuts.push(RoomCut::parse(text).ok_or_else(|| format!("cut `{text}` is not valid"))?);
        }
        let spec = RoomSpec::new(&cuts).ok_or_else(|| "a room cut is out of range".to_owned())?;
        Ok((!spec.is_neutral()).then_some(spec))
    }

    /// The hearing check's part as it may play, `Ok(None)` when it is switched off or raises
    /// nothing, and `Err` with the reason when it is damaged. The reason names no value: it goes to
    /// the log, and the values stay in the settings.
    ///
    /// # Errors
    /// The reason the part cannot play.
    pub fn hearing_spec(&self) -> Result<Option<HearingSpec>, String> {
        if let Some(key) = (HEARING_KEYS.iter()).find(|key| self.extra.contains_key(**key)) {
            return Err(format!("`{key}` could not be read"));
        }
        if !self.hearing_on {
            return Ok(None);
        }
        let side = |gains: &[f32]| -> Result<[f32; HEARING_BANDS], String> {
            if gains.is_empty() {
                return Ok([0.0; HEARING_BANDS]);
            }
            gains
                .try_into()
                .map_err(|_| format!("a side does not have {HEARING_BANDS} gains"))
        };
        let spec = HearingSpec::new(side(&self.hearing_left_db)?, side(&self.hearing_right_db)?)
            .ok_or_else(|| "a gain is out of range".to_owned())?;
        Ok((!spec.is_neutral()).then_some(spec))
    }

    /// The hearing check with its left and right sides exchanged, whole: what plays, what was found
    /// and what the tones passed through. For when the front pair is swapped, or no longer is: the
    /// check's channels are those in front of the swap, so each then sounds in the other ear.
    ///
    /// A side that could not be read is exchanged as it was read, in [`Self::extra`]: it may not
    /// meet the other side's readable numbers under one key.
    pub fn exchange_hearing_sides(&mut self) {
        std::mem::swap(&mut self.hearing_left_db, &mut self.hearing_right_db);
        std::mem::swap(&mut self.hearing_left_at, &mut self.hearing_right_at);
        std::mem::swap(
            &mut self.hearing_left_path_db,
            &mut self.hearing_right_path_db,
        );
        for (left, right) in [
            ("hearing_left_db", "hearing_right_db"),
            ("hearing_left_at", "hearing_right_at"),
            ("hearing_left_path_db", "hearing_right_path_db"),
        ] {
            let (was_left, was_right) = (self.extra.remove(left), self.extra.remove(right));
            for (key, value) in [(left, was_right), (right, was_left)] {
                if let Some(value) = value {
                    self.extra.insert(key.to_owned(), value);
                }
            }
        }
    }

    /// Forget what could not be read ([`Self::extra`]) of every key the entry has a value of its own
    /// for again: the user made that part anew. Both written, the file would have the key twice,
    /// and the next start would read none of the settings. A key whose field is empty is not
    /// written from it, and what was read stays.
    pub fn forget_replaced(&mut self) {
        if self.extra.is_empty() {
            return;
        }
        let mut read = std::mem::take(&mut self.extra);
        if let Ok(written) = toml::Table::try_from(&*self) {
            read.retain(|key, _| !written.contains_key(key));
        }
        self.extra = read;
    }

    /// The thresholds the hearing check found, left and right, dB against the loudest tone, or
    /// [`HEARING_NOT_HEARD`]. `None` unless both sides are whole and in range: gains are worked out
    /// again from a sound set only. Whether the part plays does not depend on them.
    #[must_use]
    pub fn hearing_thresholds(&self) -> Option<[[f32; HEARING_BANDS]; 2]> {
        let side = |thresholds: &[f32]| -> Option<[f32; HEARING_BANDS]> {
            let side: [f32; HEARING_BANDS] = thresholds.try_into().ok()?;
            side.iter()
                .all(|at| HEARING_THRESHOLD_DB.contains(at) || *at == HEARING_NOT_HEARD)
                .then_some(side)
        };
        Some([side(&self.hearing_left_at)?, side(&self.hearing_right_at)?])
    }

    /// What the full-range response did to the tones of the hearing check, left and right, dB:
    /// nothing where the entry says nothing. `None` when what it says is damaged: gains are not
    /// worked out again from half of it. Whether the part plays does not depend on it.
    #[must_use]
    pub fn hearing_path(&self) -> Option<[[f32; HEARING_BANDS]; 2]> {
        if self.hearing_left_path_db.is_empty() && self.hearing_right_path_db.is_empty() {
            return Some([[0.0; HEARING_BANDS]; 2]);
        }
        let side = |path: &[f32]| -> Option<[f32; HEARING_BANDS]> {
            let side: [f32; HEARING_BANDS] = path.try_into().ok()?;
            side.iter()
                .all(|db| HEARING_PATH_DB.contains(db))
                .then_some(side)
        };
        Some([
            side(&self.hearing_left_path_db)?,
            side(&self.hearing_right_path_db)?,
        ])
    }

    /// The full-range response as it may play, `Ok(None)` when it is switched off or changes
    /// nothing, and `Err` with the reason when it is damaged.
    ///
    /// # Errors
    /// The reason the part cannot play.
    pub fn response_spec(&self) -> Result<Option<ResponseSpec>, String> {
        if let Some(key) = (RESPONSE_KEYS.iter()).find(|key| self.extra.contains_key(**key)) {
            return Err(format!("`{key}` could not be read"));
        }
        if !self.response_on {
            return Ok(None);
        }
        let side = |texts: &[String]| -> Result<Vec<ResponseFilter>, String> {
            if texts.len() > MOST_RESPONSE_FILTERS {
                return Err(format!(
                    "more than {MOST_RESPONSE_FILTERS} filters on a side"
                ));
            }
            texts
                .iter()
                .map(|text| {
                    ResponseFilter::parse(text)
                        .ok_or_else(|| format!("filter `{text}` is not valid"))
                })
                .collect()
        };
        let spec = ResponseSpec::new(&side(&self.response_left)?, &side(&self.response_right)?)
            .ok_or_else(|| "a filter is out of range".to_owned())?;
        Ok((!spec.is_neutral()).then_some(spec))
    }

    /// The sweep's filters as they may play: none when it is switched off, and `Err` with the reason
    /// when it is damaged. The reason names no value, as the hearing check's does not.
    ///
    /// # Errors
    /// The reason the part cannot play.
    pub fn sweep_part(&self) -> Result<Vec<ProfileFilter>, String> {
        self.tuning_part(
            &SWEEP_KEYS,
            self.sweep_on,
            &self.sweep_filters,
            MOST_SWEEP_FILTERS,
        )
    }

    /// The tonal balance's filters, likewise.
    ///
    /// # Errors
    /// The reason the part cannot play.
    pub fn tone_part(&self) -> Result<Vec<ProfileFilter>, String> {
        self.tuning_part(
            &TONE_KEYS,
            self.tone_on,
            &self.tone_filters,
            MOST_TONE_FILTERS,
        )
    }

    fn tuning_part(
        &self,
        keys: &[&str],
        on: bool,
        texts: &[String],
        most: usize,
    ) -> Result<Vec<ProfileFilter>, String> {
        if let Some(key) = keys.iter().find(|key| self.extra.contains_key(**key)) {
            return Err(format!("`{key}` could not be read"));
        }
        if !on {
            return Ok(Vec::new());
        }
        if texts.len() > most {
            return Err(format!("more than {most} filters"));
        }
        (texts.iter())
            .map(|text| {
                ProfileFilter::parse(text)
                    .filter(|filter| TUNING_GAIN_DB.contains(&filter.gain_db))
                    .ok_or_else(|| "a filter is not valid".to_owned())
            })
            .collect()
    }

    /// The tuning by ear as it plays: the sweep's filters, then the tonal balance's; a damaged part
    /// leaves the other. `None` when nothing is on or nothing changes.
    #[must_use]
    pub fn tuning_spec(&self) -> Option<ProfileSpec> {
        let mut filters = self.sweep_part().unwrap_or_default();
        filters.extend(self.tone_part().unwrap_or_default());
        filters.retain(|filter| filter.gain_db != 0.0);
        if filters.is_empty() {
            return None;
        }
        ProfileSpec::new(&filters, self.tuning_preamp_db.min(0.0))
    }

    /// What the lane plays for this entry: each part when it is on and usable, nothing of a
    /// damaged part.
    #[must_use]
    pub fn spec(&self) -> CalibrationSpec {
        let tuning = self.tuning_spec();
        CalibrationSpec {
            profile: self.profile_spec().ok().flatten(),
            speakers: self.speaker_spec().ok().flatten(),
            timing: self.timing_spec().ok().flatten(),
            room: self.room_spec().ok().flatten(),
            hearing: self.hearing_spec().ok().flatten(),
            response: self.response_spec().ok().flatten(),
            tuning_loudness_db: (self.tuning_loudness_db)
                .filter(|db| tuning.is_some() && TUNING_LOUDNESS_DB.contains(db)),
            tuning,
            ..CalibrationSpec::default()
        }
    }

    /// One line for `--status`, or `None` when nothing plays: the profile's name, whether the
    /// channels were checked, the delayed channels and the room cuts (design §5.6), and that the
    /// hearing check's gains and the full-range response play, the former without a number.
    ///
    /// The delay count is over the stored positions, above the smallest stored delay; this type
    /// has no layout, so a delay stored equally on several positions counts here even though the
    /// lane normalises a layout's equal delays to none (`TimingSpec::is_neutral`), and the
    /// window's tooltip is simpler still: it names the delay switch whenever delays are stored
    /// and switched on. A set where every position has the same delay reports no delay part.
    #[must_use]
    pub fn summary(&self) -> Option<String> {
        let spec = self.spec();
        let mut parts = Vec::new();
        if spec.profile.is_some() {
            parts.push(if self.profile.is_empty() {
                "headphone profile".to_owned()
            } else {
                self.profile.clone()
            });
        }
        if spec.speakers.is_some() {
            parts.push("channels checked".to_owned());
        }
        if let Some(timing) = spec.timing {
            let min = timing
                .delays_ms
                .iter()
                .copied()
                .fold(f32::INFINITY, f32::min);
            let delayed = timing
                .delays_ms
                .iter()
                .filter(|&&delay| delay > min)
                .count();
            if delayed > 0 {
                parts.push(format!("delay {delayed} channels"));
            }
        }
        if let Some(room) = spec.room {
            parts.push(format!("room {} cuts", room.cuts().len()));
        }
        if spec.hearing.is_some() {
            parts.push("hearing on".to_owned());
        }
        if spec.response.is_some() {
            parts.push("full range corrected".to_owned());
        }
        if spec.tuning.is_some() {
            parts.push("tuned by ear".to_owned());
        }
        (!parts.is_empty()).then(|| parts.join(", "))
    }
}

/// The entry for `device` on `port`, if the table has one.
#[must_use]
pub fn find<'a>(
    table: &'a [OutputCalibration],
    device: &str,
    port: &str,
) -> Option<&'a OutputCalibration> {
    table.iter().find(|entry| entry.is_for(device, port))
}

/// What the lane plays on `device` and `port`: the entry's [`OutputCalibration::spec`], or nothing.
#[must_use]
pub fn spec_for(table: &[OutputCalibration], device: &str, port: &str) -> CalibrationSpec {
    find(table, device, port).map_or_else(CalibrationSpec::default, OutputCalibration::spec)
}

/// Read `output_calibrations` without ever failing (`Settings`): an item that is not a table is
/// dropped with a line in the log, as is the whole key when it is not an array.
///
/// # Errors
/// Never: only the deserializer's own, for input that is not TOML at all.
pub fn read<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<OutputCalibration>, D::Error> {
    let value = toml::Value::deserialize(deserializer)?;
    let Some(items) = value.as_array() else {
        log::warn!("settings: `output_calibrations` is not a list; ignored");
        return Ok(Vec::new());
    };
    Ok(items
        .iter()
        .filter_map(|item| {
            let table = item.as_table();
            if table.is_none() {
                log::warn!("settings: an entry of `output_calibrations` is not a table; dropped");
            }
            table.cloned().map(OutputCalibration::from_table)
        })
        .collect())
}

/// Keep at most [`MOST_ENTRIES`] entries and one per device and port, the first; drop entries
/// without a device; write no key twice ([`OutputCalibration::forget_replaced`]); log every damaged
/// part once. For `Settings::sanitise`.
pub fn sanitise(table: &mut Vec<OutputCalibration>) {
    let mut kept: Vec<OutputCalibration> = Vec::with_capacity(table.len().min(MOST_ENTRIES));
    for mut entry in std::mem::take(table) {
        entry.forget_replaced();
        if entry.device.is_empty() {
            log::warn!("settings: a calibration without a device; dropped");
            continue;
        }
        if kept
            .iter()
            .any(|seen| seen.is_for(&entry.device, &entry.port))
        {
            continue;
        }
        if kept.len() == MOST_ENTRIES {
            log::warn!("settings: more than {MOST_ENTRIES} calibrations; the rest is dropped");
            break;
        }
        if let Err(reason) = entry.profile_spec() {
            log::warn!(
                "settings: the headphone profile of `{}` is off: {reason}",
                entry.device
            );
        }
        if let Err(reason) = entry.speaker_spec() {
            log::warn!(
                "settings: the speakers part of `{}` is off: {reason}",
                entry.device
            );
        }
        if let Err(reason) = entry.timing_spec() {
            log::warn!(
                "settings: the delay part of `{}` is off: {reason}",
                entry.device
            );
        }
        if let Err(reason) = entry.room_spec() {
            log::warn!(
                "settings: the room part of `{}` is off: {reason}",
                entry.device
            );
        }
        if let Err(reason) = entry.hearing_spec() {
            log::warn!(
                "settings: the hearing part of `{}` is off: {reason}",
                entry.device
            );
        }
        if let Err(reason) = entry.response_spec() {
            log::warn!(
                "settings: the full-range part of `{}` is off: {reason}",
                entry.device
            );
        }
        if let Err(reason) = entry.sweep_part() {
            log::warn!(
                "settings: the sweep's part of `{}` is off: {reason}",
                entry.device
            );
        }
        if let Err(reason) = entry.tone_part() {
            log::warn!(
                "settings: the tonal balance of `{}` is off: {reason}",
                entry.device
            );
        }
        kept.push(entry);
    }
    *table = kept;
}

// ---------------------------------------------------------------------------------------------
// The channel check's test sound (design §4.3)
// ---------------------------------------------------------------------------------------------

/// The most channels the output lane has: the length of a [`Layout`].
pub const LANE_CHANNELS: usize = 8;

/// How long packets must have flowed through the output lane before a test sound starts: a device
/// that has slept (a Bluetooth headset, a USB DAC) must not swallow its beginning (design §4.3).
pub const PROBE_FLOWING: std::time::Duration = std::time::Duration::from_millis(300);

/// A test sound not started this long after it was asked for is dropped, never played later: the
/// window says that the sound could not be played (design §4.4).
pub const PROBE_START_LIMIT: std::time::Duration = std::time::Duration::from_secs(3);

/// How long the engine's stream of silence into the lane's own virtual device runs on after a
/// test sound, so that the sound's end and the music's return are played (design §4.3).
pub const PROBE_SILENCE_AFTER: std::time::Duration = std::time::Duration::from_secs(1);

/// The output lane's channels in the device's order, as the calibration names them: what the
/// channel check lists (design §3.4). A channel at a position the calibration does not name is
/// `None`, and the window calls it "Channel 1", "Channel 2"…
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Layout {
    positions: [Option<Position>; LANE_CHANNELS],
    len: u8,
}

impl Layout {
    /// The layout of these channels; past [`LANE_CHANNELS`] nothing is kept.
    #[must_use]
    pub fn new(positions: &[Option<Position>]) -> Self {
        let mut layout = Self::default();
        for (slot, position) in layout.positions.iter_mut().zip(positions) {
            *slot = *position;
        }
        layout.len = positions.len().min(LANE_CHANNELS) as u8;
        layout
    }

    /// The layout a Windows format's speaker mask (`WAVEFORMATEXTENSIBLE::dwChannelMask`) names for
    /// `channels` channels: the mask's speakers in the order of their bits. A channel past them, or
    /// at a speaker the calibration does not name, is `None`; a mask of zero gives Windows' own
    /// layout for the count. The render APO places its stages by it, and the engine lists the same
    /// channels from the mask the effect reports.
    #[must_use]
    pub fn of_mask(mask: u32, channels: usize) -> Self {
        use Position as P;
        /// `ksmedia.h`, `SPEAKER_*`, from the lowest bit up; the higher ones are the ceiling's.
        const SPEAKERS: [Position; 12] = [
            P::FrontLeft,
            P::FrontRight,
            P::FrontCentre,
            P::Lfe,
            P::RearLeft,
            P::RearRight,
            P::FrontLeftCentre,
            P::FrontRightCentre,
            P::RearCentre,
            P::SideLeft,
            P::SideRight,
            P::TopCentre,
        ];
        let channels = channels.clamp(1, LANE_CHANNELS);
        let mask = match (mask, channels) {
            (0, 1) => 0x4,
            (0, 2) => 0x3,
            (0, 3) => 0xB,
            (0, 4) => 0x33,
            (0, 5) => 0x37,
            (0, 6) => 0x3F,
            (0, 7) => 0x70F,
            (0, _) => 0x63F,
            (mask, _) => mask,
        };
        let mut positions = [None; LANE_CHANNELS];
        let named = (0..u32::BITS).filter(|bit| mask & (1 << bit) != 0);
        for (slot, bit) in positions.iter_mut().zip(named) {
            *slot = SPEAKERS.get(bit as usize).copied();
        }
        // One channel at the centre is Windows' mono (`KSAUDIO_SPEAKER_MONO`).
        if channels == 1 && positions[0] == Some(P::FrontCentre) {
            positions[0] = Some(P::Mono);
        }
        Self::new(&positions[..channels])
    }

    /// Every channel's position, in the device's order.
    #[must_use]
    pub fn positions(&self) -> &[Option<Position>] {
        &self.positions[..usize::from(self.len).min(LANE_CHANNELS)]
    }

    /// How many channels there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.positions().len()
    }

    /// Whether the lane has told of no channel yet.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The channel at `position`, if the layout has it.
    #[must_use]
    pub fn index_of(&self, position: Position) -> Option<usize> {
        self.positions()
            .iter()
            .position(|known| *known == Some(position))
    }

    /// The front pair's channels, left and right, when both are there.
    #[must_use]
    pub fn front_pair(&self) -> Option<(usize, usize)> {
        self.index_of(Position::FrontLeft)
            .zip(self.index_of(Position::FrontRight))
    }
}

/// Who listens, by the user's answer (design §4.1). The device's type never decides it: a headset
/// can call itself speakers. Until the user says "speakers", the headphones' low row holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Listening {
    /// Headphones, or no answer yet.
    #[default]
    Headphones,
    /// Speakers, by the user's answer.
    Speakers,
}

/// Which ear a tone of the hearing check is for. On loudspeakers both hear each, so there it is
/// always [`Self::Both`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ear {
    /// The front left channel alone.
    Left,
    /// The front right channel alone.
    Right,
    /// The same tone from both.
    Both,
}

/// The most a tone may be turned down, dB ([`ProbeSound::Tone`]).
pub const TONE_MOST_DOWN: u8 = 70;
/// [`ProbeSound::Tone`]'s `down` for a tone that is not there: exact silence, asked for, played
/// and reported like any other, so that answers given to silence can be told.
pub const TONE_SILENT: u8 = 255;

/// Whether `hz` and `down` name a tone there is: a frequency of [`HEARING_HZ`], turned down by at
/// most [`TONE_MOST_DOWN`] or silent. Another is refused, never played as the nearest.
#[must_use]
pub const fn tone_is_known(hz: u8, down: u8) -> bool {
    (hz as usize) < HEARING_BANDS && (down <= TONE_MOST_DOWN || down == TONE_SILENT)
}

/// Whether a stream at `rate` can carry the tone at [`HEARING_HZ`]`[hz]`, its warble included: at
/// 16 kHz the one at 8 kHz cannot be played, and is dropped rather than heard as another.
#[must_use]
pub fn tone_fits(hz: u8, rate: f64) -> bool {
    HEARING_HZ
        .get(usize::from(hz))
        .is_some_and(|&hz| f64::from(hz) * 1.05 <= 0.45 * rate)
}

/// The sweep's frequencies: [`SweepSound::low`] and [`SweepSound::high`] count twenty-fourths of an
/// octave from here, Hz.
pub const SWEEP_BASE_HZ: f64 = 20.0;
/// Those steps in an octave, and the highest there is: 20.48 kHz.
pub const SWEEP_STEPS: u8 = 24;
pub const SWEEP_TOP: u8 = 240;
/// The least a sweep spans, in the same steps: a sixth of an octave.
pub const SWEEP_LEAST: u8 = 4;

/// The sweep of the tuning by ear: one soft sound gliding evenly through the octaves.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SweepSound {
    /// The lowest and the highest frequency, in steps ([`Self::hz`]).
    pub low: u8,
    pub high: u8,
    /// From the top down, rather than up.
    pub falls: bool,
    /// A narrow band of noise rather than a pure tone.
    pub noise: bool,
    /// There and back, over and over, until it is stopped: for looking at one place closely.
    pub round: bool,
}

/// Without its ends: a round goes about a place that somebody hears too loud or not at all.
impl std::fmt::Debug for SweepSound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SweepSound")
            .field("round", &self.round)
            .finish_non_exhaustive()
    }
}

impl SweepSound {
    /// The frequency of a step, Hz.
    #[must_use]
    pub fn hz(step: f64) -> f64 {
        SWEEP_BASE_HZ * (step / f64::from(SWEEP_STEPS)).exp2()
    }

    /// The step closest to a frequency, within what there is.
    #[must_use]
    pub fn step(hz: f64) -> u8 {
        let step = f64::from(SWEEP_STEPS) * (hz / SWEEP_BASE_HZ).max(1.0).log2();
        step.round().min(f64::from(SWEEP_TOP)) as u8
    }

    /// The octaves it spans.
    #[must_use]
    pub fn octaves(&self) -> f64 {
        f64::from(self.high.saturating_sub(self.low)) / f64::from(SWEEP_STEPS)
    }

    /// Whether its ends name a sweep there is.
    #[must_use]
    pub const fn is_known(&self) -> bool {
        self.high <= SWEEP_TOP && self.low <= self.high && self.high - self.low >= SWEEP_LEAST
    }

    /// Whether a stream at `rate` carries all of it.
    #[must_use]
    pub fn fits(&self, rate: f64) -> bool {
        self.is_known() && Self::hz(f64::from(self.high)) <= 0.45 * rate
    }
}

/// What a test sound plays (design §4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeSound {
    /// One channel of the lane's [`Layout`] alone.
    Channel(u8),
    /// The same sound from both front speakers ("In the middle").
    Front,
    /// The phase page's two sounds on the front pair, the channel `invert` inverted in one of
    /// them: the first when `inverted_first`.
    Phase { invert: u8, inverted_first: bool },
    /// A microphone measurement's signal (design §5.2): the timing bursts or the bass sweep.
    /// Not offered by the channel check's pages.
    Measure(MeasureKind),
    /// The hearing check's tone: three soft pulses for one ear at [`HEARING_HZ`]`[hz]`, turned down
    /// by `down` dB from the loudest there is, [`TONE_SILENT`] for silence. How loud that is does not
    /// depend on [`Listening`] or on "Louder": it is always the headphones' row, −42 dBFS RMS.
    Tone { ear: Ear, hz: u8, down: u8 },
    /// The sweep of the tuning by ear, from both front channels. In the headphones' row whoever
    /// listens, and heard through the profile and the tuning as they stand.
    Sweep(SweepSound),
}

impl ProbeSound {
    /// Whether it is a microphone measurement's signal.
    #[must_use]
    pub const fn is_measure(self) -> bool {
        matches!(self, Self::Measure(_))
    }
}

/// The calibration window's request for a test sound ([`crate::messages::UiToAudio::PlayProbe`]).
///
/// It plays only on `device` and `port`: on any other the engine refuses it
/// ([`ProbeRefusal::Elsewhere`]). `generation` is the window's own count, which the lane's
/// [`ProbeReport`] names, so the window knows which request a report is of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeRequest {
    pub generation: u32,
    pub device: String,
    pub port: String,
    pub sound: ProbeSound,
    pub listening: Listening,
    /// How often "Louder" was pressed: the cap is the first sound's plus 6 dB a step.
    pub step: u8,
}

/// What the engine hands the output lane for a request (`DspEvent::Probe`): the request without
/// its place, which the engine has checked, and the moment it was asked for, so that a request the
/// lane reads late — nothing played for a while — is dropped rather than played out of the blue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProbeArm {
    pub generation: u32,
    pub sound: ProbeSound,
    pub listening: Listening,
    pub step: u8,
    pub asked: std::time::Instant,
    /// A microphone measurement's probe: while it plays, the output of the probe bypasses the
    /// speakers and room stages, so a saved calibration never feeds back into a measurement
    /// (design §3.4). `false` for the channel check's sounds.
    pub measure: bool,
}

/// Where a test sound stands, as the output lane reports it in its meters
/// ([`crate::messages::Meters::probe`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ProbePhase {
    /// No request since the lane started.
    #[default]
    Idle,
    /// Asked for; waiting for packets to have flowed (`PROBE_FLOWING`).
    Waiting,
    /// Playing, the music's fade around it included.
    Playing,
    /// Played to its end, or stopped.
    Ended,
    /// Dropped unheard: a new pair, another port, a request too old, a new request in its place.
    Dropped,
    /// Not played: the lane is muted.
    Muted,
}

impl ProbePhase {
    /// Whether the request is over, one way or another.
    #[must_use]
    pub const fn is_over(self) -> bool {
        matches!(self, Self::Ended | Self::Dropped | Self::Muted)
    }
}

/// The output lane's word on the newest test sound it was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ProbeReport {
    /// The request's [`ProbeRequest::generation`]; 0 before the first.
    pub generation: u32,
    pub phase: ProbePhase,
    /// The volume, not the cap, set how loud it was: "Louder" would change nothing.
    pub slider_limits: bool,
}

/// How far one of [`ProbeVolume::levels_db`] may move and still be the same volume, dB: less than a
/// step of any slider that matters, and a tenth of the 5 dB the hearing check's levels go by.
const SAME_VOLUME_DB: f32 = 0.5;

/// The volumes a tone of the hearing check is heard through ([`crate::messages::AudioToUi::ToneVolume`]).
/// Thresholds compare only at one volume, so the check starts again when it moves. Read, never
/// written; what cannot be read is left out, and its changes go unseen. What could be read before
/// and cannot now stands as it was read last ([`LastVolumes`]).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ProbeVolume {
    /// Every channel's level, dB: of CrossFX's own output device, where there is one, and of the
    /// real device behind it.
    pub levels_db: Vec<f32>,
    /// One of the two is muted.
    pub muted: bool,
}

impl ProbeVolume {
    /// A linear volume in dB, for a system that keeps it so; no volume is a very low level.
    #[must_use]
    pub fn db(linear: f32) -> f32 {
        if linear > 0.0 {
            (20.0 * linear.log10()).max(-120.0)
        } else {
            -120.0
        }
    }

    /// Whether a tone is as loud through `other` as through this.
    #[must_use]
    pub fn is_same(&self, other: &Self) -> bool {
        self.muted == other.muted
            && self.levels_db.len() == other.levels_db.len()
            && (self.levels_db.iter().zip(&other.levels_db))
                .all(|(a, b)| (a - b).abs() <= SAME_VOLUME_DB)
    }
}

/// What was last read of each device a tone is heard through. The volumes are read five times a
/// second for minutes, and one reading that fails is no other volume: without this it would leave
/// the device out, and the check would start again with every answer lost.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct LastVolumes(Vec<(String, ProbeVolume)>);

impl LastVolumes {
    /// The volume through `devices` one after another, each by its name with what was read of it
    /// now, or `None`. A device that is not among them any more is forgotten.
    pub fn through(
        &mut self,
        devices: impl IntoIterator<Item = (String, Option<ProbeVolume>)>,
    ) -> ProbeVolume {
        let mut before = std::mem::take(&mut self.0);
        for (device, read) in devices {
            let last = before.iter().position(|(known, _)| *known == device);
            let last = last.map(|at| before.swap_remove(at).1);
            if let Some(volume) = read.or(last) {
                self.0.push((device, volume));
            }
        }
        let mut whole = ProbeVolume::default();
        for (_, volume) in &self.0 {
            whole.muted |= volume.muted;
            whole.levels_db.extend(&volume.levels_db);
        }
        whole
    }
}

/// Why the engine would not play a request ([`crate::messages::AudioToUi::ProbeRefused`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeRefusal {
    /// The output lane is not on the device and port the request names, or on none.
    Elsewhere,
    /// Linux: the real device's own volume stands above 100 %, which would raise the test sound
    /// past its cap (design §4.1).
    AboveFull,
    /// Windows' APO mode: the effect Windows runs is of an older CrossFX, which plays no
    /// calibration and no test sound; Windows loads the new one when its audio service restarts.
    EffectOutdated,
}

// ---------------------------------------------------------------------------------------------
// Microphone measurement (K5, design §5)
// ---------------------------------------------------------------------------------------------

/// The longest one measurement request may last, from arming to the end of its sound: two timing
/// bursts back to back (design §5.2). Separate from [`crate::calibration::PROBE_START_LIMIT`]'s
/// sound, which is the channel check's.
pub const MEASURE_LONGEST: std::time::Duration = std::time::Duration::from_secs(10);

/// The longest the wizard waits for any measurement answer (engine opening, pre-roll, probe and
/// analysis) before it gives up with an interrupted fault and sends `StopMeasure`. It is a
/// safety net above the engine's own deadlines ([`MEASURE_LONGEST`] plus opening and post-roll).
pub const MEASURE_PENDING_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

/// The most speaker positions one timing burst covers (design §5.2).
pub const TIMING_GROUP: usize = 3;

/// What a measurement plays (design §5.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeasureKind {
    /// The timing burst on up to three positions (design §5.2), twice back to back.
    Timing {
        channels: [Option<Position>; TIMING_GROUP],
    },
    /// The bass sweep on all bass-capable positions.
    Bass,
    /// The full-range sweeps, one position after the other.
    Full { channels: [Option<Position>; 2] },
    /// The subwoofer's alignment: the front pair, then the subwoofer.
    Sub,
}

impl MeasureKind {
    /// The positions a signal is timed on, in the order they play: none for the bass sweep, which
    /// plays on every one at once.
    #[must_use]
    pub fn positions(&self) -> Vec<Position> {
        match self {
            Self::Timing { channels } => channels.iter().flatten().copied().collect(),
            Self::Bass => Vec::new(),
            Self::Full { channels } => channels.iter().flatten().copied().collect(),
            Self::Sub => vec![Position::FrontLeft, Position::FrontRight, Position::Lfe],
        }
    }
}

/// Why measurement is unavailable, or a measure request was refused ([`MeasureRefusal`] carries in
/// [`crate::messages::AudioToUi::MeasureRefused`] and in the wizard's disabled state, design §2.3
/// and §5.4). A closed enum: each maps to one translated text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MeasureRefusal {
    /// The answer to "What are you listening with?" is not separate speakers.
    NotSeparateSpeakers,
    /// No capture stream can be opened for the chosen microphone.
    NoCapture,
    /// A Bluetooth microphone changes profile and processing while it runs.
    BluetoothMic,
    /// The computer's own microphone for its own built-in speakers.
    BuiltInMicForBuiltInSpeakers,
    /// Windows: the microphone stream is not RAW (Voice Clarity or other processing would colour
    /// the measurement).
    MicNotRaw,
    /// A device effect is active on the output endpoint; named.
    DeviceEffectActive(String),
    /// The sound mode does not play the output lane's calibration («Like the original FxSound
    /// LLC», or the original FxSound itself in charge of the sound).
    SoundModeUnsupported,
    /// Windows' APO mode: the effect Windows runs is of an older CrossFX
    /// ([`ProbeRefusal::EffectOutdated`]).
    EffectOutdated,
    /// The output lane is not on the request's device and port, or on none.
    OutputBusy,
    /// The output lane is muted.
    OutputMuted,
    /// Linux: the real output device's own volume stands above 100 %, which would raise the
    /// measurement signal past its cap. Windows has no such check.
    AboveFull,
    /// The subwoofer's alignment, on a device that has no channel of its own for the subwoofer (or
    /// no front pair): what plays there cannot be delayed apart from the speakers.
    NoSubwooferChannel,
    /// The subwoofer's alignment, on a Bluetooth output: its delay wanders.
    BluetoothOutput,
}

impl MeasureRefusal {
    /// The name the settings/status and diagnostics print.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotSeparateSpeakers => "not_separate_speakers",
            Self::NoCapture => "no_capture",
            Self::BluetoothMic => "bluetooth_mic",
            Self::BuiltInMicForBuiltInSpeakers => "built_in_mic_for_built_in_speakers",
            Self::MicNotRaw => "mic_not_raw",
            Self::DeviceEffectActive(_) => "device_effect_active",
            Self::SoundModeUnsupported => "sound_mode_unsupported",
            Self::EffectOutdated => "effect_outdated",
            Self::OutputBusy => "output_busy",
            Self::OutputMuted => "output_muted",
            Self::AboveFull => "above_full",
            Self::NoSubwooferChannel => "no_subwoofer_channel",
            Self::BluetoothOutput => "bluetooth_output",
        }
    }
}

/// The facts the wizard and the status/diagnostics read for microphone measurement availability.
/// One pure policy ([`measure_availability`]) serves both, so the status never guesses from a
/// localized device description or the wizard's own listener state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MeasureMicFacts {
    pub bluetooth: bool,
    pub built_in: bool,
    pub virtual_node: bool,
    pub echo_cancel: bool,
    /// `Some(false)` when the endpoint says RAW capture is unsupported (Windows 10 or a driver
    /// without the property); `None` when unknown here (the engine refuses `MicNotRaw` if RAW
    /// cannot actually be opened).
    pub raw_supported: Option<bool>,
}

/// Everything that can make measurement unavailable before the engine is asked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MeasureAvailability {
    /// The user's answer is "Separate speakers" (the wizard's listener answer; for status the
    /// device form factor outside headphones/headset).
    pub separate_speakers: bool,
    /// The sound mode runs the output lane's probe (false in «Like the original FxSound LLC» with
    /// sound).
    pub sound_mode_supported: bool,
    /// Windows' APO mode runs an older version of the effect.
    pub effect_outdated: bool,
    /// The output lane is not on this device/port or has no stream.
    pub output_busy: bool,
    /// The output lane is muted.
    pub muted: bool,
    /// A known product processing the output endpoint.
    pub processed_by: Option<String>,
    /// A volume leveller behind CrossFX on the output device.
    pub leveller: bool,
    /// The user answered "Speakers in a laptop or monitor" (only then is a built-in microphone
    /// refused for its own speakers; the build cannot prove an output is built in otherwise).
    pub built_in_speakers: bool,
    /// The selected microphone's facts; `None` when no capture device is listed.
    pub mic: Option<MeasureMicFacts>,
}

/// The first reason measurement is unavailable from `facts`, in the wizard/design order, or
/// `None` when the window may send the request (the engine repeats the facts it knows).
#[must_use]
pub fn measure_availability(facts: &MeasureAvailability) -> Option<MeasureRefusal> {
    if !facts.sound_mode_supported {
        return Some(MeasureRefusal::SoundModeUnsupported);
    }
    if facts.effect_outdated {
        return Some(MeasureRefusal::EffectOutdated);
    }
    if !facts.separate_speakers {
        return Some(MeasureRefusal::NotSeparateSpeakers);
    }
    if facts.output_busy {
        return Some(MeasureRefusal::OutputBusy);
    }
    if facts.muted {
        return Some(MeasureRefusal::OutputMuted);
    }
    if let Some(product) = &facts.processed_by {
        return Some(MeasureRefusal::DeviceEffectActive(product.clone()));
    }
    if facts.leveller {
        return Some(MeasureRefusal::DeviceEffectActive(String::new()));
    }
    let Some(mic) = &facts.mic else {
        return Some(MeasureRefusal::NoCapture);
    };
    if mic.virtual_node || mic.echo_cancel {
        return Some(MeasureRefusal::NoCapture);
    }
    if mic.bluetooth {
        return Some(MeasureRefusal::BluetoothMic);
    }
    if mic.built_in && facts.built_in_speakers {
        return Some(MeasureRefusal::BuiltInMicForBuiltInSpeakers);
    }
    if mic.raw_supported == Some(false) {
        return Some(MeasureRefusal::MicNotRaw);
    }
    None
}

/// The measurement window's request for a measurement (design §5.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeasureRequest {
    pub generation: u32,
    pub device: String,
    pub port: String,
    /// The chosen microphone's identifier; empty for the system default.
    pub mic: String,
    pub kind: MeasureKind,
    pub listening: Listening,
    /// How often "Louder" was pressed: the cap is the first sound's plus 6 dB a step.
    pub step: u8,
}

/// Why a measurement attempt gave no usable result (design §5.3). The outcome of a request is
/// `Result<MeasureOutcome, MeasureFault>`.
#[derive(Clone, Debug, PartialEq)]
pub enum MeasureFault {
    /// The signal stood less than 20 dB above the noise; the loudness in dB, for the message.
    TooNoisy { snr_db: f32 },
    /// The capture reached full scale (a sample ≥ 0.999 FS or three in a row at FS).
    Clipped,
    /// The clock ratio was out of limits.
    Drift,
    /// A restart marker was missing.
    MarkerMissing,
    /// A second arrival came within 3 ms of the direct one and within 4 dB of its peak.
    TwoArrivals,
    /// The microphone gain changed between runs or positions.
    GainMoved,
    /// The two runs disagreed: level by more than 1 dB or delay by more than 0.1 ms.
    RepeatMismatch,
    /// The device, port or mute changed mid-burst, or the capture stopped early.
    Interrupted,
    /// The subwoofer was not heard well enough under 60 Hz: it is silent, or the microphone does not
    /// hear bass.
    WeakBass,
}

impl MeasureFault {
    /// The name diagnostics and tests print.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::TooNoisy { .. } => "too_noisy",
            Self::Clipped => "clipped",
            Self::Drift => "drift",
            Self::MarkerMissing => "marker_missing",
            Self::TwoArrivals => "two_arrivals",
            Self::GainMoved => "gain_moved",
            Self::RepeatMismatch => "repeat_mismatch",
            Self::Interrupted => "interrupted",
            Self::WeakBass => "weak_bass",
        }
    }
}

/// One position's result of a timing measurement.
///
/// Both values are relative to the burst's reference channel (its first slot, Front left when the
/// layout has it), which is included in every timing group so results from different groups share
/// one common anchor: the reference is `level_db = 0` and `delay_ms = 0`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimingReading {
    pub position: Position,
    /// Relative level, dB, against the reference channel: the reference is 0.
    pub level_db: f32,
    /// Arrival time relative to the reference channel, ms: positive when this position's sound
    /// arrives later (farther away), negative when earlier. This is a measurement, not the delay
    /// to apply: [`delay_trim`] turns it into a delay for the earliest (nearest) positions.
    pub delay_ms: f32,
    /// The signal-to-noise ratio of this channel's sweep, dB.
    pub snr_db: f32,
}

/// The result of one accepted timing measurement (two runs agreed).
#[derive(Clone, Debug, PartialEq)]
pub struct TimingResult {
    pub readings: Vec<TimingReading>,
    /// The worst channel's SNR, dB (the "Louder" suggestion reads it).
    pub snr_db: f32,
    /// The level of the restart markers as the matched filter measured it, dB on the decoder's
    /// arbitrary scale. Every timing group repeats the reference channel on the same microphone
    /// and output path, so a difference between groups means the gain moved and the readings are
    /// not comparable (`MeasureFault::GainMoved`).
    pub marker_db: f32,
}

/// The caps a position's level trim may use, `true` when the measured difference hit the cap and
/// the trim was clamped (design §2.2, §11 Q3).
pub fn level_trim(readings: &[TimingReading], position: Position) -> Option<(f32, bool)> {
    let reading = readings
        .iter()
        .find(|reading| reading.position == position)?;
    let reference = readings
        .iter()
        .map(|reading| reading.level_db)
        .fold(f32::INFINITY, f32::min);
    let needed = (reading.level_db - reference).max(0.0);
    let range = position.level_range();
    let trim = -needed.min(-*range.start());
    Some((trim, needed > -*range.start()))
}

/// The delay trim a position gets from its reading: the arrival difference to the latest
/// (farthest) channel, clamped 0..=20 ms; the second value says it hit 20 ms (design §2.1–2.2).
/// The latest arrival needs no delay; the nearer/earlier channels are delayed to meet it. A
/// positive `TimingReading::delay_ms` means a later arrival, so it subtracts from the latest.
pub fn delay_trim(readings: &[TimingReading], position: Position) -> Option<(f32, bool)> {
    let reading = readings
        .iter()
        .find(|reading| reading.position == position)?;
    let latest = readings
        .iter()
        .map(|reading| reading.delay_ms)
        .fold(f32::NEG_INFINITY, f32::max);
    let needed = (latest - reading.delay_ms).max(0.0);
    let trimmed = needed.min(*DELAY_MS.end());
    Some((trimmed, needed > *DELAY_MS.end()))
}

/// One microphone position's bass response (design §5.3): the power response at the analysis
/// grid of `crossfx_dsp::measure::bass_grid()`, dB, the sweep's SNR and the level of its restart
/// marker (arbitrary dB, for the gain-moved check between positions).
#[derive(Clone, Debug, PartialEq)]
pub struct BassPosition {
    pub response_db: Vec<f32>,
    pub snr_db: f32,
    pub marker_db: f32,
}

/// One run of the subwoofer's alignment: what the microphone heard of the front pair and of the
/// subwoofer, at the frequencies of `crossfx_dsp::subwoofer::grid()`. Complex values, `[re, im]`: the
/// two share one clock, so their phases tell the arrivals and the polarity apart.
#[derive(Clone, Debug, PartialEq)]
pub struct SubReading {
    /// The front pair playing the same signal.
    pub front: Vec<[f32; 2]>,
    pub sub: Vec<[f32; 2]>,
    /// The worse of the two sweeps' signal-to-noise ratios, dB.
    pub snr_db: f32,
}

/// One place's full-range response: the power of the left and of the right front speaker, dB, at
/// the frequencies of `crossfx_dsp::full_range::grid()` or, from a recording of a low rate, at as many
/// of the first of them as it has. Only its shape counts, not its height.
#[derive(Clone, Debug, PartialEq)]
pub struct FullReading {
    pub left_db: Vec<f32>,
    pub right_db: Vec<f32>,
    /// The worst signal-to-noise ratio of the two sweeps' bands, dB.
    pub snr_db: f32,
}

/// What a measurement request produced.
#[derive(Clone, Debug, PartialEq)]
pub enum MeasureOutcome {
    Timing(TimingResult),
    Bass(BassPosition),
    Sub(SubReading),
    Full(FullReading),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(text: &str) -> OutputCalibration {
        let table: toml::Table = toml::from_str(text).unwrap();
        OutputCalibration::from_table(table)
    }

    const FULL: &str = r#"
device = "{0.0.0.00000000}.{abc}"
name = "Headphones (USB)"
profile = "Example Headphones"
profile_on = true
preamp_db = -5.2
filters = ["LSC 90 4.5 0.7", "PK 250 -1.8 0.6"]
speakers_on = true
swap_front = false
invert = ["FR"]
levels_db = { FL = -1.5 }
"#;

    #[test]
    fn a_windows_mask_names_the_channels_in_the_order_of_its_bits() {
        use Position as P;
        let named = |mask, channels| Layout::of_mask(mask, channels).positions().to_vec();
        assert_eq!(named(0x3, 2), [Some(P::FrontLeft), Some(P::FrontRight)]);
        assert_eq!(named(0x3, 2), named(0, 2));
        assert_eq!(
            named(0x60F, 6),
            [
                Some(P::FrontLeft),
                Some(P::FrontRight),
                Some(P::FrontCentre),
                Some(P::Lfe),
                Some(P::SideLeft),
                Some(P::SideRight)
            ]
        );
        assert_eq!(named(0x4, 1), [Some(P::Mono)]);
        assert_eq!(
            named(0x5003, 4),
            [Some(P::FrontLeft), Some(P::FrontRight), None, None],
            "a ceiling speaker has no name here"
        );
        assert_eq!(named(0x3, 4)[2..], [None, None], "more channels than named");
        assert_eq!(named(0x3F, 2).len(), 2, "fewer channels than named");
        assert_eq!(named(0xFFFF_FFFF, 99).len(), LANE_CHANNELS);
        for channels in 1..=LANE_CHANNELS {
            assert!(named(0, channels).iter().all(Option::is_some));
        }
    }

    #[test]
    fn a_filter_reads_back_to_the_same_values_and_refuses_anything_out_of_range() {
        let filter = ProfileFilter::parse("PK 250 -1.8 0.6").unwrap();
        assert_eq!(filter.kind, FilterKind::Peak);
        assert_eq!(ProfileFilter::parse(&filter.text()), Some(filter));
        assert_eq!(filter.text(), "PK 250 -1.8 0.6");
        for kind in ["lsc", "LS", "LSQ"] {
            assert_eq!(
                ProfileFilter::parse(&format!("{kind} 100 3 0.7"))
                    .unwrap()
                    .kind,
                FilterKind::LowShelf
            );
        }
        for bad in [
            "PK 5 1 1",
            "PK 25000 1 1",
            "PK 100 21 1",
            "PK 100 -31 1",
            "PK 100 1 0.05",
            "PK 100 1 21",
            "PK 100 1",
            "PK 100 1 1 1",
            "LP 100 1 1",
            "PK nan 1 1",
            "PK inf 1 1",
            "",
        ] {
            assert_eq!(ProfileFilter::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_full_entry_reads_into_both_parts() {
        let entry = entry(FULL);
        assert!(entry.extra.is_empty(), "{:?}", entry.extra);
        let spec = entry.spec();
        let profile = spec.profile.unwrap();
        assert_eq!(profile.filters().len(), 2);
        assert_eq!(profile.preamp_db, -5.2);
        let speakers = spec.speakers.unwrap();
        assert!(speakers.invert[Position::FrontRight.index()]);
        assert_eq!(speakers.levels_db[Position::FrontLeft.index()], -1.5);
        assert_eq!(
            entry.summary().as_deref(),
            Some("Example Headphones, channels checked")
        );
    }

    #[test]
    fn an_entry_writes_back_what_it_read_and_keeps_keys_it_does_not_know() {
        let mut read = entry(&format!("{FULL}\ndistance_m = {{ FL = 1.2 }}\n"));
        assert!(read.extra.contains_key("distance_m"));
        let written = toml::to_string(&read).unwrap();
        let again = entry(&written);
        assert_eq!(again, read);
        read.extra.clear();
        assert_eq!(read, entry(FULL));
    }

    #[test]
    fn what_was_tuned_by_ear_is_never_printed_and_the_profile_is() {
        let mut read = entry("device = \"d\"\nprofile_on = true\nfilters = [\"PK 1234 3.5 1\"]\n");
        read.sweep_on = true;
        read.sweep_filters = vec!["PK 6213 -3.25 5".to_owned()];
        read.tuning_preamp_db = -7.75;
        read.tuning_loudness_db = Some(-8.5);
        let spec = read.spec();
        assert!(spec.tuning.is_some() && spec.tuning_loudness_db.is_some());
        let stages = crate::apo_stages::ApoStages {
            calibration: spec,
            ..Default::default()
        };
        let printed = format!("{read:?} {spec:?} {stages:?}");
        assert!(printed.contains("tuning: true") && printed.contains("1234"));
        for number in ["6213", "3.25", "7.75", "8.5"] {
            assert!(!printed.contains(number), "{number} in {printed}");
        }
    }

    #[test]
    fn what_the_hearing_check_found_is_never_printed() {
        let read = sides();
        let printed = format!("{read:?} {:?}", read.spec());
        assert!(printed.contains("hearing_on: true"), "{printed}");
        for number in ["2.4", "-52", "-55", "-58", "-40"] {
            assert!(!printed.contains(number), "{number} in {printed}");
        }
        let damaged = entry("device = \"d\"\nhearing_left_at = [true, -52.0]\n");
        let printed = format!("{damaged:?}");
        assert!(printed.contains("hearing_left_at") && !printed.contains("-52"));
    }

    #[test]
    fn a_volume_is_the_same_until_a_channel_moves_or_it_is_muted() {
        let volume = |levels: &[f32]| ProbeVolume {
            levels_db: levels.to_vec(),
            muted: false,
        };
        let there = volume(&[-10.0, -10.0]);
        assert!(there.is_same(&volume(&[-10.2, -9.8])), "read a little off");
        assert!(!there.is_same(&volume(&[-10.0, -8.0])), "one side alone");
        assert!(!there.is_same(&volume(&[-10.0])));
        assert!(!there.is_same(&volume(&[-10.0, f32::NAN])));
        assert!(!there.is_same(&ProbeVolume {
            muted: true,
            ..there.clone()
        }));
        assert_eq!(ProbeVolume::db(1.0), 0.0);
        assert_eq!(ProbeVolume::db(0.0), -120.0);
        assert!((ProbeVolume::db(0.4) + 7.96).abs() < 0.01);
    }

    #[test]
    fn a_volume_that_cannot_be_read_stands_as_it_was_read_last() {
        let at = |db: f32| {
            Some(ProbeVolume {
                levels_db: vec![db; 2],
                muted: false,
            })
        };
        let device = |name: &str, read| (name.to_owned(), read);
        let mut last = LastVolumes::default();
        // Never read: left out, not made up.
        let without = last.through([device("own", at(-4.0)), device("real", None)]);
        assert_eq!(without.levels_db, [-4.0, -4.0]);
        let both = last.through([device("own", at(-4.0)), device("real", at(-12.0))]);
        assert_eq!(both.levels_db, [-4.0, -4.0, -12.0, -12.0]);
        // Either fails, or both, and more than once: the same volume.
        for failed in [
            [device("own", None), device("real", at(-12.0))],
            [device("own", at(-4.0)), device("real", None)],
            [device("own", None), device("real", None)],
            [device("own", None), device("real", None)],
        ] {
            assert_eq!(last.through(failed), both);
        }
        // Read again, and other: that is a change, a mute too.
        let moved = last.through([device("own", None), device("real", at(-9.0))]);
        assert!(!moved.is_same(&both));
        let muted = ProbeVolume {
            muted: true,
            ..both.clone()
        };
        assert!(
            last.through([device("own", Some(muted)), device("real", None)])
                .muted
        );
        // Another device has nothing of the one before it, and that one nothing when it is back.
        let elsewhere = last.through([device("own", at(-4.0)), device("other", None)]);
        assert_eq!(elsewhere.levels_db, [-4.0, -4.0]);
        let back = last.through([device("own", at(-4.0)), device("real", None)]);
        assert_eq!(back.levels_db, [-4.0, -4.0]);
    }

    /// The hearing check's part and the full-range response, as later engineers' windows save them.
    const SIDES: &str = r#"
hearing_on = true
hearing_left_db = [0.0, 0.0, 0.5, 1.5, 3.0, 4.5, 6.0]
hearing_right_db = [0.0, 0.0, 0.0, 0.0, 1.2, 2.4, 0.0]
hearing_left_at = [-52.0, -55.0, -58.0, -45.0, -40.0, -30.0, -10.0]
hearing_right_at = [-52.0, -55.0, -58.0, -55.0, -50.0, -45.0, 1.0]
hearing_both = false
response_on = true
response_left = ["PK 2000 -2.5 1", "PK 6000 3 0.7"]
response_right = ["PK 900 1.1 0.5"]
"#;

    fn sides() -> OutputCalibration {
        entry(&format!("{FULL}{SIDES}"))
    }

    #[test]
    fn who_made_a_profile_is_kept_and_never_stops_the_profile() {
        let named = FULL.replace(
            "profile_on",
            "profile_by = \"Somebody\"\nprofile_source = \"OPRA\"\nprofile_on",
        );
        let read = entry(&named);
        assert_eq!(read.profile_by, "Somebody");
        assert_eq!(read.profile_source, "OPRA");
        assert_eq!(read.spec(), entry(FULL).spec());
        let written = toml::to_string(&read).unwrap();
        assert!(written.contains("profile_by = \"Somebody\"\nprofile_source = \"OPRA\"\n"));
        assert_eq!(entry(&written), read);
        let plain = toml::to_string(&entry(FULL)).unwrap();
        assert!(!plain.contains("profile_by") && !plain.contains("profile_source"));
        // Of the wrong type: kept as it was, and the profile plays.
        let odd = entry(&FULL.replace("profile_on", "profile_by = 5\nprofile_on"));
        assert_eq!(odd.extra["profile_by"], toml::Value::Integer(5));
        assert_eq!(odd.spec(), entry(FULL).spec());
    }

    #[test]
    fn an_entry_of_before_the_hearing_check_is_written_back_byte_for_byte() {
        let before = "device = \"d\"\nport = \"p\"\nname = \"n\"\nprofile = \"x\"\n\
                      profile_on = true\npreamp_db = -5.2\nfilters = [\"PK 250 -1.8 0.6\"]\n\
                      speakers_on = true\nswap_front = true\ninvert = [\"FR\"]\ntiming_on = true\n\
                      room_on = true\nroom_cuts = [\"PK 63 -4.5 5.2\"]\n\n\
                      [levels_db]\nFL = -1.5\n\n[delays_ms]\nFL = 1.2\n";
        let read = entry(before);
        assert!(read.extra.is_empty());
        assert!(read.spec().hearing.is_none() && read.spec().response.is_none());
        let written = toml::to_string(&read).expect("serialise");
        assert!(!written.contains("hearing") && !written.contains("response"));
        // The keys keep the order 1.2 gave them; what it wrote is what comes out.
        assert_eq!(
            toml::to_string(&entry(&written)).expect("serialise"),
            written
        );
        for line in before.lines() {
            assert!(written.contains(line), "{line} in {written}");
        }
        assert_eq!(
            written.split_whitespace().count(),
            before.split_whitespace().count(),
            "nothing more is written: {written}"
        );
    }

    #[test]
    fn the_hearing_check_and_the_response_are_read_played_and_written_back() {
        let read = sides();
        assert!(read.extra.is_empty());
        let spec = read.spec();
        let hearing = spec.hearing.expect("on and usable");
        assert_eq!(hearing.left_db, [0.0, 0.0, 0.5, 1.5, 3.0, 4.5, 6.0]);
        assert_eq!(hearing.right_db[5], 2.4);
        let response = spec.response.expect("on and usable");
        assert_eq!((response.left().len(), response.right().len()), (2, 1));
        assert_eq!(response.left()[1].text(), "PK 6000 3 0.7");
        assert!(!spec.compare_hearing);
        let thresholds = read.hearing_thresholds().expect("whole");
        assert_eq!(thresholds[0][6], -10.0);
        assert_eq!(thresholds[1][6], HEARING_NOT_HEARD);
        let written = toml::to_string(&read).expect("serialise");
        assert_eq!(entry(&written), read);
        assert!(!written.contains("hearing_both"), "only what is there");
        assert!(written.contains("2.4"), "as it was read: {written}");

        let summary = read.summary().expect("plays");
        assert!(
            summary.ends_with("hearing on, full range corrected"),
            "{summary}"
        );
        let mut off = read.clone();
        off.hearing_on = false;
        off.response_on = false;
        assert_eq!(off.spec().hearing, None);
        assert_eq!(off.spec().response, None);
        assert!(off.hearing_thresholds().is_some(), "kept while off");

        let mut alone = OutputCalibration::new("d", "");
        assert!(alone.is_empty());
        alone.hearing_right_at = vec![0.0; HEARING_BANDS];
        assert!(!alone.is_empty(), "thresholds are worth keeping");
        alone = OutputCalibration::new("d", "");
        alone.response_left = vec!["PK 2000 -2.5 1".to_owned()];
        assert!(!alone.is_empty());
    }

    /// The tuning by ear: written only when there is one, each part off alone, a preview's preamp
    /// never saved.
    #[test]
    fn the_tuning_is_read_played_and_written_back_part_by_part() {
        let read = entry(
            r#"
device = "d"
sweep_on = true
sweep_filters = ["PK 6200 -3 5"]
tone_on = true
tone_filters = ["LSC 45 1.5 0.7", "PK 1600 0 1.1"]
"#,
        );
        let tuning = read.spec().tuning.expect("both play");
        assert_eq!(tuning.filters().len(), 2, "a filter of 0 dB is none");
        assert_eq!(tuning.filters()[0].fc, 6200.0, "the sweep's come first");
        assert_eq!(read.summary().as_deref(), Some("tuned by ear"));
        assert_eq!(entry(&toml::to_string(&read).expect("toml")), read);
        assert!(!format!("{read:?}").contains("6200"), "not for a log");

        let mut previewed = read.clone();
        previewed.tuning_preamp_db = -7.5;
        assert_eq!(previewed.tuning_spec().expect("plays").preamp_db, -7.5);
        // How loud it says it is goes with a tuning alone, and only when it can be.
        for (db, stated) in [(-8.5, Some(-8.5)), (0.5, None), (f32::NAN, None)] {
            previewed.tuning_loudness_db = Some(db);
            assert_eq!(previewed.spec().tuning_loudness_db, stated);
        }
        let mut none = OutputCalibration::new("card", "");
        none.tuning_loudness_db = Some(-8.5);
        assert_eq!(none.spec(), CalibrationSpec::default());
        let written = toml::to_string(&previewed).expect("toml");
        assert!(!written.contains("preamp"), "{written}");

        let mut one = read.clone();
        one.sweep_on = false;
        assert_eq!(one.tuning_spec().expect("the balance").filters().len(), 1);
        for damage in ["PK 6200 -16 5", "PK 6200 13 5", "nonsense"] {
            let mut damaged = read.clone();
            damaged.sweep_filters[0] = damage.to_owned();
            assert!(damaged.sweep_part().is_err(), "{damage}");
            assert_eq!(
                damaged.tuning_spec().expect("the balance").filters().len(),
                1
            );
        }
        let mut many = read.clone();
        many.tone_filters = vec!["PK 1000 1 1".to_owned(); MOST_TONE_FILTERS + 1];
        assert!(many.tone_part().is_err());
        assert_eq!(many.tuning_spec().expect("the sweep").filters().len(), 1);
        let odd = entry("device = \"d\"\ntone_on = true\ntone_filters = 5\n");
        assert!(odd.tone_part().is_err() && odd.tuning_spec().is_none());

        let mut alone = OutputCalibration::new("d", "");
        assert_eq!(alone.tuning_spec(), None);
        alone.sweep_filters = vec!["PK 6200 -3 5".to_owned()];
        assert!(!alone.is_empty(), "kept while off");
        assert_eq!(alone.tuning_spec(), None);
    }

    #[test]
    fn a_sweep_names_its_ends_and_fits_the_rate() {
        assert_eq!(SweepSound::step(20.0), 0);
        assert_eq!(SweepSound::step(1_000_000.0), SWEEP_TOP);
        for hz in [1000.0, 4000.0, 16_000.0] {
            let back = SweepSound::hz(f64::from(SweepSound::step(hz)));
            assert!((back / hz).log2().abs() <= 0.5 / 24.0 + 1e-9, "{hz} {back}");
        }
        let sweep = SweepSound {
            low: SweepSound::step(1000.0),
            high: SweepSound::step(16_000.0),
            falls: false,
            noise: false,
            round: false,
        };
        assert!((sweep.octaves() - 4.0).abs() < 0.05);
        assert!(sweep.fits(48_000.0) && !sweep.fits(32_000.0));
        assert!(
            !SweepSound {
                high: sweep.low,
                ..sweep
            }
            .is_known()
        );
    }

    #[test]
    fn an_older_program_keeps_the_new_keys_word_for_word() {
        // What 1.2 does with a key it does not know: it lands in the flattened table and is
        // written back. Modelled by an entry of only that.
        #[derive(Deserialize, Serialize)]
        struct Older {
            device: String,
            #[serde(flatten)]
            extra: toml::Table,
        }
        let new = toml::to_string(&sides()).expect("serialise");
        let older: Older = toml::from_str(&new).expect("1.2 reads it");
        assert!(older.extra.contains_key("hearing_left_at"));
        let back = toml::to_string(&older).expect("1.2 writes it");
        assert_eq!(entry(&back), sides());
    }

    /// What the response did to the check's tones: written only where there is something to say,
    /// and nothing for an entry without it.
    #[test]
    fn what_the_checks_tones_passed_through_is_kept_whole_or_not_used() {
        let mut read = sides();
        assert_eq!(read.hearing_path(), Some([[0.0; HEARING_BANDS]; 2]));
        assert!(!toml::to_string(&read).expect("toml").contains("path"));
        read.hearing_left_path_db = vec![0.0, 0.12, -2.5, -0.8, -36.0, 18.0, 0.0];
        read.hearing_right_path_db = vec![0.0; HEARING_BANDS];
        let written = toml::to_string(&read).expect("toml");
        assert!(written.contains("0.12"), "{written}");
        let back = entry(&written);
        assert_eq!(back, read);
        assert_eq!(back.hearing_path().expect("whole")[0][2], -2.5);
        assert_eq!(back.spec(), sides().spec(), "it plays nothing");
        for damage in [
            |entry: &mut OutputCalibration| entry.hearing_left_path_db[0] = 18.5,
            |entry: &mut OutputCalibration| entry.hearing_left_path_db[0] = f32::NAN,
            |entry: &mut OutputCalibration| entry.hearing_right_path_db.clear(),
            |entry: &mut OutputCalibration| entry.hearing_right_path_db.push(0.0),
        ] {
            let mut damaged = read.clone();
            damage(&mut damaged);
            assert_eq!(damaged.hearing_path(), None);
            assert!(damaged.spec().hearing.is_some(), "what is saved plays on");
        }
        let mut alone = OutputCalibration::new("d", "");
        alone.hearing_left_path_db = vec![0.0; HEARING_BANDS];
        assert!(!alone.is_empty());
        // A later version's form of it is written back as it was read.
        let later = entry("device = \"d\"\nhearing_left_path_db = \"later\"\n");
        assert!(toml::to_string(&later).expect("toml").contains("\"later\""));
    }

    /// VG-1: also one with a side that could not be read, which must not end up beside the other
    /// side's numbers under the same key.
    #[test]
    fn exchanging_the_ears_moves_the_whole_check_and_twice_is_nothing() {
        let mut read = sides();
        read.hearing_left_path_db = vec![0.0, 0.12, -2.5, -0.8, -36.0, 18.0, 0.0];
        read.hearing_right_path_db = vec![0.5; HEARING_BANDS];
        let mut other = read.clone();
        other.exchange_hearing_sides();
        assert_eq!(other.hearing_left_db, read.hearing_right_db);
        assert_eq!(other.hearing_right_db, read.hearing_left_db);
        assert_eq!(other.hearing_left_at, read.hearing_right_at);
        assert_eq!(other.hearing_right_at, read.hearing_left_at);
        assert_eq!(other.hearing_left_path_db, read.hearing_right_path_db);
        assert_eq!(other.hearing_right_path_db, read.hearing_left_path_db);
        assert_eq!(other.spec().response, read.spec().response);
        other.exchange_hearing_sides();
        assert_eq!(other, read);

        let odd = entry(
            "device = \"d\"\nhearing_left_db = \"later\"\n\
             hearing_right_db = [0, 0, 0, 1, 2, 3, 4]\n",
        );
        let mut other = odd.clone();
        other.exchange_hearing_sides();
        let written = toml::to_string(&other).expect("no key twice");
        assert!(
            written.contains("hearing_right_db = \"later\""),
            "{written}"
        );
        let mut back = entry(&written);
        assert_eq!(back, other);
        back.exchange_hearing_sides();
        assert_eq!(back, odd);
    }

    #[test]
    fn a_damaged_hearing_check_or_response_is_off_alone() {
        let whole = sides().spec();
        for (from, to) in [
            ("hearing_on = true", "hearing_on = 1"),
            ("4.5, 6.0]", "4.5, 6.5]"),
            ("4.5, 6.0]", "4.5, -0.5]"),
            ("4.5, 6.0]", "4.5, nan]"),
            ("4.5, 6.0]", "4.5]"),
            ("4.5, 6.0]", "4.5, 6.0, 1.0]"),
            ("4.5, 6.0]", "4.5, \"x\"]"),
            ("hearing_left_at = [", "hearing_left_at = [true, "),
        ] {
            let text = SIDES.replace(from, to);
            assert_ne!(text, SIDES);
            let damaged = entry(&format!("{FULL}{text}"));
            let reason = damaged.hearing_spec().expect_err(to);
            assert!(!reason.contains("6.5"), "no value in the log: {reason}");
            let spec = damaged.spec();
            assert_eq!(spec.hearing, None, "{to}");
            assert_eq!(spec.response, whole.response);
            assert_eq!(spec.profile, whole.profile);
            assert_eq!(spec.speakers, whole.speakers);
        }
        for (from, to) in [
            ("response_on = true", "response_on = \"yes\""),
            ("PK 900 1.1 0.5", "PK 349 1.1 0.5"),
            ("PK 900 1.1 0.5", "PK 900 3.1 0.5"),
            ("PK 900 1.1 0.5", "PK 900 -6.1 0.5"),
            ("PK 900 1.1 0.5", "PK 900 1.1 2.1"),
            ("PK 900 1.1 0.5", "LSC 900 1.1 0.5"),
            ("PK 900 1.1 0.5", "PK 900 1.1 0.5 1"),
            ("[\"PK 900 1.1 0.5\"]", "[900]"),
        ] {
            let text = SIDES.replace(from, to);
            assert_ne!(text, SIDES);
            let damaged = entry(&format!("{FULL}{text}"));
            assert!(damaged.response_spec().is_err(), "{to}");
            let spec = damaged.spec();
            assert_eq!(spec.response, None, "{to}");
            assert_eq!(spec.hearing, whole.hearing);
        }
        let seven = ["\"PK 900 1 1\""; 7].join(", ");
        let many = SIDES.replace("\"PK 900 1.1 0.5\"", &seven);
        assert!(entry(&format!("{FULL}{many}")).response_spec().is_err());
    }

    #[test]
    fn a_side_part_that_changes_nothing_is_not_played() {
        let flat = entry(
            "device = \"d\"\nhearing_on = true\nhearing_left_db = [0, 0, 0, 0, 0, 0, 0]\n\
             response_on = true\nresponse_left = [\"PK 900 0 1\"]\n",
        );
        assert!(flat.extra.is_empty(), "whole numbers are numbers");
        assert_eq!(flat.spec(), CalibrationSpec::default());
        let one = entry("device = \"d\"\nhearing_on = true\nhearing_left_db = [0,0,0,0,0,0,1]\n");
        assert!(one.spec().hearing.is_some_and(|spec| {
            spec.right_db == [0.0; HEARING_BANDS] && spec.left_db[6] == 1.0
        }));
        // Thresholds that make no sense give none; the gains play all the same.
        let mut odd = sides();
        odd.hearing_left_at[2] = 0.5;
        assert_eq!(odd.hearing_thresholds(), None);
        assert!(odd.spec().hearing.is_some());
    }

    #[test]
    fn a_tone_is_one_of_those_there_are_and_only_where_the_stream_carries_it() {
        assert!(tone_is_known(0, 0) && tone_is_known(6, TONE_MOST_DOWN));
        assert!(tone_is_known(3, TONE_SILENT));
        assert!(!tone_is_known(7, 0) && !tone_is_known(255, 0));
        assert!(!tone_is_known(0, 71) && !tone_is_known(0, 254));
        for hz in 0..7 {
            assert!(tone_fits(hz, 44_100.0) && tone_fits(hz, 22_050.0));
        }
        assert!(!tone_fits(6, 16_000.0) && tone_fits(5, 16_000.0));
        assert!(!tone_fits(7, 48_000.0) && !tone_fits(0, f64::NAN));
    }

    #[test]
    fn an_empty_entry_writes_only_its_device() {
        let written = toml::to_string(&OutputCalibration::new("dev", "")).unwrap();
        assert_eq!(written.trim(), "device = \"dev\"");
    }

    #[test]
    fn a_key_of_the_wrong_type_is_kept_and_switches_its_part_off_and_only_it() {
        let damaged = entry(&FULL.replace(
            "filters = [\"LSC 90 4.5 0.7\", \"PK 250 -1.8 0.6\"]",
            "filters = 5",
        ));
        assert!(damaged.extra.contains_key("filters"));
        assert!(damaged.profile_spec().is_err());
        let spec = damaged.spec();
        assert_eq!(spec.profile, None);
        assert!(spec.speakers.is_some(), "the other part plays on");
        let written = toml::to_string(&damaged).unwrap();
        assert!(written.contains("filters = 5"), "{written}");

        let damaged =
            entry(&FULL.replace("levels_db = { FL = -1.5 }", "levels_db = { FL = \"x\" }"));
        assert_eq!(damaged.spec().speakers, None);
        assert!(damaged.spec().profile.is_some());
    }

    /// VH-2: what could not be read goes once its part is made anew, and only then: the key written
    /// twice, the next start read none of the settings.
    #[test]
    fn a_key_that_was_not_read_is_never_written_beside_its_new_value() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.toml");
        let mut settings = crate::Settings::default();
        settings.output_calibrations.push(entry(
            "device = \"d\"\nhearing_left_db = \"later\"\nhearing_right_db = \"later\"\n\
             swap_front = \"later\"\ndistance_m = 2\n",
        ));
        let kept = |settings: &crate::Settings| {
            settings.save_to(&path).expect("saved");
            let read = crate::Settings::load_from(&path).output_calibrations;
            assert_eq!(read.len(), 1, "the file is read");
            read.into_iter().next().expect("one")
        };
        let read = kept(&settings);
        for key in ["hearing_left_db", "hearing_right_db", "swap_front"] {
            assert_eq!(read.extra[key].as_str(), Some("later"), "{key}");
        }
        let made = &mut settings.output_calibrations[0];
        made.hearing_left_db = vec![1.0; HEARING_BANDS];
        made.swap_front = true;
        let read = kept(&settings);
        assert_eq!(read.hearing_left_db, vec![1.0; HEARING_BANDS]);
        assert!(read.swap_front);
        let left: Vec<_> = read.extra.keys().map(String::as_str).collect();
        assert_eq!(left.len(), 2, "{left:?}");
        assert!(left.contains(&"hearing_right_db") && left.contains(&"distance_m"));
    }

    #[test]
    fn one_bad_filter_or_level_switches_the_whole_part_off() {
        let bad_filter = entry(&FULL.replace("PK 250 -1.8 0.6", "PK 250 -1.8 BW"));
        assert_eq!(bad_filter.spec().profile, None);
        let too_low = entry(&FULL.replace("FL = -1.5", "FL = -7"));
        assert_eq!(too_low.spec().speakers, None);
        let rear = entry(&FULL.replace("FL = -1.5", "RL = -11"));
        assert!(rear.spec().speakers.is_some(), "a rear may go to -12 dB");
        let raised = entry(&FULL.replace("FL = -1.5", "FL = 1"));
        assert_eq!(raised.spec().speakers, None, "cuts only");
        let unknown = entry(&FULL.replace("[\"FR\"]", "[\"XX\"]"));
        assert_eq!(unknown.spec().speakers, None);
        let many = format!("filters = [{}]", vec!["\"PK 100 1 1\""; 21].join(", "));
        let many =
            entry(&FULL.replace("filters = [\"LSC 90 4.5 0.7\", \"PK 250 -1.8 0.6\"]", &many));
        assert_eq!(many.spec().profile, None);
    }

    #[test]
    fn a_part_switched_off_or_neutral_plays_nothing() {
        let off = entry(&FULL.replace("profile_on = true", "profile_on = false"));
        assert_eq!(off.spec().profile, None);
        let neutral = entry("device = \"d\"\nspeakers_on = true\nlevels_db = { FL = 0.0 }\n");
        assert_eq!(neutral.spec(), CalibrationSpec::default());
        assert_eq!(neutral.summary(), None);
    }

    #[test]
    fn the_table_is_read_without_failing_and_sanitised_to_one_entry_per_place() {
        #[derive(Deserialize)]
        struct File {
            #[serde(deserialize_with = "read", default)]
            output_calibrations: Vec<OutputCalibration>,
        }
        let file: File = toml::from_str("output_calibrations = 3").unwrap();
        assert!(file.output_calibrations.is_empty());
        let file: File = toml::from_str(
            "output_calibrations = [1, { device = \"a\" }, { device = \"a\" }, { device = \"a\", port = \"p\" }, { name = \"x\" }]",
        )
        .unwrap();
        let mut table = file.output_calibrations;
        assert_eq!(table.len(), 4);
        sanitise(&mut table);
        assert_eq!(table.len(), 2);
        assert!(find(&table, "a", "p").is_some());

        let mut many: Vec<_> = (0..70)
            .map(|index| OutputCalibration::new(&format!("d{index}"), ""))
            .collect();
        sanitise(&mut many);
        assert_eq!(many.len(), MOST_ENTRIES);
        assert_eq!(spec_for(&many, "nowhere", ""), CalibrationSpec::default());
    }

    const K3_K5: &str = r#"
device = "d"
timing_on = true
delays_ms = { FL = 1.25, FR = 3.0 }
room_on = true
room_cuts = ["PK 63 -4.5 5.2", "PK 122 -3.0 6.0"]
"#;

    #[test]
    fn a_room_cut_reads_back_and_refuses_boost_or_out_of_range_values() {
        let cut = RoomCut::parse("PK 63 -4.5 5.2").unwrap();
        assert_eq!(
            cut,
            RoomCut {
                fc: 63.0,
                gain_db: -4.5,
                q: 5.2
            }
        );
        assert_eq!(cut.text(), "PK 63 -4.5 5.2");
        assert_eq!(RoomCut::parse(&cut.text()), Some(cut));
        assert!(
            RoomCut::parse("pk 30 -12 8").is_some(),
            "boundaries and any case"
        );
        assert!(RoomCut::parse("PK 300 -0.0 0.5").is_some());
        for bad in [
            "PK 20 -4 4",
            "PK 310 -4 4",
            "PK 63 1 4",
            "PK 63 -13 4",
            "PK 63 -4 0.4",
            "PK 63 -4 8.1",
            "LS 63 -4 4",
            "PK 63 -4",
            "PK 63 -4 4 1",
            "PK nan -4 4",
            "",
        ] {
            assert_eq!(RoomCut::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn delays_and_room_read_write_play_and_summarise() {
        let read = entry(K3_K5);
        assert!(read.extra.is_empty(), "{:?}", read.extra);
        let written = toml::to_string(&read).unwrap();
        assert_eq!(entry(&written), read);
        let spec = read.spec();
        let timing = spec.timing.unwrap();
        assert_eq!(timing.delays_ms[Position::FrontLeft.index()], 1.25);
        assert_eq!(timing.delays_ms[Position::FrontRight.index()], 3.0);
        assert_eq!(timing.delays_ms[Position::RearLeft.index()], 0.0);
        let room = spec.room.unwrap();
        assert_eq!(room.cuts().len(), 2);
        assert_eq!(
            room.cuts()[0],
            RoomCut {
                fc: 63.0,
                gain_db: -4.5,
                q: 5.2
            }
        );
        assert_eq!(
            read.summary().as_deref(),
            Some("delay 2 channels, room 2 cuts")
        );
        // Not empty: an entry of only delays or cuts is kept.
        assert!(!entry("device = \"d\"\ntiming_on = true\ndelays_ms = { FL = 1.0 }").is_empty());
        assert!(!entry("device = \"d\"\nroom_on = true\nroom_cuts = [\"PK 63 -4 4\"]").is_empty());
    }

    #[test]
    fn delay_and_room_fields_round_trip_with_later_keys() {
        let read = entry(&format!("{K3_K5}distance_m = {{ FL = 1.2, FR = 2.4 }}\n"));
        assert!(read.extra.contains_key("distance_m"), "{:?}", read.extra);
        assert!(read.spec().timing.is_some() && read.spec().room.is_some());
        let written = toml::to_string(&read).unwrap();
        assert!(written.contains("distance_m"), "{written}");
        assert_eq!(entry(&written), read);
        assert_eq!(
            read.summary().as_deref(),
            Some("delay 2 channels, room 2 cuts")
        );
    }

    #[test]
    fn equal_delays_are_stored_but_summary_counts_only_stored_positions_above_the_minimum() {
        // On a stereo layout the lane normalises two equal delays to none; the entry keeps them
        // and summary() (which has no layout) still counts both stored positions above the zero
        // positions of other channels.
        let equal = entry("device = \"d\"\ntiming_on = true\ndelays_ms = { FL = 2.0, FR = 2.0 }");
        let timing = equal.spec().timing.expect("stored as non-zero");
        assert_eq!(timing.delays_ms[Position::FrontLeft.index()], 2.0);
        assert_eq!(equal.summary().as_deref(), Some("delay 2 channels"));
        // The same delay on every one of the thirteen positions has nothing above the minimum.
        let names = [
            "MONO", "FL", "FR", "FC", "LFE", "SL", "SR", "RL", "RR", "RC", "FLC", "FRC", "TC",
        ];
        let all = names
            .iter()
            .map(|name| format!("{name} = 2.0"))
            .collect::<Vec<_>>()
            .join(", ");
        let same = entry(&format!(
            "device = \"d\"\ntiming_on = true\ndelays_ms = {{ {all} }}\n"
        ));
        assert_eq!(same.summary(), None);
    }

    #[test]
    fn delays_or_cuts_that_change_nothing_or_are_switched_off_play_nothing() {
        let off = entry(&K3_K5.replace("timing_on = true", "timing_on = false"));
        assert!(off.spec().timing.is_none());
        assert!(off.spec().room.is_some());
        let off = entry(&K3_K5.replace("room_on = true", "room_on = false"));
        assert!(off.spec().room.is_none());
        assert!(off.spec().timing.is_some());
        // Zero delays do nothing; the engine normalises the same delay on every channel of a
        // layout to none (tested where the layout is known).
        let zero = entry("device = \"d\"\ntiming_on = true\ndelays_ms = { FL = 0.0, FR = 0.0 }");
        assert!(zero.spec().timing.is_none());
        assert_eq!(zero.summary(), None);
        // Zero-gain cuts and an empty list play nothing.
        let zero = entry("device = \"d\"\nroom_on = true\nroom_cuts = [\"PK 63 0 4\"]");
        assert!(zero.spec().room.is_none());
        let empty = entry("device = \"d\"\nroom_on = true\nroom_cuts = []");
        assert!(empty.spec().room.is_none());
    }

    #[test]
    fn wrong_types_and_out_of_range_values_switch_only_their_part_off() {
        // A key of the wrong type stays in extra and switches its part off, nothing else.
        let both = format!("{FULL}{}", K3_K5.replace("device = \"d\"\n", ""));
        let damaged = entry(&both.replace("delays_ms = { FL = 1.25, FR = 3.0 }", "delays_ms = 5"));
        assert!(damaged.extra.contains_key("delays_ms"), "wrong type kept");
        assert!(damaged.timing_spec().is_err());
        assert!(damaged.spec().timing.is_none());
        assert!(damaged.spec().room.is_some(), "room still plays");
        assert!(damaged.spec().speakers.is_some(), "speakers still play");
        assert!(damaged.spec().profile.is_some(), "profile still plays");
        let written = toml::to_string(&damaged).unwrap();
        assert!(written.contains("delays_ms = 5"), "{written}");

        let damaged = entry(&K3_K5.replace(
            "room_cuts = [\"PK 63 -4.5 5.2\", \"PK 122 -3.0 6.0\"]",
            "room_cuts = 7",
        ));
        assert!(damaged.room_spec().is_err());
        assert!(damaged.spec().room.is_none());
        assert!(damaged.spec().timing.is_some());

        // Out of range, unknown position, bad cut, a boost, too many cuts: refused, never clamped.
        for text in [
            K3_K5.replace("FR = 3.0", "FR = 20.5"),
            K3_K5.replace("FR = 3.0", "XX = 3.0"),
        ] {
            let bad = entry(&text);
            assert!(bad.timing_spec().is_err(), "{text}");
            assert!(bad.spec().timing.is_none(), "{text}");
            assert!(bad.spec().room.is_some(), "room independent");
        }
        for text in [
            K3_K5.replace("PK 122 -3.0 6.0", "PK 122 2.0 6.0"),
            K3_K5.replace("PK 122 -3.0 6.0", "PK 20 -3.0 6.0"),
            K3_K5.replace("PK 122 -3.0 6.0", "LS 122 -3.0 6.0"),
            K3_K5.replace(
                "\"PK 122 -3.0 6.0\"",
                "\"PK 63 -1 4\", \"PK 70 -1 4\", \"PK 80 -1 4\", \"PK 90 -1 4\", \"PK 100 -1 4\", \"PK 110 -1 4\"",
            ),
        ] {
            let bad = entry(&text);
            assert!(bad.room_spec().is_err(), "{text}");
            assert!(bad.spec().room.is_none(), "{text}");
            assert!(bad.spec().timing.is_some(), "timing independent");
        }
        // A key left in extra by an older reader does not play.
        let extra = entry("device = \"d\"\ntiming_on = true\n");
        assert!(extra.spec().timing.is_none());
    }

    #[test]
    fn trims_use_the_quietest_channel_caps_and_twenty_milliseconds() {
        let readings = [
            TimingReading {
                position: Position::FrontLeft,
                level_db: 0.0,
                delay_ms: 0.0,
                snr_db: 40.0,
            },
            TimingReading {
                position: Position::FrontRight,
                level_db: -9.0,
                delay_ms: 26.0,
                snr_db: 40.0,
            },
            TimingReading {
                position: Position::RearLeft,
                level_db: -15.0,
                delay_ms: 4.5,
                snr_db: 40.0,
            },
            TimingReading {
                position: Position::SideLeft,
                level_db: -5.0,
                delay_ms: 6.0,
                snr_db: 40.0,
            },
        ];
        // Quietest is RL at −15: FL needs −15 → capped at the front −6; FR needs −6 within its cap.
        assert_eq!(
            level_trim(&readings, Position::FrontLeft),
            Some((-6.0, true))
        );
        assert_eq!(
            level_trim(&readings, Position::FrontRight),
            Some((-6.0, false))
        );
        assert_eq!(
            level_trim(&readings, Position::RearLeft),
            Some((0.0, false))
        );
        // FR arrives latest (26 ms) and needs no delay. The nearer channels are delayed to meet
        // it: SL needs exactly 20 ms (not capped), FL 26 ms and RL 21.5 ms are clamped to 20 ms
        // and marked. A positive reading is a later arrival, never a delay to apply.
        assert_eq!(
            delay_trim(&readings, Position::FrontRight),
            Some((0.0, false))
        );
        assert_eq!(
            delay_trim(&readings, Position::SideLeft),
            Some((20.0, false))
        );
        assert_eq!(
            delay_trim(&readings, Position::FrontLeft),
            Some((20.0, true))
        );
        assert_eq!(
            delay_trim(&readings, Position::RearLeft),
            Some((20.0, true))
        );
        assert_eq!(level_trim(&readings, Position::Lfe), None);
        // Negative arrivals (earlier than the reference) still meet the latest arrival.
        let earlier = [
            TimingReading {
                position: Position::FrontLeft,
                level_db: 0.0,
                delay_ms: 0.0,
                snr_db: 40.0,
            },
            TimingReading {
                position: Position::FrontRight,
                level_db: 0.0,
                delay_ms: -1.25,
                snr_db: 40.0,
            },
        ];
        assert_eq!(
            delay_trim(&earlier, Position::FrontLeft),
            Some((0.0, false))
        );
        assert_eq!(
            delay_trim(&earlier, Position::FrontRight),
            Some((1.25, false))
        );
        // A single reading (a lone measured channel) needs no delay.
        let single = [TimingReading {
            position: Position::FrontRight,
            level_db: 0.0,
            delay_ms: 0.0,
            snr_db: 40.0,
        }];
        assert_eq!(
            delay_trim(&single, Position::FrontRight),
            Some((0.0, false))
        );
    }

    #[test]
    fn measurement_availability_is_the_shared_pure_policy_and_names_the_first_refusal() {
        let mic = |bluetooth: bool, built_in: bool, virtual_node: bool, echo_cancel: bool, raw| {
            Some(MeasureMicFacts {
                bluetooth,
                built_in,
                virtual_node,
                echo_cancel,
                raw_supported: raw,
            })
        };
        let ready = MeasureAvailability {
            separate_speakers: true,
            sound_mode_supported: true,
            mic: mic(false, false, false, false, Some(true)),
            ..MeasureAvailability::default()
        };
        assert_eq!(measure_availability(&ready), None);
        assert_eq!(
            measure_availability(&MeasureAvailability {
                sound_mode_supported: false,
                ..ready.clone()
            }),
            Some(MeasureRefusal::SoundModeUnsupported)
        );
        assert_eq!(
            measure_availability(&MeasureAvailability {
                effect_outdated: true,
                ..ready.clone()
            }),
            Some(MeasureRefusal::EffectOutdated)
        );
        assert_eq!(MeasureRefusal::EffectOutdated.code(), "effect_outdated");
        assert_eq!(
            measure_availability(&MeasureAvailability {
                separate_speakers: false,
                ..ready.clone()
            }),
            Some(MeasureRefusal::NotSeparateSpeakers)
        );
        assert_eq!(
            measure_availability(&MeasureAvailability {
                output_busy: true,
                ..ready.clone()
            }),
            Some(MeasureRefusal::OutputBusy)
        );
        assert_eq!(
            measure_availability(&MeasureAvailability {
                muted: true,
                ..ready.clone()
            }),
            Some(MeasureRefusal::OutputMuted)
        );
        assert_eq!(
            measure_availability(&MeasureAvailability {
                processed_by: Some("Realtek Audio Console".to_owned()),
                ..ready.clone()
            }),
            Some(MeasureRefusal::DeviceEffectActive(
                "Realtek Audio Console".to_owned()
            ))
        );
        assert_eq!(
            measure_availability(&MeasureAvailability {
                leveller: true,
                ..ready.clone()
            }),
            Some(MeasureRefusal::DeviceEffectActive(String::new()))
        );
        assert_eq!(
            measure_availability(&MeasureAvailability {
                mic: None,
                ..ready.clone()
            }),
            Some(MeasureRefusal::NoCapture)
        );
        assert_eq!(
            measure_availability(&MeasureAvailability {
                mic: mic(false, false, true, false, Some(true)),
                ..ready.clone()
            }),
            Some(MeasureRefusal::NoCapture)
        );
        assert_eq!(
            measure_availability(&MeasureAvailability {
                mic: mic(false, false, false, true, Some(true)),
                ..ready.clone()
            }),
            Some(MeasureRefusal::NoCapture)
        );
        assert_eq!(
            measure_availability(&MeasureAvailability {
                mic: mic(true, false, false, false, Some(true)),
                ..ready.clone()
            }),
            Some(MeasureRefusal::BluetoothMic)
        );
        let built_in = MeasureAvailability {
            mic: mic(false, true, false, false, Some(true)),
            ..ready.clone()
        };
        assert_eq!(measure_availability(&built_in), None);
        assert_eq!(
            measure_availability(&MeasureAvailability {
                built_in_speakers: true,
                ..built_in
            }),
            Some(MeasureRefusal::BuiltInMicForBuiltInSpeakers)
        );
        assert_eq!(
            measure_availability(&MeasureAvailability {
                mic: mic(false, false, false, false, Some(false)),
                ..ready.clone()
            }),
            Some(MeasureRefusal::MicNotRaw)
        );
        // Unknown RAW support (Linux, or Windows property unread) passes this stage; the engine
        // refuses when it cannot actually open RAW.
        assert_eq!(
            measure_availability(&MeasureAvailability {
                mic: mic(false, false, false, false, None),
                ..ready
            }),
            None
        );
    }
}
