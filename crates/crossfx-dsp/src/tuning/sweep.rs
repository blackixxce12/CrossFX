//! The sweep: a soft tone glides through the treble, the listener holds a key where it jumps out or
//! sinks away, and every such place becomes one narrow filter.
//!
//! What headphones do between 2 and 12 kHz differs from ear to ear by many decibels over a fraction
//! of an octave, and no profile measured on a dummy head knows it. A tone that glides evenly shows
//! it as a jump in loudness.
//!
//! **A key comes late.** Nobody presses the moment they hear something: [`REACTION_SECONDS`] are
//! taken off both ends. For a falling sweep that moves the mark up rather than down, which
//! [`sweep_hz`] sees to by itself.
//!
//! **Cuts are trusted, boosts hardly.** A place that is too loud can be turned down without harm.
//! One that is too quiet may be a cancellation in the ear, which swallows whatever is put into it,
//! or simply the end of one's hearing: neither is raised ([`Mark::refusal`]), and what is raised is
//! raised by 3 dB at most a mark.
//!
//! The reading of a hold and a tap, the reaction, the first guess of a mark's depth, the refusals
//! and the round about a mark are ported from unveil-eq by EduardR02,
//! <https://github.com/EduardR02/unveil-eq>, MIT License, Copyright (c) 2026 EduardR02.

use crossfx_core::calibration::{
    FilterKind, MOST_SWEEP_FILTERS, ProfileFilter, SWEEP_LEAST, SWEEP_STEPS, SWEEP_TOP, SweepSound,
};

use super::{designable_share, response_db, scaled};
use crate::probe::{sweep_hz, sweep_seconds};

/// How long after hearing it a listener presses or lets go, seconds.
pub const REACTION_SECONDS: f64 = 0.190;
/// A press shorter than this is a tap: it means the place the tone stood at, and says nothing of how
/// wide it is.
const TAP_SECONDS: f64 = 0.25;

/// Where the sweep begins, and the highest it goes, Hz; and as a share of the rate.
const LOW_HZ: f64 = 1000.0;
const HIGH_HZ: f64 = 16_000.0;
const HIGHEST_SHARE: f64 = 0.42;

/// A mark's width, octaves.
const WIDTH_OCT: std::ops::RangeInclusive<f64> = 0.125..=1.0;
/// The deepest cut, the highest boost and the least of either, dB.
const DEEPEST_DB: f64 = -9.0;
const HIGHEST_DB: f64 = 3.0;
const LEAST_DB: f64 = 0.5;
/// One step deeper or shallower for a cut and for a boost, dB; one step sideways, octaves; and one
/// step in width, a factor.
const CUT_STEP_DB: f64 = 1.0;
const BOOST_STEP_DB: f64 = 0.5;
const STEP_OCT: f64 = 1.0 / 24.0;
const WIDTH_STEP: f64 = 1.25;

/// The deepest and the highest that marks at one place come to together, dB: marks made on a second
/// round are heard through those of the first, so they add up.
const DEEPEST_SUM_DB: f64 = -12.0;
const HIGHEST_SUM_DB: f64 = 6.0;

/// Where a narrow dip is most likely a cancellation at the ear, Hz, and how narrow, octaves.
const NULL_HZ: std::ops::RangeInclusive<f64> = 6500.0..=10_500.0;
const NULL_WIDTH_OCT: f64 = 1.0 / 3.0;
/// How close to the top of the sweep a dip counts as the end of what is heard there, octaves: what
/// the sweep covers within the reaction, and a thirty-second of an octave.
const EDGE_OCT: f64 = 1.0 / 16.0;

/// What the listener heard the tone do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Heard {
    /// It jumped out.
    Louder,
    /// It sank away.
    Quieter,
}

/// Why a mark is not raised.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// A narrow dip where the ear itself cancels sound: raising it does nothing but distort.
    Null,
    /// It fades out at the top of the sweep and does not come back: the end of one's hearing.
    Edge,
}

/// One place of the sweep and what to do about it.
#[derive(Clone, Copy, PartialEq)]
pub struct Mark {
    /// The middle, Hz.
    pub hz: f64,
    /// From edge to edge, octaves; the filter does half its work at the edges.
    pub width_oct: f64,
    /// What it is changed by, dB: a cut when it is below 0.
    pub db: f64,
}

/// Without its numbers: they say what this person hears.
impl std::fmt::Debug for Mark {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Mark(..)")
    }
}

impl Mark {
    /// A mark within all limits, whatever it is made from.
    fn new(hz: f64, width_oct: f64, db: f64) -> Self {
        let or = |value: f64, otherwise: f64| if value.is_finite() { value } else { otherwise };
        let db = or(db, 0.0);
        Self {
            hz: or(hz, LOW_HZ).clamp(LOW_HZ, HIGH_HZ),
            width_oct: or(width_oct, *WIDTH_OCT.start())
                .clamp(*WIDTH_OCT.start(), *WIDTH_OCT.end()),
            db: if db > 0.0 {
                db.clamp(LEAST_DB, HIGHEST_DB)
            } else {
                db.clamp(DEEPEST_DB, -LEAST_DB)
            },
        }
    }

    /// The mark of a key held from `pressed` to `released`, seconds from the beginning of the
    /// sweep's sound.
    #[must_use]
    pub fn caught(sweep: &SweepSound, pressed: f64, released: f64, heard: Heard) -> Self {
        /// The places looked at through a hold: a round may turn within it.
        const LOOKS: u32 = 64;
        let time = |seconds: f64| {
            let seconds = if seconds.is_finite() { seconds } else { 0.0 };
            (seconds - REACTION_SECONDS).clamp(0.0, sweep_seconds(sweep))
        };
        let (from, to) = (time(pressed), time(released.max(pressed)));
        let (hz, width) = if released - pressed >= TAP_SECONDS {
            let (mut low, mut high) = (f64::INFINITY, 0.0_f64);
            for look in 0..=LOOKS {
                let hz = sweep_hz(
                    sweep,
                    from + (to - from) * f64::from(look) / f64::from(LOOKS),
                );
                low = low.min(hz);
                high = high.max(hz);
            }
            let width = (high / low).log2();
            let top = SweepSound::hz(f64::from(sweep.high));
            let widest = *WIDTH_OCT.end();
            let hz =
                if heard == Heard::Quieter && width > widest && high >= top * (-EDGE_OCT).exp2() {
                    // Too wide for one mark. One that fades out at the top has to go on reaching the
                    // top, or it would not be known for what it is.
                    high * (-0.5 * widest).exp2()
                } else {
                    (low * high).sqrt()
                };
            (hz, width)
        } else {
            (sweep_hz(sweep, from), *WIDTH_OCT.start())
        };
        let db = match heard {
            Heard::Louder => -3.0,
            // The narrower, the more careful: 1 dB for a tap, 2 dB from a third of an octave.
            Heard::Quieter => {
                let least = *WIDTH_OCT.start();
                1.0 + ((width - least) / (NULL_WIDTH_OCT - least)).clamp(0.0, 1.0)
            }
        };
        Self::new(hz, width, db)
    }

    fn by_db(self, steps: f64) -> Self {
        // A step never turns a cut into a boost: the least of either is where it stops.
        let db = if self.db > 0.0 {
            (self.db + steps * BOOST_STEP_DB).max(LEAST_DB)
        } else {
            (self.db - steps * CUT_STEP_DB).min(-LEAST_DB)
        };
        Self::new(self.hz, self.width_oct, db)
    }

    /// One step more of what it does.
    #[must_use]
    pub fn stronger(self) -> Self {
        self.by_db(1.0)
    }

    /// One step less of it.
    #[must_use]
    pub fn weaker(self) -> Self {
        self.by_db(-1.0)
    }

    /// One step down in frequency.
    #[must_use]
    pub fn lower(self) -> Self {
        Self::new(self.hz * (-STEP_OCT).exp2(), self.width_oct, self.db)
    }

    /// One step up in frequency.
    #[must_use]
    pub fn higher(self) -> Self {
        Self::new(self.hz * STEP_OCT.exp2(), self.width_oct, self.db)
    }

    #[must_use]
    pub fn wider(self) -> Self {
        Self::new(self.hz, self.width_oct * WIDTH_STEP, self.db)
    }

    #[must_use]
    pub fn narrower(self) -> Self {
        Self::new(self.hz, self.width_oct / WIDTH_STEP, self.db)
    }

    /// Why this mark is not raised, if it is not; `top_hz` is the top of the whole sweep
    /// ([`once`]), never that of a round, whose end says nothing of hearing. Only boosts are refused:
    /// a cut is safe wherever it is.
    #[must_use]
    pub fn refusal(&self, top_hz: f64) -> Option<Refusal> {
        if self.db <= 0.0 {
            return None;
        }
        let edge = self.hz * (0.5 * self.width_oct).exp2();
        if edge >= top_hz * (-EDGE_OCT).exp2() {
            return Some(Refusal::Edge);
        }
        self.is_null().then_some(Refusal::Null)
    }

    fn is_null(&self) -> bool {
        self.db > 0.0 && self.width_oct <= NULL_WIDTH_OCT + 1e-9 && NULL_HZ.contains(&self.hz)
    }

    /// The filter that does it.
    #[must_use]
    pub fn filter(&self) -> ProfileFilter {
        // The Q of a peak whose half-gain points lie `width_oct` apart. Near half the rate a digital
        // peak comes out narrower than its Q says; at 48 kHz, which most devices run at, this makes
        // up for it, though not past half again as wide, for the sake of the higher rates.
        let mark = Self::new(self.hz, self.width_oct, self.db);
        let turn = std::f64::consts::TAU * mark.hz / super::RATE;
        let squeeze = (turn / turn.sin()).clamp(1.0, 1.5);
        let q = 0.5 / (0.5 * std::f64::consts::LN_2 * mark.width_oct * squeeze).sinh();
        ProfileFilter {
            kind: FilterKind::Peak,
            fc: mark.hz.round() as f32,
            gain_db: hundredths(mark.db),
            q: hundredths(q),
        }
    }

    /// The round to look at this mark closely with: there and back over it and a quarter of an
    /// octave on either side, never above `top_hz`.
    #[must_use]
    pub fn around(&self, noise: bool, top_hz: f64) -> SweepSound {
        const SHOULDER_OCT: f64 = 0.25;
        let mark = Self::new(self.hz, self.width_oct, self.db);
        let reach = (0.5 * mark.width_oct + SHOULDER_OCT).exp2();
        between(
            mark.hz / reach,
            (mark.hz * reach).min(top_hz),
            Sweeps {
                falls: false,
                noise,
                round: true,
            },
        )
    }
}

/// How a sweep goes.
struct Sweeps {
    falls: bool,
    noise: bool,
    round: bool,
}

/// The sweep from `low_hz` to `high_hz`, neither end beyond it, as long as there is one so short.
fn between(low_hz: f64, high_hz: f64, how: Sweeps) -> SweepSound {
    let mut high = SweepSound::step(high_hz);
    if SweepSound::hz(f64::from(high)) > high_hz * (1.0 + 1e-9) {
        high = high.saturating_sub(1);
    }
    let high = high.clamp(SWEEP_LEAST, SWEEP_TOP);
    SweepSound {
        low: SweepSound::step(low_hz).min(high - SWEEP_LEAST),
        high,
        falls: how.falls,
        noise: how.noise,
        round: how.round,
    }
}

/// The sweep once through: from 1 kHz to 16 kHz, or to 0.42 of the rate where that is lower.
#[must_use]
pub fn once(rate: f64, falls: bool, noise: bool) -> SweepSound {
    let top = if rate.is_finite() {
        (HIGHEST_SHARE * rate).clamp(0.0, HIGH_HZ)
    } else {
        HIGH_HZ
    };
    let low = f64::from(SWEEP_STEPS) * (LOW_HZ / crossfx_core::calibration::SWEEP_BASE_HZ).log2();
    // Rounded up, so that no mark at the bottom lies under the limit.
    between(
        SweepSound::hz(low.ceil()),
        top,
        Sweeps {
            falls,
            noise,
            round: false,
        },
    )
}

fn hundredths(value: f64) -> f32 {
    ((value * 100.0).round() / 100.0) as f32
}

/// The filters of `marks` at `strength`, 0 for nothing to 1 for all of it: at most
/// [`MOST_SWEEP_FILTERS`], and always ones a profile can be designed from. A narrow dip that is
/// probably a cancellation is left out here too; what fades out at the top only the caller can tell,
/// who knows the sweep ([`Mark::refusal`]).
#[must_use]
pub fn filters(marks: &[Mark], strength: f64) -> Vec<ProfileFilter> {
    let strength = if strength.is_finite() {
        strength.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mut filters: Vec<ProfileFilter> = (marks.iter())
        .filter(|mark| !mark.is_null())
        .take(MOST_SWEEP_FILTERS)
        .map(Mark::filter)
        .collect();
    // Marks at one place add up; hold them to what one place may come to. The boosts and the cuts
    // each in proportion, so that no mark is singled out.
    let at_marks = |filters: &[ProfileFilter]| {
        (filters.iter())
            .map(|filter| response_db(filters, f64::from(filter.fc)))
            .fold((0.0_f64, 0.0_f64), |(low, high), db| {
                (low.min(db), high.max(db))
            })
    };
    for _ in 0..4 {
        let (low, high) = at_marks(&filters);
        let (cut, boost) = (
            (DEEPEST_SUM_DB / low.min(DEEPEST_SUM_DB)).min(1.0),
            (HIGHEST_SUM_DB / high.max(HIGHEST_SUM_DB)).min(1.0),
        );
        if cut >= 1.0 && boost >= 1.0 {
            break;
        }
        for filter in &mut filters {
            let share = if filter.gain_db < 0.0 { cut } else { boost };
            filter.gain_db = (f64::from(filter.gain_db) * share) as f32;
        }
    }
    for filter in &mut filters {
        filter.gain_db = hundredths(f64::from(filter.gain_db) * strength);
    }
    filters.retain(|filter| filter.gain_db.abs() >= 0.05);
    let share = designable_share(&filters);
    scaled(&filters, share)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::correction::{CHECKED_RATES, design};
    use crossfx_core::calibration::{ProfileSpec, TUNING_GAIN_DB};

    fn octaves(a: f64, b: f64) -> f64 {
        (a / b).log2().abs()
    }

    /// When a sweep once through stands at `hz`.
    fn time_of(sweep: &SweepSound, hz: f64) -> f64 {
        let along = (hz / SweepSound::hz(f64::from(sweep.low))).log2() / sweep.octaves();
        sweep_seconds(sweep) * if sweep.falls { 1.0 - along } else { along }
    }

    #[test]
    fn a_hold_from_known_places_lands_on_them_both_ways() {
        for rate in [44_100.0, 48_000.0, 192_000.0] {
            for falls in [false, true] {
                let sweep = once(rate, falls, false);
                for (low, high) in [(2000.0, 2600.0), (5000.0, 6000.0), (8000.0, 12_000.0)] {
                    let (first, last) = if falls { (high, low) } else { (low, high) };
                    let mark = Mark::caught(
                        &sweep,
                        time_of(&sweep, first) + REACTION_SECONDS,
                        time_of(&sweep, last) + REACTION_SECONDS,
                        Heard::Louder,
                    );
                    let middle = f64::sqrt(low * high);
                    assert!(octaves(mark.hz, middle) < 0.01, "{low} {falls}");
                    assert!((mark.width_oct - octaves(high, low)).abs() < 0.01);
                    assert_eq!(mark.db, -3.0);
                }
            }
        }
    }

    #[test]
    fn a_reaction_that_differs_from_the_usual_stays_within_a_tenth_of_an_octave() {
        for falls in [false, true] {
            let sweep = once(48_000.0, falls, true);
            for hz in [1500.0, 3000.0, 7000.0, 13_000.0] {
                for reaction in [0.05, 0.19, 0.4, 0.7] {
                    let pressed = time_of(&sweep, hz) + reaction;
                    let tap = Mark::caught(&sweep, pressed, pressed + 0.1, Heard::Louder);
                    assert!(octaves(tap.hz, hz) < 0.1, "{hz} {reaction}");
                    assert_eq!(tap.width_oct, 0.125);
                }
            }
        }
    }

    #[test]
    fn a_hold_through_the_turn_of_a_round_covers_what_was_passed() {
        let mark = Mark::new(6000.0, 0.5, -4.0);
        let round = mark.around(false, 16_000.0);
        assert!(round.is_known() && round.round);
        let top = SweepSound::hz(f64::from(round.high));
        // Three octaves in nine seconds: the turn comes after `way` seconds.
        let way = (round.octaves() * 3.0).max(1.5);
        let held = Mark::caught(&round, way - 0.6 + 0.19, way + 0.3 + 0.19, Heard::Louder);
        let edge = held.hz * (0.5 * held.width_oct).exp2();
        assert!(octaves(edge, top) < 0.02);
        assert!((held.width_oct - 0.6 * round.octaves() / way).abs() < 0.02);
    }

    #[test]
    fn odd_times_give_a_mark_within_its_limits() {
        let sweep = once(48_000.0, false, false);
        for (pressed, released) in [
            (f64::NAN, 1.0),
            (1.0, f64::NAN),
            (-5.0, -4.0),
            (0.0, 0.05),
            (5.0, 1.0),
            (0.0, 1e9),
            (1e9, 2e9),
            (f64::NEG_INFINITY, f64::INFINITY),
        ] {
            for heard in [Heard::Louder, Heard::Quieter] {
                let mark = Mark::caught(&sweep, pressed, released, heard);
                assert!(
                    (LOW_HZ..=HIGH_HZ).contains(&mark.hz),
                    "{pressed} {released}"
                );
                assert!(WIDTH_OCT.contains(&mark.width_oct));
                assert!((DEEPEST_DB..=HIGHEST_DB).contains(&mark.db) && mark.db != 0.0);
                assert_eq!(mark.db < 0.0, heard == Heard::Louder);
                assert!(mark.filter().is_valid());
            }
        }
    }

    #[test]
    fn every_step_stops_at_its_limit_and_goes_back() {
        let far = |mark: Mark, step: fn(Mark) -> Mark| (0..200).fold(mark, |mark, _| step(mark));
        for db in [-3.0, 1.5] {
            let mark = Mark::new(4000.0, 0.25, db);
            let most = far(mark, Mark::stronger).db;
            assert_eq!(most, if db < 0.0 { DEEPEST_DB } else { HIGHEST_DB });
            assert_eq!(far(mark, Mark::weaker).db, LEAST_DB.copysign(db));
            assert_eq!(far(mark, Mark::lower).hz, LOW_HZ);
            assert_eq!(far(mark, Mark::higher).hz, HIGH_HZ);
            assert_eq!(far(mark, Mark::wider).width_oct, 1.0);
            assert_eq!(far(mark, Mark::narrower).width_oct, 0.125);
            assert!((mark.stronger().weaker().db - mark.db).abs() < 1e-12);
            assert!((mark.higher().lower().hz - mark.hz).abs() < 1e-6);
            assert!((mark.wider().narrower().width_oct - 0.25).abs() < 1e-12);
        }
    }

    #[test]
    fn only_boosts_are_refused_and_only_where_they_would_do_harm() {
        let top = 16_000.0;
        let at = |hz, width, db| Mark::new(hz, width, db).refusal(top);
        assert_eq!(at(8000.0, 0.2, 2.0), Some(Refusal::Null));
        assert_eq!(at(8000.0, 0.5, 2.0), None);
        assert_eq!(at(8000.0, 0.2, -6.0), None);
        assert_eq!(at(4000.0, 0.2, 2.0), None);
        assert_eq!(at(15_000.0, 0.2, 2.0), Some(Refusal::Edge));
        assert_eq!(at(15_000.0, 0.2, -4.0), None);
    }

    #[test]
    fn a_tone_that_fades_out_for_good_is_known_as_the_end_of_hearing() {
        for rate in [44_100.0, 48_000.0] {
            for falls in [false, true] {
                let sweep = once(rate, falls, false);
                let top = SweepSound::hz(f64::from(sweep.high));
                for from in [12_000.0, 6000.0] {
                    // Going up it is held to the end; coming down, from the start until it is heard.
                    let (pressed, released) = if falls {
                        (0.1, time_of(&sweep, from) + 0.2)
                    } else {
                        (time_of(&sweep, from) + 0.2, sweep_seconds(&sweep) + 1.0)
                    };
                    let mark = Mark::caught(&sweep, pressed, released, Heard::Quieter);
                    assert_eq!(mark.refusal(top), Some(Refusal::Edge), "{from} {falls}");
                }
            }
        }
    }

    #[test]
    fn a_filter_does_half_its_work_at_the_edges_of_its_mark() {
        for hz in [1500.0, 4000.0, 9000.0] {
            for width in [0.125, 0.4, 1.0] {
                let mark = Mark::new(hz, width, -6.0);
                let filter = [mark.filter()];
                assert!((response_db(&filter, hz) + 6.0).abs() < 0.05);
                let sides = [-0.5, 0.5].map(|side| {
                    let edge = hz * f64::exp2(side * width);
                    response_db(&filter, edge)
                });
                let mean = 0.5 * (sides[0] + sides[1]);
                assert!((mean + 3.0).abs() < 0.5, "{hz} {width} {mean}");
            }
        }
    }

    #[test]
    fn the_filters_can_always_be_designed_and_are_never_more_than_eight() {
        let marks: Vec<Mark> = (0..40)
            .map(|i| Mark::new(5000.0 + f64::from(i), 0.9, if i < 20 { 3.0 } else { -9.0 }))
            .collect();
        for marks in [&marks[..20], &marks[20..], &marks[16..24]] {
            let filters = filters(marks, 1.0);
            assert!(filters.len() <= MOST_SWEEP_FILTERS && !filters.is_empty());
            let spec = ProfileSpec::new(&filters, 0.0).unwrap();
            for rate in CHECKED_RATES {
                assert!(design(&spec, rate).is_ok());
            }
            for filter in &filters {
                assert!(TUNING_GAIN_DB.contains(&filter.gain_db));
                let there = response_db(&filters, f64::from(filter.fc));
                assert!((-12.2..=6.2).contains(&there), "{there}");
            }
        }
    }

    #[test]
    fn strength_scales_and_none_or_nonsense_is_nothing() {
        let marks = [Mark::new(3000.0, 0.3, -6.0), Mark::new(8000.0, 0.2, 2.0)];
        // The second is a null, whatever the caller does.
        let full = filters(&marks, 1.0);
        assert_eq!(full.len(), 1);
        assert!((filters(&marks, 0.5)[0].gain_db - 0.5 * full[0].gain_db).abs() < 0.011);
        for strength in [0.0, -1.0, f64::NAN] {
            assert!(filters(&marks, strength).is_empty());
        }
        assert_eq!(filters(&marks, 7.0), full);
        assert!(filters(&[], 1.0).is_empty());
    }

    #[test]
    fn the_sweeps_fit_their_streams() {
        for rate in [32_000.0, 44_100.0, 48_000.0, 192_000.0] {
            let sweep = once(rate, true, true);
            assert!(sweep.fits(rate) && sweep.falls && sweep.noise && !sweep.round);
            assert!(SweepSound::hz(f64::from(sweep.low)) >= LOW_HZ);
            let top = SweepSound::hz(f64::from(sweep.high));
            assert!(top <= f64::min(16_000.0, 0.42 * rate) * 1.0001);
            for hz in [1000.0, 5000.0, top] {
                let round = Mark::new(hz, 0.125, -3.0).around(false, top);
                assert!(round.fits(rate), "{hz}");
                assert!(SweepSound::hz(f64::from(round.high)) <= top * 1.0001);
            }
        }
        for rate in [f64::NAN, 0.0, -1.0, f64::INFINITY] {
            assert!(once(rate, false, false).is_known());
        }
        assert!(
            Mark::new(5000.0, 0.2, 1.0)
                .around(true, f64::NAN)
                .is_known()
        );
        assert!(Mark::new(5000.0, 0.2, 1.0).around(true, 10.0).is_known());
    }

    #[test]
    fn a_mark_prints_no_number() {
        let text = format!("{:?}", Mark::new(5123.0, 0.2, -4.0));
        assert!(!text.chars().any(|c| c.is_ascii_digit()));
    }
}
