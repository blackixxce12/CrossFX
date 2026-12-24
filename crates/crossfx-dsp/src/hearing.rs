//! The hearing check (AGENTS.md 3.13, design R-1): which tone comes next, when an ear's answers can
//! be believed, and what gains its thresholds ask for. Arithmetic only — no clock, no sound, no
//! window: the tones are `crate::probe`'s, the pages the application's.
//!
//! **This is no medical test.** It knows no sound pressure, only decibels against the loudest tone
//! there is ([`ProbeSound::Tone`](crossfx_core::calibration::ProbeSound::Tone)), and it asks through
//! whatever headphones there are. What it finds is used for one thing: a small, bounded raise.
//!
//! **The procedure** ([`EarTest`]) follows the usual one for pure tones (ASHA's guidelines): from a
//! tone answered with "heard" 10 dB down, from one not heard 5 dB up; the threshold is the quietest
//! level heard at least twice, and at least two times in three, on the way up. It starts quietly
//! ([`START_DOWN`]) at 1 kHz, goes up in frequency, comes back to 1 kHz, and ends at 500 Hz.
//!
//! **Answers that mean nothing are told apart** in three ways:
//!
//! * About one tone in six is silence, played and shown like any other. "Heard" to two of them, and
//!   the ear is asked again ([`Verdict::Unreliable`]).
//! * 1 kHz is asked twice. A difference of over 5 dB asks a third time, one of over 10 dB asks the
//!   whole ear again ([`Verdict::Disagree`]).
//! * A frequency that settles on nothing within [`MOST_TONES`] tones is left without a threshold,
//!   and three of those are answers that do not agree either.
//!
//! **From thresholds to gains** ([`gains`]): what a threshold is above the ear's normal curve and
//! above its own middle, less [`DEAD_ZONE_DB`], times [`SHARE`], at most 6 dB. The dead zone is as
//! wide as the check itself is uncertain. A frequency not heard at all is not raised: what is not
//! heard at the loudest tone would not be for 6 dB more.
//!
//! The answers and thresholds say something of a person's health. They are kept in the settings
//! file alone: nothing here logs, and what holds them prints itself without them.

use crossfx_core::calibration::{
    HEARING_BANDS, HEARING_GAIN_DB, HEARING_HZ, HEARING_NOT_HEARD, HearingSpec, ProfileSpec,
    ResponseSpec, TONE_MOST_DOWN, TONE_SILENT,
};

use crate::correction;
use crate::side_eq::SideDesigned;

/// How far under the loudest tone the check begins, dB.
pub const START_DOWN: u8 = 30;
/// How much louder a tone gets after one that was not heard, dB; and how much quieter after one
/// that was.
pub const LOUDER_DB: u8 = 5;
pub const QUIETER_DB: u8 = 10;
/// The most tones one frequency gets, silent ones not counted.
pub const MOST_TONES: u8 = 14;
/// One tone in so many is silent, and an ear hears at least so many silent ones.
pub const SILENT_ONE_IN: u8 = 6;
pub const LEAST_SILENT: u8 = 4;
/// "Heard" to this many silent tones, and the ear's answers are not used.
pub const TOO_MANY_FALSE: u8 = 2;
/// How far the two thresholds of 1 kHz may lie apart without a third, and with one, dB.
const AGREES_DB: f32 = 5.0;
const NEARLY_DB: f32 = 10.0;
/// This many frequencies without a threshold, and the ear's answers do not agree.
const TOO_MANY_UNKNOWN: usize = 3;

/// The levels a tone can have, [`LOUDER_DB`] apart.
const LEVELS: usize = (TONE_MOST_DOWN / LOUDER_DB) as usize + 1;
/// The place of 1 kHz in [`HEARING_HZ`].
const ONE_KHZ: usize = 1;
/// The order of the frequencies: 1 kHz twice.
const ORDER: [usize; HEARING_BANDS + 1] = [1, 2, 3, 4, 5, 6, 1, 0];

/// What an ear's threshold at a frequency turned out to be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Found {
    /// The quietest tone heard, dB against the loudest.
    At(f32),
    /// Not even the loudest tone was heard.
    NotHeard,
    /// The answers settled on nothing, or the device cannot play the frequency.
    Unknown,
}

impl Found {
    /// The settings' form: a frequency without a threshold gets no gain, whatever the reason.
    const fn saved(self) -> f32 {
        match self {
            Self::At(db) => db,
            Self::NotHeard | Self::Unknown => HEARING_NOT_HEARD,
        }
    }

    /// The threshold for comparing two: one step above the loudest tone when not heard.
    fn level(self) -> Option<f32> {
        match self {
            Self::At(db) => Some(db),
            Self::NotHeard => Some(f32::from(LOUDER_DB)),
            Self::Unknown => None,
        }
    }
}

/// The thresholds of one ear at [`HEARING_HZ`].
#[derive(Clone, Copy, PartialEq)]
pub struct Thresholds(pub [Found; HEARING_BANDS]);

impl std::fmt::Debug for Thresholds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Thresholds").finish_non_exhaustive()
    }
}

impl Thresholds {
    /// An ear that heard nothing.
    pub const NOTHING: Self = Self([Found::NotHeard; HEARING_BANDS]);

    /// As the settings keep them (`OutputCalibration::hearing_left_at`).
    #[must_use]
    pub fn saved(&self) -> [f32; HEARING_BANDS] {
        self.0.map(Found::saved)
    }
}

/// How an ear's check ended.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    Done(Thresholds),
    /// No tone was heard at any frequency.
    NothingHeard,
    /// "Heard" was answered to silence too often.
    Unreliable,
    /// 1 kHz came out differently the second time, or too much settled on nothing.
    Disagree,
}

/// A tone to play: `hz` is a place in [`HEARING_HZ`], `down` as
/// [`ProbeSound::Tone`](crossfx_core::calibration::ProbeSound::Tone) has it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Tone {
    pub hz: u8,
    pub down: u8,
}

impl std::fmt::Debug for Tone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tone").finish_non_exhaustive()
    }
}

/// The search for one threshold.
#[derive(Clone, Copy)]
struct Search {
    band: usize,
    down: u8,
    /// This level was come to from a quieter one that was not heard: only such answers count, and
    /// those at either end, where the level cannot move on.
    rising: bool,
    played: u8,
    /// Per level, how often it counted and how often it was heard then.
    counted: [u8; LEVELS],
    heard: [u8; LEVELS],
}

impl Search {
    const fn new(band: usize, down: u8) -> Self {
        Self {
            band,
            down,
            rising: false,
            played: 0,
            counted: [0; LEVELS],
            heard: [0; LEVELS],
        }
    }

    /// Take the answer to the tone at `down`: the threshold, once there is one.
    fn answer(&mut self, heard: bool) -> Option<Found> {
        self.played += 1;
        let at_end = (self.down == 0 && !heard) || (self.down == TONE_MOST_DOWN && heard);
        if self.rising || at_end {
            let level = usize::from(self.down / LOUDER_DB).min(LEVELS - 1);
            self.counted[level] += 1;
            self.heard[level] += u8::from(heard);
            let (counted, yes) = (self.counted[level], self.heard[level]);
            if heard && yes >= 2 && 3 * yes >= 2 * counted {
                return Some(Found::At(-f32::from(self.down)));
            }
            if self.down == 0 && counted - yes >= 2 {
                return Some(Found::NotHeard);
            }
        }
        if self.played >= MOST_TONES {
            return Some(Found::Unknown);
        }
        self.rising = !heard;
        self.down = if heard {
            (self.down + QUIETER_DB).min(TONE_MOST_DOWN)
        } else {
            self.down.saturating_sub(LOUDER_DB)
        };
        None
    }
}

/// The check of one ear, or of both at once on loudspeakers. [`Self::tone`] is what to play now;
/// it stays the same until it is answered, so a tone that was stopped can be played again.
#[derive(Clone)]
pub struct EarTest {
    /// The frequencies still to come, the next one last.
    to_come: Vec<usize>,
    search: Search,
    found: [Found; HEARING_BANDS],
    /// What 1 kHz came out as, each time it was asked.
    one_khz: Vec<Found>,
    /// The tone now is silent.
    silent: bool,
    /// Tones left in this group of [`SILENT_ONE_IN`], and at how many left the silent one is.
    group: u8,
    silent_at: u8,
    silent_played: u8,
    false_heard: u8,
    /// Every threshold is found; what is left is silent.
    searched: bool,
    done: u8,
    progress: f32,
    random: u64,
}

impl std::fmt::Debug for EarTest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EarTest").finish_non_exhaustive()
    }
}

impl EarTest {
    /// A check of the frequencies the device can play (`fits`, by [`HEARING_HZ`]); `None` when 1 kHz
    /// is not among them. `seed` decides which tones are silent.
    #[must_use]
    pub fn new(fits: [bool; HEARING_BANDS], seed: u64) -> Option<Self> {
        let mut to_come: Vec<usize> = ORDER.into_iter().filter(|&band| fits[band]).collect();
        to_come.reverse();
        let first = to_come.pop().filter(|&band| band == ONE_KHZ)?;
        let mut test = Self {
            to_come,
            search: Search::new(first, START_DOWN),
            found: [Found::Unknown; HEARING_BANDS],
            one_khz: Vec::with_capacity(3),
            silent: false,
            group: SILENT_ONE_IN,
            silent_at: 0,
            silent_played: 0,
            false_heard: 0,
            searched: false,
            done: 0,
            progress: 0.0,
            random: seed | 1,
        };
        // Never the very first tone: the first thing asked is one there is.
        test.silent_at = 1 + test.below(SILENT_ONE_IN - 1);
        Some(test)
    }

    /// The tone to play and to have answered now.
    #[must_use]
    pub fn tone(&self) -> Tone {
        Tone {
            hz: self.search.band as u8,
            down: if self.silent {
                TONE_SILENT
            } else {
                self.search.down
            },
        }
    }

    /// How much of the ear is done, 0..=1, never less than it was.
    #[must_use]
    pub const fn progress(&self) -> f32 {
        self.progress
    }

    /// Take the answer to [`Self::tone`]. `None` while there is more to ask.
    pub fn answer(&mut self, heard: bool) -> Option<Verdict> {
        if self.silent {
            self.silent_played = self.silent_played.saturating_add(1);
            self.false_heard += u8::from(heard);
            if self.false_heard >= TOO_MANY_FALSE {
                return Some(Verdict::Unreliable);
            }
        } else if let Some(found) = self.search.answer(heard)
            && let Some(verdict) = self.settle(found)
        {
            return Some(verdict);
        }
        if self.searched && self.silent_played >= LEAST_SILENT {
            return Some(self.verdict());
        }
        self.group -= 1;
        if self.group == 0 {
            self.group = SILENT_ONE_IN;
            self.silent_at = 1 + self.below(SILENT_ONE_IN);
        }
        self.silent = self.searched || self.group == self.silent_at;
        let asked = f32::from(self.done) + f32::from(self.search.played.min(10)) / 11.0;
        let all = f32::from(self.done) + self.to_come.len() as f32 + 1.0;
        self.progress = self.progress.max((asked / all).min(1.0));
        None
    }

    /// A frequency came out as `found`: on to the next, unless the answers cannot be used.
    fn settle(&mut self, found: Found) -> Option<Verdict> {
        let band = self.search.band;
        self.done += 1;
        if band == ONE_KHZ {
            self.one_khz.push(found);
            match agreed(&self.one_khz) {
                Agreed::On(found) => self.found[band] = found,
                Agreed::Ask => self.to_come.push(ONE_KHZ),
                Agreed::Not => return Some(Verdict::Disagree),
            }
        } else {
            self.found[band] = found;
        }
        let Some(next) = self.to_come.pop() else {
            self.searched = true;
            return None;
        };
        // From 10 dB over the last threshold: 1 kHz's own when it comes again, and for 500 Hz.
        let from = if band == ONE_KHZ || next == ONE_KHZ {
            self.found[ONE_KHZ]
        } else {
            found
        };
        let down = match from {
            Found::At(db) => ((-db) as u8).saturating_sub(QUIETER_DB),
            // The last one was not heard at the loudest, so that is where this one is asked.
            Found::NotHeard => 0,
            Found::Unknown => START_DOWN,
        };
        self.search = Search::new(next, down);
        None
    }

    fn verdict(&self) -> Verdict {
        let heard = self.found.iter().any(|found| matches!(found, Found::At(_)));
        // What the device cannot play was never asked.
        let unsettled = (self
            .found
            .iter()
            .filter(|found| **found == Found::Unknown)
            .count())
        .saturating_sub(HEARING_BANDS - usize::from(self.asked()));
        if unsettled >= TOO_MANY_UNKNOWN {
            Verdict::Disagree
        } else if heard {
            Verdict::Done(Thresholds(self.found))
        } else {
            Verdict::NothingHeard
        }
    }

    /// How many different frequencies were asked.
    fn asked(&self) -> u8 {
        self.done - (self.one_khz.len() as u8).saturating_sub(1)
    }

    /// A number below `most` (xorshift: nothing here is secret).
    fn below(&mut self, most: u8) -> u8 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        ((self.random >> 24) % u64::from(most.max(1))) as u8
    }
}

/// What the answers to 1 kHz say together.
enum Agreed {
    On(Found),
    /// Once more.
    Ask,
    Not,
}

fn agreed(found: &[Found]) -> Agreed {
    let mut levels: Vec<f32> = found.iter().filter_map(|found| found.level()).collect();
    levels.sort_by(f32::total_cmp);
    let of = |level: f32| {
        if level > 0.0 {
            Found::NotHeard
        } else {
            Found::At(level)
        }
    };
    match (found.len(), levels.as_slice()) {
        // The first time there is nothing to compare with.
        (1, _) => Agreed::On(found[0]),
        // One of the two settled on nothing: the other is all there is to go by.
        (2, [one]) => Agreed::On(of(*one)),
        (2, [low, high]) if high - low <= AGREES_DB => Agreed::On(of(*low)),
        (2, [low, high]) if high - low <= NEARLY_DB => Agreed::Ask,
        (3, [low, middle, high]) if (middle - low).min(high - middle) <= AGREES_DB => {
            Agreed::On(of(*middle))
        }
        _ => Agreed::Not,
    }
}

/// The threshold of hearing at [`HEARING_HZ`], dB SPL in a free field (ISO 226:2003; 3 and 6 kHz are
/// between its frequencies). Only its shape matters here.
const NORMAL_DB: [f32; HEARING_BANDS] = [4.4, 2.4, -1.3, -5.6, -5.4, 4.4, 12.6];
/// The frequencies whose middle is an ear's own: 500, 1000 and 2000 Hz.
const MIDDLE: std::ops::Range<usize> = 0..3;
/// What a threshold may stand above the ear's middle before anything is raised, dB.
pub const DEAD_ZONE_DB: f32 = 10.0;
/// How much of the rest is raised.
pub const SHARE: f32 = 0.3;
/// How far apart the gains of two neighbouring frequencies may be, dB.
pub const NEIGHBOURS_DB: f32 = 4.0;
/// A difference between the ears at two neighbouring frequencies, and a loss at any, that a
/// specialist should look at, dB.
const EARS_DIFFER_DB: f32 = 15.0;
const LARGE_LOSS_DB: f32 = 40.0;

/// The rate the corrections' responses are taken at, Hz.
const RATE: f64 = 48_000.0;

/// What `profile` does at [`HEARING_HZ`], dB: music passes through it, and the tones do not.
#[must_use]
pub fn profile_db(profile: Option<&ProfileSpec>) -> [f32; HEARING_BANDS] {
    let Some(design) = profile.and_then(|spec| correction::design(spec, RATE).ok()) else {
        return [0.0; HEARING_BANDS];
    };
    HEARING_HZ.map(|hz| design.response_db(f64::from(hz), RATE) as f32)
}

/// What the filters of `response` do at [`HEARING_HZ`] to the front left and the front right speaker,
/// dB, in hundredths: music passes through them, and the tones do too.
#[must_use]
pub fn response_db(response: Option<&ResponseSpec>) -> [[f32; HEARING_BANDS]; 2] {
    let Some(design) = response.and_then(|spec| SideDesigned::response(spec, RATE)) else {
        return [[0.0; HEARING_BANDS]; 2];
    };
    [0, 1].map(|side| {
        HEARING_HZ.map(|hz| {
            let db = design.response_db(f64::from(hz))[side] - design.preamp_db;
            // Never a minus zero, which the settings would show.
            ((db * 100.0).round() / 100.0 + 0.0) as f32
        })
    })
}

/// What each threshold is above the normal curve and above the better ear's middle, dB: `None` for
/// one there is none of, and for all when neither ear has a middle.
fn excess(
    levels: [[Option<f32>; HEARING_BANDS]; 2],
    music_db: &[[f32; HEARING_BANDS]; 2],
) -> [[Option<f32>; HEARING_BANDS]; 2] {
    let above: [[Option<f32>; HEARING_BANDS]; 2] = std::array::from_fn(|side| {
        std::array::from_fn(|band| {
            levels[side][band].map(|level| level - music_db[side][band] - NORMAL_DB[band])
        })
    });
    let middle = |ear: &[Option<f32>; HEARING_BANDS]| {
        let mut heard: Vec<f32> = ear[MIDDLE].iter().flatten().copied().collect();
        heard.sort_by(f32::total_cmp);
        match heard.as_slice() {
            [] => None,
            [one] => Some(*one),
            [low, high] => Some(0.5 * (low + high)),
            more => Some(more[more.len() / 2]),
        }
    };
    let base = above.iter().filter_map(middle).reduce(f32::min);
    above.map(|ear| ear.map(|level| Some(level? - base?)))
}

/// The gains the thresholds `at` — left and right, as the settings keep them — ask for while music
/// passes through what does `music_db` to each side and did not to the tones: the profile
/// ([`profile_db`]), and what of the full-range response ([`response_db`]) came after the check.
/// Always within [`HEARING_GAIN_DB`], and in tenths of a decibel.
#[must_use]
pub fn gains(at: &[[f32; HEARING_BANDS]; 2], music_db: &[[f32; HEARING_BANDS]; 2]) -> HearingSpec {
    let levels = at.map(|ear| ear.map(|level| (level <= 0.0).then_some(level)));
    let [left_db, right_db] = excess(levels, music_db).map(|ear| {
        let mut gains = ear.map(|excess| {
            let gain = SHARE * (excess.unwrap_or(0.0) - DEAD_ZONE_DB);
            let gain = gain.clamp(*HEARING_GAIN_DB.start(), *HEARING_GAIN_DB.end());
            (gain * 10.0).round() / 10.0
        });
        for band in 1..HEARING_BANDS {
            gains[band] = gains[band].min(gains[band - 1] + NEIGHBOURS_DB);
        }
        for band in (1..HEARING_BANDS).rev() {
            gains[band - 1] = gains[band - 1].min(gains[band] + NEIGHBOURS_DB);
        }
        gains
    });
    HearingSpec { left_db, right_db }
}

/// What about the thresholds a hearing specialist should look at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// The ears are far apart.
    SidesDiffer,
    /// Something is heard only when it is much louder than the rest.
    LargeLoss,
}

/// Whether the thresholds are such that a hearing specialist should look at them: no diagnosis, a
/// hint. One check of both ears at once has the same thresholds on both sides.
#[must_use]
pub fn worth_a_look(
    left: &Thresholds,
    right: &Thresholds,
    profile_db: &[f32; HEARING_BANDS],
) -> Option<Look> {
    let levels = [left, right].map(|ear| ear.0.map(Found::level));
    let apart: Vec<bool> = (levels[0].iter().zip(&levels[1]))
        .map(|(left, right)| {
            left.zip(*right)
                .is_some_and(|(left, right)| (left - right).abs() >= EARS_DIFFER_DB)
        })
        .collect();
    if apart.windows(2).any(|pair| pair[0] && pair[1]) {
        return Some(Look::SidesDiffer);
    }
    (excess(levels, &[*profile_db; 2]).iter().flatten().flatten())
        .any(|excess| *excess >= LARGE_LOSS_DB)
        .then_some(Look::LargeLoss)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossfx_core::calibration::ResponseFilter;

    const ALL: [bool; HEARING_BANDS] = [true; HEARING_BANDS];
    const FLAT: [f32; HEARING_BANDS] = [0.0; HEARING_BANDS];

    /// Run a check against `listener`, which is told the band and the level, `None` for silence.
    /// The verdict, the tones played and how many of them were silent.
    fn run(
        fits: [bool; HEARING_BANDS],
        seed: u64,
        mut listener: impl FnMut(usize, Option<f32>) -> bool,
    ) -> (Verdict, Vec<Tone>, usize) {
        let mut test = EarTest::new(fits, seed).expect("1 kHz fits");
        let mut played = Vec::new();
        let mut progress = 0.0;
        loop {
            let tone = test.tone();
            assert_eq!(tone, test.tone(), "the same until it is answered");
            assert!(tone.down == TONE_SILENT || tone.down <= TONE_MOST_DOWN);
            played.push(tone);
            assert!(played.len() < 250, "it ends");
            let level = (tone.down != TONE_SILENT).then(|| -f32::from(tone.down));
            let verdict = test.answer(listener(usize::from(tone.hz), level));
            assert!((progress..=1.0).contains(&test.progress()));
            progress = test.progress();
            if let Some(verdict) = verdict {
                let silent = played
                    .iter()
                    .filter(|tone| tone.down == TONE_SILENT)
                    .count();
                return (verdict, played, silent);
            }
        }
    }

    /// A listener who hears what is at least at their threshold.
    fn steady(at: [f32; HEARING_BANDS]) -> impl Fn(usize, Option<f32>) -> bool {
        move |band, level| level.is_some_and(|level| level >= at[band])
    }

    fn thresholds(verdict: Verdict) -> [Found; HEARING_BANDS] {
        match verdict {
            Verdict::Done(Thresholds(found)) => found,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_steady_listeners_thresholds_are_found_within_a_step() {
        let ears = [
            [-50.0; HEARING_BANDS],
            [-52.0, -57.0, -58.0, -45.0, -31.0, -22.0, -9.0],
            [-3.0, -2.0, -1.0, 0.0, -1.0, -2.0, -3.0],
            [-68.0, -70.0, -69.0, -66.0, -64.0, -61.0, -60.0],
        ];
        for (at, seed) in ears.into_iter().zip(1..) {
            let (verdict, played, silent) = run(ALL, seed, steady(at));
            for (band, found) in thresholds(verdict).into_iter().enumerate() {
                let Found::At(found) = found else {
                    panic!("{at:?} {band}: {found:?}");
                };
                assert!((0.0..5.0).contains(&(found - at[band])), "{at:?} {found}");
            }
            assert!(silent >= usize::from(LEAST_SILENT));
            assert!(
                silent * 4 < played.len() + 12,
                "{silent} of {}",
                played.len()
            );
            assert!(played.len() < 110, "{} tones", played.len());
        }
    }

    /// Near the threshold people hear a tone now and then: the check still lands close, or asks
    /// again, and never takes a wild threshold.
    #[test]
    fn an_unsteady_listeners_thresholds_are_nearly_always_within_five_decibels() {
        let at = [-45.0, -50.0, -52.0, -40.0, -30.0, -28.0, -20.0];
        let mut random = 0x1234_5678_9abc_def1_u64;
        let mut uniform = move || {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            (random >> 40) as f32 / (1_u64 << 24) as f32
        };
        let (mut done, mut off, mut unknown) = (0, 0, 0);
        for seed in 1..=200 {
            let (verdict, _, _) = run(ALL, seed, |band, level| {
                level.is_some_and(|level| {
                    uniform() < 1.0 / (1.0 + (-(level - at[band]) / 1.5).exp())
                })
            });
            let Verdict::Done(Thresholds(found)) = verdict else {
                continue;
            };
            done += 1;
            for (found, at) in found.into_iter().zip(at) {
                let Some(found) = found.level() else {
                    unknown += 1;
                    continue;
                };
                assert!((found - at).abs() <= 10.0, "{found} for {at}");
                off += usize::from((found - at).abs() > 5.0);
            }
        }
        assert!(done >= 190, "{done} of 200 were used");
        assert!(
            unknown * 25 < done * HEARING_BANDS,
            "{unknown} settled on nothing"
        );
        assert!(off * 25 < done * HEARING_BANDS, "{off} were over 5 dB off");
    }

    #[test]
    fn who_always_says_heard_is_found_out_by_the_silent_tones() {
        for seed in 1..=300 {
            let (verdict, played, silent) = run(ALL, seed, |_, _| true);
            assert_eq!(verdict, Verdict::Unreliable, "{seed}");
            assert_eq!(silent, usize::from(TOO_MANY_FALSE));
            assert!(played.len() <= 2 * usize::from(SILENT_ONE_IN));
            assert_ne!(played[0].down, TONE_SILENT);
        }
    }

    #[test]
    fn who_never_says_heard_gets_no_threshold_and_no_tone_louder_than_the_loudest() {
        let (verdict, played, silent) = run(ALL, 7, |_, _| false);
        assert_eq!(verdict, Verdict::NothingHeard);
        assert!(silent >= usize::from(LEAST_SILENT));
        assert!(
            played.len() < 40,
            "it does not go on for ever: {}",
            played.len()
        );
        assert_eq!(
            gains(&[Thresholds::NOTHING.saved(); 2], &[FLAT; 2]).left_db,
            FLAT
        );
    }

    #[test]
    fn who_answers_at_random_is_turned_away() {
        let mut random = 0x9e37_79b9_7f4a_7c15_u64;
        for share in [3, 5, 7] {
            let mut used = 0;
            for seed in 1..=400 {
                let (verdict, _, _) = run(ALL, seed, |_, _| {
                    random ^= random << 13;
                    random ^= random >> 7;
                    random ^= random << 17;
                    (random >> 30) % 10 < share
                });
                used += usize::from(matches!(verdict, Verdict::Done(_)));
            }
            assert!(used <= 40, "{used} of 400 at {share} in 10");
        }
    }

    /// Louder only by one step, and only after "not heard"; or at a new frequency, from the last
    /// threshold.
    #[test]
    fn a_tone_gets_louder_by_five_decibels_after_one_not_heard() {
        let at = [-52.0, -57.0, -58.0, -45.0, -31.0, -22.0, -9.0];
        let (_, played, _) = run(ALL, 3, steady(at));
        let heard = |tone: &Tone| -f32::from(tone.down) >= at[usize::from(tone.hz)];
        let audible: Vec<_> = played
            .iter()
            .filter(|tone| tone.down != TONE_SILENT)
            .collect();
        assert_eq!((audible[0].hz, audible[0].down), (1, START_DOWN));
        for pair in audible.windows(2) {
            let (was, is) = (pair[0], pair[1]);
            if was.hz == is.hz && is.down < was.down {
                assert!(!heard(was) && was.down - is.down == LOUDER_DB);
            }
        }
        let mut order: Vec<u8> = audible.iter().map(|tone| tone.hz).collect();
        order.dedup();
        assert_eq!(order, [1, 2, 3, 4, 5, 6, 1, 0]);
    }

    #[test]
    fn one_kilohertz_is_asked_again_and_an_ear_that_changed_its_mind_is_too() {
        // The second time 1 kHz is heard `moved` dB later than the first.
        let changing = |moved: f32, third: f32| {
            let mut times = 0;
            let mut last = usize::MAX;
            move |band: usize, level: Option<f32>| {
                if band != last {
                    times += usize::from(band == ONE_KHZ);
                    last = band;
                }
                let at = match (band, times) {
                    (ONE_KHZ, 2) => -50.0 + moved,
                    (ONE_KHZ, 3) => -50.0 + third,
                    _ => -50.0,
                };
                level.is_some_and(|level| level >= at)
            }
        };
        let (verdict, _, _) = run(ALL, 5, changing(5.0, 0.0));
        assert_eq!(thresholds(verdict)[ONE_KHZ], Found::At(-50.0));
        assert_eq!(run(ALL, 5, changing(20.0, 0.0)).0, Verdict::Disagree);
        assert_eq!(run(ALL, 5, changing(-15.0, 0.0)).0, Verdict::Disagree);
        let on = |found: &[f32]| {
            let found: Vec<_> = found.iter().copied().map(Found::At).collect();
            match agreed(&found) {
                Agreed::On(Found::At(db)) => Some(db),
                Agreed::On(_) => panic!("heard"),
                Agreed::Ask => Some(f32::INFINITY),
                Agreed::Not => None,
            }
        };
        assert_eq!(on(&[-50.0, -40.0]), Some(f32::INFINITY), "a third time");
        assert_eq!(on(&[-50.0, -40.0, -45.0]), Some(-45.0));
        assert_eq!(on(&[-50.0, -40.0, -40.0]), Some(-40.0));
        assert_eq!(on(&[-50.0, -40.0, -30.0]), None);
        assert_eq!(on(&[-50.0, -40.0, -60.0]), None);
        // Not heard at all is one step above the loudest tone.
        assert!(matches!(
            agreed(&[Found::NotHeard, Found::At(0.0)]),
            Agreed::On(Found::At(0.0))
        ));
        assert!(matches!(
            agreed(&[Found::NotHeard, Found::At(-20.0)]),
            Agreed::Not
        ));
        assert!(matches!(
            agreed(&[Found::Unknown, Found::Unknown]),
            Agreed::Not
        ));
    }

    /// At 16 kHz the device cannot play 8 kHz: it is not asked, and gets no gain.
    #[test]
    fn a_frequency_the_device_cannot_play_is_left_out() {
        let mut fits = ALL;
        fits[6] = false;
        let at = [-50.0, -50.0, -50.0, -50.0, -50.0, -20.0, -50.0];
        let (verdict, played, _) = run(fits, 11, steady(at));
        assert!(played.iter().all(|tone| tone.hz != 6));
        let found = Thresholds(thresholds(verdict));
        assert_eq!(found.0[6], Found::Unknown);
        assert_eq!(found.saved()[6], HEARING_NOT_HEARD);
        let spec = gains(&[found.saved(); 2], &[FLAT; 2]);
        assert_eq!(spec.left_db[6], 0.0);
        assert!(spec.left_db[5] > 0.0);
        assert!(
            worth_a_look(&found, &found, &FLAT).is_none(),
            "not asked is no loss"
        );
        fits[ONE_KHZ] = false;
        assert!(EarTest::new(fits, 1).is_none());
    }

    /// The thresholds of somebody whose hearing is `loss` dB worse than the usual, at some volume.
    fn with_loss(loss: [f32; HEARING_BANDS]) -> [f32; HEARING_BANDS] {
        std::array::from_fn(|band| -50.0 + NORMAL_DB[band] + loss[band])
    }

    #[test]
    fn usual_hearing_needs_nothing_and_a_loss_gets_a_share_of_what_is_over_the_dead_zone() {
        let usual = with_loss([0.0; HEARING_BANDS]);
        assert!(gains(&[usual; 2], &[FLAT; 2]).is_neutral());
        let small = with_loss([0.0, 0.0, 0.0, 5.0, 10.0, 8.0, 10.0]);
        assert!(
            gains(&[small; 2], &[FLAT; 2]).is_neutral(),
            "within the dead zone"
        );
        let falling = with_loss([0.0, 0.0, 0.0, 10.0, 20.0, 25.0, 30.0]);
        let spec = gains(&[usual, falling], &[FLAT; 2]);
        assert_eq!(spec.left_db, FLAT, "each ear its own");
        assert_eq!(spec.right_db, [0.0, 0.0, 0.0, 0.0, 3.0, 4.5, 6.0]);
        // One ear worse all over: against the better one's middle.
        let worse = with_loss([20.0; HEARING_BANDS]);
        assert_eq!(
            gains(&[usual, worse], &[FLAT; 2]).right_db,
            [3.0; HEARING_BANDS]
        );
        assert!(
            gains(&[worse, worse], &[FLAT; 2]).is_neutral(),
            "just quieter"
        );
    }

    #[test]
    fn a_profiles_own_raise_is_not_raised_a_second_time() {
        let falling = with_loss([0.0, 0.0, 0.0, 10.0, 20.0, 20.0, 20.0]);
        let without = gains(&[falling; 2], &[FLAT; 2]);
        assert_eq!(without.left_db[4..], [3.0, 3.0, 3.0]);
        // Music comes 10 dB louder through the profile up there, the tones did not.
        let raised = [0.0, 0.0, 0.0, 0.0, 10.0, 10.0, 10.0];
        assert!(gains(&[falling; 2], &[raised; 2]).is_neutral());
        let lowered = [0.0, 0.0, 0.0, 0.0, -10.0, -10.0, -10.0];
        assert_eq!(gains(&[falling; 2], &[lowered; 2]).left_db[5], 6.0);
        // A profile's preamp is the same everywhere, and asks for nothing.
        assert_eq!(gains(&[falling; 2], &[[-7.0; HEARING_BANDS]; 2]), without);
        assert_eq!(profile_db(None), FLAT);
        let peak = crossfx_core::calibration::ProfileFilter::parse("PK 4000 6 1").expect("valid");
        let spec = ProfileSpec::new(&[peak], -6.0).expect("valid");
        let does = profile_db(Some(&spec));
        assert!((does[4] - does[0]) > 5.0, "{does:?}");
    }

    /// Whatever the thresholds are, the gains are the settings' own range, neighbours stay close,
    /// nothing unheard is raised, and no frequency gets louder than it came.
    #[test]
    fn any_thresholds_give_gains_that_can_be_kept_and_never_make_anything_louder() {
        let mut random = 0x0123_4567_89ab_cdef_u64;
        let mut level = || {
            random ^= random << 13;
            random ^= random >> 7;
            random ^= random << 17;
            match (random >> 20) % 17 {
                16 | 15 => HEARING_NOT_HEARD,
                steps => -5.0 * steps as f32,
            }
        };
        for round in 0..400 {
            let at: [[f32; HEARING_BANDS]; 2] =
                std::array::from_fn(|_| std::array::from_fn(|_| level()));
            let spec = gains(&at, &[FLAT; 2]);
            assert!(HearingSpec::new(spec.left_db, spec.right_db).is_some());
            for (gains, at) in [(spec.left_db, at[0]), (spec.right_db, at[1])] {
                for pair in gains.windows(2) {
                    assert!(
                        (pair[0] - pair[1]).abs() <= NEIGHBOURS_DB + 1e-3,
                        "{gains:?}"
                    );
                }
                for (gain, at) in gains.into_iter().zip(at) {
                    assert!(at != HEARING_NOT_HEARD || gain == 0.0);
                }
            }
            for rate in [16_000.0, 44_100.0, 192_000.0] {
                if round % 10 == 0
                    && let Some(designed) = SideDesigned::hearing(&spec, rate)
                {
                    assert!(designed.highest_response_db() <= 0.0);
                }
            }
        }
    }

    #[test]
    fn a_response_is_its_filters_without_their_preamp_each_side_its_own() {
        assert_eq!(response_db(None), [FLAT; 2]);
        let peak = ResponseFilter {
            fc: 4000.0,
            gain_db: -4.0,
            q: 1.0,
        };
        let spec = ResponseSpec::new(&[peak], &[]).expect("in range");
        let [left, right] = response_db(Some(&spec));
        assert_eq!(left[4], -4.0);
        assert!(
            (-3.0..-0.5).contains(&left[2]) && left[0] > -0.5,
            "{left:?}"
        );
        assert_eq!(right, FLAT);
        // What only one side gets changes that side's gains, and not the other's.
        let at = [[-52.0, -54.0, -57.0, -40.0, -40.0, -30.0, -22.0]; 2];
        let (without, with) = (gains(&at, &[FLAT; 2]), gains(&at, &[left, right]));
        assert!(with.left_db[4] > without.left_db[4], "lowered, so raised");
        assert_eq!(with.right_db, without.right_db);
    }

    #[test]
    fn a_large_loss_or_a_difference_between_the_ears_is_worth_a_look() {
        let ear = |loss: [f32; HEARING_BANDS]| Thresholds(with_loss(loss).map(Found::At));
        let usual = ear([0.0; HEARING_BANDS]);
        assert!(worth_a_look(&usual, &usual, &FLAT).is_none());
        let one = ear([0.0, 0.0, 0.0, 0.0, 20.0, 0.0, 0.0]);
        assert!(
            worth_a_look(&usual, &one, &FLAT).is_none(),
            "at one frequency alone"
        );
        let two = ear([0.0, 0.0, 0.0, 0.0, 15.0, 15.0, 0.0]);
        assert_eq!(worth_a_look(&two, &usual, &FLAT), Some(Look::SidesDiffer));
        assert!(worth_a_look(&two, &two, &FLAT).is_none());
        let large = ear([0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 41.0]);
        assert_eq!(worth_a_look(&large, &large, &FLAT), Some(Look::LargeLoss));
        assert_eq!(
            worth_a_look(&usual, &Thresholds::NOTHING, &FLAT),
            Some(Look::SidesDiffer)
        );
    }

    /// Nothing that holds an answer prints it: what is printed can end in a log.
    #[test]
    fn what_holds_the_answers_prints_none() {
        let test = EarTest::new(ALL, 1).expect("1 kHz fits");
        let found = Thresholds([Found::At(-35.0); HEARING_BANDS]);
        for text in [
            format!("{test:?} {:?}", test.tone()),
            format!("{:?}", Verdict::Done(found)),
        ] {
            assert!(!text.contains(|c: char| c.is_ascii_digit()), "{text}");
        }
    }
}
