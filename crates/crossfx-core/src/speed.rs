//! The speed modes of item 3.10: «Обычный» / Normal, «Замедленный» / Slowed, «Ускоренный» /
//! Speed and «Замедленный + реверб» / Slowed + Reverb.
//!
//! CrossFX cannot slow or speed a live stream on its output: the buffer would grow or run dry.
//! Only the source can change its tempo, so a browser userscript sets each player's
//! `playbackRate` (with `preservesPitch = false`, unless the user keeps the pitch), and CrossFX
//! adds the reverb where the page does not play its own (design `speed-modes/design.md` §2, §4).
//!
//! This module holds what the settings, the loopback server, the command line and the interface
//! share: the modes and their keys, each rate mode's quick values, slider range and default, and
//! the reverb strength. The strength's meaning (wet level, tank decay, RT60) has one copy, in
//! [`crate::reverb`]; [`ReverbStrength`] reads it from there.
//!
//! # Settings
//!
//! `settings.toml` keeps the opt-out (`speed_modes_off`), the remember switch
//! (`speed_mode_remember`), the remembered mode (`speed_mode`), the three rates and the strength
//! ([`crate::Settings`]). Every one of them reads leniently: a value this version cannot read costs
//! that key only, never the file ([`SpeedMode::from_toml`], [`rate_from_toml`],
//! [`strength_from_toml`]).

use std::ops::RangeInclusive;

use serde::{Deserialize, Serialize};

pub use crate::reverb::rt60_from_decay;
use crate::reverb::{self, STRENGTH_DEFAULT, STRENGTH_MAX, STRENGTH_MIN};

/// The step of the speed sliders, and what every stored rate is rounded to.
pub const RATE_STEP: f64 = 0.01;

/// The default rate of Slowed (the owner's answer 9.1).
pub const SLOWED_DEFAULT: f64 = 0.85;
/// The default rate of Speed (the owner's answer 9.1).
pub const SPEED_DEFAULT: f64 = 1.25;
/// The default rate of Slowed + Reverb (the owner's answer 9.1): its own value, equal to Slowed's.
pub const SLOWED_REVERB_DEFAULT: f64 = 0.85;

/// The quick values of Slowed and Slowed + Reverb, in order: the genre's common range.
pub const SLOWED_QUICK: [f64; 4] = [0.75, 0.80, 0.85, 0.90];
/// The quick values of Speed, in order: nightcore's common range.
pub const SPEED_QUICK: [f64; 5] = [1.15, 1.20, 1.25, 1.30, 1.35];

/// The slider range of Slowed and Slowed + Reverb: down to an octave below.
pub const SLOWED_RANGE: RangeInclusive<f64> = 0.50..=0.95;
/// The slider range of Speed.
pub const SPEED_RANGE: RangeInclusive<f64> = 1.05..=1.50;

/// The slider range of Slowed and Slowed + Reverb with the wide range on
/// ([`crate::Settings::speed_wide_range`]): down to two octaves below.
pub const SLOWED_WIDE_RANGE: RangeInclusive<f64> = 0.25..=0.95;
/// The slider range of Speed with the wide range on.
pub const SPEED_WIDE_RANGE: RangeInclusive<f64> = 1.05..=4.0;
/// The slowest and the fastest speed there is, whatever sets it. Firefox plays no sound outside
/// them (MDN, `playbackRate`); the ends themselves sound.
pub const WIDE_RATE_LIMITS: (f64, f64) = (0.25, 4.0);
/// The quick values of Slowed and Slowed + Reverb with the wide range on, in order.
pub const SLOWED_WIDE_QUICK: [f64; 4] = [0.25, 0.50, 0.75, 0.85];
/// The quick values of Speed with the wide range on, in order.
pub const SPEED_WIDE_QUICK: [f64; 5] = [1.25, 1.50, 2.0, 3.0, 4.0];

/// The step of the reverb strength slider, per cent.
pub const STRENGTH_STEP: u8 = 5;

/// One of the four speed modes.
///
/// The first is the mode labelled Normal («Обычный»). Its key stays `original`, as the userscript
/// and the protocol spell it; it is written nowhere in `settings.toml`, since only a mode other
/// than Normal is ever stored there (design §3.1, §5.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SpeedMode {
    /// Normal: the browser's players are left at their own rate.
    #[default]
    Original,
    /// Slowed: slower, lower in pitch.
    Slowed,
    /// Speed: faster, higher in pitch.
    Speed,
    /// Slowed + Reverb: slower, lower, with a hall reverb.
    SlowedReverb,
}

impl SpeedMode {
    /// The four modes, in the order every selector shows them.
    pub const ALL: [Self; 4] = [
        Self::Original,
        Self::Slowed,
        Self::Speed,
        Self::SlowedReverb,
    ];

    /// The one canonical spelling, in the settings, the protocol, the command line and the status.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Original => "original",
            Self::Slowed => "slowed",
            Self::Speed => "speed",
            Self::SlowedReverb => "slowed_reverb",
        }
    }

    /// The English label, the key of the translation tables.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Original => "Normal",
            Self::Slowed => "Slowed",
            Self::Speed => "Speed",
            Self::SlowedReverb => "Slowed + Reverb",
        }
    }

    /// Whether the mode changes the players' rate: every mode but Normal.
    #[must_use]
    pub const fn is_rate_mode(self) -> bool {
        !matches!(self, Self::Original)
    }

    /// Whether this is Normal, the mode that is never written to `settings.toml`.
    #[must_use]
    #[allow(clippy::trivially_copy_pass_by_ref)] // serde's `skip_serializing_if` passes a reference
    pub const fn is_normal(&self) -> bool {
        matches!(self, Self::Original)
    }

    /// Whether the mode asks for a reverb: Slowed + Reverb only.
    #[must_use]
    pub const fn has_reverb(self) -> bool {
        matches!(self, Self::SlowedReverb)
    }

    /// The mode's quick values in order, empty for Normal.
    #[must_use]
    pub const fn quick_values(self) -> &'static [f64] {
        self.quick_values_in(false)
    }

    /// [`SpeedMode::quick_values`], or those of the wide range.
    #[must_use]
    pub const fn quick_values_in(self, wide: bool) -> &'static [f64] {
        match (self, wide) {
            (Self::Original, _) => &[],
            (Self::Slowed | Self::SlowedReverb, false) => &SLOWED_QUICK,
            (Self::Slowed | Self::SlowedReverb, true) => &SLOWED_WIDE_QUICK,
            (Self::Speed, false) => &SPEED_QUICK,
            (Self::Speed, true) => &SPEED_WIDE_QUICK,
        }
    }

    /// The mode's slider range, `None` for Normal.
    #[must_use]
    pub const fn rate_range(self) -> Option<RangeInclusive<f64>> {
        self.rate_range_in(false)
    }

    /// [`SpeedMode::rate_range`], or the wide one ([`crate::Settings::speed_wide_range`]).
    #[must_use]
    pub const fn rate_range_in(self, wide: bool) -> Option<RangeInclusive<f64>> {
        match (self, wide) {
            (Self::Original, _) => None,
            (Self::Slowed | Self::SlowedReverb, false) => Some(SLOWED_RANGE),
            (Self::Slowed | Self::SlowedReverb, true) => Some(SLOWED_WIDE_RANGE),
            (Self::Speed, false) => Some(SPEED_RANGE),
            (Self::Speed, true) => Some(SPEED_WIDE_RANGE),
        }
    }

    /// The mode's default rate, `None` for Normal.
    #[must_use]
    pub const fn default_rate(self) -> Option<f64> {
        match self {
            Self::Original => None,
            Self::Slowed => Some(SLOWED_DEFAULT),
            Self::Speed => Some(SPEED_DEFAULT),
            Self::SlowedReverb => Some(SLOWED_REVERB_DEFAULT),
        }
    }

    /// `rate` as the mode stores it: rounded to [`RATE_STEP`] and clamped to the mode's slider
    /// range. `None` for Normal, and for a rate that is not a finite number.
    #[must_use]
    pub fn snap_rate(self, rate: f64) -> Option<f64> {
        self.snap_rate_in(rate, false)
    }

    /// [`SpeedMode::snap_rate`], or into the wide range.
    #[must_use]
    pub fn snap_rate_in(self, rate: f64, wide: bool) -> Option<f64> {
        let range = self.rate_range_in(wide)?;
        if !rate.is_finite() {
            return None;
        }
        Some(round_to_step(rate).clamp(*range.start(), *range.end()))
    }

    /// A mode by its key, in any case and with the blanks around it ignored. Also accepts
    /// `normal` for the first mode and `slowed-reverb` and `slowed+reverb` for the last, as the
    /// command line's other aliases do (design §3.1).
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.eq_ignore_ascii_case("normal") {
            return Some(Self::Original);
        }
        if text.eq_ignore_ascii_case("slowed-reverb") || text.eq_ignore_ascii_case("slowed+reverb")
        {
            return Some(Self::SlowedReverb);
        }
        Self::ALL
            .into_iter()
            .find(|mode| text.eq_ignore_ascii_case(mode.key()))
    }

    /// The mode a `settings.toml` value stands for. Never an error: a value this version cannot
    /// read — a hand edit, or a later version's fifth mode — is Normal, with a warning in the
    /// log, and costs this one key rather than the file.
    #[must_use]
    pub fn from_toml(value: &toml::Value) -> Self {
        if let toml::Value::String(text) = value
            && let Some(mode) = Self::parse(text)
        {
            return mode;
        }
        log::warn!("settings.toml: speed_mode = {value} is not a speed mode; using normal");
        Self::Original
    }
}

impl std::fmt::Display for SpeedMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.key())
    }
}

impl Serialize for SpeedMode {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.key())
    }
}

/// Never fails: see [`SpeedMode::from_toml`].
impl<'de> Deserialize<'de> for SpeedMode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = toml::Value::deserialize(deserializer)?;
        Ok(Self::from_toml(&value))
    }
}

/// How many [`RATE_STEP`]s make 1.0.
const STEPS_PER_UNIT: f64 = 100.0;

/// `rate` rounded to [`RATE_STEP`], so that the file shows `0.8`, not an artefact of arithmetic:
/// a whole number of hundredths divided by 100 is the double nearest that decimal, the one its
/// literal parses to and its shortest form prints.
pub(crate) fn round_to_step(rate: f64) -> f64 {
    (rate * STEPS_PER_UNIT).round() / STEPS_PER_UNIT
}

/// The pitch shift a rate gives with `preservesPitch = false`, in semitones: `12 · log2(rate)`.
#[must_use]
pub fn semitones(rate: f64) -> f64 {
    12.0 * rate.log2()
}

/// The rate of each rate mode. Slowed and Slowed + Reverb have one each, though both default to
/// 0.85× (design §3.1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpeedRates {
    /// Slowed's rate.
    pub slowed: f64,
    /// Speed's rate.
    pub speed: f64,
    /// Slowed + Reverb's rate.
    pub slowed_reverb: f64,
}

impl Default for SpeedRates {
    fn default() -> Self {
        Self {
            slowed: SLOWED_DEFAULT,
            speed: SPEED_DEFAULT,
            slowed_reverb: SLOWED_REVERB_DEFAULT,
        }
    }
}

impl SpeedRates {
    /// `mode`'s rate, `None` for Normal.
    #[must_use]
    pub const fn rate(&self, mode: SpeedMode) -> Option<f64> {
        match mode {
            SpeedMode::Original => None,
            SpeedMode::Slowed => Some(self.slowed),
            SpeedMode::Speed => Some(self.speed),
            SpeedMode::SlowedReverb => Some(self.slowed_reverb),
        }
    }

    /// Set `mode`'s rate, snapped as [`SpeedMode::snap_rate`] does. Whether anything changed:
    /// never for Normal or a rate that is not a finite number.
    pub fn set_rate(&mut self, mode: SpeedMode, rate: f64) -> bool {
        self.set_rate_in(mode, rate, false)
    }

    /// [`SpeedRates::set_rate`], or into the wide range.
    pub fn set_rate_in(&mut self, mode: SpeedMode, rate: f64, wide: bool) -> bool {
        let Some(rate) = mode.snap_rate_in(rate, wide) else {
            return false;
        };
        let slot = match mode {
            SpeedMode::Original => return false,
            SpeedMode::Slowed => &mut self.slowed,
            SpeedMode::Speed => &mut self.speed,
            SpeedMode::SlowedReverb => &mut self.slowed_reverb,
        };
        if slot.to_bits() == rate.to_bits() {
            return false;
        }
        *slot = rate;
        true
    }

    /// Every rate snapped to its mode's step and range; a rate that is not a finite number goes
    /// back to its default.
    #[must_use]
    pub fn sanitised(self) -> Self {
        self.sanitised_in(false)
    }

    /// [`SpeedRates::sanitised`], or into the wide range.
    #[must_use]
    pub fn sanitised_in(self, wide: bool) -> Self {
        let snap = |mode: SpeedMode, rate: f64| {
            mode.snap_rate_in(rate, wide)
                .or_else(|| mode.default_rate())
                .unwrap_or(rate)
        };
        Self {
            slowed: snap(SpeedMode::Slowed, self.slowed),
            speed: snap(SpeedMode::Speed, self.speed),
            slowed_reverb: snap(SpeedMode::SlowedReverb, self.slowed_reverb),
        }
    }
}

/// The strength of Slowed + Reverb's reverb, per cent: [`STRENGTH_MIN`]–[`STRENGTH_MAX`] in steps
/// of [`STRENGTH_STEP`], [`STRENGTH_DEFAULT`] by default. It drives both reverbs, CrossFX's Hall
/// and the page's own, through [`crate::reverb`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ReverbStrength(u8);

impl Default for ReverbStrength {
    fn default() -> Self {
        Self(STRENGTH_DEFAULT)
    }
}

impl ReverbStrength {
    /// The weakest strength.
    pub const MIN: Self = Self(STRENGTH_MIN);
    /// The strongest strength.
    pub const MAX: Self = Self(STRENGTH_MAX);
    /// The default strength.
    pub const DEFAULT: Self = Self(STRENGTH_DEFAULT);

    /// `percent` rounded to the nearest step and clamped to the slider's range.
    #[must_use]
    pub const fn new(percent: u8) -> Self {
        let rounded = (percent as u16 + STRENGTH_STEP as u16 / 2) / STRENGTH_STEP as u16
            * STRENGTH_STEP as u16;
        let rounded = if rounded > u8::MAX as u16 {
            u8::MAX
        } else {
            rounded as u8
        };
        Self(reverb::clamp_strength(rounded))
    }

    /// The strength in per cent.
    #[must_use]
    pub const fn percent(self) -> u8 {
        self.0
    }

    /// The wet level, dB relative to the dry, without tuning: −7 at 10 %, −4 at 50 %, −0.25 at
    /// 100 % ([`reverb::wet_db`]).
    #[must_use]
    pub fn wet_db(self) -> f32 {
        reverb::wet_db(self.0)
    }

    /// The Hall tank's decay, without tuning: 0.536 at 10 %, 0.60 at 50 %, 0.68 at 100 %
    /// ([`reverb::decay`]).
    #[must_use]
    pub fn decay(self) -> f32 {
        reverb::decay(self.0)
    }

    /// The RT60 the decay gives, seconds ([`rt60_from_decay`]).
    #[must_use]
    pub fn rt60_s(self) -> f64 {
        rt60_from_decay(f64::from(self.decay()))
    }
}

/// The number `value` is, an integer or a float.
pub(crate) const fn number_from_toml(value: &toml::Value) -> Option<f64> {
    match value {
        toml::Value::Float(number) => Some(*number),
        #[allow(clippy::cast_precision_loss)] // any integer this large is clamped anyway
        toml::Value::Integer(number) => Some(*number as f64),
        _ => None,
    }
}

/// A rate as `settings.toml` holds it for `mode`: an integer or a float, rounded to the step and
/// clamped to the mode's wide range; [`crate::Settings::sanitise`], which knows whether the wide
/// range is on, narrows it. Anything else — a string, a table, a boolean, `nan` — is the mode's
/// default, with a warning, and costs this key only.
#[must_use]
pub fn rate_from_toml(value: &toml::Value, mode: SpeedMode, key: &str) -> f64 {
    let number = number_from_toml(value);
    let default = mode.default_rate().unwrap_or(1.0);
    number
        .and_then(|n| mode.snap_rate_in(n, true))
        .unwrap_or_else(|| {
            log::warn!("settings.toml: {key} = {value} is not a rate; using {default}");
            default
        })
}

/// The strength as `settings.toml` holds it: an integer or a float, rounded to the step and
/// clamped to 10–100. Anything else is the default, with a warning, and costs this key only.
#[must_use]
pub fn strength_from_toml(value: &toml::Value) -> u8 {
    let number = match value {
        toml::Value::Float(number) if number.is_finite() => Some(*number),
        #[allow(clippy::cast_precision_loss)]
        toml::Value::Integer(number) => Some(*number as f64),
        _ => None,
    };
    match number {
        Some(n) => {
            let step = f64::from(STRENGTH_STEP);
            let snapped =
                ((n / step).round() * step).clamp(f64::from(STRENGTH_MIN), f64::from(STRENGTH_MAX));
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            // clamped to 10..=100 just above
            let percent = snapped as u8;
            percent
        }
        None => {
            log::warn!(
                "settings.toml: speed_reverb_strength = {value} is not a strength; using \
                 {STRENGTH_DEFAULT}"
            );
            STRENGTH_DEFAULT
        }
    }
}

/// A switch as `settings.toml` holds it: anything but a boolean is off, with a warning, and costs
/// this key only.
#[must_use]
pub fn switch_from_toml(value: &toml::Value, key: &str) -> bool {
    if let toml::Value::Boolean(on) = value {
        *on
    } else {
        log::warn!("settings.toml: {key} = {value} is not true or false; using false");
        false
    }
}

/// The `deserialize_with` helpers and `skip_serializing_if` predicates of the settings' speed
/// fields ([`crate::Settings`]).
pub(crate) mod serde_fields {
    use serde::{Deserialize, Deserializer};

    use super::{
        SLOWED_DEFAULT, SLOWED_REVERB_DEFAULT, SPEED_DEFAULT, STRENGTH_DEFAULT, SpeedMode,
        rate_from_toml, strength_from_toml, switch_from_toml,
    };

    fn value<'de, D: Deserializer<'de>>(deserializer: D) -> Result<toml::Value, D::Error> {
        toml::Value::deserialize(deserializer)
    }

    pub(crate) fn speed_modes_off<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
        Ok(switch_from_toml(&value(d)?, "speed_modes_off"))
    }

    pub(crate) fn speed_mode_remember<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
        Ok(switch_from_toml(&value(d)?, "speed_mode_remember"))
    }

    pub(crate) fn keep_pitch<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
        Ok(switch_from_toml(&value(d)?, "speed_keep_pitch"))
    }

    pub(crate) fn wide_range<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
        Ok(switch_from_toml(&value(d)?, "speed_wide_range"))
    }

    pub(crate) fn reverb_in_normal<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
        Ok(switch_from_toml(&value(d)?, "speed_reverb_in_normal"))
    }

    pub(crate) fn reverb_in_speed<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
        Ok(switch_from_toml(&value(d)?, "speed_reverb_in_speed"))
    }

    pub(crate) fn rate_slowed<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
        Ok(rate_from_toml(
            &value(d)?,
            SpeedMode::Slowed,
            "speed_rate_slowed",
        ))
    }

    pub(crate) fn rate_speed<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
        Ok(rate_from_toml(
            &value(d)?,
            SpeedMode::Speed,
            "speed_rate_speed",
        ))
    }

    pub(crate) fn rate_slowed_reverb<'de, D: Deserializer<'de>>(d: D) -> Result<f64, D::Error> {
        Ok(rate_from_toml(
            &value(d)?,
            SpeedMode::SlowedReverb,
            "speed_rate_slowed_reverb",
        ))
    }

    pub(crate) fn strength<'de, D: Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
        Ok(strength_from_toml(&value(d)?))
    }

    pub(crate) fn reverb_config<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<crate::ReverbConfig, D::Error> {
        Ok(crate::ReverbConfig::from_toml(&value(d)?))
    }

    #[allow(clippy::trivially_copy_pass_by_ref)] // serde passes a reference
    pub(crate) fn is_slowed_default(rate: &f64) -> bool {
        rate.to_bits() == SLOWED_DEFAULT.to_bits()
    }

    #[allow(clippy::trivially_copy_pass_by_ref)]
    pub(crate) fn is_speed_default(rate: &f64) -> bool {
        rate.to_bits() == SPEED_DEFAULT.to_bits()
    }

    #[allow(clippy::trivially_copy_pass_by_ref)]
    pub(crate) fn is_slowed_reverb_default(rate: &f64) -> bool {
        rate.to_bits() == SLOWED_REVERB_DEFAULT.to_bits()
    }

    #[allow(clippy::trivially_copy_pass_by_ref)]
    pub(crate) fn is_strength_default(strength: &u8) -> bool {
        *strength == STRENGTH_DEFAULT
    }
}

#[cfg(test)]
mod settings_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keys_are_canonical_and_the_aliases_read() {
        for mode in SpeedMode::ALL {
            assert_eq!(SpeedMode::parse(mode.key()), Some(mode));
            assert_eq!(
                SpeedMode::parse(&format!("  {}  ", mode.key().to_uppercase())),
                Some(mode)
            );
            assert_eq!(mode.to_string(), mode.key());
        }
        assert_eq!(SpeedMode::parse("normal"), Some(SpeedMode::Original));
        assert_eq!(SpeedMode::parse("Normal"), Some(SpeedMode::Original));
        assert_eq!(
            SpeedMode::parse("slowed-reverb"),
            Some(SpeedMode::SlowedReverb)
        );
        assert_eq!(
            SpeedMode::parse("slowed+reverb"),
            Some(SpeedMode::SlowedReverb)
        );
        for unknown in ["", "nightcore", "slowed reverb", "slowed_", "fast"] {
            assert_eq!(SpeedMode::parse(unknown), None, "{unknown:?}");
        }
        assert_eq!(
            SpeedMode::ALL.map(SpeedMode::key),
            ["original", "slowed", "speed", "slowed_reverb"]
        );
        assert_eq!(
            SpeedMode::ALL.map(SpeedMode::label),
            ["Normal", "Slowed", "Speed", "Slowed + Reverb"]
        );
        assert_eq!(
            SpeedMode::ALL.map(SpeedMode::is_rate_mode),
            [false, true, true, true]
        );
        assert_eq!(
            SpeedMode::ALL.map(SpeedMode::has_reverb),
            [false, false, false, true]
        );
        assert_eq!(SpeedMode::default(), SpeedMode::Original);
    }

    #[test]
    fn a_value_the_mode_cannot_read_is_normal() {
        let read = |value: toml::Value| SpeedMode::from_toml(&value);
        assert_eq!(read("slowed".into()), SpeedMode::Slowed);
        assert_eq!(read("Slowed+Reverb".into()), SpeedMode::SlowedReverb);
        assert_eq!(read("hyperspeed".into()), SpeedMode::Original);
        assert_eq!(read(toml::Value::Integer(2)), SpeedMode::Original);
        assert_eq!(read(toml::Value::Boolean(true)), SpeedMode::Original);
        assert_eq!(
            read(toml::Value::Table(toml::Table::new())),
            SpeedMode::Original
        );
    }

    #[test]
    fn the_defaults_are_the_owners() {
        assert_eq!(SpeedMode::Slowed.default_rate(), Some(0.85));
        assert_eq!(SpeedMode::Speed.default_rate(), Some(1.25));
        assert_eq!(SpeedMode::SlowedReverb.default_rate(), Some(0.85));
        assert_eq!(SpeedMode::Original.default_rate(), None);
        assert_eq!(ReverbStrength::default().percent(), 50);
        let rates = SpeedRates::default();
        for mode in SpeedMode::ALL {
            assert_eq!(rates.rate(mode), mode.default_rate(), "{mode:?}");
        }
    }

    #[test]
    fn the_quick_values_and_defaults_lie_inside_each_slider_range_on_its_step() {
        for mode in SpeedMode::ALL {
            let Some(range) = mode.rate_range() else {
                assert!(mode.quick_values().is_empty());
                assert!(!mode.is_rate_mode());
                continue;
            };
            let default = mode.default_rate().expect("a rate mode has a default");
            assert!(range.contains(&default), "{mode:?}");
            assert!(mode.quick_values().contains(&default), "{mode:?}");
            let mut last = f64::NEG_INFINITY;
            for &quick in mode.quick_values() {
                assert!(range.contains(&quick), "{mode:?} {quick}");
                assert!(quick > last, "{mode:?}: in order");
                assert_eq!(mode.snap_rate(quick), Some(quick), "{mode:?} on the step");
                last = quick;
            }
            // Inside what every script takes, the seventh revision and older ones too.
            assert!(*range.start() >= 0.5 && *range.end() <= 2.0, "{mode:?}");
        }
        assert_eq!(SpeedMode::Slowed.quick_values(), &[0.75, 0.80, 0.85, 0.90]);
        assert_eq!(
            SpeedMode::Speed.quick_values(),
            &[1.15, 1.20, 1.25, 1.30, 1.35]
        );
        assert_eq!(
            SpeedMode::SlowedReverb.quick_values(),
            SpeedMode::Slowed.quick_values()
        );
        assert_eq!(SpeedMode::Slowed.rate_range(), Some(0.50..=0.95));
        assert_eq!(SpeedMode::Speed.rate_range(), Some(1.05..=1.50));
    }

    #[test]
    fn the_wide_range_holds_the_defaults_and_its_own_quick_values() {
        for mode in SpeedMode::ALL {
            assert_eq!(mode.rate_range_in(false), mode.rate_range());
            assert_eq!(mode.quick_values_in(false), mode.quick_values());
            let Some(range) = mode.rate_range_in(true) else {
                assert!(mode.quick_values_in(true).is_empty());
                continue;
            };
            assert!(*range.start() >= WIDE_RATE_LIMITS.0 && *range.end() <= WIDE_RATE_LIMITS.1);
            let narrow = mode.rate_range().expect("a rate mode");
            assert!(range.contains(narrow.start()) && range.contains(narrow.end()));
            let default = mode.default_rate().expect("a rate mode has a default");
            assert!(mode.quick_values_in(true).contains(&default), "{mode:?}");
            assert!(mode.quick_values_in(true).is_sorted());
            for &quick in mode.quick_values_in(true) {
                assert_eq!(mode.snap_rate_in(quick, true), Some(quick), "{mode:?}");
            }
        }
        assert_eq!(SpeedMode::Slowed.snap_rate_in(0.1, true), Some(0.25));
        assert_eq!(SpeedMode::Speed.snap_rate_in(3.004, true), Some(3.0));
        assert_eq!(SpeedMode::Speed.snap_rate_in(9.0, true), Some(4.0));
        assert_eq!(SpeedMode::Original.snap_rate_in(1.0, true), None);
        let mut rates = SpeedRates::default();
        assert!(rates.set_rate_in(SpeedMode::Speed, 3.0, true));
        assert_eq!(rates.sanitised_in(true).speed, 3.0);
        assert_eq!(rates.sanitised().speed, 1.5);
    }

    #[test]
    fn a_rate_snaps_to_the_step_and_the_range() {
        assert_eq!(SpeedMode::Slowed.snap_rate(0.834), Some(0.83));
        assert_eq!(SpeedMode::Slowed.snap_rate(0.836), Some(0.84));
        assert_eq!(SpeedMode::Slowed.snap_rate(0.3), Some(0.5));
        assert_eq!(SpeedMode::Slowed.snap_rate(1.2), Some(0.95));
        assert_eq!(SpeedMode::Speed.snap_rate(0.9), Some(1.05));
        assert_eq!(SpeedMode::Speed.snap_rate(3.0), Some(1.5));
        assert_eq!(SpeedMode::Slowed.snap_rate(f64::NAN), None);
        assert_eq!(SpeedMode::Speed.snap_rate(f64::INFINITY), None);
        assert_eq!(SpeedMode::Original.snap_rate(0.85), None);
        // Every slider position reads back as the shortest decimal of itself.
        for mode in [SpeedMode::Slowed, SpeedMode::Speed] {
            let range = mode.rate_range().expect("a rate mode");
            let mut hundredths = (range.start() * 100.0).round() as i64;
            while hundredths <= (range.end() * 100.0).round() as i64 {
                let rate = mode.snap_rate(hundredths as f64 / 100.0).expect("in range");
                let text = rate.to_string();
                assert!(text.len() <= 4, "{mode:?}: {text}");
                hundredths += 1;
            }
        }
    }

    #[test]
    fn setting_a_rate_snaps_it_and_says_whether_it_changed() {
        let mut rates = SpeedRates::default();
        assert!(!rates.set_rate(SpeedMode::Slowed, 0.85));
        assert!(rates.set_rate(SpeedMode::Slowed, 0.8));
        assert_eq!(rates.slowed, 0.8);
        assert_eq!(
            rates.slowed_reverb, 0.85,
            "the other slowed mode keeps its own"
        );
        assert!(rates.set_rate(SpeedMode::Speed, 9.0));
        assert_eq!(rates.speed, 1.5);
        assert!(!rates.set_rate(SpeedMode::Speed, f64::NAN));
        assert!(!rates.set_rate(SpeedMode::Original, 0.9));
        assert!(rates.set_rate(SpeedMode::SlowedReverb, 0.754));
        assert_eq!(rates.slowed_reverb, 0.75);
        let odd = SpeedRates {
            slowed: f64::NAN,
            speed: 0.2,
            slowed_reverb: 0.876,
        }
        .sanitised();
        assert_eq!(odd.slowed, 0.85);
        assert_eq!(odd.speed, 1.05);
        assert_eq!(odd.slowed_reverb, 0.88);
    }

    #[test]
    fn the_pitch_is_twelve_times_the_octaves() {
        for (rate, expected) in [
            (0.50, -12.0),
            (0.75, -4.98),
            (0.85, -2.81),
            (0.95, -0.89),
            (1.05, 0.84),
            (1.25, 3.86),
            (1.35, 5.20),
            (1.50, 7.02),
        ] {
            assert!(
                (semitones(rate) - expected).abs() < 0.01,
                "{rate}: {}",
                semitones(rate)
            );
        }
    }

    #[test]
    fn the_strength_maps_through_the_one_copy_of_the_hall_mapping() {
        for (percent, wet, decay) in [(10, -7.0, 0.536), (50, -4.0, 0.60), (100, -0.25, 0.68)] {
            let strength = ReverbStrength::new(percent);
            assert_eq!(strength.percent(), percent);
            assert!((strength.wet_db() - wet).abs() < 1e-4, "{percent}");
            assert!((strength.decay() - decay).abs() < 1e-4, "{percent}");
            assert_eq!(strength.wet_db(), reverb::wet_db(percent));
            assert_eq!(strength.decay(), reverb::decay(percent));
        }
        assert!((ReverbStrength::new(10).rt60_s() - 2.19).abs() < 0.01);
        assert!((ReverbStrength::DEFAULT.rt60_s() - 2.64).abs() < 0.01);
        assert!((ReverbStrength::new(100).rt60_s() - 3.46).abs() < 0.01);
        assert_eq!(ReverbStrength::DEFAULT, ReverbStrength::default());
        assert_eq!(ReverbStrength::MIN.percent(), 10);
        assert_eq!(ReverbStrength::MAX.percent(), 100);
    }

    #[test]
    fn a_strength_snaps_to_its_step_and_range() {
        for (asked, got) in [
            (0, 10),
            (7, 10),
            (12, 10),
            (13, 15),
            (52, 50),
            (53, 55),
            (98, 100),
            (100, 100),
            (101, 100),
            (255, 100),
        ] {
            assert_eq!(ReverbStrength::new(asked).percent(), got, "{asked}");
        }
    }

    #[test]
    fn the_numbers_read_leniently() {
        use toml::Value;
        let slowed = |value: Value| rate_from_toml(&value, SpeedMode::Slowed, "speed_rate_slowed");
        assert_eq!(slowed(Value::Float(0.8)), 0.8);
        assert_eq!(slowed(Value::Integer(1)), 0.95, "an integer, clamped");
        assert_eq!(slowed(Value::Float(0.1)), 0.25, "clamped to the wide range");
        assert_eq!(slowed(Value::Float(0.8333)), 0.83, "rounded");
        assert_eq!(slowed(Value::Float(f64::NAN)), 0.85);
        assert_eq!(slowed(Value::String("0.8".into())), 0.85);
        assert_eq!(slowed(Value::Boolean(true)), 0.85);
        assert_eq!(slowed(Value::Table(toml::Table::new())), 0.85);
        let speed = |value: Value| rate_from_toml(&value, SpeedMode::Speed, "speed_rate_speed");
        assert_eq!(speed(Value::Integer(1)), 1.05);
        assert_eq!(speed(Value::Integer(i64::MAX)), 4.0);
        assert_eq!(speed(Value::String("fast".into())), 1.25);

        assert_eq!(strength_from_toml(&Value::Integer(70)), 70);
        assert_eq!(strength_from_toml(&Value::Integer(72)), 70);
        assert_eq!(strength_from_toml(&Value::Float(72.5)), 75);
        assert_eq!(strength_from_toml(&Value::Integer(-3)), 10);
        assert_eq!(strength_from_toml(&Value::Integer(1000)), 100);
        assert_eq!(strength_from_toml(&Value::Float(f64::INFINITY)), 50);
        assert_eq!(strength_from_toml(&Value::String("loud".into())), 50);

        assert!(switch_from_toml(&Value::Boolean(true), "k"));
        assert!(!switch_from_toml(&Value::String("yes".into()), "k"));
        assert!(!switch_from_toml(&Value::Integer(1), "k"));
    }
}
