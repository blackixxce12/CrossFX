//! Output calibration (AGENTS.md 3.13): what CrossFX keeps for each real output device, and what
//! of it the music lane plays.
//!
//! Two parts, each switched on its own, for one device and port:
//!
//! * **The headphone profile**: up to [`MOST_FILTERS`] peak and shelf filters and a preamp, read
//!   from a file the user chose (AutoEq's "EqualizerAPO ParametricEq"). Played first inside the
//!   music chain, in front of the presets (`crossfx_dsp::correction`).
//! * **The speakers**: the front pair swapped, a channel's polarity inverted, a channel turned down.
//!   Played last, behind the volume (`crossfx_dsp::speakers`).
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

/// How far the front pair may be turned down, in dB (design §3.3). Cuts only.
pub const FRONT_LEVEL_DB: std::ops::RangeInclusive<f32> = -6.0..=0.0;
/// How far any other channel may be turned down, in dB.
pub const OTHER_LEVEL_DB: std::ops::RangeInclusive<f32> = -12.0..=0.0;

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

    /// Read the settings' form, `"PK 125 -2.7 0.55"`: kind, Fc, gain, Q, separated by blanks.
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

/// What the output lane plays for the device it is on (design §3.7): written by the engine's
/// control side, read once a block by the lane. The default plays nothing and, with nothing to
/// fade out of, touches no sample.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct CalibrationSpec {
    /// The profile, when one is switched on and usable.
    pub profile: Option<ProfileSpec>,
    /// The speakers part, when it is switched on, usable and changes something.
    pub speakers: Option<SpeakerSpec>,
    /// "Hold to compare": the profile rests, level-matched, without its filters.
    pub compare: bool,
    /// The calibration window previews this: a speaker's level may rise in a 20 ms glide rather
    /// than at most 3 dB a second.
    pub preview: bool,
}

/// What of the calibration the output lane plays, as the engine reports it in its status
/// (`AudioStatus::calibration`), for `--status` (design §5.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Playing {
    /// The entry's place in the table the engine was last given; `None` for no entry, and while
    /// the calibration window previews one.
    pub entry: Option<u16>,
    /// A profile is switched on and usable.
    pub profile: bool,
    /// The speakers part is switched on, usable and changes something.
    pub speakers: bool,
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
/// profile = "Sennheiser HD 600"
/// profile_on = true
/// preamp_db = -6.3
/// filters = ["LSC 105 6.5 0.7", "PK 125 -2.7 0.55"]
/// speakers_on = true
/// swap_front = false
/// invert = ["FR"]
/// levels_db = { FL = -1.5 }
/// ```
///
/// Read without ever failing (see the module documentation); a key of the wrong type, and every
/// key this version does not know, stays in [`Self::extra`] and is written back as it was read.
#[derive(Clone, Debug, PartialEq, Default, Serialize)]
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
    /// Every key this version does not know or could not read, kept and written back (later
    /// versions' distances, design §5.5, among them).
    #[serde(flatten)]
    pub extra: toml::Table,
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
            && !self.swap_front
            && self.invert.is_empty()
            && self.levels_db.is_empty()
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

    /// What the lane plays for this entry: each part when it is on and usable, nothing of a
    /// damaged part.
    #[must_use]
    pub fn spec(&self) -> CalibrationSpec {
        CalibrationSpec {
            profile: self.profile_spec().ok().flatten(),
            speakers: self.speaker_spec().ok().flatten(),
            compare: false,
            preview: false,
        }
    }

    /// One line for `--status`, or `None` when nothing plays: the profile's name and whether the
    /// channels were checked (design §5.6).
    #[must_use]
    pub fn summary(&self) -> Option<String> {
        let spec = self.spec();
        let profile = spec.profile.map(|_| {
            if self.profile.is_empty() {
                "headphone profile".to_owned()
            } else {
                self.profile.clone()
            }
        });
        let speakers = spec.speakers.map(|_| "channels checked".to_owned());
        match (profile, speakers) {
            (None, None) => None,
            (Some(one), None) | (None, Some(one)) => Some(one),
            (Some(profile), Some(speakers)) => Some(format!("{profile}, {speakers}")),
        }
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
/// without a device; log every damaged part once. For `Settings::sanitise`.
pub fn sanitise(table: &mut Vec<OutputCalibration>) {
    let mut kept: Vec<OutputCalibration> = Vec::with_capacity(table.len().min(MOST_ENTRIES));
    for entry in std::mem::take(table) {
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

/// Why the engine would not play a request ([`crate::messages::AudioToUi::ProbeRefused`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeRefusal {
    /// The output lane is not on the device and port the request names, or on none.
    Elsewhere,
    /// Linux: the real device's own volume stands above 100 %, which would raise the test sound
    /// past its cap (design §4.1).
    AboveFull,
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
profile = "Sennheiser HD 600"
profile_on = true
preamp_db = -6.3
filters = ["LSC 105 6.5 0.7", "PK 125 -2.7 0.55"]
speakers_on = true
swap_front = false
invert = ["FR"]
levels_db = { FL = -1.5 }
"#;

    #[test]
    fn a_filter_reads_back_to_the_same_values_and_refuses_anything_out_of_range() {
        let filter = ProfileFilter::parse("PK 125 -2.7 0.55").unwrap();
        assert_eq!(filter.kind, FilterKind::Peak);
        assert_eq!(ProfileFilter::parse(&filter.text()), Some(filter));
        assert_eq!(filter.text(), "PK 125 -2.7 0.55");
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
        assert_eq!(profile.preamp_db, -6.3);
        let speakers = spec.speakers.unwrap();
        assert!(speakers.invert[Position::FrontRight.index()]);
        assert_eq!(speakers.levels_db[Position::FrontLeft.index()], -1.5);
        assert_eq!(
            entry.summary().as_deref(),
            Some("Sennheiser HD 600, channels checked")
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
    fn an_empty_entry_writes_only_its_device() {
        let written = toml::to_string(&OutputCalibration::new("dev", "")).unwrap();
        assert_eq!(written.trim(), "device = \"dev\"");
    }

    #[test]
    fn a_key_of_the_wrong_type_is_kept_and_switches_its_part_off_and_only_it() {
        let damaged = entry(&FULL.replace(
            "filters = [\"LSC 105 6.5 0.7\", \"PK 125 -2.7 0.55\"]",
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

    #[test]
    fn one_bad_filter_or_level_switches_the_whole_part_off() {
        let bad_filter = entry(&FULL.replace("PK 125 -2.7 0.55", "PK 125 -2.7 BW"));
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
        let many = entry(&FULL.replace(
            "filters = [\"LSC 105 6.5 0.7\", \"PK 125 -2.7 0.55\"]",
            &many,
        ));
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
}
