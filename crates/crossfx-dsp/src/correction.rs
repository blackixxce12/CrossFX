//! The headphone profile (AGENTS.md 3.13, design §3.2): the first stage inside the music chain, in
//! front of the presets.
//!
//! Up to [`MOST_FILTERS`] peak and shelf filters in the forms AutoEq and Equalizer APO use (RBJ,
//! with Q), the same on every channel; the subwoofer gets the preamp alone, so its balance with the
//! rest stays. Coefficients and state are `f64`: at 192 kHz a 20 Hz shelf is beyond `f32`. A
//! filter above 0.475 of the rate is left out.
//!
//! **Headroom.** The preamp is `min(file's preamp, −peak, 0)`, the peak found on a 384-point grid
//! from 1 Hz to 0.4999 of the rate ([`SEARCH_TOP_SHARE`]: a shelf low in the band overshoots below
//! 10 Hz, and a high shelf with a high Q overshoots its gain between its corner and half the rate),
//! each maximum of the grid refined between its neighbours, at every filter's frequency and at both
//! ends of the band (`band_ends`), where a shelf reaches its full gain, so no frequency from DC to
//! half the rate is raised above its input. A profile that needs less than [`LOWEST_NEEDED_PREAMP_DB`] is refused and plays as
//! none. Sample peaks can still grow through the filters' phase; the limiter behind catches them,
//! which is why the filters never run in front of the bypass (power off).
//!
//! **Nothing gets suddenly louder.** A profile makes the sound quieter by `L` dB, its loudness:
//! pink noise weighted as in BS.1770, computed from the curve, never above 0 ([`loudness_db`]).
//! The stage plays one of three things:
//!
//! * nothing: no profile, «Like the original FxSound LLC» with sound, or one refused;
//! * the profile resting: no filters and the gain `L`, while it is on but does not run (power off,
//!   a rate below 32 kHz, "Hold to compare"), so comparing and the power button are level-matched;
//! * the profile running.
//!
//! Moving from one to another crossfades over [`CROSSFADE_SECONDS`], the incoming one from rest; a
//! change that comes during a crossfade waits for it to end, and only the newest waits. The power
//! switch changes at once, in the engine's closed dip. When the new sound would be louder than
//! the old one, it starts at the old loudness and rises at most [`RISE_DB_PER_SECOND`]: one gain,
//! `extra ≤ 0`, kept across pairs and formats, 0 when the stage is built.
//!
//! **A stated loudness.** The tonal balance's page listens to the music that plays, and pink noise is
//! not it: two places of a slider that are equally loud on that music differ by decibels on pink
//! noise, and the rise above would play one of them quieter for a second, always the same one. So its
//! previews state how loud they are ([`Correction::set_tuning_designed`]), and rest at that.
//! What `extra` takes when one sound gives way to another (`Loud::step_to`):
//!
//! * both stated, and the same: nothing. They are one question, or a result held to compare;
//! * a stated one ends: the stated loudness against the most the next can have, which is its gain
//!   when it runs no filter, and the input's own loudness when it does;
//! * otherwise (into a preview, to the next question or the result) the larger step of the two
//!   measures, pink noise standing in where nothing is stated. Out of filters nothing was stated of
//!   it never gives any of `extra` back: on the music they may be quieter than on pink noise.
//!
//! The same design under another statement goes on playing as it is: only what is known of it
//! changed. The headphone profile never states one.
//!
//! With nothing to play and `extra` run out the stage returns before touching a sample: with no
//! calibration the chain is bit for bit what it was.
//!
//! Real-time rules: designing a profile is a bounded computation on fixed arrays, done when its
//! spec or the rate changes; nothing here allocates.

use crossfx_core::calibration::{FilterKind, LOWEST_NEEDED_PREAMP_DB, MOST_FILTERS, ProfileSpec};

use crate::biquad::MAX_CHANNELS;

/// How long one sound takes to replace another.
pub const CROSSFADE_SECONDS: f64 = 0.030;
/// How fast the sound may get louder when the profile goes or changes.
pub const RISE_DB_PER_SECOND: f64 = 3.0;
/// The lowest rate the profile runs at; below it the profile rests.
pub const LOWEST_RUNNING_RATE: f64 = 32_000.0;
/// The highest frequency of a filter, as a share of the rate; a filter above it is left out.
pub const HIGHEST_FC_SHARE: f64 = 0.475;
/// The points of the grid the peak is searched on.
pub const PEAK_GRID_POINTS: usize = 384;
/// The top of the band the peak is searched in, as a share of the rate. A filter's own frequency is
/// at most [`HIGHEST_FC_SHARE`], but a high shelf with a Q above 0.707 rises above its gain between
/// its corner and half the rate (its maximum lies at 0.48 of the rate for a corner at 0.475), so the
/// search goes up to here, the last point that is short of half the rate.
pub const SEARCH_TOP_SHARE: f64 = 0.4999;
/// How long the stage fades back in after a non-finite sample silenced the chain.
pub const RECOVERY_SECONDS: f64 = 0.300;

/// One biquad's coefficients, normalised (`a0 = 1`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Coeffs {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

impl Coeffs {
    /// Passes everything unchanged.
    pub const IDENTITY: Self = Self {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
    };

    /// The RBJ form of a peak or shelf with Q at `rate`, as AutoEq and Equalizer APO design it.
    #[must_use]
    pub fn design(kind: FilterKind, fc: f64, gain_db: f64, q: f64, rate: f64) -> Self {
        let a = 10_f64.powf(gain_db / 40.0);
        let w0 = std::f64::consts::TAU * fc / rate;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * q);
        let root = 2.0 * a.sqrt() * alpha;
        let (b0, b1, b2, a0, a1, a2) = match kind {
            FilterKind::Peak => (
                1.0 + alpha * a,
                -2.0 * cos,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cos,
                1.0 - alpha / a,
            ),
            FilterKind::LowShelf => (
                a * ((a + 1.0) - (a - 1.0) * cos + root),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                a * ((a + 1.0) - (a - 1.0) * cos - root),
                (a + 1.0) + (a - 1.0) * cos + root,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                (a + 1.0) + (a - 1.0) * cos - root,
            ),
            FilterKind::HighShelf => (
                a * ((a + 1.0) + (a - 1.0) * cos + root),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                a * ((a + 1.0) + (a - 1.0) * cos - root),
                (a + 1.0) - (a - 1.0) * cos + root,
                2.0 * ((a - 1.0) - (a + 1.0) * cos),
                (a + 1.0) - (a - 1.0) * cos - root,
            ),
        };
        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        }
    }

    /// `|H|²` at `frequency` for `rate`.
    #[must_use]
    pub fn power_at(&self, frequency: f64, rate: f64) -> f64 {
        let w = std::f64::consts::TAU * frequency / rate;
        let (s1, c1) = w.sin_cos();
        let (s2, c2) = (2.0 * w).sin_cos();
        let (nr, ni) = (
            self.b0 + self.b1 * c1 + self.b2 * c2,
            -(self.b1 * s1 + self.b2 * s2),
        );
        let (dr, di) = (
            1.0 + self.a1 * c1 + self.a2 * c2,
            -(self.a1 * s1 + self.a2 * s2),
        );
        (nr * nr + ni * ni) / (dr * dr + di * di).max(f64::MIN_POSITIVE)
    }

    /// Whether both poles lie inside the unit circle.
    #[must_use]
    pub fn is_stable(&self) -> bool {
        self.a2.abs() < 1.0 && self.a1.abs() < 1.0 + self.a2 && self.is_finite()
    }

    fn is_finite(&self) -> bool {
        [self.b0, self.b1, self.b2, self.a1, self.a2]
            .iter()
            .all(|value| value.is_finite())
    }
}

/// A profile designed for one rate: the filters that play, the preamp and the loudness.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Design {
    pub sections: [Coeffs; MOST_FILTERS],
    pub len: usize,
    /// The gain in front of the filters, dB: `min(file's preamp, −peak, 0)`.
    pub preamp_db: f64,
    /// How much quieter the profile makes pink noise, BS.1770-weighted, dB, never above 0.
    pub loudness_db: f64,
}

impl Design {
    /// The response of the filters and the preamp at `frequency`, dB.
    #[must_use]
    pub fn response_db(&self, frequency: f64, rate: f64) -> f64 {
        self.preamp_db + filters_db(&self.sections[..self.len], frequency, rate)
    }
}

pub(crate) fn filters_db(sections: &[Coeffs], frequency: f64, rate: f64) -> f64 {
    sections
        .iter()
        .map(|section| 10.0 * section.power_at(frequency, rate).max(1e-30).log10())
        .sum()
}

/// Why a profile does not play at a rate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Refused {
    /// It would need less preamp than [`LOWEST_NEEDED_PREAMP_DB`] to raise no frequency.
    TooMuchBoost { needed_db: f64 },
    /// A filter is not stable at this rate.
    Unstable,
}

/// A profile designed ahead, off the audio thread, for one rate (design §3.2): what the control side
/// hands the lane with the profile, so that the lane only swaps banks. `design` is `None` for a
/// profile refused at that rate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Designed {
    pub rate: f64,
    pub design: Option<Design>,
}

impl Designed {
    /// Design `spec` for `rate` ([`design`]), keeping the rate it is for.
    #[must_use]
    pub fn for_rate(spec: &ProfileSpec, rate: f64) -> Self {
        let rate = rate.max(1.0);
        Self {
            rate,
            design: design(spec, rate).ok(),
        }
    }
}

/// Design `spec` for `rate`. No allocation.
///
/// # Errors
/// [`Refused`] when the profile cannot play at this rate.
pub fn design(spec: &ProfileSpec, rate: f64) -> Result<Design, Refused> {
    let mut sections = [Coeffs::IDENTITY; MOST_FILTERS];
    let mut len = 0;
    let highest = HIGHEST_FC_SHARE * rate;
    for filter in spec.filters() {
        let fc = f64::from(filter.fc);
        if fc > highest {
            continue;
        }
        let section = Coeffs::design(
            filter.kind,
            fc,
            f64::from(filter.gain_db),
            f64::from(filter.q),
            rate,
        );
        if !section.is_stable() {
            return Err(Refused::Unstable);
        }
        sections[len] = section;
        len += 1;
    }
    let peak = peak_db(
        &sections[..len],
        spec.filters().iter().map(|filter| f64::from(filter.fc)),
        rate,
    );
    if -peak < f64::from(LOWEST_NEEDED_PREAMP_DB) {
        return Err(Refused::TooMuchBoost { needed_db: -peak });
    }
    let preamp_db = f64::from(spec.preamp_db).min(-peak).min(0.0);
    let mut design = Design {
        sections,
        len,
        preamp_db,
        loudness_db: 0.0,
    };
    design.loudness_db = loudness_db(&design, rate);
    Ok(design)
}

/// The two ends of the band at `rate`: just above DC and just below half the rate. A low shelf
/// reaches its full gain at DC and a high shelf at half the rate, and both are monotonic beyond
/// their corner, so their maxima outside the grid lie here.
pub(crate) fn band_ends(rate: f64) -> [f64; 2] {
    [0.01, SEARCH_TOP_SHARE * rate]
}

/// The highest gain of `sections` on the grid (1 Hz to [`SEARCH_TOP_SHARE`] of the rate), at every
/// filter's frequency (`corners`) and at the ends of the band (`band_ends`), dB.
pub(crate) fn peak_db(sections: &[Coeffs], corners: impl Iterator<Item = f64>, rate: f64) -> f64 {
    let (low, high) = (1.0_f64, SEARCH_TOP_SHARE * rate);
    let step = (high / low).ln() / (PEAK_GRID_POINTS - 1) as f64;
    let grid = (0..PEAK_GRID_POINTS).map(|point| low * (step * point as f64).exp());
    let corners = corners.filter(|fc| *fc <= HIGHEST_FC_SHARE * rate);
    let at = |frequency: f64| filters_db(sections, frequency, rate);
    let on_grid = |point: usize| at(low * (step * point as f64).exp());
    // Each maximum of the grid is refined between its neighbours (a golden-section search on the
    // logarithm of the frequency), so a narrow peak between two points is not missed; the last
    // point has only one neighbour, below it.
    let mut refined = f64::NEG_INFINITY;
    for point in 1..PEAK_GRID_POINTS {
        let last = point == PEAK_GRID_POINTS - 1;
        let here = on_grid(point);
        if here < on_grid(point - 1) || (!last && here < on_grid(point + 1)) {
            continue;
        }
        let (mut a, mut b) = (
            step * (point - 1) as f64,
            step * (if last { point } else { point + 1 }) as f64,
        );
        const RATIO: f64 = 0.618_033_988_749_895;
        for _ in 0..24 {
            let (c, d) = (b - RATIO * (b - a), a + RATIO * (b - a));
            if at(low * c.exp()) > at(low * d.exp()) {
                b = d;
            } else {
                a = c;
            }
        }
        refined = refined.max(at(low * (0.5 * (a + b)).exp()));
    }
    grid.chain(corners)
        .chain(band_ends(rate))
        .map(at)
        .fold(refined, f64::max)
}

/// The rates the self-test designs every profile at.
pub const CHECKED_RATES: [f64; 4] = [44_100.0, 48_000.0, 96_000.0, 192_000.0];

/// What `--self-test` asks of a profile (design §5.6): at every rate of [`CHECKED_RATES`] it is
/// designed, every filter is stable, and no frequency on a fine grid or at the ends of the band is
/// raised above its input by more than 0.05 dB. Nothing is played.
///
/// # Errors
/// The first rate it fails at, and why.
pub fn verify(spec: &ProfileSpec) -> Result<(), String> {
    for rate in CHECKED_RATES {
        let design = design(spec, rate).map_err(|refused| match refused {
            Refused::TooMuchBoost { needed_db } => {
                format!("at {rate} Hz it would need {needed_db:.1} dB of preamp")
            }
            Refused::Unstable => format!("a filter is not stable at {rate} Hz"),
        })?;
        let worst = highest_response_db(&design, rate);
        if worst > 0.05 {
            return Err(format!(
                "it raises a frequency by {worst:.2} dB at {rate} Hz"
            ));
        }
    }
    Ok(())
}

/// The highest response of `design` (preamp included), dB, on a fine grid from 1 Hz to
/// [`SEARCH_TOP_SHARE`] of the rate and at the ends of the band (`band_ends`): what `verify` holds
/// against the design's own search.
fn highest_response_db(design: &Design, rate: f64) -> f64 {
    const POINTS: usize = 2000;
    let high = SEARCH_TOP_SHARE * rate;
    (0..POINTS)
        .map(|point| high.powf(point as f64 / (POINTS - 1) as f64))
        .chain(band_ends(rate))
        .map(|frequency| design.response_db(frequency, rate))
        .fold(f64::NEG_INFINITY, f64::max)
}

/// `|H|²` of BS.1770's K-weighting at `frequency` (its 48 kHz coefficients).
pub(crate) fn k_weight(frequency: f64) -> f64 {
    let shelf = Coeffs {
        b0: 1.535_124_859_586_97,
        b1: -2.691_696_189_406_38,
        b2: 1.198_392_810_852_85,
        a1: -1.690_659_293_182_41,
        a2: 0.732_480_774_215_85,
    };
    let high_pass = Coeffs {
        b0: 1.0,
        b1: -2.0,
        b2: 1.0,
        a1: -1.990_047_454_833_98,
        a2: 0.990_072_250_366_21,
    };
    shelf.power_at(frequency, 48_000.0) * high_pass.power_at(frequency, 48_000.0)
}

/// How much quieter `design` makes pink noise, K-weighted, dB, never above 0: the power average of
/// its response on a logarithmic grid from 20 Hz to 20 kHz (or 0.475 of the rate), each point
/// weighted by K-weighting. Pink noise has equal power in every equal share of an octave, so the
/// logarithmic grid needs no other weight.
#[must_use]
pub fn loudness_db(design: &Design, rate: f64) -> f64 {
    loudness_of(|frequency| design.response_db(frequency, rate), rate)
}

/// [`loudness_db`] of any response, dB at a frequency.
pub(crate) fn loudness_of(response_db: impl Fn(f64) -> f64, rate: f64) -> f64 {
    const POINTS: usize = 256;
    let (low, high) = (20.0_f64, (HIGHEST_FC_SHARE * rate).min(20_000.0));
    let step = (high / low).ln() / (POINTS - 1) as f64;
    let (mut with, mut without) = (0.0, 0.0);
    for point in 0..POINTS {
        let frequency = low * (step * point as f64).exp();
        let weight = k_weight(frequency);
        with += weight * 10_f64.powf(response_db(frequency) / 10.0);
        without += weight;
    }
    (10.0 * (with / without).log10()).min(0.0)
}

/// What the stage plays.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sound {
    /// Nothing: every sample as it came.
    Nothing,
    /// The profile resting: no filters, its loudness as a gain.
    Resting { loudness_db: f64 },
    /// The profile.
    Running,
}

/// How loud a sound is, as far as the stage knows.
#[derive(Clone, Copy, Debug)]
struct Loud {
    /// On pink noise, dB.
    pink_db: f64,
    /// On the music that plays, as the window states it, dB.
    stated_db: Option<f64>,
    /// Whether filters run. Without them the loudness is one gain, whatever plays.
    runs: bool,
}

impl Loud {
    /// How much quieter `to` has to start than it is, dB, so that it is no louder than this one:
    /// above 0 when it is the quieter one by itself. See "A stated loudness" of the module.
    fn step_to(self, to: Self) -> f64 {
        let pink = self.pink_db - to.pink_db;
        match (self.stated_db, to.stated_db) {
            (None, None) => pink,
            (Some(from), Some(stated)) if from == stated => 0.0,
            (Some(from), None) => from - if to.runs { 0.0 } else { to.pink_db },
            (Some(from), Some(stated)) => pink.min(from - stated),
            // Filters nothing was stated of can be quieter on the music than on pink noise: what is
            // still rising is not let off its rise on the word of a noise.
            (None, Some(stated)) => {
                let step = pink.min(self.pink_db - stated);
                if self.runs { step.min(0.0) } else { step }
            }
        }
    }
}

/// One of the two sounds a crossfade moves between, with its filters' history.
#[derive(Clone, Debug)]
struct Bank {
    sound: Sound,
    sections: [Coeffs; MOST_FILTERS],
    len: usize,
    /// The gain on every channel but the subwoofer, linear.
    gain: f64,
    /// The subwoofer's gain, linear.
    lfe_gain: f64,
    /// The loudness this sound has on pink noise, dB.
    loudness_db: f64,
    /// The one the window states for it ([`Correction::set_tuning_designed`]), dB.
    stated: Option<f64>,
    state: [[[f64; 2]; MAX_CHANNELS]; MOST_FILTERS],
}

impl Bank {
    const fn nothing() -> Self {
        Self {
            sound: Sound::Nothing,
            sections: [Coeffs::IDENTITY; MOST_FILTERS],
            len: 0,
            gain: 1.0,
            lfe_gain: 1.0,
            loudness_db: 0.0,
            stated: None,
            state: [[[0.0; 2]; MAX_CHANNELS]; MOST_FILTERS],
        }
    }

    fn loud(&self) -> Loud {
        Loud {
            pink_db: self.loudness_db,
            stated_db: self.stated,
            runs: self.sound == Sound::Running,
        }
    }

    /// Become `sound`, from rest.
    fn become_(&mut self, sound: Sound, design: Option<&Design>, stated: Option<f64>) {
        self.sound = sound;
        self.stated = stated;
        self.state = [[[0.0; 2]; MAX_CHANNELS]; MOST_FILTERS];
        self.len = 0;
        match (sound, design) {
            (Sound::Running, Some(design)) => {
                self.sections = design.sections;
                self.len = design.len;
                self.gain = db_to_gain(design.preamp_db);
                self.lfe_gain = self.gain;
                self.loudness_db = design.loudness_db;
            }
            (Sound::Resting { loudness_db }, _) => {
                self.gain = db_to_gain(loudness_db);
                self.lfe_gain = self.gain;
                self.loudness_db = design.map_or(loudness_db, |design| design.loudness_db);
            }
            _ => {
                self.sound = Sound::Nothing;
                self.stated = None;
                self.gain = 1.0;
                self.lfe_gain = 1.0;
                self.loudness_db = 0.0;
            }
        }
    }

    #[inline]
    fn run(&mut self, channel: usize, lfe: bool, input: f64) -> f64 {
        if lfe {
            return input * self.lfe_gain;
        }
        let mut sample = input * self.gain;
        for (section, state) in self.sections[..self.len].iter().zip(self.state.iter_mut()) {
            let state = &mut state[channel];
            let output = section.b0 * sample + state[0];
            state[0] = section.b1 * sample - section.a1 * output + state[1];
            state[1] = section.b2 * sample - section.a2 * output;
            sample = output;
        }
        sample
    }

    fn clear(&mut self) {
        self.state = [[[0.0; 2]; MAX_CHANNELS]; MOST_FILTERS];
    }

    /// Bring the states that have decayed below [`STATE_FLUSH`] to rest.
    fn flush(&mut self) {
        flush_decayed(self.state[..self.len].as_flattened_mut().as_flattened_mut());
    }
}

/// A filter state smaller than this is read as zero once a block is done: hundreds of dB under the
/// smallest sample that is heard, and far above the numbers a processor is slow with.
pub(crate) const STATE_FLUSH: f64 = 1.0e-30;

/// Zero the filter states below [`STATE_FLUSH`].
///
/// In digital silence a recursion decays towards zero and never arrives: its state sticks among
/// the subnormals, and every sample after that is slow arithmetic on many processors for as long as
/// the silence lasts. The effect in `audiodg` is handed such silence whenever a program keeps its
/// stream open. Once a block rather than once a sample, as the leveller does it.
pub(crate) fn flush_decayed(states: &mut [f64]) {
    for state in states {
        if state.abs() < STATE_FLUSH {
            *state = 0.0;
        }
    }
}

pub(crate) fn db_to_gain(db: f64) -> f64 {
    10_f64.powf(db / 20.0)
}

/// The profile stage. See the module documentation.
#[derive(Clone, Debug)]
pub struct Correction {
    rate: f64,
    lfe: Option<usize>,
    /// The profile wanted, and its design for the rate (`None` when refused or absent).
    spec: Option<ProfileSpec>,
    design: Option<Design>,
    /// How loud the window says it is on the music that plays, dB.
    stated: Option<f64>,
    compare: bool,
    power: bool,
    original: bool,
    /// The bank playing (or fading in), and the one fading out.
    banks: [Bank; 2],
    active: usize,
    /// How far the crossfade has got, in frames, and how long it is; `fade_left == 0` when none
    /// runs.
    fade_left: u32,
    fade_frames: u32,
    /// The outgoing bank's own make-up gain, frozen when the crossfade began.
    outgoing_extra: f64,
    /// A change that came during a crossfade: the newest wins.
    queued: bool,
    /// `extra`, linear, ≤ 1, and how much it may grow per frame.
    extra: f64,
    rise: f64,
    /// Frames left of the fade in after a recovery, and its length.
    recovery_left: u32,
    recovery_frames: u32,
    /// Sound has gone through since the stage was built or last reset. Until it has, a change
    /// lands at once: there is nothing to crossfade from.
    heard: bool,
}

impl Correction {
    /// A stage that plays nothing, at `rate`.
    #[must_use]
    pub fn new(rate: f64) -> Self {
        let mut stage = Self {
            rate: 0.0,
            lfe: None,
            spec: None,
            design: None,
            stated: None,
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
            recovery_left: 0,
            recovery_frames: 1,
            heard: false,
        };
        stage.set_rate(rate);
        stage
    }

    /// A new rate: the profile is designed again, and what plays changes at once, from rest
    /// (the engine calls this with the stream's history cleared). `extra` is kept.
    pub fn set_rate(&mut self, rate: f64) {
        let rate = rate.max(1.0);
        if rate == self.rate {
            return;
        }
        self.rate = rate;
        self.fade_frames = frames(CROSSFADE_SECONDS, rate);
        self.recovery_frames = frames(RECOVERY_SECONDS, rate);
        self.rise = db_to_gain(RISE_DB_PER_SECOND / rate);
        self.redesign();
        self.land_at_once();
    }

    /// Name the subwoofer, which gets the preamp without the filters.
    pub const fn set_lfe_channel(&mut self, channel: Option<usize>) {
        self.lfe = channel;
    }

    /// The profile wanted (`None` for none) and whether "Hold to compare" rests it. The profile is
    /// designed here; the lane hands it over designed ([`Self::set_profile_designed`]).
    pub fn set_profile(&mut self, spec: Option<&ProfileSpec>, compare: bool) {
        self.set_profile_designed(spec, None, compare);
    }

    /// [`Self::set_profile`] with the profile designed ahead, off the audio thread: when
    /// `designed` is for the stage's rate it is taken as it is, and the stage only swaps banks.
    /// Otherwise (no design, or one for a rate the stage no longer runs at) it is designed here.
    pub fn set_profile_designed(
        &mut self,
        spec: Option<&ProfileSpec>,
        designed: Option<&Designed>,
        compare: bool,
    ) {
        self.set_tuning_designed(spec, designed, compare, None);
    }

    /// [`Self::set_profile_designed`] for the tuning by ear. `stated` is how loud the calibration
    /// window says it plays on the music that is playing, its preamp included, dB, at most 0:
    /// `None` for pink noise's word ("A stated loudness" of the module).
    pub fn set_tuning_designed(
        &mut self,
        spec: Option<&ProfileSpec>,
        designed: Option<&Designed>,
        compare: bool,
        stated: Option<f32>,
    ) {
        let stated = stated.filter(|_| spec.is_some()).map(f64::from);
        if spec.copied() == self.spec && compare == self.compare && stated == self.stated {
            return;
        }
        if spec.copied() != self.spec {
            self.spec = spec.copied();
            match designed.filter(|designed| designed.rate == self.rate) {
                Some(designed) if self.spec.is_some() => self.design = designed.design,
                _ => self.redesign(),
            }
        }
        self.compare = compare;
        self.stated = stated;
        self.change();
    }

    /// The power switch: the profile rests while it is off. Changes at once — the engine calls it
    /// in its closed dip, or before any sound.
    pub fn set_power(&mut self, power: bool) {
        if power == self.power {
            return;
        }
        self.power = power;
        self.land_at_once();
    }

    /// «Like the original FxSound LLC» with sound: the stage plays nothing, crossfaded.
    pub fn set_original(&mut self, original: bool) {
        if original == self.original {
            return;
        }
        self.original = original;
        self.change();
    }

    /// The design playing or wanted, for the status and the tests: `None` without a usable
    /// profile.
    #[must_use]
    pub const fn design(&self) -> Option<&Design> {
        self.design.as_ref()
    }

    /// Whether the profile really runs: designed, powered, not resting.
    #[must_use]
    pub fn runs(&self) -> bool {
        matches!(self.wanted(), Sound::Running)
    }

    /// The make-up gain still to rise, dB (0 when there is none).
    #[must_use]
    pub fn extra_db(&self) -> f64 {
        20.0 * self.extra.log10()
    }

    /// Whether a block would leave the stage untouched.
    #[must_use]
    pub fn is_transparent(&self) -> bool {
        self.banks[self.active].sound == Sound::Nothing
            && self.fade_left == 0
            && self.extra >= 1.0
            && self.recovery_left == 0
            && !self.queued
    }

    /// Clear the filters' history; a crossfade under way lands. `extra` is kept.
    pub fn reset(&mut self) {
        self.land_at_once();
        self.heard = false;
    }

    /// A non-finite sample silenced the chain: clear the history and fade back in over
    /// [`RECOVERY_SECONDS`].
    pub fn recover(&mut self) {
        self.reset();
        self.recovery_left = self.recovery_frames;
    }

    fn redesign(&mut self) {
        self.design = self
            .spec
            .as_ref()
            .and_then(|spec| design(spec, self.rate).ok());
    }

    fn wanted(&self) -> Sound {
        match &self.design {
            None => Sound::Nothing,
            Some(_) if self.original => Sound::Nothing,
            Some(design) if self.compare || !self.power || self.rate < LOWEST_RUNNING_RATE => {
                Sound::Resting {
                    loudness_db: self.stated.unwrap_or(design.loudness_db),
                }
            }
            Some(_) => Sound::Running,
        }
    }

    /// The make-up the new sound starts with, so that it is no louder than the old one was.
    fn carry_extra(&mut self, from: Loud, to: Loud) {
        self.extra = (self.extra * db_to_gain(from.step_to(to))).min(1.0);
    }

    /// The design that plays goes on under what is stated of it now: nothing of the sound changes.
    /// When it is about to rest with nothing stated any more, the last word is what it rests from.
    fn restate(&mut self, wanted: Sound) {
        if self.banks[self.active].sound == Sound::Running
            && self.design.is_some()
            && !self.differs(Sound::Running)
            && (self.stated.is_some() || wanted == Sound::Running)
        {
            self.banks[self.active].stated = self.stated;
        }
    }

    /// Something changed what is wanted: crossfade to it, or wait for the crossfade under way.
    fn change(&mut self) {
        if !self.heard {
            self.land_at_once();
            return;
        }
        if self.fade_left > 0 {
            self.queued = true;
            return;
        }
        let wanted = self.wanted();
        self.restate(wanted);
        if wanted == self.banks[self.active].sound && !self.differs(wanted) {
            return;
        }
        let from = self.banks[self.active].loud();
        self.outgoing_extra = self.extra;
        self.active ^= 1;
        let design = self.design;
        self.banks[self.active].become_(wanted, design.as_ref(), self.stated);
        let to = self.banks[self.active].loud();
        self.carry_extra(from, to);
        self.fade_left = self.fade_frames;
    }

    /// Whether the active bank runs another design than the one wanted.
    fn differs(&self, wanted: Sound) -> bool {
        let bank = &self.banks[self.active];
        match (wanted, &self.design) {
            (Sound::Running, Some(design)) => {
                bank.sections[..bank.len] != design.sections[..design.len]
                    || bank.gain != db_to_gain(design.preamp_db)
            }
            _ => false,
        }
    }

    /// What is wanted plays now, from rest: in silence, or with the history cleared.
    fn land_at_once(&mut self) {
        let wanted = self.wanted();
        self.restate(wanted);
        let from = self.banks[self.active].loud();
        let design = self.design;
        self.banks[self.active].become_(wanted, design.as_ref(), self.stated);
        let to = self.banks[self.active].loud();
        self.carry_extra(from, to);
        self.banks[self.active ^ 1].clear();
        self.fade_left = 0;
        self.queued = false;
    }

    /// Run over one interleaved block in place. Returns at once when the stage is transparent.
    pub fn process(&mut self, buffer: &mut [f32], channels: usize) {
        if !buffer.is_empty() {
            self.heard = true;
        }
        if self.is_transparent() || channels == 0 {
            return;
        }
        let channels = channels.min(MAX_CHANNELS);
        let lfe = self.lfe;
        for frame in buffer.chunks_exact_mut(channels) {
            let weight = if self.fade_left > 0 {
                1.0 - f64::from(self.fade_left) / f64::from(self.fade_frames)
            } else {
                1.0
            };
            let recovery = if self.recovery_left > 0 {
                1.0 - f64::from(self.recovery_left) / f64::from(self.recovery_frames)
            } else {
                1.0
            };
            let (active, outgoing) = (self.active, self.active ^ 1);
            for (channel, sample) in frame.iter_mut().enumerate() {
                let input = f64::from(*sample);
                let is_lfe = lfe == Some(channel);
                let mut output = self.banks[active].run(channel, is_lfe, input) * self.extra;
                if weight < 1.0 {
                    let old =
                        self.banks[outgoing].run(channel, is_lfe, input) * self.outgoing_extra;
                    output = weight * output + (1.0 - weight) * old;
                }
                *sample = (output * recovery) as f32;
            }
            if self.fade_left > 0 {
                self.fade_left -= 1;
                if self.fade_left == 0 {
                    self.banks[outgoing].clear();
                    if std::mem::take(&mut self.queued) {
                        self.change();
                    }
                }
            }
            if self.extra < 1.0 {
                self.extra = (self.extra * self.rise).min(1.0);
            }
            self.recovery_left = self.recovery_left.saturating_sub(1);
        }
        for bank in &mut self.banks {
            bank.flush();
        }
    }
}

pub(crate) fn frames(seconds: f64, rate: f64) -> u32 {
    ((seconds * rate).round() as u32).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossfx_core::calibration::ProfileFilter;

    fn spec(filters: &[(FilterKind, f32, f32, f32)], preamp: f32) -> ProfileSpec {
        let filters: Vec<_> = filters
            .iter()
            .map(|&(kind, fc, gain_db, q)| ProfileFilter {
                kind,
                fc,
                gain_db,
                q,
            })
            .collect();
        ProfileSpec::new(&filters, preamp).unwrap()
    }

    /// A profile of made-up numbers, in the shape of a headphone's: no measured data is in the
    /// repository (design §2).
    fn typical() -> ProfileSpec {
        spec(
            &[
                (FilterKind::LowShelf, 80.0, 5.0, 0.7),
                (FilterKind::Peak, 320.0, -2.0, 0.8),
                (FilterKind::Peak, 3000.0, 4.0, 2.0),
                (FilterKind::HighShelf, 10_000.0, -3.0, 0.7),
            ],
            -5.5,
        )
    }

    #[test]
    fn a_profile_designed_ahead_for_the_stages_rate_is_taken_as_it_is_and_another_rates_is_not() {
        let mut ahead = Designed::for_rate(&typical(), 48_000.0);
        assert_eq!(ahead.design, design(&typical(), 48_000.0).ok());
        let Some(made) = ahead.design.as_mut() else {
            unreachable!("the typical profile plays");
        };
        // Marked, so that it can be told from one designed by the stage.
        made.preamp_db = -7.25;
        let mut stage = Correction::new(48_000.0);
        stage.set_profile_designed(Some(&typical()), Some(&ahead), false);
        assert_eq!(stage.design().map(|design| design.preamp_db), Some(-7.25));

        let mut stage = Correction::new(96_000.0);
        stage.set_profile_designed(Some(&typical()), Some(&ahead), false);
        assert_eq!(
            stage.design().copied(),
            design(&typical(), 96_000.0).ok(),
            "designed by the stage for its own rate"
        );
        stage.set_profile_designed(None, Some(&ahead), false);
        assert!(stage.design().is_none(), "no profile, whatever is handed");
    }

    /// The textbook response of an RBJ peak at its centre is its gain.
    #[test]
    fn the_forms_match_their_formula_at_every_rate() {
        for rate in [44_100.0, 48_000.0, 96_000.0, 192_000.0] {
            let peak = Coeffs::design(FilterKind::Peak, 1000.0, 6.0, 1.0, rate);
            let at = 10.0 * peak.power_at(1000.0, rate).log10();
            assert!((at - 6.0).abs() < 0.05, "{rate}: {at}");
            let low = Coeffs::design(FilterKind::LowShelf, 100.0, 6.0, 0.707, rate);
            let deep = 10.0 * low.power_at(10.0, rate).log10();
            let half = 10.0 * low.power_at(100.0, rate).log10();
            assert!(
                (deep - 6.0).abs() < 0.05 && (half - 3.0).abs() < 0.05,
                "{deep} {half}"
            );
            let high = Coeffs::design(FilterKind::HighShelf, 5000.0, -6.0, 0.707, rate);
            let top = 10.0 * high.power_at(rate * 0.45, rate).log10();
            let half = 10.0 * high.power_at(5000.0, rate).log10();
            assert!((half + 3.0).abs() < 0.05, "{half}");
            assert!(top < -5.0, "{top}");
            for section in [peak, low, high] {
                assert!(section.is_stable());
            }
        }
    }

    #[test]
    fn the_preamp_keeps_every_frequency_at_or_below_its_input() {
        let rate = 48_000.0;
        let design = design(&typical(), rate).unwrap();
        assert!(design.preamp_db <= -5.5);
        let worst = (0..4000)
            .map(|point| 10.0 * (2400.0_f64).powf(f64::from(point) / 3999.0))
            .map(|frequency| design.response_db(frequency, rate))
            .fold(f64::NEG_INFINITY, f64::max);
        assert!(worst <= 0.01, "{worst}");
        assert!(design.loudness_db < 0.0 && design.loudness_db > -15.0);
    }

    /// Random profiles: no frequency is raised, at any rate (design §7).
    #[test]
    fn no_frequency_is_raised_by_ten_thousand_random_profiles() {
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1_u64 << 53) as f64
        };
        let kinds = [
            FilterKind::Peak,
            FilterKind::LowShelf,
            FilterKind::HighShelf,
        ];
        let rates = [44_100.0, 48_000.0, 96_000.0, 192_000.0];
        let mut refused = 0;
        for index in 0..10_000 {
            let count = 1 + (next() * 10.0) as usize;
            let filters: Vec<_> = (0..count)
                .map(|_| {
                    (
                        kinds[(next() * 3.0) as usize % 3],
                        (20.0 * 1000_f64.powf(next())) as f32,
                        (next() * 24.0 - 12.0) as f32,
                        (0.3 + next() * 4.0) as f32,
                    )
                })
                .collect();
            let rate = rates[index % rates.len()];
            let Ok(design) = design(&spec(&filters, 0.0), rate) else {
                refused += 1;
                continue;
            };
            // From DC to half the rate, not only the band the grid covers.
            let worst = (0..600)
                .map(|point| 0.01 * (0.5 * rate / 0.01).powf(f64::from(point) / 599.0))
                .chain([0.0, 0.5 * rate])
                .map(|frequency| design.response_db(frequency, rate))
                .fold(f64::NEG_INFINITY, f64::max);
            assert!(worst <= 0.05, "{index}: {worst} dB, {filters:?}");
            assert!(design.loudness_db <= 0.0);
        }
        assert!(refused < 5000, "{refused}");
    }

    #[test]
    fn a_shelf_at_either_end_of_the_band_raises_nothing_below_10_hz_or_near_half_the_rate() {
        let filters = [
            (FilterKind::LowShelf, 10.0, 12.0, 0.7, 1.0, 48_000.0),
            (FilterKind::LowShelf, 20.0, 12.0, 0.7, 1.0, 48_000.0),
            (
                FilterKind::HighShelf,
                22_800.0,
                12.0,
                0.7,
                23_990.0,
                48_000.0,
            ),
            (
                FilterKind::HighShelf,
                20_900.0,
                12.0,
                0.7,
                22_040.0,
                44_100.0,
            ),
        ];
        for (kind, fc, gain, q, end, rate) in filters {
            let profile = spec(&[(kind, fc, gain, q)], 0.0);
            let design = design(&profile, rate).expect("12 dB of preamp is allowed");
            let at_end = design.response_db(end, rate);
            assert!(
                at_end <= 0.05,
                "{kind:?} at {fc} Hz: {at_end} dB at {end} Hz"
            );
            assert!(verify(&profile).is_ok(), "{kind:?} at {fc} Hz");
        }
        // One that would need 20 dB at DC is refused, not accepted at 10.
        let deep = spec(&[(FilterKind::LowShelf, 10.0, 20.0, 0.7)], 0.0);
        assert!(matches!(
            design(&deep, 48_000.0),
            Err(Refused::TooMuchBoost { .. })
        ));
    }

    /// A high shelf with a Q above 0.707 rises above its gain between its corner and half the
    /// rate. A corner at the highest allowed frequency puts that maximum (at 0.48 of the rate) into
    /// the band above 0.475, where the search used to look only at one point.
    #[test]
    fn a_high_shelf_with_a_high_q_at_the_top_raises_nothing_between_its_corner_and_half_the_rate() {
        // (gain, Q, the true maximum of the shelf, dB, found on a grid of a million points)
        let accepted = [
            (3.0, 2.0, 4.55),
            (6.0, 2.0, 8.86),
            (3.0, 5.0, 8.34),
            (6.0, 5.0, 14.60),
        ];
        for rate in [32_000.0, 44_100.0, 48_000.0] {
            let fc = (HIGHEST_FC_SHARE * rate) as f32;
            for (gain, q, highest) in accepted {
                let profile = spec(&[(FilterKind::HighShelf, fc, gain, q)], 0.0);
                let design = design(&profile, rate).expect("the preamp it needs is allowed");
                assert!(
                    (design.preamp_db + highest).abs() < 0.03,
                    "{rate} Hz, {gain} dB, Q {q}: preamp {} for a maximum of {highest}",
                    design.preamp_db
                );
                let worst = (0..=100_000)
                    .map(|point| rate * (0.3 + 0.1999 * f64::from(point) / 100_000.0))
                    .map(|frequency| design.response_db(frequency, rate))
                    .fold(f64::NEG_INFINITY, f64::max);
                assert!(
                    worst <= 0.01,
                    "{rate} Hz, {gain} dB, Q {q}: {worst} dB above the input"
                );
                assert!(highest_response_db(&design, rate) <= 0.05);
            }
            // The preamp it would need is more than the stage allows: refused, not accepted at
            // the gain alone.
            for (gain, q, needed) in [(12.0, 2.0, 16.58), (3.0, 20.0, 18.51)] {
                let profile = spec(&[(FilterKind::HighShelf, fc, gain, q)], 0.0);
                match design(&profile, rate) {
                    Err(Refused::TooMuchBoost { needed_db }) => assert!(
                        (needed_db + needed).abs() < 0.03,
                        "{rate} Hz, {gain} dB, Q {q}: {needed_db} dB"
                    ),
                    other => panic!("{rate} Hz, {gain} dB, Q {q}: {other:?}"),
                }
            }
        }
    }

    /// The self-test's own search covers the band up to 0.4999 of the rate, whatever the design
    /// did: a shelf without its headroom is seen to rise above 0.475.
    #[test]
    fn the_self_tests_search_sees_a_shelfs_overshoot_above_the_highest_corner() {
        let rate = 48_000.0;
        let mut sections = [Coeffs::IDENTITY; MOST_FILTERS];
        sections[0] = Coeffs::design(FilterKind::HighShelf, 22_800.0, 6.0, 2.0, rate);
        let bare = Design {
            sections,
            len: 1,
            preamp_db: 0.0,
            loudness_db: 0.0,
        };
        // The true maximum is 8.86 dB, at 0.4818 of the rate; the grid of 2000 points gets within
        // a tenth of a dB of it, the old one stopped at 6.
        let highest = highest_response_db(&bare, rate);
        assert!(highest > 8.75 && highest <= 8.87, "{highest}");
        let held = Design {
            preamp_db: -8.86,
            ..bare
        };
        assert!(highest_response_db(&held, rate) <= 0.01);
    }

    #[test]
    fn a_profile_that_needs_too_much_preamp_or_a_filter_too_high_is_handled() {
        let boost = spec(&[(FilterKind::Peak, 1000.0, 20.0, 1.0)], 0.0);
        assert!(matches!(
            design(&boost, 48_000.0),
            Err(Refused::TooMuchBoost { .. })
        ));
        let high = spec(&[(FilterKind::Peak, 23_000.0, 6.0, 1.0)], 0.0);
        let at_48 = design(&high, 48_000.0).unwrap();
        assert_eq!(at_48.len, 0, "left out above 0.475 of the rate");
        assert_eq!(design(&high, 96_000.0).unwrap().len, 1);
    }

    fn noise(frames: usize, channels: usize, seed: u64) -> Vec<f32> {
        let mut state = seed | 1;
        (0..frames * channels)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                ((state >> 40) as f32 / (1_u64 << 24) as f32 - 0.5) * 0.5
            })
            .collect()
    }

    #[test]
    fn with_nothing_to_play_the_stage_touches_no_sample() {
        for channels in 1..=8 {
            let mut stage = Correction::new(48_000.0);
            let input = noise(1024, channels, 7);
            let mut block = input.clone();
            stage.process(&mut block, channels);
            assert_eq!(block, input);
            stage.set_profile(None, false);
            stage.set_power(false);
            stage.set_original(true);
            stage.process(&mut block, channels);
            assert_eq!(block, input);
        }
    }

    fn rms_db(block: &[f32]) -> f64 {
        let sum: f64 = block.iter().map(|&x| f64::from(x) * f64::from(x)).sum();
        10.0 * (sum / block.len() as f64).log10()
    }

    /// Pink noise (Paul Kellet's economy filter over `noise`), which the loudness is matched on.
    fn pink(frames: usize, channels: usize, seed: u64) -> Vec<f32> {
        let white = noise(frames, channels, seed);
        let mut state = [[0.0_f32; 3]; 8];
        white
            .chunks(channels)
            .flat_map(|frame| {
                frame
                    .iter()
                    .zip(state.iter_mut())
                    .map(|(&w, b)| {
                        b[0] = 0.997_65 * b[0] + w * 0.099_046;
                        b[1] = 0.963 * b[1] + w * 0.296_516_4;
                        b[2] = 0.57 * b[2] + w * 1.052_691_3;
                        (b[0] + b[1] + b[2] + w * 0.1848) * 0.25
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Run a stage over `seconds` of pink noise, block by block, and return the level of each
    /// 50 ms.
    fn levels(stage: &mut Correction, seconds: f64, block: usize) -> Vec<f64> {
        let rate = stage.rate;
        let frames = (seconds * rate) as usize;
        let input = pink(frames, 2, 99);
        let mut output = input.clone();
        for chunk in output.chunks_mut(block * 2) {
            stage.process(chunk, 2);
        }
        // Weighted as BS.1770 weights it (its 48 kHz filters), which the loudness is matched on.
        assert_eq!(rate, 48_000.0, "the K-weighting below is the 48 kHz one");
        let stages = [
            Coeffs {
                b0: 1.535_124_859_586_97,
                b1: -2.691_696_189_406_38,
                b2: 1.198_392_810_852_85,
                a1: -1.690_659_293_182_41,
                a2: 0.732_480_774_215_85,
            },
            Coeffs {
                b0: 1.0,
                b1: -2.0,
                b2: 1.0,
                a1: -1.990_047_454_833_98,
                a2: 0.990_072_250_366_21,
            },
        ];
        let mut state = [[[0.0_f64; 2]; 2]; 2];
        for frame in output.chunks_mut(2) {
            for (channel, sample) in frame.iter_mut().enumerate() {
                let mut x = f64::from(*sample);
                for (section, state) in stages.iter().zip(state.iter_mut()) {
                    let state = &mut state[channel];
                    let y = section.b0 * x + state[0];
                    state[0] = section.b1 * x - section.a1 * y + state[1];
                    state[1] = section.b2 * x - section.a2 * y;
                    x = y;
                }
                *sample = x as f32;
            }
        }
        let window = (0.050 * rate) as usize * 2;
        output.chunks(window).map(rms_db).collect()
    }

    #[test]
    fn switching_the_profile_off_never_gets_louder_faster_than_three_db_a_second() {
        let mut stage = Correction::new(48_000.0);
        stage.set_profile(Some(&typical()), false);
        let before = levels(&mut stage, 1.0, 256);
        let settled = before[before.len() - 5..].iter().sum::<f64>() / 5.0;
        stage.set_profile(None, false);
        let after = levels(&mut stage, 4.0, 256);
        let loudness = stage.extra_db();
        assert!(loudness.abs() < 1e-9 || loudness < 0.0);
        // Each 50 ms window at most 3 dB/s above the level before the switch, plus a margin for
        // the noise's own spread between windows and for the K-weighting the loudness carries.
        for (index, level) in after.iter().enumerate() {
            let allowed = settled + 3.0 * (index + 1) as f64 * 0.050 + 1.0;
            assert!(*level <= allowed, "{index}: {level} > {allowed}");
        }
        assert!(stage.is_transparent(), "extra has run out by then");
    }

    #[test]
    fn the_power_switch_and_compare_are_level_matched_and_the_profile_returns_where_it_was() {
        for change in 0..2 {
            let mut stage = Correction::new(48_000.0);
            stage.set_profile(Some(&typical()), false);
            let running = levels(&mut stage, 0.5, 512);
            let running = running[2..].iter().sum::<f64>() / (running.len() - 2) as f64;
            match change {
                0 => stage.set_power(false),
                _ => stage.set_profile(Some(&typical()), true),
            }
            assert!(!stage.runs());
            assert!(stage.extra_db().abs() < 1e-9, "no make-up while resting");
            let rate = stage.rate;
            let resting = levels(&mut stage, 0.5, 512);
            let resting = resting[2..].iter().sum::<f64>() / (resting.len() - 2) as f64;
            // Pink noise against its K-weighted loudness: within a decibel.
            assert!(
                (running - resting).abs() < 1.0,
                "{change}: {running} {resting} at {rate}"
            );
        }
    }

    #[test]
    fn below_32_khz_the_profile_rests_and_above_it_runs() {
        let mut stage = Correction::new(22_050.0);
        stage.set_profile(Some(&typical()), false);
        assert!(!stage.runs());
        let resting = stage.banks[stage.active].sound;
        assert!(matches!(resting, Sound::Resting { loudness_db } if loudness_db < 0.0));
        stage.set_rate(44_100.0);
        assert!(stage.runs());
    }

    #[test]
    fn a_change_during_a_crossfade_waits_and_the_newest_wins() {
        let mut stage = Correction::new(48_000.0);
        stage.set_profile(Some(&typical()), false);
        let mut block = noise(64, 2, 3);
        stage.process(&mut block, 2);
        stage.set_profile(None, false);
        let other = spec(&[(FilterKind::Peak, 500.0, -3.0, 1.0)], 0.0);
        stage.set_profile(Some(&typical()), true);
        stage.set_profile(Some(&other), false);
        assert!(stage.queued);
        let mut long = noise(4800, 2, 4);
        stage.process(&mut long, 2);
        assert_eq!(stage.banks[stage.active].sound, Sound::Running);
        assert_eq!(stage.design().unwrap().len, 1);
    }

    #[test]
    fn the_subwoofer_gets_the_preamp_without_the_filters() {
        let mut stage = Correction::new(48_000.0);
        stage.set_lfe_channel(Some(2));
        stage.set_profile(Some(&typical()), false);
        let preamp = db_to_gain(stage.design().unwrap().preamp_db);
        let mut block = vec![0.5_f32; 3 * 64];
        stage.process(&mut block, 3);
        assert!((f64::from(block[2]) - 0.5 * preamp).abs() < 1e-6);
        assert!((f64::from(block[3 * 63 + 2]) - 0.5 * preamp).abs() < 1e-6);
    }

    /// Another device without a profile, and the original's sound: the new sound starts at the
    /// old loudness; `extra` survives the pair's reset and the new format.
    #[test]
    fn another_device_or_the_original_sound_starts_at_the_old_loudness() {
        for way in 0..3 {
            let mut stage = Correction::new(48_000.0);
            stage.set_profile(Some(&typical()), false);
            let loudness = stage.design().unwrap().loudness_db;
            let mut block = pink(4800, 2, 5);
            stage.process(&mut block, 2);
            match way {
                0 => {
                    // A new pair on another device: the engine resets, then the feed says none.
                    stage.reset();
                    stage.set_profile(None, false);
                }
                1 => {
                    stage.set_rate(96_000.0);
                    stage.set_profile(None, false);
                }
                _ => stage.set_original(true),
            }
            assert!(
                (stage.extra_db() - loudness).abs() < 1e-6,
                "{way}: {} {loudness}",
                stage.extra_db()
            );
            assert!(!stage.is_transparent());
        }
    }

    /// A shelf in the bass, as a preview of the tuning gives it, and its design.
    fn previewed(gain_db: f32, preamp: f32) -> (ProfileSpec, Designed) {
        let spec = spec(&[(FilterKind::LowShelf, 120.0, gain_db, 0.7)], preamp);
        (spec, Designed::for_rate(&spec, 48_000.0))
    }

    /// Give `stage` that tuning, stated `loudness` loud.
    fn state(
        stage: &mut Correction,
        (spec, designed): &(ProfileSpec, Designed),
        compare: bool,
        loudness: Option<f32>,
    ) {
        stage.set_tuning_designed(Some(spec), Some(designed), compare, loudness);
    }

    /// A stage that has played `tuning` for half a second.
    fn playing(tuning: &(ProfileSpec, Designed), loudness: Option<f32>) -> Correction {
        let mut stage = Correction::new(48_000.0);
        state(&mut stage, tuning, false, loudness);
        stage.process(&mut pink(24_000, 2, 5), 2);
        assert_eq!(stage.extra_db(), 0.0);
        stage
    }

    #[test]
    fn what_is_stated_says_how_a_preview_follows_another() {
        let (bright, dark) = (previewed(-5.0, -3.0), previewed(5.0, -8.0));
        let pink_db = |tuning: &(ProfileSpec, Designed)| tuning.1.design.unwrap().loudness_db;
        assert!(
            pink_db(&bright) > pink_db(&dark) + 1.0,
            "or it tells little"
        );
        let near = |stage: &Correction, db: f64| {
            let extra = stage.extra_db();
            assert!((extra - db).abs() < 1e-6, "{extra} {db}");
        };
        // One question: at once, to the place that is louder on pink noise too, held or not.
        let mut stage = playing(&dark, Some(-8.0));
        state(&mut stage, &bright, false, Some(-8.0));
        near(&stage, 0.0);
        stage.process(&mut pink(4800, 2, 6), 2);
        for held in [true, false] {
            state(&mut stage, &bright, held, Some(-8.0));
            near(&stage, 0.0);
            if held {
                let resting = &stage.banks[stage.active];
                assert_eq!(resting.gain, db_to_gain(-8.0), "at what is stated");
            }
            stage.process(&mut pink(4800, 2, 6), 2);
        }
        // Another, louder one: from the loudness before it, by whichever measure is the stricter.
        let mut stage = playing(&bright, Some(-8.0));
        state(&mut stage, &dark, false, Some(-4.0));
        near(&stage, -4.0);
        stage.process(&mut pink(48_000, 2, 6), 2);
        near(&stage, -1.0);
        let mut stage = playing(&dark, Some(-4.2));
        state(&mut stage, &bright, false, Some(-4.0));
        near(&stage, pink_db(&dark) - pink_db(&bright));
        // Into one from what states nothing, by the same rule.
        let mut stage = playing(&dark, None);
        state(&mut stage, &bright, false, Some(-1.0));
        let step = pink_db(&dark) - pink_db(&bright);
        near(&stage, step.min(pink_db(&dark) + 1.0));
        // And never by letting go of a rise under way: out of a question to what is saved, and
        // back before the sound was up again.
        let mut stage = playing(&bright, Some(-8.0));
        state(&mut stage, &dark, false, None);
        near(&stage, -8.0);
        stage.process(&mut pink(24_000, 2, 6), 2);
        let rising = stage.extra_db();
        assert!((-7.0..-6.0).contains(&rising), "{rising}");
        let lower = previewed(5.0, -14.0);
        assert!(pink_db(&lower) < pink_db(&dark) - 3.0);
        state(&mut stage, &lower, false, Some(-14.0));
        near(&stage, rising);
        // Out of it: nothing is the input itself, another tuning may be as loud as that, and one
        // that rests is as loud as its gain.
        for way in 0..3 {
            let mut stage = playing(&dark, Some(-8.0));
            match way {
                0 => stage.set_tuning_designed(None, None, false, None),
                1 => state(&mut stage, &bright, false, None),
                _ => state(&mut stage, &bright, true, None),
            }
            near(
                &stage,
                if way < 2 {
                    -8.0
                } else {
                    -8.0 - pink_db(&bright)
                },
            );
        }
        // The power off and on, another rate and a reset are no change of loudness.
        let mut stage = playing(&dark, Some(-8.0));
        stage.set_power(false);
        near(&stage, 0.0);
        stage.set_power(true);
        stage.set_rate(96_000.0);
        stage.reset();
        near(&stage, 0.0);
        // And landed at once, out of it is the same as crossfaded.
        stage.set_tuning_designed(None, None, false, None);
        near(&stage, -8.0);
    }

    /// The music becomes known in the middle of a question: the same filters, further down. No
    /// window is louder than before, and none rises faster than 3 dB a second.
    #[test]
    fn a_question_that_goes_on_lower_gets_no_louder() {
        for (from, to) in [((-6.0, -8.0), (-9.0, -10.0)), ((-6.0, -8.0), (-9.0, -7.0))] {
            let (before, after) = (previewed(3.0, from.0), previewed(3.0, to.0));
            let mut stage = Correction::new(48_000.0);
            state(&mut stage, &before, false, Some(from.1));
            let played = levels(&mut stage, 1.0, 256);
            let settled = played[played.len() - 5..].iter().sum::<f64>() / 5.0;
            state(&mut stage, &after, false, Some(to.1));
            for (index, level) in levels(&mut stage, 1.0, 256).iter().enumerate() {
                let allowed = settled + 3.0 * (index + 1) as f64 * 0.050 + 1.0;
                assert!(*level <= allowed, "{index}: {level} > {allowed}");
            }
        }
    }

    /// Another statement alone moves no sample, whenever it comes: while a crossfade runs, while
    /// `extra` rises, on a sound that has settled. The next change goes by the new one.
    #[test]
    fn another_statement_of_the_same_design_changes_no_sample() {
        let (dark, bright) = (previewed(5.0, -8.0), previewed(-5.0, -3.0));
        let mut stage = playing(&dark, Some(-8.0));
        let mut twin = stage.clone();
        for stage in [&mut stage, &mut twin] {
            state(stage, &bright, false, Some(-4.0));
        }
        for (block, loudness) in [Some(-5.0), None, Some(-6.0), Some(-7.0), None, Some(-9.0)]
            .into_iter()
            .enumerate()
        {
            state(&mut stage, &bright, false, loudness);
            // The first two come within the 30 ms.
            let frames = if block < 2 { 256 } else { 24_000 };
            let mut heard = pink(frames, 2, 7 + block as u64);
            let mut meant = heard.clone();
            stage.process(&mut heard, 2);
            twin.process(&mut meant, 2);
            assert_eq!(heard, meant, "{block}");
            assert_eq!(stage.extra_db(), twin.extra_db());
        }
        stage.set_tuning_designed(None, None, false, None);
        assert!((stage.extra_db() + 9.0).abs() < 1e-6);
        // It came while a crossfade ran, and holds once that is over.
        let mut stage = playing(&dark, Some(-8.0));
        state(&mut stage, &bright, false, Some(-8.0));
        stage.process(&mut pink(256, 2, 8), 2);
        state(&mut stage, &bright, false, Some(-3.0));
        stage.process(&mut pink(4800, 2, 9), 2);
        stage.set_tuning_designed(None, None, false, None);
        assert!((stage.extra_db() + 3.0).abs() < 1e-6);
    }

    #[test]
    fn a_recovery_fades_back_in() {
        let mut stage = Correction::new(48_000.0);
        stage.set_profile(Some(&typical()), false);
        stage.recover();
        let mut block = vec![0.5_f32; 2 * 4800];
        let mut steady = Correction::new(48_000.0);
        steady.set_profile(Some(&typical()), false);
        let mut reference = block.clone();
        stage.process(&mut block, 2);
        steady.process(&mut reference, 2);
        assert!(block[0].abs() < 1e-3);
        // 100 ms into the 300 ms fade: a third of the way up.
        let share = block[2 * 4799] / reference[2 * 4799];
        assert!((share - 1.0 / 3.0).abs() < 0.01, "{share}");
    }
}
