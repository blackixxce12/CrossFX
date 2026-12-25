//! The Hall reverb of the Slowed + Reverb speed mode: what its strength means, and the developer's
//! tuning knob.
//!
//! One copy of the mapping for everything that needs it, which is why it lives here and not in
//! the DSP crate:
//!
//! - the stage itself (`crossfx_dsp::effects::hall::Hall`), which turns a strength into a wet
//!   gain and a tank decay;
//!
//! and, once the later packages of item 3.10 land (they do not exist yet on this branch), the
//! contract they are to meet:
//!
//! - the setting (`ReverbStrength` in `speed.rs`, WP1) is to take its `wet_db` and `decay` from
//!   these functions rather than keep a copy;
//! - the loopback server's `/v1/state` `reverb` object (WP2) is to hand the browser script the
//!   same effective values ([`HallTuning::settings`]), so that one setting and one tuning drive
//!   both the Hall and the in-page reverb.
//!
//! # The mapping
//!
//! The strength `s` runs from [`STRENGTH_MIN`] to [`STRENGTH_MAX`] per cent, [`STRENGTH_DEFAULT`]
//! by default:
//!
//! - wet level `−4 + 0.075 · (s − 50)` dB: the wet's RMS on pink noise relative to the dry (which
//!   plays at −1 dB while the reverb is engaged), so −7 dB at 10 %, −4 dB at 50 %, −0.25 dB at
//!   100 %;
//! - tank decay `0.60 + 0.0016 · (s − 50)`: 0.536, 0.60 and 0.68, an RT60 of about 2.2, 2.65 and
//!   3.45 s ([`rt60_from_decay`]) — the design's 2.2, 2.7 and 3.5 s.
//!
//! The design (item 3.10, §3.1) wrote the decay as `0.52 + 0.0016 · (s − 50)`, from a research
//! bench whose input filter let through only a few hertz of the impulse. At those frequencies the
//! tank's all-passes delay the most, so the bench's tail rang longer than it does anywhere a
//! listener hears it: measured on the stage itself, in the 500 Hz and 1 kHz octaves, a decay of
//! 0.52 rings for 2.1 s, not 2.7. The slope is the design's; the centre, the clamps and the tuning
//! range are moved up by 0.08, so the strength gives the RT60s the design asks for.
//!
//! Since 1.3.0 the decay is a name for a length: the stage takes the RT60 that
//! [`rt60_from_decay`] gives it and sets its tank for that, as it does for every reverb type, so
//! the lengths above stay what they are however the tank is built.
//!
//! Pre-delay, high-pass and damping do not depend on the strength.
//!
//! # Tuning without a rebuild
//!
//! `CROSSFX_HALL_TUNE`, read once per process ([`HallTuning::from_env`]), for the owner's
//! listening session: for example `pre_ms=22,hp_hz=160,damp_hz=7000,decay=0.63,wet_db=-3`.
//! Unknown keys are ignored, each value is clamped to its tuning range, and a variable that does
//! not parse is ignored as a whole. `decay` and `wet_db` set the *centre*, the 50 % point; the
//! strength then moves around it with the slopes above, clamped to [`DECAY_MIN`]–[`DECAY_MAX`] and
//! [`WET_DB_MIN`]–[`WET_DB_MAX`]. It is a developer knob, not a user setting.

use std::ops::RangeInclusive;
use std::sync::OnceLock;

/// The weakest strength, per cent. At 0 % the mode would just be Slowed.
pub const STRENGTH_MIN: u8 = 10;
/// The strongest strength, per cent: the wet just under the dry.
pub const STRENGTH_MAX: u8 = 100;
/// The default strength, per cent.
pub const STRENGTH_DEFAULT: u8 = 50;

/// The wet level at the default strength, dB relative to the dry, before any tuning.
pub const CENTRE_WET_DB: f32 = -4.0;
/// How far one per cent of strength moves the wet level, dB.
pub const WET_DB_PER_PERCENT: f32 = 0.075;
/// The decay at the default strength, before any tuning: the name of an RT60 of about 2.65 s
/// ([`rt60_from_decay`]), not a coefficient of the tank since 1.3.0.
pub const CENTRE_DECAY: f32 = 0.60;
/// How far one per cent of strength moves the decay.
pub const DECAY_PER_PERCENT: f32 = 0.0016;

/// The lowest decay the strength and the tuning can reach together (RT60 ≈ 2.15 s).
pub const DECAY_MIN: f32 = 0.53;
/// The highest decay the strength and the tuning can reach together (RT60 ≈ 3.7 s).
pub const DECAY_MAX: f32 = 0.70;
/// The lowest wet level the strength and the tuning can reach together, dB.
pub const WET_DB_MIN: f32 = -12.0;
/// The highest wet level the strength and the tuning can reach together, dB: level with the dry.
/// The look-ahead limiter after the stage holds the sum.
pub const WET_DB_MAX: f32 = 0.0;

/// The wet path's pre-delay, ms. The dry path is never delayed.
pub const PRE_DELAY_MS: f32 = 25.0;
/// The corner of the second-order Butterworth high-pass on the reverb's input, Hz.
pub const HIGH_PASS_HZ: f32 = 180.0;
/// The corner of the in-tank damping low-pass, Hz: the one-pole whose coefficient is exactly 0.3
/// at 48 kHz (`exp(−2π · f / fs)`), the value of the research's bench.
pub const DAMPING_HZ: f32 = 9_197.6;

/// The tuning range of the pre-delay, ms.
pub const PRE_DELAY_MS_RANGE: RangeInclusive<f32> = 20.0..=30.0;
/// The tuning range of the high-pass corner, Hz.
pub const HIGH_PASS_HZ_RANGE: RangeInclusive<f32> = 150.0..=200.0;
/// The tuning range of the damping corner, Hz. The design's range is 5–9 kHz; its top is raised
/// to 9.2 kHz so that the default corner can be asked for too.
pub const DAMPING_HZ_RANGE: RangeInclusive<f32> = 5_000.0..=9_200.0;
/// The tuning range of the centre decay.
pub const CENTRE_DECAY_RANGE: RangeInclusive<f32> = 0.56..=0.66;
/// The tuning range of the centre wet level, dB.
pub const CENTRE_WET_DB_RANGE: RangeInclusive<f32> = -6.0..=-2.0;

/// The name of the tuning variable.
pub const TUNE_VARIABLE: &str = "CROSSFX_HALL_TUNE";

/// A strength forced into [`STRENGTH_MIN`]..=[`STRENGTH_MAX`].
#[must_use]
pub const fn clamp_strength(strength: u8) -> u8 {
    if strength < STRENGTH_MIN {
        STRENGTH_MIN
    } else if strength > STRENGTH_MAX {
        STRENGTH_MAX
    } else {
        strength
    }
}

/// The wet level for `strength`, dB relative to the dry, without tuning: −7 at 10 %, −4 at 50 %,
/// −0.25 at 100 %.
#[must_use]
pub fn wet_db(strength: u8) -> f32 {
    HallTuning::DEFAULT.wet_db(strength)
}

/// The decay for `strength`, without tuning: 0.536 at 10 %, 0.60 at 50 %, 0.68 at 100 %.
#[must_use]
pub fn decay(strength: u8) -> f32 {
    HallTuning::DEFAULT.decay(strength)
}

/// The RT60 a Hall decay stands for, seconds: linear between the measured points 0.53 → 2.15 s,
/// 0.57 → 2.41 s, 0.60 → 2.64 s, 0.65 → 3.09 s and 0.70 → 3.70 s, so 0.536 → 2.19 s and
/// 0.68 → 3.46 s. Outside 0.53–0.70 the end segments carry on; every decay the Hall can play lies
/// inside.
///
/// Each point is the mean of the T30 RT60s of the 500 Hz and 1 kHz octaves (the usual "RT60, mid")
/// of the 1.1 stage's impulse response at 48 kHz with the default tuning. Since 1.3.0 the stage
/// sets its tank for the RT60 this gives, and its tests hold what it plays to the same points.
/// The broadband figure is about 10 % shorter, since the damping shortens the highs. The design's
/// points (0.40 → 1.8 s up to 0.70 → 5.4 s) came from a bench that heard only a few hertz of the
/// impulse, and are not what the stage plays (see the module documentation).
///
/// The Hall sets its tank for it, and the server hands it to the in-page reverb as `rt60_s`, so
/// that both ring for as long.
#[must_use]
pub fn rt60_from_decay(decay: f64) -> f64 {
    const POINTS: [(f64, f64); 5] = [
        (0.53, 2.15),
        (0.57, 2.41),
        (0.60, 2.64),
        (0.65, 3.09),
        (0.70, 3.70),
    ];
    let mut segment = 0;
    while segment + 2 < POINTS.len() && decay > POINTS[segment + 1].0 {
        segment += 1;
    }
    let (x0, y0) = POINTS[segment];
    let (x1, y1) = POINTS[segment + 1];
    y0 + (decay - x0) * (y1 - y0) / (x1 - x0)
}

/// What the Hall plays at one strength: the tuned constants and the two values the strength sets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HallSettings {
    /// Pre-delay of the wet path, ms.
    pub pre_ms: f32,
    /// High-pass corner on the reverb's input, Hz.
    pub hp_hz: f32,
    /// In-tank damping corner, Hz.
    pub damp_hz: f32,
    /// The decay: the name of the RT60 below.
    pub decay: f32,
    /// The wet level, dB relative to the dry.
    pub wet_db: f32,
    /// The RT60 that decay gives, seconds ([`rt60_from_decay`]).
    pub rt60_s: f32,
}

/// The values `CROSSFX_HALL_TUNE` can move: the constants, and the 50 % point of the two the
/// strength sets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HallTuning {
    /// Pre-delay, ms, within [`PRE_DELAY_MS_RANGE`].
    pub pre_ms: f32,
    /// High-pass corner, Hz, within [`HIGH_PASS_HZ_RANGE`].
    pub hp_hz: f32,
    /// Damping corner, Hz, within [`DAMPING_HZ_RANGE`].
    pub damp_hz: f32,
    /// The decay at 50 %, within [`CENTRE_DECAY_RANGE`].
    pub decay: f32,
    /// The wet level at 50 %, dB, within [`CENTRE_WET_DB_RANGE`].
    pub wet_db: f32,
}

impl Default for HallTuning {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl HallTuning {
    /// The design's values: what plays without the variable.
    pub const DEFAULT: Self = Self {
        pre_ms: PRE_DELAY_MS,
        hp_hz: HIGH_PASS_HZ,
        damp_hz: DAMPING_HZ,
        decay: CENTRE_DECAY,
        wet_db: CENTRE_WET_DB,
    };

    /// Read a tuning string such as `pre_ms=22,hp_hz=160,damp_hz=7000,decay=0.63,wet_db=-3`.
    ///
    /// Entries are separated by commas, spaces around keys and values are ignored, and an empty
    /// entry is skipped. Unknown keys are ignored; a known key's value is clamped to its range, and
    /// the last of a repeated key wins. `None`, so that nothing is tuned, when an entry has no `=`,
    /// a known key's value is not a finite number, or no known key is named at all.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let mut tuning = Self::DEFAULT;
        let mut known = false;
        for entry in text.split(',') {
            let entry = entry.trim();
            if entry.is_empty() {
                continue;
            }
            let (key, value) = entry.split_once('=')?;
            let (slot, range) = match key.trim() {
                "pre_ms" => (&mut tuning.pre_ms, PRE_DELAY_MS_RANGE),
                "hp_hz" => (&mut tuning.hp_hz, HIGH_PASS_HZ_RANGE),
                "damp_hz" => (&mut tuning.damp_hz, DAMPING_HZ_RANGE),
                "decay" => (&mut tuning.decay, CENTRE_DECAY_RANGE),
                "wet_db" => (&mut tuning.wet_db, CENTRE_WET_DB_RANGE),
                _ => continue,
            };
            let value: f32 = value.trim().parse().ok()?;
            if !value.is_finite() {
                return None;
            }
            *slot = value.clamp(*range.start(), *range.end());
            known = true;
        }
        known.then_some(tuning)
    }

    /// The tuning `CROSSFX_HALL_TUNE` asks for, read once per process and kept: `None` while the
    /// variable is unset, not Unicode, or does not parse ([`Self::parse`]). The contract for the
    /// status of WP2/WP5, which does not show it yet: `"reverb_tune": "env"` exactly while this is
    /// `Some`.
    #[must_use]
    pub fn from_env() -> Option<Self> {
        static TUNING: OnceLock<Option<HallTuning>> = OnceLock::new();
        *TUNING.get_or_init(|| {
            std::env::var(TUNE_VARIABLE)
                .ok()
                .and_then(|text| Self::parse(&text))
        })
    }

    /// What plays: the variable's tuning, or [`Self::DEFAULT`].
    #[must_use]
    pub fn current() -> Self {
        Self::from_env().unwrap_or(Self::DEFAULT)
    }

    /// The wet level at `strength` (clamped to 10–100 %), dB: the centre moved by
    /// [`WET_DB_PER_PERCENT`] per per cent, clamped to [`WET_DB_MIN`]–[`WET_DB_MAX`].
    #[must_use]
    pub fn wet_db(&self, strength: u8) -> f32 {
        let offset = f32::from(clamp_strength(strength)) - f32::from(STRENGTH_DEFAULT);
        (self.wet_db + WET_DB_PER_PERCENT * offset).clamp(WET_DB_MIN, WET_DB_MAX)
    }

    /// The decay at `strength` (clamped to 10–100 %): the centre moved by [`DECAY_PER_PERCENT`]
    /// per per cent, clamped to [`DECAY_MIN`]–[`DECAY_MAX`].
    #[must_use]
    pub fn decay(&self, strength: u8) -> f32 {
        let offset = f32::from(clamp_strength(strength)) - f32::from(STRENGTH_DEFAULT);
        (self.decay + DECAY_PER_PERCENT * offset).clamp(DECAY_MIN, DECAY_MAX)
    }

    /// Everything the Hall plays at `strength`, as the server hands it to the in-page reverb.
    #[must_use]
    pub fn settings(&self, strength: u8) -> HallSettings {
        let decay = self.decay(strength);
        HallSettings {
            pre_ms: self.pre_ms,
            hp_hz: self.hp_hz,
            damp_hz: self.damp_hz,
            decay,
            wet_db: self.wet_db(strength),
            rt60_s: rt60_from_decay(f64::from(decay)) as f32,
        }
    }
}

// -------------------------------------------------------------------------------------------------
// The five reverb types of Slowed + Reverb and their seven sliders
// -------------------------------------------------------------------------------------------------

/// The five reverb types offered in Slowed + Reverb, in the order the settings list them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ReverbAlgorithm {
    /// A small, tight room: short tail, early reflections.
    Room,
    /// The default: a hall with the lengths and levels of 1.1's.
    #[default]
    Hall,
    /// A bright, dense studio plate.
    Plate,
    /// A soft, wide wash with gentle highs.
    Ambient,
    /// A very large, long-tailed space.
    Cathedral,
}

impl ReverbAlgorithm {
    /// All five types in display order.
    pub const ALL: [Self; 5] = [
        Self::Room,
        Self::Hall,
        Self::Plate,
        Self::Ambient,
        Self::Cathedral,
    ];

    /// The canonical key in the settings, the browser API and the APO blob.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Room => "room",
            Self::Hall => "hall",
            Self::Plate => "plate",
            Self::Ambient => "ambient",
            Self::Cathedral => "cathedral",
        }
    }

    /// The English label, the key of the translation tables.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Room => "Room",
            Self::Hall => "Hall",
            Self::Plate => "Plate",
            Self::Ambient => "Ambient",
            Self::Cathedral => "Cathedral",
        }
    }

    /// Compact discriminant for the APO wire extension.
    #[must_use]
    pub const fn to_u8(self) -> u8 {
        match self {
            Self::Room => 0,
            Self::Hall => 1,
            Self::Plate => 2,
            Self::Ambient => 3,
            Self::Cathedral => 4,
        }
    }

    /// Decode a discriminant; an unknown value falls back to the default Hall.
    #[must_use]
    pub const fn from_u8(raw: u8) -> Self {
        match raw {
            0 => Self::Room,
            2 => Self::Plate,
            3 => Self::Ambient,
            4 => Self::Cathedral,
            _ => Self::Hall,
        }
    }

    /// Parse a key or English label, case-insensitively, with blanks ignored.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let trimmed = text.trim();
        Self::ALL.into_iter().find(|alg| {
            trimmed.eq_ignore_ascii_case(alg.key()) || trimmed.eq_ignore_ascii_case(alg.label())
        })
    }
}

impl serde::Serialize for ReverbAlgorithm {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.key())
    }
}

/// Range of the decay (RT60) slider, seconds. The upper end keeps the worst-case default and a
/// dragged slider well below the 12–18 s ringing the 2026-12 review objected to.
pub const RT60_RANGE: RangeInclusive<f32> = 0.2..=6.0;
/// Range of the pre-delay slider, milliseconds.
pub const PRE_DELAY_RANGE_MS: RangeInclusive<f32> = 0.0..=200.0;
/// Range of the damping slider (in-tank low-pass), Hz.
pub const DAMPING_RANGE_HZ: RangeInclusive<f32> = 1_000.0..=16_000.0;
/// Range of the high-pass slider on the reverb's input, Hz.
pub const HIGH_PASS_RANGE_HZ: RangeInclusive<f32> = 20.0..=1_000.0;
/// Range of the low-pass slider on the reverb's wet output, Hz. At or above
/// [`LOW_PASS_OFF_HZ`] the filter is bypassed.
pub const LOW_PASS_RANGE_HZ: RangeInclusive<f32> = 2_000.0..=20_000.0;
/// The low-pass corner at which the wet low-pass is treated as off.
pub const LOW_PASS_OFF_HZ: f32 = 19_500.0;
/// Range of the stereo width slider: 0 is mono wet, 1 is natural, 2 is wide.
pub const STEREO_WIDTH_RANGE: RangeInclusive<f32> = 0.0..=2.0;

/// What the user chose for the reverb type and its acoustic sliders (`settings.toml`
/// `speed_reverb_config`). Default is Hall with the calibrated 1.1 values, so an old file and a
/// default Hall both play [`crate::messages::ModeReverb::Hall`].
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct ReverbConfig {
    /// The acoustic type.
    pub algorithm: ReverbAlgorithm,
    /// Decay time RT60, seconds.
    pub rt60_s: f32,
    /// Pre-delay of the wet path, milliseconds.
    pub pre_delay_ms: f32,
    /// In-tank damping low-pass corner, Hz.
    pub damping_hz: f32,
    /// High-pass corner on the reverb's input, Hz.
    pub hp_hz: f32,
    /// Low-pass corner on the wet output, Hz.
    pub lp_hz: f32,
    /// Stereo width multiplier.
    pub stereo_width: f32,
}

impl Default for ReverbConfig {
    fn default() -> Self {
        Self::for_algorithm(ReverbAlgorithm::Hall)
    }
}

impl ReverbConfig {
    /// That type's sensible defaults.
    #[must_use]
    pub const fn for_algorithm(algorithm: ReverbAlgorithm) -> Self {
        match algorithm {
            ReverbAlgorithm::Room => Self {
                algorithm,
                rt60_s: 0.7,
                pre_delay_ms: 8.0,
                damping_hz: 7_500.0,
                hp_hz: 200.0,
                lp_hz: 14_000.0,
                stereo_width: 0.9,
            },
            ReverbAlgorithm::Hall => Self {
                algorithm,
                rt60_s: 2.64,
                pre_delay_ms: PRE_DELAY_MS,
                damping_hz: DAMPING_HZ,
                hp_hz: HIGH_PASS_HZ,
                lp_hz: 20_000.0,
                stereo_width: 1.0,
            },
            ReverbAlgorithm::Plate => Self {
                algorithm,
                rt60_s: 1.8,
                pre_delay_ms: 5.0,
                damping_hz: 11_500.0,
                hp_hz: 250.0,
                lp_hz: 16_000.0,
                stereo_width: 1.15,
            },
            ReverbAlgorithm::Ambient => Self {
                algorithm,
                rt60_s: 3.2,
                pre_delay_ms: 45.0,
                damping_hz: 6_000.0,
                hp_hz: 140.0,
                lp_hz: 11_000.0,
                stereo_width: 1.35,
            },
            ReverbAlgorithm::Cathedral => Self {
                algorithm,
                rt60_s: 4.5,
                pre_delay_ms: 65.0,
                damping_hz: 5_200.0,
                hp_hz: 120.0,
                lp_hz: 10_500.0,
                stereo_width: 1.25,
            },
        }
    }

    /// Whether this is the default Hall, which plays the legacy calibrated path.
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    fn clamped_field(value: f32, range: RangeInclusive<f32>, fallback: f32) -> f32 {
        if value.is_finite() {
            value.clamp(*range.start(), *range.end())
        } else {
            fallback
        }
    }

    /// Clamp every acoustic field to its valid finite range; a non-finite field falls back to
    /// that type's default alone, never resetting the rest of the configuration.
    #[must_use]
    pub fn sanitised(self) -> Self {
        let base = Self::for_algorithm(self.algorithm);
        Self {
            algorithm: self.algorithm,
            rt60_s: Self::clamped_field(self.rt60_s, RT60_RANGE, base.rt60_s),
            pre_delay_ms: Self::clamped_field(
                self.pre_delay_ms,
                PRE_DELAY_RANGE_MS,
                base.pre_delay_ms,
            ),
            damping_hz: Self::clamped_field(self.damping_hz, DAMPING_RANGE_HZ, base.damping_hz),
            hp_hz: Self::clamped_field(self.hp_hz, HIGH_PASS_RANGE_HZ, base.hp_hz),
            lp_hz: Self::clamped_field(self.lp_hz, LOW_PASS_RANGE_HZ, base.lp_hz),
            stereo_width: Self::clamped_field(
                self.stereo_width,
                STEREO_WIDTH_RANGE,
                base.stereo_width,
            ),
        }
    }

    /// Read `speed_reverb_config` leniently from a `settings.toml` value: a bad type falls back
    /// to the default Hall, and a bad field falls back to that field's default for the chosen
    /// type alone. An unknown algorithm name is Hall; all other valid fields are kept.
    #[must_use]
    pub fn from_toml(value: &toml::Value) -> Self {
        let toml::Value::Table(table) = value else {
            log::warn!(
                "settings.toml: speed_reverb_config = {value} is not a table; using the default Hall"
            );
            return Self::default();
        };
        let algorithm = match table.get("algorithm") {
            None => ReverbAlgorithm::Hall,
            Some(toml::Value::String(text)) => ReverbAlgorithm::parse(text).unwrap_or_else(|| {
                log::warn!(
                    "settings.toml: speed_reverb_config.algorithm = {text:?} is not a reverb type; using hall"
                );
                ReverbAlgorithm::Hall
            }),
            Some(other) => {
                log::warn!(
                    "settings.toml: speed_reverb_config.algorithm = {other} is not a reverb type; using hall"
                );
                ReverbAlgorithm::Hall
            }
        };
        let base = Self::for_algorithm(algorithm);
        let field = |name: &str, range: RangeInclusive<f32>, fallback: f32| -> f32 {
            let Some(value) = table.get(name) else {
                return fallback;
            };
            let number = match value {
                toml::Value::Float(number) if number.is_finite() => Some(*number),
                #[allow(clippy::cast_precision_loss)]
                toml::Value::Integer(number) => Some(*number as f64),
                _ => None,
            };
            match number {
                Some(number) => {
                    let clamped = number.clamp(f64::from(*range.start()), f64::from(*range.end()));
                    #[allow(clippy::cast_possible_truncation)]
                    let value = clamped as f32;
                    value
                }
                None => {
                    log::warn!(
                        "settings.toml: speed_reverb_config.{name} = {value} is not a number; using {fallback}"
                    );
                    fallback
                }
            }
        };
        Self {
            algorithm,
            rt60_s: field("rt60_s", RT60_RANGE, base.rt60_s),
            pre_delay_ms: field("pre_delay_ms", PRE_DELAY_RANGE_MS, base.pre_delay_ms),
            damping_hz: field("damping_hz", DAMPING_RANGE_HZ, base.damping_hz),
            hp_hz: field("hp_hz", HIGH_PASS_RANGE_HZ, base.hp_hz),
            lp_hz: field("lp_hz", LOW_PASS_RANGE_HZ, base.lp_hz),
            stereo_width: field("stereo_width", STEREO_WIDTH_RANGE, base.stereo_width),
        }
    }
}

/// The resolved parameters a custom reverb type plays, carried in [`crate::messages::ModeReverb`]
/// and in the APO control blob's v1.1 extension. `Copy` and heap-free.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReverbDspParams {
    /// Which of the five types.
    pub algorithm: ReverbAlgorithm,
    /// The strength / wet-dry mix slider, 10–100 per cent (clamped).
    pub strength: u8,
    /// Decay time RT60, seconds.
    pub rt60_s: f32,
    /// Pre-delay, milliseconds.
    pub pre_delay_ms: f32,
    /// Wet level relative to the dry, dB (the strength's curve).
    pub wet_db: f32,
    /// In-tank damping corner, Hz.
    pub damping_hz: f32,
    /// Input high-pass corner, Hz.
    pub hp_hz: f32,
    /// Wet low-pass corner, Hz (bypassed at or above [`LOW_PASS_OFF_HZ`]).
    pub lp_hz: f32,
    /// Stereo width multiplier.
    pub stereo_width: f32,
}

impl Default for ReverbDspParams {
    fn default() -> Self {
        ReverbConfig::default().resolve(STRENGTH_DEFAULT)
    }
}

impl ReverbDspParams {
    /// Clamp every parameter to its valid finite range; a non-finite field falls back to that
    /// type's default, or to the plain wet level for `wet_db`.
    #[must_use]
    pub fn sanitised(self) -> Self {
        let base = ReverbConfig::for_algorithm(self.algorithm);
        let wet_db = if self.wet_db.is_finite() {
            self.wet_db.clamp(WET_DB_MIN, WET_DB_MAX)
        } else {
            -4.0
        };
        Self {
            algorithm: self.algorithm,
            strength: clamp_strength(self.strength),
            rt60_s: ReverbConfig::clamped_field(self.rt60_s, RT60_RANGE, base.rt60_s),
            pre_delay_ms: ReverbConfig::clamped_field(
                self.pre_delay_ms,
                PRE_DELAY_RANGE_MS,
                base.pre_delay_ms,
            ),
            wet_db,
            damping_hz: ReverbConfig::clamped_field(
                self.damping_hz,
                DAMPING_RANGE_HZ,
                base.damping_hz,
            ),
            hp_hz: ReverbConfig::clamped_field(self.hp_hz, HIGH_PASS_RANGE_HZ, base.hp_hz),
            lp_hz: ReverbConfig::clamped_field(self.lp_hz, LOW_PASS_RANGE_HZ, base.lp_hz),
            stereo_width: ReverbConfig::clamped_field(
                self.stereo_width,
                STEREO_WIDTH_RANGE,
                base.stereo_width,
            ),
        }
    }
}

impl ReverbConfig {
    /// Resolve the effective DSP parameters for `strength` (10–100, clamped). The default Hall
    /// takes its values from the calibrated [`HallTuning::current`] mapping, so old files keep
    /// their lengths and levels; every other choice uses its own sliders and the same wet-level
    /// strength curve centered at −4 dB.
    #[must_use]
    pub fn resolve(&self, strength: u8) -> ReverbDspParams {
        let strength = clamp_strength(strength);
        let clean = self.sanitised();
        if clean == Self::default() {
            let calibrated = HallTuning::current().settings(strength);
            return ReverbDspParams {
                algorithm: ReverbAlgorithm::Hall,
                strength,
                rt60_s: calibrated.rt60_s,
                pre_delay_ms: calibrated.pre_ms,
                wet_db: calibrated.wet_db,
                damping_hz: calibrated.damp_hz,
                hp_hz: calibrated.hp_hz,
                lp_hz: 20_000.0,
                stereo_width: 1.0,
            };
        }
        ReverbDspParams {
            algorithm: clean.algorithm,
            strength,
            rt60_s: clean.rt60_s,
            pre_delay_ms: clean.pre_delay_ms,
            wet_db: HallTuning::DEFAULT.wet_db(strength),
            damping_hz: clean.damping_hz,
            hp_hz: clean.hp_hz,
            lp_hz: clean.lp_hz,
            stereo_width: clean.stereo_width,
        }
    }

    /// Convert to [`crate::messages::ModeReverb`]. The default Hall stays the
    /// [`crate::messages::ModeReverb::Hall`] variant, whose strength also moves the tail's
    /// length; anything else is a `Custom` resolved snapshot.
    #[must_use]
    pub fn to_mode_reverb(&self, strength: u8) -> crate::messages::ModeReverb {
        let clean = self.sanitised();
        if clean == Self::default() {
            crate::messages::ModeReverb::Hall {
                strength: clamp_strength(strength),
            }
        } else {
            crate::messages::ModeReverb::Custom(clean.resolve(strength))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn the_strength_maps_to_the_designs_wet_levels_and_decays() {
        assert!(close(wet_db(10), -7.0));
        assert!(close(wet_db(50), -4.0));
        assert!(close(wet_db(100), -0.25));
        assert!(close(decay(10), 0.536));
        assert!(close(decay(50), 0.60));
        assert!(close(decay(100), 0.68));
        // Outside the range the ends hold.
        assert!(close(wet_db(0), -7.0));
        assert!(close(wet_db(255), -0.25));
        assert!(close(decay(3), 0.536));
        // The RT60s the design asks for: 2.2, 2.7 and 3.5 s, each within 0.1 s.
        for (strength, wanted) in [(10, 2.2), (50, 2.7), (100, 3.5)] {
            let rt60 = rt60_from_decay(f64::from(decay(strength)));
            assert!((rt60 - wanted).abs() < 0.1, "{strength} %: {rt60}");
        }
    }

    #[test]
    fn rt60_from_decay_is_exact_at_the_measured_points_and_linear_between() {
        for (decay, rt60) in [
            (0.53, 2.15),
            (0.57, 2.41),
            (0.60, 2.64),
            (0.65, 3.09),
            (0.70, 3.70),
        ] {
            assert!((rt60_from_decay(decay) - rt60).abs() < 1e-12, "{decay}");
        }
        for (decay, rt60) in [(0.536, 2.189), (0.55, 2.28), (0.62, 2.82), (0.68, 3.456)] {
            assert!((rt60_from_decay(decay) - rt60).abs() < 1e-9, "{decay}");
        }
        // Monotonic over everything the Hall can play.
        let mut last = 0.0;
        for step in 0..=170 {
            let rt60 = rt60_from_decay(0.53 + f64::from(step) * 0.001);
            assert!(rt60 > last);
            last = rt60;
        }
    }

    #[test]
    fn the_settings_carry_the_rt60_of_their_decay() {
        let settings = HallTuning::DEFAULT.settings(50);
        assert!(close(settings.decay, 0.60));
        assert!(close(settings.rt60_s, 2.64));
        assert!(close(settings.pre_ms, 25.0));
        assert!(close(settings.hp_hz, 180.0));
        assert!(close(settings.damp_hz, DAMPING_HZ));
    }

    #[test]
    fn the_damping_corner_is_a_coefficient_of_0_3_at_48_khz() {
        let pole = (-std::f64::consts::TAU * f64::from(DAMPING_HZ) / 48_000.0).exp();
        assert!((pole - 0.3).abs() < 1e-5, "{pole}");
        assert!(DAMPING_HZ_RANGE.contains(&DAMPING_HZ));
    }

    #[test]
    fn a_tuning_string_moves_each_value_within_its_range() {
        let tuning = HallTuning::parse("pre_ms=22,hp_hz=160,damp_hz=7000,decay=0.63,wet_db=-3")
            .expect("parses");
        assert_eq!(
            tuning,
            HallTuning {
                pre_ms: 22.0,
                hp_hz: 160.0,
                damp_hz: 7000.0,
                decay: 0.63,
                wet_db: -3.0,
            }
        );
        // Clamped, each to its own range.
        let tuning =
            HallTuning::parse("pre_ms=5, hp_hz=900 ,damp_hz=100,decay=0.9,wet_db=+4").unwrap();
        assert_eq!(tuning.pre_ms, 20.0);
        assert_eq!(tuning.hp_hz, 200.0);
        assert_eq!(tuning.damp_hz, 5000.0);
        assert_eq!(tuning.decay, 0.66);
        assert_eq!(tuning.wet_db, -2.0);
        // Unknown keys are ignored, the rest stays at the design's value, the last repeat wins.
        let tuning = HallTuning::parse("colour=blue,decay=0.6,,decay=0.62,").unwrap();
        assert_eq!(
            tuning,
            HallTuning {
                decay: 0.62,
                ..HallTuning::DEFAULT
            }
        );
    }

    #[test]
    fn a_tuning_string_that_does_not_parse_is_ignored_as_a_whole() {
        for text in [
            "",
            " ",
            "decay",
            "decay=0.5,wet_db",
            "decay=loud",
            "decay=0.5,wet_db=nan",
            "pre_ms=inf",
            "colour=blue",
        ] {
            assert_eq!(HallTuning::parse(text), None, "{text:?}");
        }
        // An unknown key's value is never looked at.
        assert!(HallTuning::parse("colour=?,decay=0.5").is_some());
    }

    #[test]
    fn the_strength_moves_around_the_tuned_centre_and_is_clamped() {
        let tuning = HallTuning::parse("decay=0.66,wet_db=-2").unwrap();
        assert!(close(tuning.decay(50), 0.66));
        assert!(close(tuning.decay(100), 0.70)); // 0.74 clamped
        assert!(close(tuning.decay(10), 0.596));
        assert!(close(tuning.wet_db(50), -2.0));
        assert!(close(tuning.wet_db(100), 0.0)); // +1.75 clamped
        assert!(close(tuning.wet_db(10), -5.0));
        let tuning = HallTuning::parse("decay=0.56,wet_db=-6").unwrap();
        assert!(close(tuning.decay(10), 0.53)); // 0.496 clamped
        assert!(close(tuning.wet_db(10), -9.0));
    }

    #[test]
    fn the_five_types_have_canonical_keys_labels_and_wire_codes() {
        assert_eq!(
            ReverbAlgorithm::ALL.map(ReverbAlgorithm::key),
            ["room", "hall", "plate", "ambient", "cathedral"]
        );
        assert_eq!(
            ReverbAlgorithm::ALL.map(ReverbAlgorithm::label),
            ["Room", "Hall", "Plate", "Ambient", "Cathedral"]
        );
        for alg in ReverbAlgorithm::ALL {
            assert_eq!(ReverbAlgorithm::parse(alg.key()), Some(alg));
            assert_eq!(
                ReverbAlgorithm::parse(&alg.label().to_uppercase()),
                Some(alg)
            );
            assert_eq!(ReverbAlgorithm::from_u8(alg.to_u8()), alg);
        }
        assert_eq!(ReverbAlgorithm::default(), ReverbAlgorithm::Hall);
        assert_eq!(ReverbAlgorithm::parse("concert"), None);
        // Unknown wire codes fall back to Hall, the safe default, never a panic.
        assert_eq!(ReverbAlgorithm::from_u8(99), ReverbAlgorithm::Hall);
    }

    #[test]
    fn the_default_hall_resolves_through_the_legacy_mapping_at_every_strength() {
        let config = ReverbConfig::default();
        assert!(config.is_default());
        assert_eq!(config.algorithm, ReverbAlgorithm::Hall);
        for strength in [0, 10, 25, 50, 75, 100, 255] {
            let clamped = clamp_strength(strength);
            assert_eq!(
                config.to_mode_reverb(strength),
                crate::messages::ModeReverb::Hall { strength: clamped }
            );
            let resolved = config.resolve(strength);
            let legacy = HallTuning::DEFAULT.settings(clamped);
            assert_eq!(resolved.algorithm, ReverbAlgorithm::Hall);
            assert_eq!(resolved.strength, clamped);
            assert!(close(resolved.rt60_s, legacy.rt60_s));
            assert!(close(resolved.pre_delay_ms, legacy.pre_ms));
            assert!(close(resolved.wet_db, legacy.wet_db));
            assert!(close(resolved.damping_hz, legacy.damp_hz));
            assert!(close(resolved.hp_hz, legacy.hp_hz));
            assert!(close(resolved.lp_hz, 20_000.0));
            assert!(close(resolved.stereo_width, 1.0));
        }
    }

    #[test]
    fn each_type_has_its_own_defaults_and_resolves_to_the_expected_parameters() {
        assert!(ReverbConfig::for_algorithm(ReverbAlgorithm::Room).rt60_s < 1.0);
        assert!(ReverbConfig::for_algorithm(ReverbAlgorithm::Hall).rt60_s < 3.0);
        assert!(ReverbConfig::for_algorithm(ReverbAlgorithm::Plate).rt60_s < 2.5);
        assert!(
            ReverbConfig::for_algorithm(ReverbAlgorithm::Ambient).rt60_s
                < ReverbConfig::for_algorithm(ReverbAlgorithm::Cathedral).rt60_s
        );
        // No default is the unruly ~8.5 s tail the 2026-12 review flagged.
        for alg in ReverbAlgorithm::ALL {
            let cfg = ReverbConfig::for_algorithm(alg);
            assert!(cfg.rt60_s <= 5.0, "{alg:?}: {}", cfg.rt60_s);
            assert!(RT60_RANGE.contains(&cfg.rt60_s));
            assert!(PRE_DELAY_RANGE_MS.contains(&cfg.pre_delay_ms));
            assert!(DAMPING_RANGE_HZ.contains(&cfg.damping_hz));
            assert!(HIGH_PASS_RANGE_HZ.contains(&cfg.hp_hz));
            assert!(LOW_PASS_RANGE_HZ.contains(&cfg.lp_hz));
            assert!(STEREO_WIDTH_RANGE.contains(&cfg.stereo_width));
            let resolved = cfg.resolve(70);
            assert_eq!(resolved.algorithm, alg);
            assert_eq!(resolved.strength, 70);
            if alg == ReverbAlgorithm::Hall {
                // The default Hall keeps its legacy strength-driven decay and wet level.
                let legacy = HallTuning::DEFAULT.settings(70);
                assert!(close(resolved.rt60_s, legacy.rt60_s));
                assert!(close(resolved.wet_db, legacy.wet_db));
            } else {
                assert!(close(resolved.rt60_s, cfg.rt60_s));
                assert!(close(resolved.wet_db, HallTuning::DEFAULT.wet_db(70)));
            }
            assert!(close(resolved.pre_delay_ms, cfg.pre_delay_ms));
            assert!(close(resolved.damping_hz, cfg.damping_hz));
            assert!(close(resolved.hp_hz, cfg.hp_hz));
            assert!(close(resolved.lp_hz, cfg.lp_hz));
            assert!(close(resolved.stereo_width, cfg.stereo_width));
            let mode = cfg.to_mode_reverb(70);
            if alg == ReverbAlgorithm::Hall {
                assert_eq!(mode, crate::messages::ModeReverb::Hall { strength: 70 });
            } else {
                assert_eq!(mode, crate::messages::ModeReverb::Custom(resolved));
            }
        }
        // Changing one Hall slider leaves the legacy path and resolves that parameter.
        let edited = ReverbConfig {
            lp_hz: 12_000.0,
            ..ReverbConfig::default()
        };
        assert!(!edited.is_default());
        let resolved = edited.resolve(50);
        assert_eq!(resolved.algorithm, ReverbAlgorithm::Hall);
        assert!(close(resolved.rt60_s, 2.64));
        assert!(close(resolved.lp_hz, 12_000.0));
        assert_eq!(
            edited.to_mode_reverb(50),
            crate::messages::ModeReverb::Custom(resolved)
        );
    }

    #[test]
    fn a_bad_reverb_config_field_costs_only_that_field_and_clamps_the_rest() {
        let value: toml::Value = toml::from_str(
            "algorithm = \"room\"\n\
             rt60_s = 99\n\
             pre_delay_ms = \"late\"\n\
             damping_hz = 0.0\n\
             hp_hz = -5\n\
             lp_hz = 50000\n\
             stereo_width = 9\n",
        )
        .expect("toml");
        let config = ReverbConfig::from_toml(&value);
        assert_eq!(config.algorithm, ReverbAlgorithm::Room);
        assert!(close(config.rt60_s, *RT60_RANGE.end()));
        let room = ReverbConfig::for_algorithm(ReverbAlgorithm::Room);
        assert!(close(config.pre_delay_ms, room.pre_delay_ms));
        assert!(close(config.damping_hz, *DAMPING_RANGE_HZ.start()));
        assert!(close(config.hp_hz, *HIGH_PASS_RANGE_HZ.start()));
        assert!(close(config.lp_hz, *LOW_PASS_RANGE_HZ.end()));
        assert!(close(config.stereo_width, *STEREO_WIDTH_RANGE.end()));

        // An unknown algorithm falls back to Hall alone; the valid fields stay.
        let unknown: toml::Value =
            toml::from_str("algorithm = \"concert\"\nrt60_s = 1.5\n").expect("toml");
        let config = ReverbConfig::from_toml(&unknown);
        assert_eq!(config.algorithm, ReverbAlgorithm::Hall);
        assert!(close(config.rt60_s, 1.5));
        assert!(close(config.stereo_width, 1.0));

        // A missing field takes the chosen type's default; a wrong whole kind is the default
        // Hall, never an error that would reset the settings file.
        let partial: toml::Value =
            toml::from_str("algorithm = \"plate\"\ndamping_hz = 9000\n").expect("toml");
        let config = ReverbConfig::from_toml(&partial);
        assert_eq!(config.algorithm, ReverbAlgorithm::Plate);
        assert!(close(config.damping_hz, 9000.0));
        assert!(close(
            config.rt60_s,
            ReverbConfig::for_algorithm(ReverbAlgorithm::Plate).rt60_s
        ));
        for value in [
            toml::Value::String("hall".into()),
            toml::Value::Integer(7),
            toml::Value::Array(vec![]),
        ] {
            assert_eq!(ReverbConfig::from_toml(&value), ReverbConfig::default());
        }
    }

    #[test]
    fn sanitising_a_resolved_snapshot_clamps_each_field_independently() {
        let params = ReverbDspParams {
            algorithm: ReverbAlgorithm::Cathedral,
            strength: 255,
            rt60_s: f32::NAN,
            pre_delay_ms: 9999.0,
            wet_db: f32::INFINITY,
            damping_hz: 0.0,
            hp_hz: 0.0,
            lp_hz: 1.0,
            stereo_width: -3.0,
        }
        .sanitised();
        let base = ReverbConfig::for_algorithm(ReverbAlgorithm::Cathedral);
        assert_eq!(params.algorithm, ReverbAlgorithm::Cathedral);
        assert_eq!(params.strength, 100);
        assert!(close(params.rt60_s, base.rt60_s), "NaN falls back alone");
        assert!(close(params.pre_delay_ms, *PRE_DELAY_RANGE_MS.end()));
        assert!(close(params.wet_db, -4.0));
        assert!(close(params.damping_hz, *DAMPING_RANGE_HZ.start()));
        assert!(close(params.hp_hz, *HIGH_PASS_RANGE_HZ.start()));
        assert!(close(params.lp_hz, *LOW_PASS_RANGE_HZ.start()));
        assert!(close(params.stereo_width, *STEREO_WIDTH_RANGE.start()));
        assert_eq!(
            crate::messages::ModeReverb::Custom(params).sanitised(),
            crate::messages::ModeReverb::Custom(params)
        );
    }
}
