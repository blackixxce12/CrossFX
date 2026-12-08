//! Hall — the reverb of the Slowed + Reverb speed mode.
//!
//! A **modulated Dattorro plate** (J. Dattorro, "Effect Design Part 1: Reverberator and Other
//! Filters", JAES 45(9), 1997): the figure-of-eight tank [`super::Ambience`] ports from the
//! original, but a stage of its own with its own constants, so that Ambience — a short ambience
//! wash whose decay never passes 0.206, whose slider lives in users' `.fac` presets and whose
//! arithmetic is held bit for bit — is untouched. It is not an [`crossfx_core::Effect`]: it has no
//! slider and no preset value, and the app switches it through
//! [`crossfx_core::messages::DspParams::mode_reverb`].
//!
//! ```text
//! (L+R)/2 [+ C at −3 dB] → high-pass 180 Hz → band-limit 9 kHz → pre-delay 25 ms
//!   → 4 input diffusers → tank (2 × [modulated all-pass → delay → damping → ×decay → all-pass
//!   → delay → ×decay], cross-fed) → Dattorro's 7-tap output per side → wet L, wet R
//! out = dry · (−1 dB) + wet · gain(strength)
//! ```
//!
//! Every length is in milliseconds (Dattorro's sample counts at 29 761 Hz), converted per rate, so
//! every rate from 16 to 192 kHz plays the same reverb; the corners and the LFO are in hertz. The
//! strength sets the wet gain and the tank's decay through [`crossfx_core::reverb`], the copy the
//! setting and the browser script use too; the pre-delay, the high-pass and the damping come from
//! the [`HallTuning`] the stage is built with (`CROSSFX_HALL_TUNE`, read once per process).
//!
//! # Switching
//!
//! - **Engage** ([`Hall::set_mode`] with [`ModeReverb::Hall`]): the tank is emptied before it next
//!   runs, the wet fades in from nothing over [`ENGAGE_SECONDS`], and the feed into the tank fades
//!   in and the dry from 0 dB to −1 dB, both over [`GLIDE_SECONDS`]. Engaged again while a tail is still ringing, it never stopped, so the
//!   tank is kept and only the feed and the dry glide back.
//! - **Disengage** ([`ModeReverb::Off`]): the feed into the tank fades to nothing and the dry back
//!   to 0 dB, both over [`GLIDE_SECONDS`]; the tail rings out at its own pace. The stage goes
//!   inactive — and the chain stops running it — once a whole block of the tail is under
//!   −120 dBFS, or after 1.5 × the RT60 of its decay ([`crossfx_core::reverb::rt60_from_decay`]),
//!   whichever comes first.
//! - **The sound that fed it ended** ([`Hall::end_tail`]): the wet fades to nothing in a straight
//!   line, over [`STOPPED_SECONDS`] after a pause or the track's end and over [`MOVED_SECONDS`]
//!   where the sound goes on from another place (a seek, the next track), and the tank is emptied.
//!   Engaged, the stage starts again from rest on the empty tank; ringing out, it goes idle.
//!   Engaged again before a fade after a pause is over, the rest of it takes no longer than
//!   [`MOVED_SECONDS`]. The app says it ([`crossfx_core::messages::DspEvent::ReverbTail`]), never
//!   the sound itself: a silence inside a playing track keeps its whole tail. A plain disengage
//!   without it (the mode switched off, the page taking the reverb over) still rings out.
//! - **The lane stood still** ([`Hall::drop_tail`]): nothing ran the stage for a while, so its tank
//!   holds a tail that stopped in the middle. It is dropped before the next sound.
//! - **A fast stop** ([`Hall::reset`], [`Hall::set_sample_rate`]): the tail is dropped at once.
//!   It comes only where the sound is broken or silent anyway: CrossFX switched off or on (the
//!   engine's dip), a new rate or channel count or a new stream (a format change or a stream
//!   restart), the engine's recovery from a non-finite block, and a system wake
//!   ([`crossfx_core::messages::DspEvent::ResetAfterWake`], which the audio engine sends while
//!   the lane is still silenced after the suspend; a device that is back at once keeps its
//!   stream, and its lane is heard again as soon as its rules attach it, well inside the wake
//!   mute's two seconds, which are only its upper bound).
//! - **`ResetFilterState` leaves the Hall alone** ([`super::Chain::clear_filter_history`]). The
//!   app sends it while music plays — a preset with another band count, the band count edited,
//!   the power button's follow-up, its own clearing on the resume — to clear stale filter
//!   history; the tank holds valid, stable audio, and dropping it there would cut a tail up to
//!   0.25 dB under the music between two samples and leave the sound dry while a new one built.
//!   Engaged, it carries on; ringing out, it rings on.
//! - **A new strength while engaged:** the wet gain glides over [`GLIDE_SECONDS`]; the decay
//!   glides over [`DECAY_GLIDE_SECONDS`] in one step per block. It stays inside
//!   [`crossfx_core::reverb::DECAY_MIN`]..=[`crossfx_core::reverb::DECAY_MAX`], far below one, so
//!   the tank is stable at every point of the glide; only the tail's length changes.
//! - **Tail gate:** while engaged, once the input has been under −120 dBFS and the wet under
//!   −120 dBFS for [`TAIL_GATE_SECONDS`], the tank stops running and is emptied, so a paused
//!   track costs nothing; the dry gain still plays. The first sound wakes it.
//!
//! # Real time
//!
//! One arena, sized at construction for [`MAX_SAMPLE_RATE`] and never grown, holds every line;
//! it is written once at construction, off the audio thread, so that none of its pages is first
//! touched in an audio callback. A rate change re-slices it. Clearing it is deferred to the next
//! block the stage runs, and covers only as much of it as has been written since it was last
//! clear: a reset of a stage that never engaged writes nothing. Nothing per sample allocates, locks, divides or calls
//! a transcendental function: the two LFOs are one rotating phasor, renormalised once a block;
//! the decay's glide and the gate's bookkeeping run once a block. The crate forbids `unsafe`, so
//! there is no flush-to-zero: [`DENORM_BIAS`] on the tank's input keeps every recursion above the
//! subnormal range, as [`super::Ambience`] does, and the high-pass carries the biquad's own bias.
//!
//! # Layout
//!
//! Like Ambience and Surround, the stage works on the front pair ([`Hall::set_front_pair`]). Mono:
//! the tank hears the one channel and both wet sides are summed back into it at −3 dB each
//! (`1/√2`): the two sides are decorrelated, so that sum has one side's RMS and the wet plays at
//! the strength's level, as it does on each channel of a stereo device. 5.1 and
//! 7.1: the tank hears the front pair and the centre at −3 dB ([`Hall::set_centre_channel`]);
//! the wet goes to the front pair only, and the centre, the subwoofer and the surrounds keep their
//! signal untouched.
//!
//! [`GLIDE_SECONDS`]: crate::smooth::GLIDE_SECONDS

use super::{MAX_SAMPLE_RATE, MIN_SAMPLE_RATE, pair_mut};
use crate::biquad::{Real, Section, calc_butterworth_highpass};
use crate::smooth::{Ramp, glide_frames};
use crossfx_core::messages::{ModeReverb, TailEnd};
use crossfx_core::reverb::{self, HallTuning};
use std::fmt;

/// How long the wet takes to fade in when the reverb is engaged.
pub const ENGAGE_SECONDS: Real = 0.100;
/// How long a new decay takes to arrive, in one step per block.
pub const DECAY_GLIDE_SECONDS: Real = 0.200;
/// How long input and wet have to stay under [`SILENCE`] before an engaged tank stops running.
pub const TAIL_GATE_SECONDS: Real = 1.0;
/// −120 dBFS: what counts as silence for the tail gate and for the end of a ringing tail.
pub const SILENCE: Real = 1.0e-6;
/// The dry level while the reverb is engaged: −1 dB.
pub const DRY_GAIN: Real = 0.891_250_9;
/// A tail rings for at most this many times its RT60 once the reverb is disengaged.
pub const RING_OUT_RT60S: f64 = 1.5;
/// How long the wet takes to fade away once the sound that fed it was paused or ended. With the
/// browser script's report on its way for about a tenth of a second, the tail is gone about 0.4 s
/// after the pause.
pub const STOPPED_SECONDS: Real = 0.300;
/// The same where the sound goes on from another place: a short cross-fade.
pub const MOVED_SECONDS: Real = 0.060;
/// `DSP_DENORM_BIAS`, the value [`super::Ambience`] adds to its tank's input for the same reason.
pub const DENORM_BIAS: Real = 1.0e-36;

/// The rate Dattorro gives his sample counts at.
const DATTORRO_RATE: f64 = 29_761.0;

/// The longest pre-delay the tuning can ask for, ms: what the pre-delay line is sized for.
const PRE_DELAY_MAX_MS: f64 = 30.0;
/// The four input diffusers, ms (Dattorro's 142 / 107 / 379 / 277).
const INPUT_DIFFUSER_MS: [f64; 4] = [4.771, 3.595, 12.735, 9.307];
/// Their coefficients: input diffusion 1 and 2.
const INPUT_DIFFUSER_G: [Real; 4] = [0.75, 0.75, 0.625, 0.625];
/// The tank's modulated all-passes, ms (Dattorro's 672 / 908).
const DECAY_DIFFUSER_1_MS: [f64; 2] = [22.580, 30.510];
/// Decay diffusion 1.
const DECAY_DIFFUSION_1: Real = 0.70;
/// The modulation's excursion either side of those lengths, ms (Dattorro's 16 samples).
const EXCURSION_MS: f64 = 0.54;
/// The modulation's rate, Hz; the two all-passes run in quadrature.
const LFO_HZ: f64 = 0.8;
/// The tank's first delays, ms (Dattorro's 4453 / 4217).
const TANK_DELAY_1_MS: [f64; 2] = [149.627, 141.697];
/// The tank's second all-passes, ms (Dattorro's 1800 / 2656).
const DECAY_DIFFUSER_2_MS: [f64; 2] = [60.48, 89.25];
/// Decay diffusion 2.
const DECAY_DIFFUSION_2: Real = 0.50;
/// The tank's second delays, ms (Dattorro's 3720 / 3163).
const TANK_DELAY_2_MS: [f64; 2] = [125.0, 106.28];
/// The input's band limit, Hz.
const BANDWIDTH_HZ: f64 = 9_000.0;
/// Dattorro's output scale.
const OUTPUT_SCALE: Real = 0.6;
/// −3 dB, the centre's share of the tank's input on 5.1 and 7.1.
const CENTRE_SEND: Real = std::f32::consts::FRAC_1_SQRT_2;
/// −3 dB, each wet side's share of a mono device's one channel. Public so that the tests can fold
/// a stereo run the way the stage folds.
pub const MONO_FOLD: Real = std::f32::consts::FRAC_1_SQRT_2;

/// The lines, by index into [`Layout::lengths`].
const PRE: usize = 0;
const AP1: usize = 1;
const AP2: usize = 2;
const AP3: usize = 3;
const AP4: usize = 4;
/// Left half: modulated all-pass, delay, all-pass, delay.
const DD1: usize = 5;
const D1: usize = 6;
const AP6: usize = 7;
const D2: usize = 8;
/// Right half.
const DD2: usize = 9;
const D3: usize = 10;
const AP8: usize = 11;
const D4: usize = 12;
const NUM_LINES: usize = 13;

/// Dattorro's output taps at 29 761 Hz, `(line, samples, sign)`: seven per side, each side read
/// mostly from the other half of the tank, which is what decorrelates the two.
const LEFT_TAPS: [(usize, f64, Real); 7] = [
    (D3, 266.0, 1.0),
    (D3, 2974.0, 1.0),
    (AP8, 1913.0, -1.0),
    (D4, 1996.0, 1.0),
    (D1, 1990.0, -1.0),
    (AP6, 187.0, -1.0),
    (D2, 1066.0, -1.0),
];
const RIGHT_TAPS: [(usize, f64, Real); 7] = [
    (D1, 353.0, 1.0),
    (D1, 3627.0, 1.0),
    (AP6, 1228.0, -1.0),
    (D2, 2673.0, 1.0),
    (D3, 2111.0, -1.0),
    (AP8, 335.0, -1.0),
    (D4, 121.0, -1.0),
];

/// The wet path's gain on pink noise with unity output gain, dB, against the decay: what the wet
/// gain is divided by so that the wet's RMS lands on the strength's level. Measured on 30 s of
/// band-limited (20 Hz–20 kHz) pink noise at 48 kHz, the same in both channels, with the default
/// tuning; linear between the points. Nothing re-measures the table: after a change to the tank or
/// the tuning, `at_the_default_strength_the_tail_and_the_level_are_the_designs_at_every_rate`,
/// `at_the_ends_of_the_slider_the_tail_and_the_level_are_the_designs` and
/// `the_tuning_moves_the_centre_and_the_strength_moves_around_it` in `tests/hall.rs` say whether it
/// still holds. They print the levels they measure (`--nocapture`), and a level `x` dB away from
/// the strength's [`crossfx_core::reverb::wet_db`] is the table `x` dB off at that strength's decay:
/// add `x` to the point to correct it.
const TANK_GAIN_DB: [(Real, Real); 5] = [
    (0.53, -0.550),
    (0.57, -0.247),
    (0.60, 0.003),
    (0.65, 0.474),
    (0.70, 1.027),
];

fn ms_to_frames(ms: f64, sample_rate: Real) -> f64 {
    ms * 0.001 * f64::from(sample_rate)
}

fn dattorro_to_frames(samples: f64, sample_rate: Real) -> f64 {
    samples * f64::from(sample_rate) / DATTORRO_RATE
}

/// A one-pole low-pass's pole for a corner at `hz`: `exp(−2π · hz / fs)`, the impulse-invariant
/// mapping, so the time constant is the same at every rate.
fn one_pole(hz: f64, sample_rate: Real) -> Real {
    (-std::f64::consts::TAU * hz / f64::from(sample_rate)).exp() as Real
}

fn clamp_rate(sample_rate: Real) -> Real {
    if sample_rate.is_finite() {
        sample_rate.clamp(MIN_SAMPLE_RATE, MAX_SAMPLE_RATE)
    } else {
        MIN_SAMPLE_RATE
    }
}

/// `10^(db / 20)`.
fn db_to_gain(db: Real) -> Real {
    10.0_f32.powf(db / 20.0)
}

/// The wet path's own gain on pink noise at `decay` ([`TANK_GAIN_DB`]), dB.
fn tank_gain_db(decay: Real) -> Real {
    let points = TANK_GAIN_DB;
    let decay = decay.clamp(points[0].0, points[points.len() - 1].0);
    let mut segment = 0;
    while segment + 2 < points.len() && decay > points[segment + 1].0 {
        segment += 1;
    }
    let (x0, y0) = points[segment];
    let (x1, y1) = points[segment + 1];
    y0 + (decay - x0) * (y1 - y0) / (x1 - x0)
}

/// The linear wet gain that puts the wet's pink-noise RMS `wet_db` under the dry's, the dry
/// playing at [`DRY_GAIN`].
fn wet_gain_for(wet_db: Real, decay: Real) -> Real {
    db_to_gain(wet_db - tank_gain_db(decay)) * DRY_GAIN
}

/// One delay line: a window of the shared arena and the slot written next.
#[derive(Clone, Copy, Debug, Default)]
struct Line {
    start: usize,
    len: usize,
    write: usize,
}

impl Line {
    /// The sample written `delay` frames ago, `1..=len`, read before this frame's write.
    #[inline(always)]
    fn read(&self, arena: &[Real], delay: usize) -> Real {
        let offset = if delay <= self.write {
            self.write - delay
        } else {
            self.write + self.len - delay
        };
        arena.get(self.start + offset).copied().unwrap_or(0.0)
    }
}

/// Every rate-dependent length, computed once per rate.
#[derive(Clone, Copy, Debug)]
struct Layout {
    lengths: [usize; NUM_LINES],
    /// The two modulated all-passes' centre delays and their excursion, in frames.
    dd_centre: [Real; 2],
    excursion: Real,
    left_taps: [usize; 7],
    right_taps: [usize; 7],
}

impl Layout {
    fn for_rate(sample_rate: Real) -> Self {
        let frames = |ms: f64| (ms_to_frames(ms, sample_rate).round() as usize).max(1);
        let excursion = ms_to_frames(EXCURSION_MS, sample_rate);
        let mut lengths = [1usize; NUM_LINES];
        lengths[PRE] = ms_to_frames(PRE_DELAY_MAX_MS, sample_rate).ceil() as usize + 1;
        for (line, ms) in [AP1, AP2, AP3, AP4].into_iter().zip(INPUT_DIFFUSER_MS) {
            lengths[line] = frames(ms);
        }
        let mut dd_centre = [0.0; 2];
        for (half, (line, ms)) in [DD1, DD2].into_iter().zip(DECAY_DIFFUSER_1_MS).enumerate() {
            let centre = ms_to_frames(ms, sample_rate);
            dd_centre[half] = centre as Real;
            // The interpolator reads `floor(delay)` and the sample after it.
            lengths[line] = (centre + excursion).ceil() as usize + 2;
        }
        for (line, ms) in [D1, D3].into_iter().zip(TANK_DELAY_1_MS) {
            lengths[line] = frames(ms);
        }
        for (line, ms) in [AP6, AP8].into_iter().zip(DECAY_DIFFUSER_2_MS) {
            lengths[line] = frames(ms);
        }
        for (line, ms) in [D2, D4].into_iter().zip(TANK_DELAY_2_MS) {
            lengths[line] = frames(ms);
        }
        let tap = |(line, samples, _): (usize, f64, Real)| {
            (dattorro_to_frames(samples, sample_rate).round() as usize).clamp(1, lengths[line])
        };
        Self {
            lengths,
            dd_centre,
            excursion: excursion as Real,
            left_taps: LEFT_TAPS.map(tap),
            right_taps: RIGHT_TAPS.map(tap),
        }
    }

    fn total(&self) -> usize {
        self.lengths.iter().sum()
    }
}

/// Where the stage stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// Off and silent: the chain does not run the stage.
    Idle,
    /// Engaged: the tank hears the music.
    Engaged,
    /// Disengaged with a tail still ringing, for at most this many more frames.
    Ringing(u64),
}

/// The values the mix runs on, each on its own ramp.
#[derive(Clone, Copy, Debug)]
struct Gains {
    wet: Ramp,
    dry: Ramp,
    /// How much of the input reaches the tank.
    feed: Ramp,
}

impl Gains {
    const fn idle() -> Self {
        Self {
            wet: Ramp::new(0.0),
            dry: Ramp::new(1.0),
            feed: Ramp::new(0.0),
        }
    }

    const fn is_gliding(&self) -> bool {
        self.wet.is_gliding() || self.dry.is_gliding() || self.feed.is_gliding()
    }

    #[inline(always)]
    fn advance(&mut self) {
        self.wet.advance();
        self.dry.advance();
        self.feed.advance();
    }

    const fn settle(&mut self) {
        self.wet.settle();
        self.dry.settle();
        self.feed.settle();
    }
}

/// The Slowed + Reverb Hall: a modulated Dattorro plate (see the module documentation).
pub struct Hall {
    /// Every line, sized for [`MAX_SAMPLE_RATE`]: ~600 kB. Empty for a stage built without one
    /// ([`Hall::absent`]), which never engages.
    arena: Box<[Real]>,
    lines: [Line; NUM_LINES],
    layout: Layout,

    tuning: HallTuning,
    sample_rate: Real,
    pre_delay: usize,
    high_pass: Section,
    bandwidth: Real,
    one_minus_bandwidth: Real,
    damping: Real,
    one_minus_damping: Real,

    bandwidth_z: Real,
    damp1_z: Real,
    damp2_z: Real,
    /// The right half's last output, which feeds the left half one frame later.
    right_out: Real,
    /// The LFO: a unit phasor, `(cos, sin)`, turned by `rotation` every frame.
    lfo: (Real, Real),
    rotation: (Real, Real),

    /// The decay the tank runs on, gliding to `decay_target` in one step per block.
    decay: Real,
    decay_target: Real,
    decay_frames_left: u32,
    gains: Gains,
    /// What the wet gain heads for while engaged, for the strength asked for.
    wet_target: Real,
    strength: Option<u8>,
    phase: Phase,
    /// The wet is fading away because the sound that fed the tank ended ([`Hall::end_tail`]).
    /// Once it has, the tank is emptied.
    ending: bool,
    /// The tank still holds a previous engagement's audio and is to be emptied before it runs.
    clear_pending: bool,
    /// How much of the arena, from its start, may hold anything but zeros: the most the lines
    /// have covered since it was last cleared, whatever the rate. A clear writes this much.
    dirty_len: usize,
    /// The tail gate has stopped the tank (see the module documentation).
    parked: bool,
    quiet_frames: u64,

    glide_frames: u32,
    engage_frames: u32,
    stopped_frames: u32,
    moved_frames: u32,
    decay_glide_frames: u32,
    gate_frames: u64,

    front_pair: Option<(usize, usize)>,
    centre: Option<usize>,
}

impl Hall {
    /// A stage with the design's values, sized for the highest rate.
    #[must_use]
    pub fn new(sample_rate: Real) -> Self {
        Self::with_tuning(sample_rate, HallTuning::DEFAULT)
    }

    /// A stage with `tuning`'s pre-delay, high-pass, damping and centre values
    /// ([`HallTuning::current`] is what the chain builds with).
    #[must_use]
    pub fn with_tuning(sample_rate: Real, tuning: HallTuning) -> Self {
        let arena_len = Layout::for_rate(MAX_SAMPLE_RATE).total();
        let mut arena = vec![0.0; arena_len].into_boxed_slice();
        prefault(&mut arena);
        Self::build(sample_rate, tuning, arena)
    }

    /// A stage with no arena, for an engine that never plays the reverb (a per-application route):
    /// it never engages, whatever it is told, and costs no memory.
    #[must_use]
    pub fn absent() -> Self {
        Self::build(MIN_SAMPLE_RATE, HallTuning::DEFAULT, Box::new([]))
    }

    fn build(sample_rate: Real, tuning: HallTuning, arena: Box<[Real]>) -> Self {
        let sample_rate = clamp_rate(sample_rate);
        let mut stage = Self {
            arena,
            lines: [Line::default(); NUM_LINES],
            layout: Layout::for_rate(sample_rate),
            tuning,
            sample_rate,
            pre_delay: 1,
            high_pass: Section::new(),
            bandwidth: 0.0,
            one_minus_bandwidth: 1.0,
            damping: 0.0,
            one_minus_damping: 1.0,
            bandwidth_z: 0.0,
            damp1_z: 0.0,
            damp2_z: 0.0,
            right_out: 0.0,
            lfo: (1.0, 0.0),
            rotation: (1.0, 0.0),
            decay: tuning.decay(reverb::STRENGTH_DEFAULT),
            decay_target: tuning.decay(reverb::STRENGTH_DEFAULT),
            decay_frames_left: 0,
            gains: Gains::idle(),
            wet_target: 0.0,
            strength: None,
            phase: Phase::Idle,
            ending: false,
            clear_pending: false,
            dirty_len: 0,
            parked: false,
            quiet_frames: 0,
            glide_frames: 1,
            engage_frames: 1,
            stopped_frames: 1,
            moved_frames: 1,
            decay_glide_frames: 1,
            gate_frames: 1,
            front_pair: None,
            centre: None,
        };
        stage.design();
        stage
    }

    /// Whether the stage has an arena, and so can ever engage.
    #[must_use]
    pub fn has_arena(&self) -> bool {
        !self.arena.is_empty()
    }

    /// The arena's length in floats: fixed at construction.
    #[must_use]
    pub fn arena_len(&self) -> usize {
        self.arena.len()
    }

    /// The tuning the stage was built with.
    #[must_use]
    pub const fn tuning(&self) -> HallTuning {
        self.tuning
    }

    #[must_use]
    pub const fn sample_rate(&self) -> Real {
        self.sample_rate
    }

    /// The decay coefficient the tank runs on now.
    #[must_use]
    pub const fn decay(&self) -> Real {
        self.decay
    }

    /// The strength the stage is engaged at; `None` while it is off, ringing out or idle.
    #[must_use]
    pub const fn strength(&self) -> Option<u8> {
        self.strength
    }

    /// Whether the chain has to run the stage: engaged, or a tail still ringing out.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.phase != Phase::Idle
    }

    /// Whether the reverb is engaged (a tail ringing out is not).
    #[must_use]
    pub fn is_engaged(&self) -> bool {
        self.phase == Phase::Engaged
    }

    /// Whether the tail gate has stopped the tank while engaged.
    #[must_use]
    pub const fn is_parked(&self) -> bool {
        self.parked
    }

    /// Which channels are the front pair. `None` falls back to the first two.
    pub fn set_front_pair(&mut self, pair: Option<(usize, usize)>) {
        self.front_pair = pair;
    }

    /// Which channel is the front centre, which the tank hears at −3 dB. `None`, or a channel that
    /// is part of the front pair, means none.
    pub fn set_centre_channel(&mut self, channel: Option<usize>) {
        self.centre = channel;
    }

    /// The stream format changed: redesign the filters and the lines for the new rate and clear
    /// everything — a fast stop.
    pub fn set_sample_rate(&mut self, sample_rate: Real) {
        let sample_rate = clamp_rate(sample_rate);
        if sample_rate == self.sample_rate {
            return;
        }
        self.sample_rate = sample_rate;
        self.design();
        self.reset();
    }

    /// Re-slice the arena and redesign everything rate-dependent.
    fn design(&mut self) {
        let fs = self.sample_rate;
        self.glide_frames = glide_frames(fs);
        self.engage_frames = frames_for(ENGAGE_SECONDS, fs);
        self.stopped_frames = frames_for(STOPPED_SECONDS, fs);
        self.moved_frames = frames_for(MOVED_SECONDS, fs);
        self.decay_glide_frames = frames_for(DECAY_GLIDE_SECONDS, fs);
        self.gate_frames = u64::from(frames_for(TAIL_GATE_SECONDS, fs));

        self.high_pass.coeffs = calc_butterworth_highpass(fs, self.tuning.hp_hz);
        self.bandwidth = one_pole(BANDWIDTH_HZ, fs);
        self.one_minus_bandwidth = 1.0 - self.bandwidth;
        self.damping = one_pole(f64::from(self.tuning.damp_hz), fs);
        self.one_minus_damping = 1.0 - self.damping;
        let step = std::f64::consts::TAU * LFO_HZ / f64::from(fs);
        self.rotation = (step.cos() as Real, step.sin() as Real);

        if !self.has_arena() {
            return;
        }
        self.layout = Layout::for_rate(fs);
        debug_assert!(self.layout.total() <= self.arena.len());
        let mut start = 0;
        for (line, len) in self.lines.iter_mut().zip(self.layout.lengths) {
            *line = Line {
                start,
                len,
                write: 0,
            };
            start += len;
        }
        let pre = ms_to_frames(f64::from(self.tuning.pre_ms), fs).round() as usize;
        self.pre_delay = pre.clamp(1, self.lines[PRE].len);
    }

    /// Engage, disengage or move the strength: what a snapshot's
    /// [`crossfx_core::messages::DspParams::mode_reverb`] says. Repeating the current value
    /// changes nothing. Safe on the audio thread: no allocation, a handful of `powf`s.
    pub fn set_mode(&mut self, mode: ModeReverb) {
        let asked = mode.strength();
        if !self.has_arena() || asked == self.strength {
            return;
        }
        match asked {
            Some(strength) => self.engage(strength),
            None => self.disengage(),
        }
    }

    fn engage(&mut self, strength: u8) {
        self.strength = Some(strength);
        let decay = self.tuning.decay(strength);
        self.wet_target = wet_gain_for(self.tuning.wet_db(strength), decay);
        let frames = self.glide_frames;
        match self.phase {
            Phase::Idle => {
                self.decay_target = decay;
                self.start_from_rest();
                self.gains.dry.glide_to(DRY_GAIN, frames);
            }
            Phase::Engaged | Phase::Ringing(_) if self.ending => {
                // The old sound's tail is still fading away: the music that plays on gets an
                // empty room as soon as it is gone ([`Hall::end_block`]), and only a short
                // cross-fade of it.
                self.decay_target = decay;
                self.decay_frames_left = 0;
                if self.phase != Phase::Engaged {
                    self.fade_wet_out(self.moved_frames);
                }
                self.gains.dry.glide_to(DRY_GAIN, frames);
            }
            Phase::Engaged | Phase::Ringing(_) => {
                // Still ringing, or a new strength: the tank carries on.
                self.glide_decay_to(decay);
                self.gains.wet.glide_to(self.wet_target, frames);
                self.gains.feed.glide_to(1.0, frames);
                self.gains.dry.glide_to(DRY_GAIN, frames);
            }
        }
        self.phase = Phase::Engaged;
    }

    fn disengage(&mut self) {
        self.strength = None;
        if self.phase != Phase::Engaged {
            return;
        }
        let frames = self.glide_frames;
        self.gains.feed.glide_to(0.0, frames);
        self.gains.dry.glide_to(1.0, frames);
        let rt60 = reverb::rt60_from_decay(f64::from(self.decay_target));
        let ring = (RING_OUT_RT60S * rt60 * f64::from(self.sample_rate)).ceil();
        // At least the fades, so the stage never stops on a dry gain that has not landed.
        self.phase = Phase::Ringing((ring as u64).max(u64::from(frames)));
        if self.parked {
            // A stopped tank has nothing to ring out.
            self.parked = false;
            self.phase = Phase::Ringing(u64::from(frames));
        }
    }

    /// Engaged on an empty tank, whatever it held: the wet and the feed fade in from nothing.
    fn start_from_rest(&mut self) {
        self.ending = false;
        self.clear_pending = true;
        self.decay = self.decay_target;
        self.decay_frames_left = 0;
        self.gains.wet = Ramp::new(0.0);
        self.gains.wet.glide_to(self.wet_target, self.engage_frames);
        // The feed fades in too: music switched into an empty tank mid-waveform is a step, and
        // its transient would reach the output through the fading wet.
        self.gains.feed = Ramp::new(0.0);
        self.gains.feed.glide_to(1.0, self.glide_frames);
    }

    /// The sound that fed the tank ended: fade its tail away, then empty the tank (see the module
    /// documentation). Said again while it fades, it never takes longer than it would have.
    pub fn end_tail(&mut self, end: TailEnd) {
        // Nothing rings in a stage that is idle, parked, or about to be emptied anyway.
        if self.phase == Phase::Idle || self.parked || self.clear_pending {
            return;
        }
        self.fade_wet_out(match end {
            TailEnd::Stopped => self.stopped_frames,
            TailEnd::Moved => self.moved_frames,
        });
    }

    fn fade_wet_out(&mut self, frames: u32) {
        if self.ending && self.gains.wet.frames_left() <= frames {
            return;
        }
        self.ending = true;
        // From where it is: a ramp already heading for nothing would keep its own pace.
        self.gains.wet = Ramp::new(self.gains.wet.value());
        self.gains.wet.glide_to(0.0, frames);
    }

    /// The lane stood still and starts again with a sound: what the tank holds stopped ringing in
    /// the middle, a while ago. Engaged, the stage starts from rest; ringing out, it goes idle.
    pub fn drop_tail(&mut self) {
        match self.phase {
            Phase::Idle => {}
            Phase::Engaged => {
                self.parked = false;
                self.start_from_rest();
            }
            Phase::Ringing(_) => self.go_idle(),
        }
    }

    fn glide_decay_to(&mut self, decay: Real) {
        if decay == self.decay_target {
            return;
        }
        self.decay_target = decay;
        self.decay_frames_left = self.decay_glide_frames;
    }

    /// Finish every glide at once: for a stage nobody has heard yet, where there is nothing to
    /// glide from. The chain calls it until audio has gone through.
    pub fn settle(&mut self) {
        self.land();
        if matches!(self.phase, Phase::Ringing(_)) {
            self.go_idle();
        }
    }

    /// Every glide landed, and a tail fading away gone: an engaged stage is then at its wet level,
    /// on an empty tank.
    fn land(&mut self) {
        if self.ending {
            self.start_from_rest();
        }
        self.gains.settle();
        self.decay = self.decay_target;
        self.decay_frames_left = 0;
    }

    /// Clear all history — a fast stop. A tail ringing out is dropped and the stage goes idle; an
    /// engaged stage stays engaged, its glides landed, on an empty tank.
    ///
    /// The delay memory itself is emptied when the stage next runs, and only as far as it has been
    /// written ([`Hall::process`]): the chain resets on every power switch and format change, on
    /// every lane, and a stage idle since its last clear has nothing to write.
    pub fn reset(&mut self) {
        self.clear_state();
        self.land();
        if self.phase != Phase::Engaged {
            self.go_idle();
        }
        // Whatever the phase, the tank is empty before it runs again.
        self.clear_pending = true;
    }

    /// Everything but the delay memory.
    fn clear_state(&mut self) {
        for line in &mut self.lines {
            line.write = 0;
        }
        self.high_pass.reset();
        self.bandwidth_z = 0.0;
        self.damp1_z = 0.0;
        self.damp2_z = 0.0;
        self.right_out = 0.0;
        self.lfo = (1.0, 0.0);
        self.parked = false;
        self.quiet_frames = 0;
    }

    /// Empty as much of the arena as the lines have written since it was last clear, at this rate
    /// or an earlier one (`dirty_len`); the rest is zero already.
    fn clear_tank(&mut self) {
        let dirty = self.dirty_len.min(self.arena.len());
        if let Some(tank) = self.arena.get_mut(..dirty) {
            tank.fill(0.0);
        }
        self.dirty_len = 0;
        self.clear_state();
        self.clear_pending = false;
    }

    fn go_idle(&mut self) {
        self.phase = Phase::Idle;
        self.strength = None;
        self.ending = false;
        self.gains = Gains::idle();
        self.parked = false;
        self.quiet_frames = 0;
        // What the tank holds is a previous engagement's: the next one starts on an empty tank.
        self.clear_pending = true;
    }

    /// Added latency: none. The pre-delay is on the wet path only.
    #[must_use]
    pub const fn latency_frames(&self) -> usize {
        0
    }

    #[inline(always)]
    fn read(&self, line: usize, delay: usize) -> Real {
        self.lines[line].read(&self.arena, delay)
    }

    #[inline(always)]
    fn read_oldest(&self, line: usize) -> Real {
        self.read(line, self.lines[line].len)
    }

    /// The line's content `delay` frames ago, `delay` fractional, by linear interpolation.
    #[inline(always)]
    fn read_fractional(&self, line: usize, delay: Real) -> Real {
        let whole = delay as usize;
        let fraction = delay - whole as Real;
        let a = self.read(line, whole.max(1));
        let b = self.read(line, whole + 1);
        a + (b - a) * fraction
    }

    #[inline(always)]
    fn write(&mut self, line: usize, value: Real) {
        let Line { start, len, write } = self.lines[line];
        if let Some(slot) = self.arena.get_mut(start + write) {
            *slot = value;
        }
        let next = write + 1;
        self.lines[line].write = if next >= len { 0 } else { next };
    }

    /// `y = d + g·(x − g·d)`, the input diffusers' and decay diffusion 2's lattice.
    #[inline(always)]
    fn allpass(&mut self, line: usize, x: Real, g: Real) -> Real {
        let delayed = self.read_oldest(line);
        let fed = x - g * delayed;
        self.write(line, fed);
        delayed + g * fed
    }

    /// Decay diffusion 1: the lattice with its signs flipped, read at a modulated delay.
    #[inline(always)]
    fn modulated_allpass(&mut self, line: usize, x: Real, delay: Real) -> Real {
        let delayed = self.read_fractional(line, delay);
        let fed = x + DECAY_DIFFUSION_1 * delayed;
        self.write(line, fed);
        delayed - DECAY_DIFFUSION_1 * fed
    }

    /// A plain delay: what went in `len` frames ago.
    #[inline(always)]
    fn delay(&mut self, line: usize, x: Real) -> Real {
        let out = self.read_oldest(line);
        self.write(line, x);
        out
    }

    /// One frame of the tank for a mono input already high-passed and biased; returns the wet pair
    /// at unity gain.
    #[inline]
    fn tick(&mut self, input: Real, decay: Real) -> (Real, Real) {
        // The output taps, read before this frame writes anything.
        let mut left = 0.0;
        for (&(line, _, sign), &delay) in LEFT_TAPS.iter().zip(&self.layout.left_taps) {
            left += sign * self.read(line, delay);
        }
        let mut right = 0.0;
        for (&(line, _, sign), &delay) in RIGHT_TAPS.iter().zip(&self.layout.right_taps) {
            right += sign * self.read(line, delay);
        }

        let banded = input * self.one_minus_bandwidth + self.bandwidth * self.bandwidth_z;
        self.bandwidth_z = banded;
        let pre = self.read(PRE, self.pre_delay);
        self.write(PRE, banded);

        let mut x = self.allpass(AP1, pre, INPUT_DIFFUSER_G[0]);
        x = self.allpass(AP2, x, INPUT_DIFFUSER_G[1]);
        x = self.allpass(AP3, x, INPUT_DIFFUSER_G[2]);
        let diffused = self.allpass(AP4, x, INPUT_DIFFUSER_G[3]);

        // The LFO, one turn of the phasor: sine for the left half, cosine for the right.
        let (c, s) = self.lfo;
        let (rc, rs) = self.rotation;
        self.lfo = (c * rc - s * rs, s * rc + c * rs);
        let excursion = self.layout.excursion;

        // Left half, fed by the right half's last output.
        let mut a = diffused + decay * self.right_out;
        a = self.modulated_allpass(DD1, a, self.layout.dd_centre[0] + excursion * s);
        a = self.delay(D1, a);
        a = a * self.one_minus_damping + self.damping * self.damp1_z;
        self.damp1_z = a;
        a = self.allpass(AP6, a * decay, DECAY_DIFFUSION_2);
        let left_out = self.delay(D2, a);

        // Right half, fed by the left half's.
        let mut b = diffused + decay * left_out;
        b = self.modulated_allpass(DD2, b, self.layout.dd_centre[1] + excursion * c);
        b = self.delay(D3, b);
        b = b * self.one_minus_damping + self.damping * self.damp2_z;
        self.damp2_z = b;
        b = self.allpass(AP8, b * decay, DECAY_DIFFUSION_2);
        self.right_out = self.delay(D4, b);

        (left * OUTPUT_SCALE, right * OUTPUT_SCALE)
    }

    /// The once-a-block work: the decay's step, and keeping the phasor on the unit circle.
    fn begin_block(&mut self, frames: usize) {
        if self.decay_frames_left > 0 {
            let frames = u32::try_from(frames).unwrap_or(u32::MAX);
            if frames >= self.decay_frames_left {
                self.decay = self.decay_target;
                self.decay_frames_left = 0;
            } else {
                let share = frames as Real / self.decay_frames_left as Real;
                self.decay += (self.decay_target - self.decay) * share;
                self.decay_frames_left -= frames;
            }
        }
        let (c, s) = self.lfo;
        let k = 1.5 - 0.5 * (c * c + s * s);
        self.lfo = (c * k, s * k);
    }

    /// Interleaved, in place. Runs only while [`Hall::is_active`]; the chain checks.
    pub fn process(&mut self, buffer: &mut [Real], channels: usize) {
        if !self.is_active() || channels == 0 || buffer.is_empty() {
            return;
        }
        let frames = buffer.len() / channels;
        let (li, ri) = self.front_pair.unwrap_or((0, 1));
        let centre = self
            .centre
            .filter(|&c| channels > 2 && c < channels && c != li && c != ri);

        // The tail gate needs to know whether anything at all is coming in.
        let loud_input = buffer.iter().any(|sample| sample.abs() >= SILENCE);
        if self.parked {
            if loud_input || self.phase != Phase::Engaged {
                self.parked = false;
                self.quiet_frames = 0;
            } else {
                self.process_dry(buffer, channels, li, ri);
                return;
            }
        }
        if self.clear_pending {
            self.clear_tank();
        }
        // What this block's ticks are about to write.
        self.dirty_len = self.dirty_len.max(self.layout.total());
        self.begin_block(frames);
        let decay = self.decay;
        let gliding = self.gains.is_gliding();
        let mut wet_peak: Real = 0.0;

        if channels == 1 {
            for sample in buffer.iter_mut() {
                if gliding {
                    self.gains.advance();
                }
                let dry = *sample;
                let fed = self
                    .high_pass
                    .tick_general(0, dry * self.gains.feed.value())
                    + DENORM_BIAS;
                let (l, r) = self.tick(fed, decay);
                // −3 dB each: the sides are decorrelated, so the sum keeps one side's level.
                let wet = (l + r) * MONO_FOLD * self.gains.wet.value();
                wet_peak = wet_peak.max(wet.abs());
                *sample = dry * self.gains.dry.value() + wet;
            }
        } else {
            for frame in buffer.chunks_exact_mut(channels) {
                if gliding {
                    self.gains.advance();
                }
                let centre_in = centre.and_then(|c| frame.get(c).copied()).unwrap_or(0.0);
                let Some((left, right)) = pair_mut(frame, li, ri) else {
                    continue;
                };
                let mono = (*left + *right) * 0.5 + centre_in * CENTRE_SEND;
                let fed = self
                    .high_pass
                    .tick_general(0, mono * self.gains.feed.value())
                    + DENORM_BIAS;
                let (l, r) = self.tick(fed, decay);
                let wet_gain = self.gains.wet.value();
                let (wet_l, wet_r) = (l * wet_gain, r * wet_gain);
                wet_peak = wet_peak.max(wet_l.abs()).max(wet_r.abs());
                let dry_gain = self.gains.dry.value();
                *left = *left * dry_gain + wet_l;
                *right = *right * dry_gain + wet_r;
            }
        }
        self.end_block(frames, loud_input, wet_peak);
    }

    /// The tail gate's and the ring-out's bookkeeping, once a block.
    fn end_block(&mut self, frames: usize, loud_input: bool, wet_peak: Real) {
        let frames = frames as u64;
        let quiet = wet_peak < SILENCE;
        match self.phase {
            Phase::Idle => {}
            // The old tail has faded away: an empty room for what plays now.
            Phase::Engaged if self.ending => {
                if !self.gains.wet.is_gliding() {
                    self.start_from_rest();
                }
            }
            Phase::Engaged => {
                if quiet && !loud_input {
                    self.quiet_frames = self.quiet_frames.saturating_add(frames);
                    if self.quiet_frames >= self.gate_frames {
                        self.clear_tank();
                        self.parked = true;
                    }
                } else {
                    self.quiet_frames = 0;
                }
            }
            Phase::Ringing(left) => {
                let faded = !self.gains.is_gliding();
                let left = left.saturating_sub(frames);
                if faded && (quiet || left == 0) {
                    self.go_idle();
                } else {
                    self.phase = Phase::Ringing(left);
                }
            }
        }
    }

    /// A parked stage: the dry gain alone on the front pair (or the one channel).
    fn process_dry(&mut self, buffer: &mut [Real], channels: usize, li: usize, ri: usize) {
        if channels == 1 {
            for sample in buffer.iter_mut() {
                self.gains.advance();
                *sample *= self.gains.dry.value();
            }
            return;
        }
        for frame in buffer.chunks_exact_mut(channels) {
            self.gains.advance();
            let gain = self.gains.dry.value();
            if let Some((left, right)) = pair_mut(frame, li, ri) {
                *left *= gain;
                *right *= gain;
            }
        }
    }
}

/// Write one float in every 4 KiB page of a freshly allocated arena, so that the system backs each
/// page now, on the thread that builds the stage, and none is first touched — a page fault, and on
/// Windows a demand-zero fault — inside an audio callback. `vec![0.0; n]` gets pages that are only
/// mapped, and a store of a zero the compiler can see would be dropped as redundant: the value goes
/// through [`std::hint::black_box`].
fn prefault(arena: &mut [Real]) {
    const FLOATS_PER_PAGE: usize = 4_096 / std::mem::size_of::<Real>();
    for page in arena.chunks_mut(FLOATS_PER_PAGE) {
        if let Some(first) = page.first_mut() {
            *first = std::hint::black_box(0.0);
        }
    }
}

/// `seconds` at `sample_rate` in frames, never zero.
fn frames_for(seconds: Real, sample_rate: Real) -> u32 {
    let frames = (sample_rate * seconds).round();
    if frames.is_finite() && frames >= 1.0 {
        frames as u32
    } else {
        1
    }
}

/// Prints the state, never the arena.
impl fmt::Debug for Hall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Hall")
            .field("phase", &self.phase)
            .field("strength", &self.strength)
            .field("decay", &self.decay)
            .field("parked", &self.parked)
            .field("sample_rate", &self.sample_rate)
            .field("tuning", &self.tuning)
            .field("arena_floats", &self.arena.len())
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn music(frames: usize) -> Vec<Real> {
        (0..frames * 2)
            .map(|n| ((n as Real) * 0.013).sin() * 0.4)
            .collect()
    }

    #[test]
    fn a_reset_of_a_stage_that_never_engaged_writes_nothing() {
        let mut hall = Hall::new(48_000.0);
        hall.reset();
        hall.set_sample_rate(96_000.0);
        hall.reset();
        assert_eq!(hall.dirty_len, 0);
        assert!(!hall.is_active());
        let mut block = music(480);
        let before = block.clone();
        // Idle: the chain would not run it, and run all the same it leaves the block alone.
        hall.process(&mut block, 2);
        assert_eq!(block, before);
        assert_eq!(hall.dirty_len, 0, "an idle stage wrote its arena");
    }

    #[test]
    fn a_reset_defers_the_clear_and_the_clear_covers_what_an_earlier_rate_wrote() {
        let mut hall = Hall::new(192_000.0);
        hall.set_mode(ModeReverb::Hall { strength: 100 });
        hall.settle();
        let mut block = music(4_800);
        hall.process(&mut block, 2);
        let wide = hall.layout.total();
        assert_eq!(hall.dirty_len, wide);
        assert!(hall.arena[..wide].iter().any(|s| *s != 0.0));

        // A new rate: nothing is written yet, the clear waits for the next block.
        hall.set_sample_rate(48_000.0);
        assert!(hall.clear_pending);
        let narrow = hall.layout.total();
        assert!(narrow < wide);
        let mut block = music(480);
        hall.process(&mut block, 2);
        assert!(
            hall.arena[narrow..].iter().all(|s| *s == 0.0),
            "what the higher rate wrote beyond the new lines was not cleared"
        );
        assert_eq!(hall.dirty_len, narrow);

        // A reset of an engaged stage clears on its next block too, and leaves the tank empty.
        hall.reset();
        assert!(hall.is_engaged());
        assert!(hall.clear_pending);
        let mut silence = vec![0.0; 2 * 480];
        hall.process(&mut silence, 2);
        assert!(silence.iter().all(|s| s.abs() < 1e-20));
    }

    #[test]
    fn the_arena_is_written_at_construction() {
        // Every page holds a written zero: nothing to observe but the values, which must be zero.
        let hall = Hall::new(48_000.0);
        assert!(hall.arena.iter().all(|s| *s == 0.0));
        assert_eq!(hall.dirty_len, 0);
    }
}
