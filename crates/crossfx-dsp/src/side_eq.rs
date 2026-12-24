//! A few peak filters that differ between the left and the right (AGENTS.md 3.13, 1.3.0): the stage
//! that plays the hearing check's gains and the one that plays the full-range response. Both are
//! [`SideEq`]; they differ in where they stand and in which channels the filters are for
//! ([`Sides`]).
//!
//! * **Hearing** stands behind the volume and in front of the test sounds: what one ear needs is
//!   put on every channel of its side, and the check's own tones do not pass through the answer to
//!   them.
//! * **Response** stands behind the speakers part and in front of the room cuts: it was measured on
//!   the front pair as it is wired, and corrects those two speakers alone.
//!
//! **Headroom.** Every channel, the subwoofer and the centre too, gets the same preamp,
//! `−(the higher peak of the two sides) − `[`PHASE_ROOM_DB`], so the sides keep their balance and no
//! frequency from DC to half the rate comes out louder than it went in. The last decibel is for the
//! sample peaks, which grow through the filters' phase: no limiter follows these stages.
//!
//! **The hearing check's gains are fitted, not played as they are.** Its frequencies lie as close as
//! 0.4 of an octave, where peaks with [`HEARING_Q`] add up: 6 dB asked for from 2 to 8 kHz would come
//! out as 14 dB. The filters' gains are therefore chosen so that the sum of the peaks comes closest
//! to the gains asked for ([`fitted`]). Closest is not equal: gains that change slowly from one
//! frequency to the next are met within about a decibel, but peaks this wide cannot make a narrow
//! one, and 6 dB asked for at 6 kHz alone come out as 4 dB there and 2 dB at 4 and 8 kHz. What a
//! window draws is therefore [`SideDesigned::response_db`] less the preamp, not the gains asked for.
//!
//! **Nothing gets suddenly louder**, by the profile's rules (`crate::correction`): a change
//! crossfades over [`CROSSFADE_SECONDS`]; the stage plays nothing, the filters, or — while they are
//! switched on and rest — one gain that is as loud as they are; and where the new sound would be
//! louder than the old one on any side, it starts at the old loudness and rises at most
//! [`RISE_DB_PER_SECOND`].
//!
//! With nothing to play and the rise over, `process` returns before touching a sample.
//!
//! Real-time rules: [`SideDesigned`] is made on the control side (`crate::calibrated`). Here are
//! fixed arrays, no allocation and bounded loops.

use crossfx_core::calibration::{
    FilterKind, HEARING_BANDS, HEARING_GAIN_DB, HEARING_HZ, HEARING_Q, HearingSpec,
    LOWEST_NEEDED_PREAMP_DB, MOST_RESPONSE_FILTERS, Position, ResponseFilter, ResponseSpec,
};

use crate::biquad::MAX_CHANNELS;
use crate::correction::{
    CHECKED_RATES, CROSSFADE_SECONDS, Coeffs, HIGHEST_FC_SHARE, RISE_DB_PER_SECOND,
    SEARCH_TOP_SHARE, STATE_FLUSH, band_ends, db_to_gain, filters_db, frames, loudness_of, peak_db,
};

/// The most filters a side has.
pub const SIDE_FILTERS: usize = HEARING_BANDS;
const _: () = assert!(MOST_RESPONSE_FILTERS <= SIDE_FILTERS);

/// How far under the filters' peak the preamp goes, dB.
pub const PHASE_ROOM_DB: f64 = 1.0;

/// Which channels a stage's two sides are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sides {
    /// Every channel on the listener's left, and every one on the right: the hearing check's.
    Listener,
    /// The front left and the front right speaker: the full-range response's.
    FrontPair,
}

impl Sides {
    const fn of(self, position: Option<Position>) -> Side {
        use Position as P;
        let Some(position) = position else {
            return Side::Neither;
        };
        match (self, position) {
            (_, P::FrontLeft)
            | (Self::Listener, P::RearLeft | P::SideLeft | P::FrontLeftCentre) => Side::Left,
            (_, P::FrontRight)
            | (Self::Listener, P::RearRight | P::SideRight | P::FrontRightCentre) => Side::Right,
            _ => Side::Neither,
        }
    }

    /// Whether any channel of these is on a side: where there is none (a mono device) the filters
    /// would do nothing, and their preamp only make it quieter.
    #[must_use]
    pub fn are_in(self, positions: &[Option<Position>]) -> bool {
        (positions.iter()).any(|&position| self.of(position) != Side::Neither)
    }
}

/// The filters a channel gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Left,
    Right,
    /// Neither side's: the preamp alone.
    Neither,
}

impl Side {
    const ALL: [Self; 3] = [Self::Left, Self::Right, Self::Neither];
}

/// The filters of both sides designed for one rate, off the audio thread.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SideDesigned {
    pub rate: f64,
    /// The sides' coefficients; only the first `len_l` and `len_r` play.
    pub left: [Coeffs; SIDE_FILTERS],
    pub right: [Coeffs; SIDE_FILTERS],
    pub len_l: usize,
    pub len_r: usize,
    /// The gain on every channel, dB, never above 0.
    pub preamp_db: f64,
    /// How much quieter the two sides together make pink noise, BS.1770-weighted, dB, never above 0:
    /// the gain that stands in for them in a comparison.
    pub loudness_db: f64,
    /// The same of the left and of the right alone.
    pub side_loudness_db: [f64; 2],
}

impl SideDesigned {
    /// The hearing check's gains for `rate`; `None` when they change nothing there. The gain at a
    /// frequency a stream of this rate cannot carry is left out.
    #[must_use]
    pub fn hearing(spec: &HearingSpec, rate: f64) -> Option<Self> {
        let rate = rate.max(1.0);
        let side = |gains: &[f32; HEARING_BANDS]| {
            let gains = fitted(&gains.map(f64::from), rate);
            std::array::from_fn(|band| {
                (
                    f64::from(HEARING_HZ[band]),
                    gains[band],
                    f64::from(HEARING_Q),
                )
            })
        };
        Self::design(&side(&spec.left_db), &side(&spec.right_db), rate)
    }

    /// The full-range response for `rate`; `None` when it changes nothing there, or cannot play.
    #[must_use]
    pub fn response(spec: &ResponseSpec, rate: f64) -> Option<Self> {
        let side = |filters: &[ResponseFilter]| {
            let mut peaks = [(1000.0, 0.0, 1.0); SIDE_FILTERS];
            for (peak, filter) in peaks.iter_mut().zip(filters) {
                *peak = (
                    f64::from(filter.fc),
                    f64::from(filter.gain_db),
                    f64::from(filter.q),
                );
            }
            peaks
        };
        Self::design(&side(spec.left()), &side(spec.right()), rate.max(1.0))
    }

    /// Two sides of peaks, each `(fc, gain dB, Q)`.
    fn design(
        left: &[(f64, f64, f64); SIDE_FILTERS],
        right: &[(f64, f64, f64); SIDE_FILTERS],
        rate: f64,
    ) -> Option<Self> {
        let mut designed = Self {
            rate,
            left: [Coeffs::IDENTITY; SIDE_FILTERS],
            right: [Coeffs::IDENTITY; SIDE_FILTERS],
            len_l: 0,
            len_r: 0,
            preamp_db: 0.0,
            loudness_db: 0.0,
            side_loudness_db: [0.0; 2],
        };
        let mut peak = 0.0_f64;
        for (from, sections, len) in [
            (left, &mut designed.left, &mut designed.len_l),
            (right, &mut designed.right, &mut designed.len_r),
        ] {
            let plays = |&&(fc, gain_db, _): &&(f64, f64, f64)| {
                gain_db != 0.0 && fc <= HIGHEST_FC_SHARE * rate
            };
            for &(fc, gain_db, q) in from.iter().filter(plays) {
                let section = Coeffs::design(FilterKind::Peak, fc, gain_db, q, rate);
                if !section.is_stable() {
                    return None;
                }
                sections[*len] = section;
                *len += 1;
            }
            let corners = from.iter().filter(plays).map(|&(fc, _, _)| fc);
            peak = peak.max(peak_db(&sections[..*len], corners, rate));
        }
        if designed.len_l == 0 && designed.len_r == 0 {
            return None;
        }
        designed.preamp_db = -peak - PHASE_ROOM_DB;
        if !designed.preamp_db.is_finite()
            || designed.preamp_db < f64::from(LOWEST_NEEDED_PREAMP_DB)
        {
            return None;
        }
        let sides = [0, 1].map(|side| {
            loudness_of(
                |frequency| designed.response_db(frequency)[side],
                designed.rate,
            )
        });
        designed.side_loudness_db = sides;
        let power = sides.map(|db| 10_f64.powf(db / 10.0));
        designed.loudness_db = (10.0 * (0.5 * (power[0] + power[1])).log10()).min(0.0);
        Some(designed)
    }

    /// The left side's filters that play.
    #[must_use]
    pub fn left(&self) -> &[Coeffs] {
        &self.left[..self.len_l.min(SIDE_FILTERS)]
    }

    /// The right side's.
    #[must_use]
    pub fn right(&self) -> &[Coeffs] {
        &self.right[..self.len_r.min(SIDE_FILTERS)]
    }

    /// The response of the left and of the right at `frequency`, dB, the preamp included: never
    /// above 0. Less [`Self::preamp_db`] it is what the filters alone do, for a graph.
    #[must_use]
    pub fn response_db(&self, frequency: f64) -> [f64; 2] {
        [self.left(), self.right()]
            .map(|sections| self.preamp_db + filters_db(sections, frequency, self.rate))
    }

    /// The highest response of either side on a fine grid from 1 Hz to [`SEARCH_TOP_SHARE`] of the
    /// rate and at the ends of the band, dB.
    #[must_use]
    pub fn highest_response_db(&self) -> f64 {
        const POINTS: usize = 2000;
        let high = SEARCH_TOP_SHARE * self.rate;
        (0..POINTS)
            .map(|point| high.powf(point as f64 / (POINTS - 1) as f64))
            .chain(band_ends(self.rate))
            .flat_map(|frequency| self.response_db(frequency))
            .fold(f64::NEG_INFINITY, f64::max)
    }

    /// The loudness of a side's channels, dB.
    const fn loudness_of_side(&self, side: Side) -> f64 {
        match side {
            Side::Left => self.side_loudness_db[0],
            Side::Right => self.side_loudness_db[1],
            Side::Neither => self.preamp_db,
        }
    }
}

/// The gains of peaks at [`HEARING_HZ`] whose sum comes closest to `wanted` at those frequencies,
/// each within [`HEARING_GAIN_DB`]: least squares by coordinate descent. A peak's response in
/// decibels is all but proportional to its gain, so one table of how far each reaches serves. The
/// bounds keep the filters from working against each other, as an exact solution's would.
fn fitted(wanted: &[f64; HEARING_BANDS], rate: f64) -> [f64; HEARING_BANDS] {
    /// Where the table is taken, dB: the middle of the range.
    const AT_DB: f64 = 3.0;
    /// Far past where the seven gains stop moving.
    const ROUNDS: usize = 200;
    let hz = HEARING_HZ.map(f64::from);
    let plays = hz.map(|hz| hz <= HIGHEST_FC_SHARE * rate);
    // How much of a peak's gain at `hz[on]` is felt at `hz[at]`.
    let reach: [[f64; HEARING_BANDS]; HEARING_BANDS] = std::array::from_fn(|at| {
        std::array::from_fn(|on| {
            if !plays[at] || !plays[on] {
                return 0.0;
            }
            let q = f64::from(HEARING_Q);
            let peak = Coeffs::design(FilterKind::Peak, hz[on], AT_DB, q, rate);
            filters_db(&[peak], hz[at], rate) / AT_DB
        })
    });
    let highest = f64::from(*HEARING_GAIN_DB.end());
    let mut gains = [0.0_f64; HEARING_BANDS];
    for _ in 0..ROUNDS {
        for band in 0..HEARING_BANDS {
            let (mut along, mut weight) = (0.0, 0.0);
            for (row, &wanted) in reach.iter().zip(wanted) {
                let others: f64 = (row.iter().zip(&gains).enumerate())
                    .filter(|&(other, _)| other != band)
                    .map(|(_, (reach, gain))| reach * gain)
                    .sum();
                along += row[band] * (wanted - others);
                weight += row[band] * row[band];
            }
            gains[band] = if weight > 0.0 {
                (along / weight).clamp(0.0, highest)
            } else {
                0.0
            };
        }
    }
    gains
}

/// What `--self-test` asks of both parts: at every rate of [`CHECKED_RATES`] a part that says
/// something is designed, its filters are stable, and no frequency is raised above its input.
/// Nothing is played, and no value is named.
///
/// # Errors
/// The first rate it fails at, and why.
fn verify(design: impl Fn(f64) -> Option<SideDesigned>) -> Result<(), String> {
    for rate in CHECKED_RATES {
        let designed = design(rate).ok_or_else(|| format!("it cannot play at {rate} Hz"))?;
        let worst = designed.highest_response_db();
        // Not a number is not a pass either.
        if worst.is_nan() || worst > 0.0 {
            return Err(format!("it raises a frequency at {rate} Hz"));
        }
    }
    Ok(())
}

/// [`verify`] of the hearing check's gains.
///
/// # Errors
/// The first rate it fails at, and why.
pub fn verify_hearing(spec: &HearingSpec) -> Result<(), String> {
    if spec.is_neutral() {
        return Ok(());
    }
    verify(|rate| SideDesigned::hearing(spec, rate))
}

/// [`verify`] of the full-range response.
///
/// # Errors
/// The first rate it fails at, and why.
pub fn verify_response(spec: &ResponseSpec) -> Result<(), String> {
    if spec.is_neutral() {
        return Ok(());
    }
    verify(|rate| SideDesigned::response(spec, rate))
}

/// What the stage plays.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sound {
    /// Nothing: every sample as it came.
    Nothing,
    /// The filters resting: their loudness as one gain.
    Resting,
    /// The filters.
    Running,
}

/// One of the two sounds a crossfade moves between, with its filters' history.
#[derive(Clone, Debug)]
struct Bank {
    sound: Sound,
    /// What it was made from; `None` for nothing.
    design: Option<SideDesigned>,
    /// The gain on every channel, linear.
    gain: f64,
    state: [[[f64; 2]; SIDE_FILTERS]; MAX_CHANNELS],
}

impl Bank {
    const REST: [[[f64; 2]; SIDE_FILTERS]; MAX_CHANNELS] = [[[0.0; 2]; SIDE_FILTERS]; MAX_CHANNELS];

    const fn nothing() -> Self {
        Self {
            sound: Sound::Nothing,
            design: None,
            gain: 1.0,
            state: Self::REST,
        }
    }

    /// Become `sound` of `design`, from rest.
    fn become_(&mut self, sound: Sound, design: Option<&SideDesigned>) {
        self.state = Self::REST;
        (self.sound, self.design, self.gain) = match (sound, design) {
            (Sound::Running, Some(design)) => (sound, Some(*design), db_to_gain(design.preamp_db)),
            (Sound::Resting, Some(design)) => {
                (sound, Some(*design), db_to_gain(design.loudness_db))
            }
            _ => (Sound::Nothing, None, 1.0),
        };
    }

    /// The loudness it has on the channels of `side`, dB.
    fn loudness_db(&self, side: Side) -> f64 {
        match (self.sound, &self.design) {
            (Sound::Running, Some(design)) => design.loudness_of_side(side),
            (Sound::Resting, Some(design)) => design.loudness_db,
            _ => 0.0,
        }
    }

    #[inline]
    fn run(&mut self, channel: usize, side: Side, input: f64) -> f64 {
        let mut sample = input * self.gain;
        if self.sound != Sound::Running {
            return sample;
        }
        let Some(design) = &self.design else {
            return sample;
        };
        let sections = match side {
            Side::Left => design.left(),
            Side::Right => design.right(),
            Side::Neither => return sample,
        };
        for (section, state) in sections.iter().zip(&mut self.state[channel]) {
            let output = section.b0 * sample + state[0];
            state[0] = section.b1 * sample - section.a1 * output + state[1];
            state[1] = section.b2 * sample - section.a2 * output;
            sample = output;
        }
        sample
    }

    /// Bring the states that have decayed to rest (`correction::flush_decayed` says why), and with
    /// them one that is no number, which would never leave the recursion again.
    fn flush(&mut self) {
        for state in self.state.as_flattened_mut().as_flattened_mut() {
            if !state.is_finite() || state.abs() < STATE_FLUSH {
                *state = 0.0;
            }
        }
    }
}

/// The stage. See the module documentation.
#[derive(Clone, Debug)]
pub struct SideEq {
    rate: f64,
    sides: Sides,
    /// Each channel's filters, and which of them the layout has.
    channels: [Side; MAX_CHANNELS],
    present: [bool; 3],
    /// The filters wanted.
    design: Option<SideDesigned>,
    compare: bool,
    power: bool,
    original: bool,
    /// The bank playing (or fading in), and the one fading out.
    banks: [Bank; 2],
    active: usize,
    /// Frames left of the crossfade, and its length; `fade_left == 0` when none runs.
    fade_left: u32,
    fade_frames: u32,
    /// The outgoing bank's own make-up gain, frozen when the crossfade began.
    outgoing_extra: f64,
    /// A change that came during a crossfade: the newest wins.
    queued: bool,
    /// What the sound still has to rise by, linear, ≤ 1, and how much it may a frame.
    extra: f64,
    rise: f64,
    /// Sound has gone through since the stage was built or last reset. Until it has, a change lands
    /// at once: there is nothing to crossfade from.
    heard: bool,
}

impl SideEq {
    /// A stage for `sides` that plays nothing, at `rate`.
    #[must_use]
    pub fn new(rate: f64, sides: Sides) -> Self {
        let mut stage = Self {
            rate: 0.0,
            sides,
            channels: [Side::Neither; MAX_CHANNELS],
            present: [false; 3],
            design: None,
            compare: false,
            power: true,
            original: false,
            banks: [Bank::nothing(), Bank::nothing()],
            active: 0,
            fade_left: 0,
            fade_frames: 1,
            outgoing_extra: 1.0,
            queued: false,
            extra: 1.0,
            rise: 1.0,
            heard: false,
        };
        stage.set_rate(rate);
        stage
    }

    /// A new rate: everything lands at once (a new format starts from silence). The filters are the
    /// control side's to design for it ([`Self::set_designed`]).
    pub fn set_rate(&mut self, rate: f64) {
        let rate = rate.max(1.0);
        if rate == self.rate {
            return;
        }
        self.rate = rate;
        self.fade_frames = frames(CROSSFADE_SECONDS, rate);
        self.rise = db_to_gain(RISE_DB_PER_SECOND / rate);
        self.reset();
    }

    /// The position of every channel, in the device's order. One that is not a [`Position`] is on
    /// neither side.
    pub fn set_positions(&mut self, positions: &[Option<Position>]) {
        let mut channels = [Side::Neither; MAX_CHANNELS];
        for (side, &position) in channels.iter_mut().zip(positions) {
            *side = self.sides.of(position);
        }
        self.present =
            Side::ALL.map(|side| channels.iter().take(positions.len()).any(|&on| on == side));
        if channels != self.channels {
            self.channels = channels;
            self.restart();
        }
    }

    /// The filters to play (`None` for none), and whether "Hold to compare" rests them.
    pub fn set_designed(&mut self, designed: Option<&SideDesigned>, compare: bool) {
        if designed == self.design.as_ref() && compare == self.compare {
            return;
        }
        self.design = designed.copied();
        self.compare = compare;
        self.change();
    }

    /// The power switch, for a stage it rests: off, the filters rest, as loud as they were.
    pub fn set_power(&mut self, power: bool) {
        if power != self.power {
            self.power = power;
            self.change();
        }
    }

    /// «Like the original FxSound LLC» with sound: the stage plays nothing.
    pub fn set_original(&mut self, original: bool) {
        if original != self.original {
            self.original = original;
            self.change();
        }
    }

    /// Clear what is under way: a new pair starts from silence with what is wanted now.
    pub fn reset(&mut self) {
        self.land();
        self.extra = 1.0;
        self.heard = false;
    }

    /// The same pair starts again from silence: a crossfade under way lands, and a sound on its way
    /// up goes on rising from where it was.
    pub fn restart(&mut self) {
        let before = self.active;
        let wanted = self.wanted();
        let carried = self.carried(before, wanted);
        self.land();
        self.extra = (self.extra * carried).min(1.0);
    }

    /// Whether a block would leave the stage untouched.
    #[must_use]
    pub fn is_transparent(&self) -> bool {
        self.banks[self.active].sound == Sound::Nothing
            && self.fade_left == 0
            && self.extra >= 1.0
            && !self.queued
    }

    /// Whether the filters really run: designed, and not resting.
    #[must_use]
    pub fn runs(&self) -> bool {
        self.wanted() == Sound::Running
    }

    /// What the sound still has to rise by, dB (0 when nothing).
    #[must_use]
    pub fn extra_db(&self) -> f64 {
        20.0 * self.extra.log10()
    }

    fn wanted(&self) -> Sound {
        if self.design.is_none() || self.original {
            Sound::Nothing
        } else if self.compare || !self.power {
            Sound::Resting
        } else {
            Sound::Running
        }
    }

    /// The make-up gain with which `wanted` of [`Self::design`] is no louder than the bank `from`
    /// on any side the layout has; linear, and above 1 where it is quieter. Filters that come to
    /// rest, or back from it, are as loud as they were by the measure of the comparison.
    fn carried(&self, from: usize, wanted: Sound) -> f64 {
        let from = &self.banks[from];
        let (Some(design), true) = (&self.design, wanted != Sound::Nothing) else {
            let quietest = (Side::ALL.iter().zip(self.present))
                .filter(|(_, present)| *present)
                .map(|(&side, _)| from.loudness_db(side))
                .fold(0.0, f64::min);
            return db_to_gain(quietest);
        };
        let compared = matches!(
            (from.sound, wanted),
            (Sound::Running, Sound::Resting) | (Sound::Resting, Sound::Running)
        );
        if compared && let Some(old) = &from.design {
            return db_to_gain(old.loudness_db - design.loudness_db);
        }
        let louder = (Side::ALL.iter().zip(self.present))
            .filter(|(_, present)| *present)
            .map(|(&side, _)| {
                let to = match wanted {
                    Sound::Running => design.loudness_of_side(side),
                    _ => design.loudness_db,
                };
                from.loudness_db(side) - to
            })
            .fold(f64::INFINITY, f64::min);
        if louder.is_finite() {
            db_to_gain(louder)
        } else {
            1.0
        }
    }

    /// Something changed what is wanted: crossfade to it, or wait for the crossfade under way.
    fn change(&mut self) {
        if !self.heard {
            self.land();
            return;
        }
        if self.fade_left > 0 {
            self.queued = true;
            return;
        }
        let wanted = self.wanted();
        let playing = &self.banks[self.active];
        if wanted == playing.sound && (wanted == Sound::Nothing || playing.design == self.design) {
            return;
        }
        let carried = self.carried(self.active, wanted);
        self.outgoing_extra = self.extra;
        self.extra = (self.extra * carried).min(1.0);
        self.active ^= 1;
        self.banks[self.active].become_(wanted, self.design.as_ref());
        self.fade_left = self.fade_frames;
    }

    /// What is wanted plays now, from rest.
    fn land(&mut self) {
        let wanted = self.wanted();
        self.banks[self.active].become_(wanted, self.design.as_ref());
        self.banks[self.active ^ 1].become_(Sound::Nothing, None);
        self.fade_left = 0;
        self.queued = false;
    }

    /// Run over one interleaved block in place. Returns at once when the stage is transparent.
    pub fn process(&mut self, buffer: &mut [f32], channels: usize) {
        if !buffer.is_empty() {
            self.heard = true;
        }
        if self.is_transparent() || channels == 0 || channels > MAX_CHANNELS {
            return;
        }
        for frame in buffer.chunks_exact_mut(channels) {
            let weight = 1.0 - f64::from(self.fade_left) / f64::from(self.fade_frames);
            let (active, outgoing) = (self.active, self.active ^ 1);
            for (channel, sample) in frame.iter_mut().enumerate() {
                let input = f64::from(*sample);
                let side = self.channels[channel];
                let mut output = self.banks[active].run(channel, side, input) * self.extra;
                if weight < 1.0 {
                    let old = self.banks[outgoing].run(channel, side, input) * self.outgoing_extra;
                    output = weight * output + (1.0 - weight) * old;
                }
                *sample = output as f32;
            }
            if self.fade_left > 0 {
                self.fade_left -= 1;
                if self.fade_left == 0 && std::mem::take(&mut self.queued) {
                    self.change();
                }
            }
            if self.extra < 1.0 {
                self.extra = (self.extra * self.rise).min(1.0);
            }
        }
        for bank in &mut self.banks {
            bank.flush();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEREO: [Option<Position>; 2] = [Some(Position::FrontLeft), Some(Position::FrontRight)];

    fn hearing(left: [f32; 7], right: [f32; 7]) -> HearingSpec {
        HearingSpec::new(left, right).expect("in range")
    }

    /// The left ear hears its high tones worse than the right.
    fn typical() -> HearingSpec {
        hearing(
            [0.0, 0.0, 1.0, 2.5, 4.0, 6.0, 5.0],
            [0.0, 0.0, 0.0, 0.5, 1.5, 2.0, 1.0],
        )
    }

    fn stage(sides: Sides, positions: &[Option<Position>]) -> SideEq {
        let mut stage = SideEq::new(48_000.0, sides);
        stage.set_positions(positions);
        stage
    }

    fn random() -> impl FnMut() -> f64 {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1_u64 << 53) as f64
        }
    }

    /// The level of a sine at `hz` through `stage` on each channel, dB against its input, once the
    /// filters have settled.
    fn gain_db(stage: &mut SideEq, hz: f64, channels: usize) -> Vec<f64> {
        let mut power = vec![0.0; channels];
        let block = 480;
        for index in 0..100 {
            let mut buffer: Vec<f32> = (0..block)
                .flat_map(|frame| {
                    let t = (index * block + frame) as f64 / 48_000.0;
                    let sample = (0.25 * (std::f64::consts::TAU * hz * t).sin()) as f32;
                    std::iter::repeat_n(sample, channels)
                })
                .collect();
            stage.process(&mut buffer, channels);
            if index >= 50 {
                for frame in buffer.chunks_exact(channels) {
                    for (power, sample) in power.iter_mut().zip(frame) {
                        *power += f64::from(*sample).powi(2);
                    }
                }
            }
        }
        power
            .iter()
            .map(|power| 10.0 * (power / (50 * block) as f64 / 0.03125).log10())
            .collect()
    }

    #[test]
    fn with_nothing_to_play_no_sample_is_touched() {
        let mut stage = stage(Sides::Listener, &STEREO);
        // Bit patterns a multiplication by one would not all bring back.
        let block: Vec<f32> = [
            0.1,
            -0.0,
            f32::MIN_POSITIVE / 2.0,
            f32::NAN,
            1.5,
            f32::INFINITY,
        ]
        .into_iter()
        .cycle()
        .take(960)
        .collect();
        let mut heard = block.clone();
        stage.process(&mut heard, 2);
        let bits = |block: &[f32]| block.iter().map(|s| s.to_bits()).collect::<Vec<_>>();
        assert_eq!(bits(&heard), bits(&block));
        // Nor after it has played, once the sound has come back up.
        let designed = SideDesigned::hearing(&typical(), 48_000.0);
        stage.set_designed(designed.as_ref(), false);
        stage.process(&mut vec![0.1; 9600], 2);
        assert!(!stage.is_transparent());
        stage.set_designed(None, false);
        for _ in 0..1000 {
            stage.process(&mut vec![0.1; 960], 2);
        }
        assert!(stage.is_transparent());
        let mut heard = block.clone();
        stage.process(&mut heard, 2);
        assert_eq!(bits(&heard), bits(&block));
    }

    #[test]
    fn a_spec_that_changes_nothing_is_not_designed() {
        let flat = hearing([0.0; 7], [0.0; 7]);
        assert_eq!(SideDesigned::hearing(&flat, 48_000.0), None);
        assert_eq!(SideDesigned::response(&ResponseSpec::NONE, 48_000.0), None);
        // At 16 kHz there is nothing at 8 kHz to raise.
        let top = hearing([0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 6.0], [0.0; 7]);
        assert_eq!(SideDesigned::hearing(&top, 16_000.0), None);
        assert!(SideDesigned::hearing(&top, 22_050.0).is_some());
    }

    #[test]
    fn the_gains_asked_for_are_what_the_filters_come_to() {
        for (wanted, within) in [
            // Peaks as they are would come out at 14 dB here.
            ([0.0, 0.0, 6.0, 6.0, 6.0, 6.0, 6.0], 0.6),
            ([6.0; 7], 0.6),
            ([0.0, 0.0, 0.0, 2.0, 5.0, 6.0, 6.0], 1.0),
            ([0.0, 0.0, 1.0, 3.0, 6.0, 4.0, 2.0], 0.6),
        ] {
            let designed =
                SideDesigned::hearing(&hearing(wanted, [0.0; 7]), 48_000.0).expect("plays");
            for (hz, wanted) in HEARING_HZ.iter().zip(wanted) {
                let at = designed.response_db(f64::from(*hz))[0] - designed.preamp_db;
                // 1 kHz lies in the skirt of 2 kHz: peaks cannot leave it at nothing.
                let within = if *hz == 1000.0 { 1.3 } else { within };
                assert!((at - f64::from(wanted)).abs() < within, "{hz}: {at}");
            }
            assert!(designed.preamp_db > -8.0, "{}", designed.preamp_db);
        }
    }

    /// A peak on its own is not met: a graph of the gains asked for would show what does not play.
    #[test]
    fn a_narrow_gain_comes_out_lower_and_wider_than_asked_for() {
        let alone = hearing([0.0, 0.0, 0.0, 0.0, 0.0, 6.0, 0.0], [0.0; 7]);
        let designed = SideDesigned::hearing(&alone, 48_000.0).expect("plays");
        for (hz, comes_to) in [(4000.0, 1.6), (6000.0, 4.1), (8000.0, 2.2)] {
            let at = designed.response_db(hz)[0] - designed.preamp_db;
            assert!((at - comes_to).abs() < 0.1, "{hz}: {at}");
        }
    }

    /// Random parts at every rate: no frequency is raised, on either side (design §1).
    #[test]
    fn no_frequency_is_raised_at_any_rate() {
        let mut next = random();
        for round in 0..150 {
            let mut gains = || -> [f32; 7] { std::array::from_fn(|_| (next() * 6.0) as f32) };
            let spec = hearing(gains(), gains());
            let mut filters = || -> Vec<ResponseFilter> {
                (0..(next() * 6.99) as usize)
                    .map(|_| ResponseFilter {
                        fc: (350.0 * (28.5_f64).powf(next())) as f32,
                        gain_db: (next() * 9.0 - 6.0) as f32,
                        q: (0.5 + next() * 1.5) as f32,
                    })
                    .collect()
            };
            let response = ResponseSpec::new(&filters(), &filters()).expect("in range");
            for rate in CHECKED_RATES {
                let designed = SideDesigned::hearing(&spec, rate).expect("plays");
                let worst = designed.highest_response_db();
                assert!(worst <= -0.9, "round {round}, {rate} Hz: {worst}");
                assert!(designed.loudness_db <= 0.0);
                // The response may be refused, when its filters pile up; never raised.
                if let Some(designed) = SideDesigned::response(&response, rate) {
                    let worst = designed.highest_response_db();
                    assert!(worst <= -0.9, "round {round}, {rate} Hz: {worst}");
                }
            }
        }
        for rate in [16_000.0, 22_050.0, 32_000.0] {
            let designed = SideDesigned::hearing(&typical(), rate).expect("plays");
            assert!(designed.highest_response_db() <= -0.9);
        }
        assert_eq!(verify_hearing(&typical()), Ok(()));
        let pile = ResponseFilter {
            fc: 1000.0,
            gain_db: 3.0,
            q: 1.0,
        };
        let piled = ResponseSpec::new(&[pile; 6], &[]).expect("each is in range");
        assert_eq!(SideDesigned::response(&piled, 48_000.0), None, "18 dB");
        assert!(verify_response(&piled).is_err());
    }

    #[test]
    fn each_side_plays_its_own_filters_and_the_rest_the_preamp() {
        use Position as P;
        let layout = [
            P::FrontLeft,
            P::FrontRight,
            P::FrontCentre,
            P::Lfe,
            P::RearLeft,
            P::RearRight,
            P::SideLeft,
            P::SideRight,
        ]
        .map(Some);
        let designed = SideDesigned::hearing(&typical(), 48_000.0).expect("plays");
        let mut ears = stage(Sides::Listener, &layout);
        ears.set_designed(Some(&designed), false);
        let at = gain_db(&mut ears, 6000.0, 8);
        let [left, right] = designed.response_db(6000.0);
        for (channel, wanted) in [
            left,
            right,
            designed.preamp_db,
            designed.preamp_db,
            left,
            right,
            left,
            right,
        ]
        .into_iter()
        .enumerate()
        {
            assert!((at[channel] - wanted).abs() < 0.05, "{channel}: {at:?}");
        }
        assert!(left > right + 2.0, "{left} {right}");

        // The response was measured on the front pair, and is for no other speaker.
        let cut = ResponseFilter {
            fc: 2000.0,
            gain_db: -4.0,
            q: 1.0,
        };
        let response = ResponseSpec::new(&[cut], &[]).expect("in range");
        let designed = SideDesigned::response(&response, 48_000.0).expect("plays");
        let mut front = stage(Sides::FrontPair, &layout);
        front.set_designed(Some(&designed), false);
        let at = gain_db(&mut front, 2000.0, 8);
        assert!((at[0] + 5.0).abs() < 0.05, "{at:?}");
        assert!(at[1..].iter().all(|db| (db + 1.0).abs() < 0.05), "{at:?}");
        assert!(!Sides::Listener.are_in(&[Some(P::Mono)]));
        assert!(!Sides::FrontPair.are_in(&[Some(P::RearLeft), None]));
        assert!(Sides::Listener.are_in(&[None, Some(P::RearLeft)]));
    }

    /// The steepest step between two samples of a channel, and the loudest sample.
    fn steepest(blocks: &[f32], last: &mut [f32; 2]) -> f32 {
        let mut steepest = 0.0_f32;
        for frame in blocks.as_chunks::<2>().0 {
            for (last, sample) in last.iter_mut().zip(frame) {
                steepest = steepest.max((sample - *last).abs());
                *last = *sample;
            }
        }
        steepest
    }

    fn sine(block: usize, hz: f64) -> Vec<f32> {
        (0..480)
            .flat_map(|frame| {
                let t = (block * 480 + frame) as f64 / 48_000.0;
                let sample = (0.3 * (std::f64::consts::TAU * hz * t).sin()) as f32;
                [sample, sample]
            })
            .collect()
    }

    #[test]
    fn no_change_clicks_and_none_makes_the_sound_louder_at_once() {
        let first = SideDesigned::hearing(&typical(), 48_000.0);
        let swapped = hearing(typical().right_db, typical().left_db);
        let second = SideDesigned::hearing(&swapped, 48_000.0);
        let mut stage = stage(Sides::Listener, &STEREO);
        let mut last = [0.0; 2];
        // Changes come closer than a crossfade is long, too.
        type Step<'a> = (usize, Box<dyn Fn(&mut SideEq) + 'a>);
        let steps: Vec<Step<'_>> = vec![
            (50, Box::new(|s| s.set_designed(first.as_ref(), false))),
            (100, Box::new(|s| s.set_designed(second.as_ref(), false))),
            (101, Box::new(|s| s.set_designed(first.as_ref(), false))),
            (150, Box::new(|s| s.set_designed(first.as_ref(), true))),
            (200, Box::new(|s| s.set_designed(first.as_ref(), false))),
            (201, Box::new(|s| s.set_power(false))),
            (250, Box::new(|s| s.set_power(true))),
            (300, Box::new(|s| s.set_original(true))),
            (301, Box::new(|s| s.set_original(false))),
            (350, Box::new(|s| s.set_designed(None, false))),
        ];
        for block in 0..900 {
            for (_, step) in steps.iter().filter(|(at, _)| *at == block) {
                step(&mut stage);
            }
            let mut buffer = sine(block, 440.0);
            stage.process(&mut buffer, 2);
            // A 440 Hz sine of 0.3 moves 0.0173 a sample at the steepest.
            let step = steepest(&buffer, &mut last);
            assert!(step < 0.019, "block {block}: {step}");
            assert!(buffer.iter().all(|sample| sample.abs() <= 0.3001));
        }
        assert!(stage.is_transparent(), "all of it has come back");
    }

    #[test]
    fn taking_it_away_rises_at_three_decibels_a_second() {
        let designed = SideDesigned::hearing(&typical(), 48_000.0).expect("plays");
        let mut stage = stage(Sides::Listener, &STEREO);
        stage.set_designed(Some(&designed), false);
        stage.process(&mut sine(0, 440.0), 2);
        stage.set_designed(None, false);
        let quieter = stage.extra_db();
        // The side that was quieter sets where the rise starts: neither ear gets louder at once.
        let [left, right] = designed.side_loudness_db;
        assert!((quieter - left.min(right)).abs() < 1e-9, "{quieter}");
        for block in 0..100 {
            stage.process(&mut sine(block, 440.0), 2);
        }
        assert!((stage.extra_db() - quieter - 3.0).abs() < 0.05);
        // The same pair starts again: it goes on from there. A new one starts whole.
        let before = stage.extra_db();
        stage.restart();
        assert!((stage.extra_db() - before).abs() < 1e-9);
        stage.reset();
        assert!(stage.is_transparent());
    }

    #[test]
    fn a_comparison_is_as_loud_as_the_filters_and_needs_no_rise() {
        let designed = SideDesigned::hearing(&typical(), 48_000.0).expect("plays");
        let mut stage = stage(Sides::Listener, &STEREO);
        stage.set_designed(Some(&designed), false);
        stage.process(&mut sine(0, 440.0), 2);
        stage.set_designed(Some(&designed), true);
        assert!(!stage.runs());
        assert!(stage.extra_db().abs() < 1e-9, "{}", stage.extra_db());
        let at = gain_db(&mut stage, 6000.0, 2);
        for db in at {
            assert!((db - designed.loudness_db).abs() < 0.01, "{db}");
        }
        stage.set_designed(Some(&designed), false);
        assert!(stage.runs() && stage.extra_db().abs() < 1e-9);
    }

    #[test]
    fn a_sample_that_is_no_number_does_not_stay() {
        let designed = SideDesigned::hearing(&typical(), 48_000.0);
        let mut stage = stage(Sides::Listener, &STEREO);
        stage.set_designed(designed.as_ref(), false);
        stage.process(&mut [f32::NAN; 96], 2);
        let mut after = sine(0, 440.0);
        stage.process(&mut after, 2);
        assert!(after.iter().all(|sample| sample.is_finite()));
    }
}
