//! The headphones tuned by ear (the design of 1.3.5): what the pages of the window ask, and what
//! filters come of the answers. Arithmetic only: no clock, no sound, no words of the interface.
//!
//! * [`sweep`]: a soft tone glides through the treble, the listener marks where it jumps out or
//!   disappears, and every mark becomes one narrow filter.
//! * [`balance`]: the listener moves a slider under their own music, a few broad questions in turn,
//!   and the answers become [`BANDS`](balance::BANDS) broad filters.
//! * [`music`]: what the music that is playing consists of, so that every position of one slider is
//!   equally loud.
//!
//! Both kinds of filters play as one profile behind the headphones' own, so together they have to
//! be a profile that can be designed at every rate: [`together`].
//!
//! The answers say something of a person's hearing and taste. Nothing here logs, and what holds
//! them prints itself without them.
//!
//! The method (a gaussian mixture over the wanted curve, the questions that tell the most about it,
//! the reading of the sweep's marks) is ported from unveil-eq by EduardR02,
//! <https://github.com/EduardR02/unveil-eq>, MIT License, Copyright (c) 2026 EduardR02.

pub mod balance;
pub mod music;
pub mod sweep;

pub use balance::{Balance, Question, Region};
pub use music::{Loudness, Music};
pub use sweep::{Heard, Mark, Refusal};

use crossfx_core::calibration::{
    FilterKind, LOWEST_NEEDED_PREAMP_DB, MOST_SWEEP_FILTERS, MOST_TONE_FILTERS, ProfileFilter,
    ProfileSpec,
};

use crate::correction::{self, CHECKED_RATES, Coeffs, HIGHEST_FC_SHARE, Refused};

/// The points a curve is kept at: every quarter of an octave from 20 Hz to 20.48 kHz.
pub const KNOTS: usize = 41;
/// Those points in an octave.
const KNOTS_PER_OCTAVE: f64 = 4.0;
/// A curve, dB at every knot.
pub type Curve = [f64; KNOTS];

/// The rate the curves are computed at. At another one only the top of the treble differs.
const RATE: f64 = 48_000.0;
/// The highest rate a tuning is checked at.
const HIGHEST_RATE: f64 = 192_000.0;

/// The frequency of a knot, Hz.
#[must_use]
pub fn knot_hz(knot: usize) -> f64 {
    20.0 * (knot as f64 / KNOTS_PER_OCTAVE).exp2()
}

/// The sections of `filters` at `rate`; one that is out of range or too high plays nothing, as in
/// the stage itself.
fn sections(filters: &[ProfileFilter], rate: f64) -> Vec<Coeffs> {
    (filters.iter())
        .filter(|filter| filter.is_valid() && f64::from(filter.fc) <= HIGHEST_FC_SHARE * rate)
        .map(|filter| {
            Coeffs::design(
                filter.kind,
                f64::from(filter.fc),
                f64::from(filter.gain_db),
                f64::from(filter.q),
                rate,
            )
        })
        .collect()
}

/// What `filters` do at `hz`, dB: at 48 kHz and without any preamp. For the curve on a page.
#[must_use]
pub fn response_db(filters: &[ProfileFilter], hz: f64) -> f64 {
    if !hz.is_finite() {
        return 0.0;
    }
    correction::filters_db(&sections(filters, RATE), hz.clamp(0.0, 0.5 * RATE), RATE)
}

/// The highest Q (a hair over 1/√2) at which a shelf rises to its gain without passing it.
const SMOOTH_SHELF_Q: f32 = 0.7072;

/// How much preamp `filters` need at most over [`CHECKED_RATES`], as `Err` when it is more than a
/// profile may need (`f64::INFINITY` when they are no profile at all).
fn check(filters: &[ProfileFilter]) -> Result<(), f64> {
    let Some(spec) = ProfileSpec::new(filters, 0.0) else {
        return Err(f64::INFINITY);
    };
    // The full search takes milliseconds at every rate, and a slider asks often. A filter without a
    // hump of its own raises nothing by more than its gain, so gains that cannot add up to the limit
    // need no search; nor do wide filters that stay well clear of it at the knots, at their own
    // frequencies and at the ends of the band, between which they hold no surprise.
    const CLEAR_DB: f64 = 1.0;
    const WIDE_Q: f32 = 1.5;
    let most = -f64::from(LOWEST_NEEDED_PREAMP_DB);
    let is_peak = |filter: &ProfileFilter| filter.kind == FilterKind::Peak;
    if (filters.iter()).all(|filter| is_peak(filter) || filter.q <= SMOOTH_SHELF_Q) {
        let sum: f64 = (filters.iter())
            .map(|filter| f64::from(filter.gain_db).max(0.0))
            .sum();
        if sum < most {
            return Ok(());
        }
        if filters.iter().all(|filter| filter.q <= WIDE_Q) {
            // At 48 kHz, and at the highest rate, where the treble's filters keep the width they lose
            // near half a lower one, and add up to more.
            let highest = ([RATE, HIGHEST_RATE].into_iter())
                .flat_map(|rate| {
                    let sections = sections(filters, rate);
                    (0..KNOTS)
                        .map(knot_hz)
                        .chain(filters.iter().map(|filter| f64::from(filter.fc)))
                        .chain(correction::band_ends(rate))
                        .map(move |hz| correction::filters_db(&sections, hz, rate))
                })
                .fold(0.0, f64::max);
            if highest < most - CLEAR_DB {
                return Ok(());
            }
        }
    }
    let mut worst: f64 = 0.0;
    for rate in CHECKED_RATES {
        match correction::design(&spec, rate) {
            Ok(_) => {}
            Err(Refused::TooMuchBoost { needed_db }) => worst = worst.max(-needed_db),
            Err(Refused::Unstable) => return Err(f64::INFINITY),
        }
    }
    if worst > 0.0 { Err(worst) } else { Ok(()) }
}

/// Whether these filters play as one profile at every rate the self-test checks.
#[must_use]
pub fn is_designable(filters: &[ProfileFilter]) -> bool {
    check(filters).is_ok()
}

/// The share of their gains with which `filters` can be designed: 1 nearly always.
fn designable_share(filters: &[ProfileFilter]) -> f64 {
    let mut share = 1.0;
    for _ in 0..8 {
        match check(&scaled(filters, share)) {
            Ok(()) => return share,
            // The decibels of these filters grow very nearly in step with their gains.
            Err(needed) if needed.is_finite() => {
                share *= 0.99 * -f64::from(LOWEST_NEEDED_PREAMP_DB) / needed;
            }
            Err(_) => return 0.0,
        }
    }
    0.0
}

fn scaled(filters: &[ProfileFilter], share: f64) -> Vec<ProfileFilter> {
    if share >= 1.0 {
        return filters.to_vec();
    }
    (filters.iter())
        .map(|filter| ProfileFilter {
            gain_db: (f64::from(filter.gain_db) * share) as f32,
            ..*filter
        })
        .collect()
}

/// The sweep's filters and the tonal balance's as they can play together: as they are nearly
/// always, and both turned down by the same share where their boosts would add up to a profile that
/// is refused. A filter that is out of range, and more than either part may have, is left out.
#[must_use]
pub fn together(
    sweep: &[ProfileFilter],
    tone: &[ProfileFilter],
) -> (Vec<ProfileFilter>, Vec<ProfileFilter>) {
    let usable = |filters: &[ProfileFilter], most: usize| -> Vec<ProfileFilter> {
        (filters.iter().copied())
            .filter(ProfileFilter::is_valid)
            .take(most)
            .collect()
    };
    let (sweep, tone) = (
        usable(sweep, MOST_SWEEP_FILTERS),
        usable(tone, MOST_TONE_FILTERS),
    );
    let share = designable_share(&[sweep.as_slice(), tone.as_slice()].concat());
    (scaled(&sweep, share), scaled(&tone, share))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn filter(kind: FilterKind, fc: f32, gain_db: f32, q: f32) -> ProfileFilter {
        ProfileFilter {
            kind,
            fc,
            gain_db,
            q,
        }
    }

    #[test]
    fn the_knots_run_from_20_hz_to_20_khz_in_quarters_of_an_octave() {
        assert_eq!(knot_hz(0), 20.0);
        assert!((knot_hz(4) - 40.0).abs() < 1e-9);
        assert!((knot_hz(KNOTS - 1) - 20_480.0).abs() < 1e-6);
    }

    #[test]
    fn a_response_is_the_sum_of_its_filters_and_bad_input_does_nothing() {
        let peak = filter(FilterKind::Peak, 1000.0, 4.0, 1.0);
        assert!((response_db(&[peak], 1000.0) - 4.0).abs() < 1e-9);
        assert!((response_db(&[peak, peak], 1000.0) - 8.0).abs() < 1e-9);
        assert_eq!(response_db(&[], 1000.0), 0.0);
        assert_eq!(response_db(&[peak], f64::NAN), 0.0);
        let bad = filter(FilterKind::Peak, f32::NAN, 4.0, 1.0);
        assert_eq!(response_db(&[bad], 1000.0), 0.0);
        assert!(response_db(&[peak], 1e9).is_finite());
    }

    #[test]
    fn what_boosts_too_much_together_is_turned_down_until_every_rate_designs_it() {
        let sweep = [filter(FilterKind::Peak, 9000.0, 3.0, 4.0); MOST_SWEEP_FILTERS];
        let tone = [filter(FilterKind::Peak, 9000.0, 9.0, 1.0); MOST_TONE_FILTERS];
        let both = [sweep.as_slice(), tone.as_slice()].concat();
        assert!(!is_designable(&both));
        let (a, b) = together(&sweep, &tone);
        assert_eq!((a.len(), b.len()), (MOST_SWEEP_FILTERS, MOST_TONE_FILTERS));
        let spec = ProfileSpec::new(&[a.as_slice(), b.as_slice()].concat(), 0.0).unwrap();
        for rate in CHECKED_RATES {
            assert!(correction::design(&spec, rate).is_ok(), "{rate}");
        }
        // No more than needed, and in the same proportion.
        assert!(response_db(spec.filters(), 9000.0) > 14.0);
        assert!((a[0].gain_db / b[0].gain_db - 3.0 / 9.0).abs() < 1e-4);
    }

    #[test]
    fn what_can_play_together_is_left_alone_and_what_is_broken_is_left_out() {
        let good = filter(FilterKind::LowShelf, 60.0, 5.0, 0.7);
        let bad = filter(FilterKind::Peak, 1000.0, f32::INFINITY, 1.0);
        let (sweep, tone) = together(&[bad, good], &[good; 20]);
        assert_eq!(sweep.len(), 1);
        assert_eq!(tone.len(), MOST_TONE_FILTERS);
        assert_eq!(together(&[good], &[good]), (vec![good], vec![good]));
        assert_eq!(together(&[], &[]), (vec![], vec![]));
    }

    #[test]
    fn the_quick_check_lets_nothing_through_that_the_design_refuses() {
        let (mut state, mut close) = (7_u32, 0);
        let mut dice = |low: f32, high: f32| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            low + (high - low) * (state >> 8) as f32 / (1 << 24) as f32
        };
        for round in 0..400 {
            // Half of them as wide as the tonal balance's, half with the sweep's narrow ones.
            let (narrowest, highest) = if round % 2 == 0 {
                (1.5, 4.5)
            } else {
                (12.0, 6.0)
            };
            let filters: Vec<ProfileFilter> = (0..MOST_TONE_FILTERS + MOST_SWEEP_FILTERS)
                .map(|place| {
                    let hz = 20.0 * dice(0.0, 9.9).exp2();
                    match place {
                        0 => filter(FilterKind::LowShelf, hz, dice(-2.0, 9.0), dice(0.3, 0.707)),
                        1 => filter(FilterKind::HighShelf, hz, dice(-2.0, 9.0), dice(0.3, 0.707)),
                        _ => filter(
                            FilterKind::Peak,
                            hz,
                            dice(-2.0, highest),
                            dice(0.5, narrowest),
                        ),
                    }
                })
                .collect();
            let spec = ProfileSpec::new(&filters, 0.0).unwrap();
            let designed =
                (CHECKED_RATES.iter()).all(|&rate| correction::design(&spec, rate).is_ok());
            assert_eq!(is_designable(&filters), designed, "{round}");
            close += u32::from(!designed);
        }
        assert!((40..360).contains(&close), "{close}");
    }
}
