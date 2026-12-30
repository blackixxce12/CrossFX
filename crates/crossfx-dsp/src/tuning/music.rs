//! What the music that is playing consists of, and how loud a tuning makes it.
//!
//! A tuning that plays louder is taken for the better one, so every position of a slider has to be
//! equally loud, and how loud a curve is depends on what is played through it. [`Music`] hears the
//! ten bars of the meter; [`Loudness`] is what it heard, frozen for one question: were it to go on
//! changing, the level would drift under the listener's hand.
//!
//! The bars show the end of the chain, so what plays now (the tuning itself) is undone first. A bar
//! that stands at its top says only "at least this much", so such a moment counts for little: the
//! quieter ones say what the shape of the spectrum is, and only the shape matters.
//!
//! That a comparison is matched on the K-weighted spectrum of the passage that plays, and one level
//! kept for a whole slider, is after unveil-eq by EduardR02,
//! <https://github.com/EduardR02/unveil-eq>, MIT License, Copyright (c) 2026 EduardR02.

use crossfx_core::SpectrumFrame;
use crossfx_core::calibration::{PREAMP_DB, ProfileFilter};

use super::{Curve, HIGHEST_RATE, KNOTS, RATE, knot_hz, sections};
use crate::correction::{Coeffs, band_ends, k_weight};
use crate::spectrum::{
    BAND_EDGES_HZ, BAND_WARP, DEFAULT_SENSITIVITY, MAX_OUTPUT_VALUE, NUM_BANDS, SENSITIVITY_FACTOR,
};

/// How far back what was heard counts, seconds.
const MEMORY_SECONDS: f64 = 8.0;
/// How much sound it takes to know a piece of music at all; pink noise stands in for it until then.
const LEAST_SECONDS: f64 = 3.0;
/// How long after the last sound the music still counts as playing: a rest is no end.
const REST_SECONDS: f64 = 2.0;
/// The longest a single look may count for: the window may have been hidden since the last one.
const LONGEST_LOOK: f64 = 0.5;
/// A bar under this is silence: about −65 dBFS.
const SILENT_BAR: f32 = 0.004;
/// How much a moment counts in which a bar stood at its top.
const CLIPPED_SHARE: f64 = 0.1;
/// Where the open ends of the first and the last band are taken to lie, Hz: music has next to
/// nothing beyond.
const LOWEST_HZ: f64 = 30.0;
const HIGHEST_HZ: f64 = 18_000.0;
/// The points looked at within one band when the playing tuning is undone.
const LOOKS: usize = 4;

/// The points loudness is summed over: every twelfth of an octave from 20 Hz to 20.48 kHz.
const POINTS: usize = 121;
const POINTS_PER_OCTAVE: f64 = 12.0;
/// How far a peak may rise between two of those points, dB.
const PEAK_MARGIN_DB: f64 = 0.1;

fn point_hz(point: usize) -> f64 {
    20.0 * (point as f64 / POINTS_PER_OCTAVE).exp2()
}

/// Where band `band` begins and ends, Hz.
fn band_hz(band: usize) -> (f64, f64) {
    let low = if band == 0 {
        LOWEST_HZ
    } else {
        f64::from(BAND_EDGES_HZ[band])
    };
    let high = if band + 1 == NUM_BANDS {
        HIGHEST_HZ
    } else {
        f64::from(BAND_EDGES_HZ[band + 1])
    };
    (low, high)
}

/// The spectrum of the music that is playing, as the meter's bars tell it.
#[derive(Clone, Debug)]
pub struct Music {
    /// The energy heard in every band, the older the less. Only the proportions mean anything.
    energy: [f64; NUM_BANDS],
    /// How long there has been sound, seconds.
    heard: f64,
    /// How long ago the last of it was, seconds.
    quiet: f64,
}

impl Default for Music {
    fn default() -> Self {
        Self::new()
    }
}

impl Music {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            energy: [0.0; NUM_BANDS],
            heard: 0.0,
            quiet: f64::INFINITY,
        }
    }

    /// Look at the meter: `bars` as [`SpectrumAnalyser::bands`](crate::SpectrumAnalyser::bands)
    /// gives them, `removed_db` what the tuning that plays now does at a frequency, its preamp
    /// included, `dt` the seconds since the last look.
    pub fn hear(&mut self, bars: &SpectrumFrame, removed_db: impl Fn(f64) -> f64, dt: f64) {
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        let sounds = bars.iter().all(|bar| bar.is_finite())
            && bars.iter().any(|&bar| bar > SILENT_BAR)
            && bars.iter().all(|&bar| bar >= 0.0);
        if !sounds {
            self.quiet += dt;
            return;
        }
        self.quiet = 0.0;
        let look = dt.min(LONGEST_LOOK);
        self.heard += look;
        let clipped = bars.iter().any(|&bar| bar >= MAX_OUTPUT_VALUE * 0.999);
        let counts = look * if clipped { CLIPPED_SHARE } else { 1.0 };
        let kept = (-look / MEMORY_SECONDS).exp();
        for (band, (energy, &bar)) in self.energy.iter_mut().zip(bars).enumerate() {
            let scale = SENSITIVITY_FACTOR * DEFAULT_SENSITIVITY * BAND_WARP[band];
            let rms = f64::from(bar / scale);
            let (low, high) = band_hz(band);
            let raised: f64 = (0..LOOKS)
                .map(|look| {
                    let along = (look as f64 + 0.5) / LOOKS as f64;
                    let db = removed_db(low * (high / low).powf(along));
                    let db = if db.is_finite() { db } else { 0.0 };
                    10_f64.powf(db.clamp(-40.0, 40.0) / 10.0)
                })
                .sum();
            *energy = *energy * kept + counts * rms * rms * LOOKS as f64 / raised;
        }
    }

    /// Whether there was sound within the last two seconds.
    #[must_use]
    pub fn is_playing(&self) -> bool {
        self.quiet < REST_SECONDS
    }

    fn is_known(&self) -> bool {
        self.heard >= LEAST_SECONDS && self.energy.iter().any(|&energy| energy > 0.0)
    }

    /// What was heard, frozen: pink noise until there were three seconds of sound.
    #[must_use]
    pub fn weights(&self) -> Loudness {
        if !self.is_known() {
            return Loudness::pink();
        }
        Loudness::from_power(&self.power())
    }

    /// The power at every point of the loudness's grid. Ten bands are a staircase; a line through
    /// their middles is closer to music, and every band keeps the energy that was heard in it.
    fn power(&self) -> [f64; POINTS] {
        let most = self.energy.iter().copied().fold(0.0, f64::max);
        let mut middles = [0.0; NUM_BANDS];
        let mut density = [0.0; NUM_BANDS];
        for band in 0..NUM_BANDS {
            let (low, high) = band_hz(band);
            middles[band] = (low * high).sqrt().log2();
            density[band] =
                10.0 * (self.energy[band].max(most * 1e-8) / (high / low).log2()).log10();
        }
        let shape = |hz: f64| {
            let at = hz.log2();
            let right = middles.partition_point(|&middle| middle < at);
            let db = match right {
                // Beyond the outer middles the music falls away.
                0 => density[0] - 12.0 * (LOWEST_HZ.log2() - at).max(0.0),
                NUM_BANDS => density[NUM_BANDS - 1] - 9.0 * (at - middles[NUM_BANDS - 1]).max(0.0),
                right => {
                    let (a, b) = (middles[right - 1], middles[right]);
                    let t = (at - a) / (b - a);
                    density[right - 1] + t * (density[right] - density[right - 1])
                }
            };
            10_f64.powf(db / 10.0)
        };
        let band_of = |hz: f64| {
            (1..NUM_BANDS)
                .take_while(|&edge| hz >= f64::from(BAND_EDGES_HZ[edge]))
                .count()
        };
        let mut power = [0.0; POINTS];
        let mut sums = [0.0; NUM_BANDS];
        for (point, power) in power.iter_mut().enumerate() {
            *power = shape(point_hz(point));
            sums[band_of(point_hz(point))] += *power;
        }
        for (point, power) in power.iter_mut().enumerate() {
            let band = band_of(point_hz(point));
            *power *= self.energy[band].max(most * 1e-8) / sums[band].max(f64::MIN_POSITIVE);
        }
        power
    }

    /// How much of `line`, a change of the curve, the music that is playing lets hear: 1 for all of
    /// it, and 1 as well while the music is not known. `weights` say how much each knot matters.
    pub(super) fn coverage(&self, line: &Curve, weights: &Curve) -> f64 {
        /// How far under the loudest part of the music something is lost, dB.
        const DEPTH_DB: f64 = 40.0;
        if !self.is_known() {
            return 1.0;
        }
        let power = self.power();
        let at_knot = |knot: usize| {
            let point = (knot * POINTS_PER_OCTAVE as usize / 4).min(POINTS - 1);
            10.0 * (power[point] * k_weight(knot_hz(knot)))
                .max(f64::MIN_POSITIVE)
                .log10()
        };
        let loudest = (0..KNOTS).map(at_knot).fold(f64::NEG_INFINITY, f64::max);
        let (mut covered, mut all) = (0.0, 0.0);
        for (knot, (line, weight)) in line.iter().zip(weights).enumerate() {
            let matters = weight * line * line;
            all += matters;
            covered += matters * (1.0 - (loudest - at_knot(knot)) / DEPTH_DB).clamp(0.0, 1.0);
        }
        if all > 0.0 { covered / all } else { 1.0 }
    }
}

/// How loud filters make one piece of music: its spectrum, weighted as in BS.1770.
#[derive(Clone, Debug)]
pub struct Loudness {
    /// The share of every point of the grid; together 1.
    shares: [f64; POINTS],
}

impl Loudness {
    /// Pink noise: as much in every octave.
    #[must_use]
    pub fn pink() -> Self {
        Self::from_power(&[1.0; POINTS])
    }

    fn from_power(power: &[f64; POINTS]) -> Self {
        let mut shares = [0.0; POINTS];
        for (point, (share, power)) in shares.iter_mut().zip(power).enumerate() {
            *share = power * k_weight(point_hz(point));
        }
        let sum: f64 = shares.iter().sum();
        for share in &mut shares {
            *share /= sum;
        }
        Self { shares }
    }

    /// How much louder `filters` make it, dB, without any preamp.
    #[must_use]
    pub fn of(&self, filters: &[ProfileFilter]) -> f64 {
        self.loudness_and_peak(filters).0
    }

    /// [`Self::of`], and the most `filters` raise any frequency by, never under 0.
    fn loudness_and_peak(&self, filters: &[ProfileFilter]) -> (f64, f64) {
        let played = sections(filters, RATE);
        let gain = |sections: &[Coeffs], hz: f64, rate: f64| -> f64 {
            (sections.iter())
                .map(|section| section.power_at(hz, rate))
                .product()
        };
        let (mut sum, mut peak) = (0.0, 1.0_f64);
        for (point, share) in self.shares.iter().enumerate() {
            let gain = gain(&played, point_hz(point), RATE);
            sum += share * gain;
            peak = peak.max(gain);
        }
        // Where the grid does not look: a narrow filter's own middle, and the ends of the band, at
        // which a shelf reaches its full gain. And the treble at the highest rate, where filters
        // near the top keep the width they lose at 48 kHz, and add up to more.
        let corners = || {
            (filters.iter())
                .map(|filter| f64::from(filter.fc))
                .filter(|fc| fc.is_finite())
        };
        for hz in corners().chain(band_ends(RATE)) {
            peak = peak.max(gain(&played, hz, RATE));
        }
        let widest = sections(filters, HIGHEST_RATE);
        let treble = (0..POINTS).map(point_hz).filter(|&hz| hz > 2000.0);
        for hz in treble.chain(corners()).chain(band_ends(HIGHEST_RATE)) {
            peak = peak.max(gain(&widest, hz, HIGHEST_RATE));
        }
        let peak = 10.0 * peak.log10();
        let margin = if peak > 0.01 { PEAK_MARGIN_DB } else { 0.0 };
        let loudness = 10.0 * sum.max(f64::MIN_POSITIVE).log10();
        (loudness, peak + margin)
    }

    /// The level at which all of `variants` can play equally loud: that of the one that is quietest
    /// at its own full headroom, dB against the music untouched, never above 0.
    #[must_use]
    pub fn level(&self, variants: &[Vec<ProfileFilter>]) -> f64 {
        (variants.iter())
            .map(|filters| {
                let (loudness, peak) = self.loudness_and_peak(filters);
                loudness - peak
            })
            .fold(0.0, f64::min)
    }

    /// The preamp `filters` play at `level` with, dB. For every variant the level was found from it
    /// is at most what keeps them from raising any frequency above its input.
    #[must_use]
    pub fn preamp(&self, level: f64, filters: &[ProfileFilter]) -> f32 {
        let preamp = level - self.of(filters);
        if preamp.is_finite() {
            (preamp as f32).clamp(*PREAMP_DB.start(), 0.0)
        } else {
            0.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::correction::{CHECKED_RATES, design};
    use crossfx_core::calibration::{FilterKind, ProfileSpec};

    fn filter(kind: FilterKind, fc: f32, gain_db: f32, q: f32) -> ProfileFilter {
        ProfileFilter {
            kind,
            fc,
            gain_db,
            q,
        }
    }

    /// The bars of music with this energy in every band, seen behind `playing` with this preamp.
    fn bars(energy: &[f64; NUM_BANDS], gain_db: impl Fn(f64) -> f64) -> SpectrumFrame {
        let mut bars = [0.0; NUM_BANDS];
        for (band, bar) in bars.iter_mut().enumerate() {
            let (low, high) = band_hz(band);
            let gain = 10_f64.powf(gain_db((low * high).sqrt()) / 20.0);
            *bar = (4.5 * f64::from(BAND_WARP[band]) * energy[band].sqrt() * gain).min(1.0) as f32;
        }
        bars
    }

    fn typical() -> [f64; NUM_BANDS] {
        // Falling towards the treble, quiet enough for no bar to reach its top.
        std::array::from_fn(|band| 2e-3 * 10_f64.powf(-0.25 * band as f64))
    }

    fn shares_by_band(loudness: &Loudness) -> [f64; NUM_BANDS] {
        let mut sums = [0.0; NUM_BANDS];
        for (point, share) in loudness.shares.iter().enumerate() {
            let hz = point_hz(point);
            let band = (1..NUM_BANDS)
                .take_while(|&edge| hz >= f64::from(BAND_EDGES_HZ[edge]))
                .count();
            sums[band] += share / k_weight(hz);
        }
        let all: f64 = sums.iter().sum();
        sums.map(|sum| sum / all)
    }

    #[test]
    fn the_spectrum_is_what_was_in_the_music_before_the_warp_and_the_tuning() {
        let energy = typical();
        let all: f64 = energy.iter().sum();
        // A gain that is the same all through a band can be undone exactly.
        let step = |hz: f64| if hz < 1333.0 { -6.0 } else { 3.0 };
        for tuned in [false, true] {
            let mut music = Music::new();
            let gain = |hz: f64| if tuned { step(hz) } else { 0.0 };
            for _ in 0..200 {
                music.hear(&bars(&energy, gain), gain, 0.05);
            }
            for (heard, meant) in shares_by_band(&music.weights()).iter().zip(energy) {
                assert!(
                    (10.0 * (heard / (meant / all)).log10()).abs() < 0.3,
                    "{heard} {meant}"
                );
            }
        }
    }

    #[test]
    fn until_three_seconds_of_sound_it_is_pink_noise() {
        let mut music = Music::new();
        let pink = Loudness::pink().shares;
        assert!(!music.is_playing());
        for _ in 0..29 {
            music.hear(&bars(&typical(), |_| 0.0), |_| 0.0, 0.1);
        }
        assert!(music.is_playing());
        assert_eq!(music.weights().shares, pink);
        for _ in 0..2 {
            music.hear(&bars(&typical(), |_| 0.0), |_| 0.0, 0.1);
        }
        assert_ne!(music.weights().shares, pink);
    }

    #[test]
    fn a_rest_is_no_end_and_silence_teaches_nothing() {
        let mut music = Music::new();
        for _ in 0..50 {
            music.hear(&bars(&typical(), |_| 0.0), |_| 0.0, 0.1);
        }
        let before = music.weights().shares;
        for _ in 0..19 {
            music.hear(&[0.0; NUM_BANDS], |_| 0.0, 0.1);
        }
        assert!(music.is_playing());
        music.hear(&[0.0; NUM_BANDS], |_| 0.0, 0.2);
        assert!(!music.is_playing());
        assert_eq!(music.weights().shares, before);
    }

    #[test]
    fn a_moment_at_the_top_of_the_bars_hardly_counts() {
        let mut music = Music::new();
        let loud = typical().map(|energy| energy * 60.0);
        for _ in 0..60 {
            music.hear(&bars(&typical(), |_| 0.0), |_| 0.0, 0.05);
            music.hear(&bars(&loud, |_| 0.0), |_| 0.0, 0.001);
        }
        let all: f64 = typical().iter().sum();
        for (heard, meant) in shares_by_band(&music.weights()).iter().zip(typical()) {
            assert!((10.0 * (heard / (meant / all)).log10()).abs() < 1.0);
        }
    }

    #[test]
    fn broken_numbers_change_nothing_lasting() {
        let mut music = Music::new();
        for bad in [f32::NAN, f32::INFINITY, -1.0] {
            let mut broken = bars(&typical(), |_| 0.0);
            broken[3] = bad;
            music.hear(&broken, |_| 0.0, 0.1);
        }
        assert!(!music.is_playing());
        for dt in [f64::NAN, f64::INFINITY, -5.0, 0.0] {
            music.hear(&bars(&typical(), |_| 0.0), |_| f64::NAN, dt);
        }
        for _ in 0..40 {
            music.hear(&bars(&typical(), |_| 0.0), |_| f64::NEG_INFINITY, 0.1);
        }
        assert!((music.weights().shares.iter()).all(|share| share.is_finite() && *share >= 0.0));
    }

    #[test]
    fn a_plain_gain_in_every_band_is_as_loud_as_it_is() {
        let loudness = Loudness::pink();
        assert!(loudness.of(&[]).abs() < 1e-9);
        let shelf = [filter(FilterKind::HighShelf, 10.0, -6.0, 0.7)];
        let of = loudness.of(&shelf);
        assert!((of + 6.0).abs() < 0.1, "{of}");
    }

    #[test]
    fn variants_are_equally_loud_and_none_needs_more_than_its_headroom() {
        let variants: Vec<Vec<ProfileFilter>> = (-6..=6)
            .map(|step| {
                let gain = step as f32 * 1.5;
                vec![
                    filter(FilterKind::LowShelf, 90.0, gain, 0.7),
                    filter(FilterKind::Peak, 7000.0, -gain / 3.0, 11.0),
                    filter(FilterKind::HighShelf, 10_200.0, -gain / 2.0, 0.7),
                ]
            })
            .chain([vec![]])
            .collect();
        let mut music = Music::new();
        for _ in 0..100 {
            music.hear(&bars(&typical(), |_| 0.0), |_| 0.0, 0.1);
        }
        for loudness in [Loudness::pink(), music.weights()] {
            let level = loudness.level(&variants);
            assert!(level < 0.0);
            for filters in &variants {
                let preamp = loudness.preamp(level, filters);
                assert!((loudness.of(filters) + f64::from(preamp) - level).abs() < 0.01);
                let spec = ProfileSpec::new(filters, preamp).unwrap();
                for rate in CHECKED_RATES {
                    let played = design(&spec, rate).unwrap().preamp_db;
                    assert!((played - f64::from(preamp)).abs() < 1e-3, "{rate} {played}");
                }
            }
        }
        assert_eq!(Loudness::pink().level(&[]), 0.0);
        assert_eq!(Loudness::pink().preamp(f64::NAN, &[]), 0.0);
    }
}
