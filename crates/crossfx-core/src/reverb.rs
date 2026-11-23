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
/// The tank's decay coefficient at the default strength, before any tuning: RT60 ≈ 2.65 s.
pub const CENTRE_DECAY: f32 = 0.60;
/// How far one per cent of strength moves the decay coefficient.
pub const DECAY_PER_PERCENT: f32 = 0.0016;

/// The lowest decay the strength and the tuning can reach together. With [`DECAY_MAX`] it keeps
/// the tank's loop gain far below one, so the tank is stable however the decay glides.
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

/// The tank's decay for `strength`, without tuning: 0.536 at 10 %, 0.60 at 50 %, 0.68 at 100 %.
#[must_use]
pub fn decay(strength: u8) -> f32 {
    HallTuning::DEFAULT.decay(strength)
}

/// The RT60 a Hall decay gives, seconds: linear between the stage's own measurements 0.53 → 2.15 s,
/// 0.57 → 2.41 s, 0.60 → 2.64 s, 0.65 → 3.09 s and 0.70 → 3.70 s, so 0.536 → 2.19 s and
/// 0.68 → 3.46 s. Outside 0.53–0.70 the end segments carry on; every decay the Hall can play lies
/// inside.
///
/// Each point is the mean of the T30 RT60s of the 500 Hz and 1 kHz octaves (the usual "RT60, mid")
/// of the stage's impulse response at 48 kHz with the default tuning; 192 kHz agrees to 0.01 s.
/// The broadband figure is about 10 % shorter, since the damping shortens the highs. The design's
/// points (0.40 → 1.8 s up to 0.70 → 5.4 s) came from a bench that heard only a few hertz of the
/// impulse, and are not what the stage plays (see the module documentation).
///
/// The Hall uses it for how long a tail may ring after the reverb is disengaged, and the server
/// for the `rt60_s` it hands the in-page reverb, so that both reverbs ring for as long.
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
    /// The tank's decay coefficient.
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
}
