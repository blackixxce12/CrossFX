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
//! # The four other types
//!
//! Room, Plate, Ambient and Cathedral run the same tank at their own lengths and diffusion, and
//! since 1.3.0 a frame of their own around it ([`Hall::tick_voiced`]; the Hall, calibrated or with
//! touched sliders, keeps the path above bit for bit, which `tests/hall_exact.rs` holds):
//!
//! ```text
//! … → pre-delay ─┬→ 4 input diffusers ─┬→ tank, all 4 of its all-passes modulated ─→ 7 taps ─┐
//!                │                     └→ × onset ───────────────────────────────────────────┴→ +
//!                │                         + → 3 or 4 output diffusers per side ─→ + → low-pass → wet
//!                └→ the Room's 9 early reflections per side ──────────────────────┘
//! ```
//!
//! The tap from in front of the tank makes the sound begin when the pre-delay ends; the output
//! diffusers blur Dattorro's single first arrivals and change neither spectrum nor decay; the
//! second modulator keeps the resonances from ringing. Their low-pass cuts where its slider says
//! at every rate ([`wet_low_pass`]), and their level follows the Hall's over the time slider
//! ([`Level`]).
//!
//! # Switching
//!
//! - **Engage** ([`Hall::set_mode`] with [`ModeReverb::Hall`]): the tank is emptied before it next
//!   runs, the wet fades in from nothing over [`ENGAGE_SECONDS`], and the feed into the tank fades
//!   in and the dry from 0 dB to −1 dB, both over [`GLIDE_SECONDS`]. Engaged again while a tail is still ringing, it never stopped, so the
//!   tank is kept and only the feed and the dry glide back.
//! - **Disengage** ([`ModeReverb::Off`]): the feed into the tank fades to nothing and the dry back
//!   to 0 dB, both over [`GLIDE_SECONDS`]. The wet itself fades smoothly to zero over
//!   [`STOPPED_SECONDS`] (0.3 s), so the tail of every type — the calibrated Hall and any custom
//!   type — is gone within 0.4 s even after a long Cathedral decay (before 1.2 the calibrated
//!   Hall rang out for 1.5 × its RT60, about 4 s). The stage then stays active as a fading ring
//!   for at most `STOPPED_SECONDS` before it goes idle.
//! - **Custom types** ([`ModeReverb::Custom`]): the same Dattorro tank with a per-type profile
//!   (Room, Hall, Plate, Ambient, Cathedral), a crossfaded 200 ms pre-delay ring, glided
//!   damping/pre-delay/width, crossfaded high-pass and low-pass filters and a constant-power
//!   stereo-width matrix. Changing type fades the old wet out over [`SWITCH_FADE_SECONDS`] and
//!   starts the new type from rest on an empty tank; moving a slider glides or crossfades its
//!   parameter without restarting. The untouched default Hall stays on the calibrated legacy
//!   path above, bit for bit.
//! - **The sound that fed it ended** ([`Hall::end_tail`]): the wet fades to nothing in a straight
//!   line, over [`STOPPED_SECONDS`] after a pause or the track's end and over [`MOVED_SECONDS`]
//!   where the sound goes on from another place (a seek, the next track), and the tank is emptied.
//!   Engaged, the stage starts again from rest on the empty tank; ringing out, it goes idle.
//!   Engaged again before a fade after a pause is over, the rest of it takes no longer than
//!   [`MOVED_SECONDS`]. The app says it ([`crossfx_core::messages::DspEvent::ReverbTail`]), never
//!   the sound itself: a silence inside a playing track keeps its whole tail. A plain disengage
//!   without it (the mode switched off, the page taking the reverb over) fades the wet out as
//!   well.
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
//! a transcendental function (but for the width matrix's norm, a root, while that slider moves):
//! each pair of LFOs is one rotating phasor, renormalised once a block;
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
use crate::biquad::{
    BiquadCoeffs, Real, Section, calc_butterworth_highpass, calc_butterworth_lowpass,
};
use crate::smooth::{Ramp, glide_frames};
use crossfx_core::messages::{ModeReverb, TailEnd};
use crossfx_core::reverb::{self, HallTuning, ReverbAlgorithm, ReverbDspParams};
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
/// How long the wet takes to fade away once the sound that fed it was paused or ended. With the
/// browser script's report on its way for about a tenth of a second, the tail is gone about 0.4 s
/// after the pause.
pub const STOPPED_SECONDS: Real = 0.300;
/// The same where the sound goes on from another place: a short cross-fade.
pub const MOVED_SECONDS: Real = 0.060;
/// A slider's filter, damping, pre-delay or width moves over this long: long enough to hide the
/// steps of a drag, short enough to feel immediate.
pub const PARAM_GLIDE_SECONDS: Real = 0.060;
/// When the type changes while a tail is sounding, the old wet fades to zero over this long
/// before the new type starts on an empty tank: no click, just a brief dip of the wet.
pub const SWITCH_FADE_SECONDS: Real = 0.050;
/// `DSP_DENORM_BIAS`, the value [`super::Ambience`] adds to its tank's input for the same reason.
pub const DENORM_BIAS: Real = 1.0e-36;

/// The four types' own bias, −480 dBFS. A short tail falls all the way to the bias, and there two
/// neighbours in a line differ by a last bit or by nothing: of 1e-30 a last bit is 1e-37, and the
/// interpolation's fraction of it is subnormal. Of this one it is far from that.
const VOICED_BIAS: Real = 1.0e-24;

/// The rate Dattorro gives his sample counts at.
const DATTORRO_RATE: f64 = 29_761.0;

/// The longest pre-delay the legacy tuning can ask for, ms: what the PRE line is sized for.
const PRE_DELAY_MAX_MS: f64 = 30.0;
/// Longest custom pre-delay, ms: what the separate pre-delay ring is sized for, with
/// [`REFLECTIONS_MAX_MS`] on top.
const CUSTOM_PRE_DELAY_MAX_MS: f64 = 200.0;
/// Largest delay scale among the five types: caps every tank line in the arena.
const TANK_SCALE_MAX: f64 = 1.08;
/// Largest modulation-depth factor among the five types, of either pair of all-passes.
const MOD_SCALE_MAX: f64 = 1.00;
/// Calibrated relation between the Hall's decay coefficient and RT60: `rt60 ≈ K / -ln(decay)`
/// (at decay 0.60, K = 0.5108 × 2.64 ≈ 1.3486). Each profile carries its own calibrated K.
const HALL_RT60_K: f64 = 1.348_6;
/// Maximum absolute decay coefficient any custom type can design.
const CUSTOM_DECAY_MAX: Real = 0.92;
/// Minimum absolute decay coefficient any custom type can design.
const CUSTOM_DECAY_MIN: Real = 0.02;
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
/// The four types' own modulation, Hz: slow and shallow, on all four of the tank's all-passes, so
/// that no resonance stands still long enough to ring and none swings far enough to be heard as a
/// wobble. The second pair turns at another rate, so the two never fall into step.
const VOICED_LFO_HZ: f64 = 0.55;
const VOICED_LFO_2_HZ: f64 = VOICED_LFO_HZ * 1.37;
/// Their depth on decay diffusion 1, as a share of [`EXCURSION_MS`].
const VOICED_MOD_SCALE: f64 = 0.5;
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
/// The four types' output diffusers, left and right by turns; the Hall leaves them empty.
const FRONT: usize = 13;
const FRONT_STAGES: usize = 4;
const NUM_LINES: usize = FRONT + 2 * FRONT_STAGES;

/// One output diffuser: its length on the left and on the right, ms, and its coefficient.
type FrontStage = (f64, f64, Real);

/// The output diffusers of the types whose sound starts at once.
const SHORT_FRONT: [FrontStage; 3] = [(1.31, 1.73, 0.6), (3.37, 2.83, 0.6), (6.11, 7.27, 0.6)];
/// Of the two that open slowly.
const LONG_FRONT: [FrontStage; FRONT_STAGES] = [
    (1.31, 1.73, 0.6),
    (3.37, 2.83, 0.6),
    (8.11, 9.27, 0.6),
    (17.9, 19.7, 0.5),
];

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

/// One early reflection: when it arrives after the pre-delay, ms, and how loud it is.
pub type Reflection = (f64, Real);

/// The Room's early reflections, left and right: the nine strongest images of a source in a room of
/// 6.1 × 4.7 × 2.7 m, as two ears 0.8 m apart get them (the image-source method, walls that
/// return 0.86 of the pressure, no two closer than 2.4 ms). The browser script plays the same
/// table; a test compares the two.
pub const ROOM_REFLECTIONS: [[Reflection; 9]; 2] = [
    [
        (3.03, 0.370),
        (7.32, 0.264),
        (10.57, 0.217),
        (14.60, 0.153),
        (17.66, 0.116),
        (21.47, 0.117),
        (24.52, 0.106),
        (28.48, 0.081),
        (34.79, 0.080),
    ],
    [
        (2.78, 0.379),
        (5.59, 0.299),
        (9.61, 0.229),
        (12.10, 0.172),
        (16.04, 0.144),
        (18.99, 0.128),
        (22.37, 0.113),
        (24.98, 0.090),
        (35.22, 0.079),
    ],
];
/// The latest of them, ms, rounded up: what the pre-delay ring holds beyond the longest pre-delay.
const REFLECTIONS_MAX_MS: f64 = 36.0;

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

/// The custom pre-delay ring's length at a rate: the longest pre-delay, the reflections after it,
/// and a frame to interpolate with.
fn pre_delay_ring_len(sample_rate: Real) -> usize {
    ms_to_frames(CUSTOM_PRE_DELAY_MAX_MS + REFLECTIONS_MAX_MS, sample_rate).ceil() as usize + 2
}

fn dattorro_to_frames(samples: f64, sample_rate: Real) -> f64 {
    samples * f64::from(sample_rate) / DATTORRO_RATE
}

/// A one-pole low-pass's pole for a corner at `hz`: `exp(−2π · hz / fs)`, the impulse-invariant
/// mapping, so the time constant is the same at every rate.
fn one_pole(hz: f64, sample_rate: Real) -> Real {
    (-std::f64::consts::TAU * hz / f64::from(sample_rate)).exp() as Real
}

/// The turn a phasor makes in one frame to go round `hz` times a second.
fn rotation_for(hz: f64, sample_rate: Real) -> (Real, Real) {
    let step = std::f64::consts::TAU * hz / f64::from(sample_rate);
    (step.cos() as Real, step.sin() as Real)
}

/// A phasor one frame on.
#[inline(always)]
fn turned((c, s): (Real, Real), (rc, rs): (Real, Real)) -> (Real, Real) {
    (c * rc - s * rs, s * rc + c * rs)
}

/// A phasor back on the unit circle, by one step of Newton's method: no root, no division.
fn renormalised((c, s): (Real, Real)) -> (Real, Real) {
    let k = 1.5 - 0.5 * (c * c + s * s);
    (c * k, s * k)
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

/// One delay line: a window of the shared arena, sized for the largest type (`cap`) with an
/// active length (`len`) set by the type's geometry and the slot written next.
#[derive(Clone, Copy, Debug, Default)]
struct Line {
    start: usize,
    cap: usize,
    len: usize,
    write: usize,
}

impl Line {
    /// Where in the arena the sample written `delay` frames ago sits, `1..=len`, before this
    /// frame's write: every delay is clamped to its line when it is worked out, never here.
    #[inline(always)]
    fn at(&self, delay: usize) -> usize {
        debug_assert!((1..=self.len).contains(&delay) && self.write < self.len);
        let offset = if delay <= self.write {
            self.write - delay
        } else {
            (self.write + self.len).saturating_sub(delay)
        };
        self.start + offset
    }

    /// The slot this frame writes, which until then holds the line's oldest sample, `len` frames
    /// old; the line moves on to the next.
    #[inline(always)]
    fn turn(&mut self) -> usize {
        let slot = self.start + self.write;
        let next = self.write + 1;
        self.write = if next >= self.len { 0 } else { next };
        slot
    }
}

/// Every rate-dependent capacity length, computed once per rate; the active lengths are set by
/// [`Hall::apply_geometry`].
#[derive(Clone, Copy, Debug)]
struct Layout {
    lengths: [usize; NUM_LINES],
    /// The two modulated all-passes' centre delays and their excursion, in frames.
    dd_centre: [Real; 2],
    excursion: Real,
    /// The same of decay diffusion 2 (AP6 and AP8), for a type that modulates it.
    ap_centre: [Real; 2],
    ap_excursion: Real,
    left_taps: [usize; 7],
    right_taps: [usize; 7],
    /// When each of [`ROOM_REFLECTIONS`] arrives after the pre-delay, in frames.
    reflections: [[usize; 9]; 2],
}

impl Layout {
    fn for_rate(sample_rate: Real) -> Self {
        let cap_frames =
            |ms: f64| (ms_to_frames(ms * TANK_SCALE_MAX, sample_rate).ceil() as usize).max(2);
        let max_excursion = ms_to_frames(EXCURSION_MS * MOD_SCALE_MAX, sample_rate);
        let mut lengths = [1usize; NUM_LINES];
        lengths[PRE] = ms_to_frames(PRE_DELAY_MAX_MS, sample_rate).ceil() as usize + 1;
        for (line, ms) in [AP1, AP2, AP3, AP4].into_iter().zip(INPUT_DIFFUSER_MS) {
            lengths[line] = cap_frames(ms);
        }
        let modulated = [DD1, DD2, AP6, AP8]
            .into_iter()
            .zip(DECAY_DIFFUSER_1_MS.into_iter().chain(DECAY_DIFFUSER_2_MS));
        for (line, ms) in modulated {
            lengths[line] = (ms_to_frames(ms * TANK_SCALE_MAX, sample_rate) + max_excursion).ceil()
                as usize
                + 2;
        }
        for (line, ms) in [D1, D3].into_iter().zip(TANK_DELAY_1_MS) {
            lengths[line] = cap_frames(ms);
        }
        for (line, ms) in [D2, D4].into_iter().zip(TANK_DELAY_2_MS) {
            lengths[line] = cap_frames(ms);
        }
        for (stage, lines) in lengths[FRONT..]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .enumerate()
        {
            let longest = |side: fn(&FrontStage) -> f64| {
                [SHORT_FRONT.get(stage), LONG_FRONT.get(stage)]
                    .into_iter()
                    .flatten()
                    .map(side)
                    .fold(0.0, f64::max)
            };
            for (cap, ms) in lines.iter_mut().zip([longest(|s| s.0), longest(|s| s.1)]) {
                *cap = (ms_to_frames(ms, sample_rate).ceil() as usize).max(2);
            }
        }
        Self {
            lengths,
            dd_centre: [0.0; 2],
            excursion: 0.0,
            ap_centre: [0.0; 2],
            ap_excursion: 0.0,
            left_taps: [1; 7],
            right_taps: [1; 7],
            reflections: ROOM_REFLECTIONS
                .map(|side| side.map(|(ms, _)| ms_to_frames(ms, sample_rate).round() as usize)),
        }
    }

    fn total(&self) -> usize {
        self.lengths.iter().sum()
    }
}

/// What the lengths and the modulation depths of the tank's lines follow from: one per type.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Geometry {
    /// Every tank line's length against Dattorro's.
    scale: f64,
    /// The same of the four input diffusers.
    input_scale: f64,
    /// The modulation's depth on decay diffusion 1 and on decay diffusion 2, as shares of
    /// [`EXCURSION_MS`]. The Hall's second pair stands still.
    mod_scale: f64,
    ap_mod_scale: f64,
    front: &'static [FrontStage],
}

impl Geometry {
    const HALL: Self = Self {
        scale: 1.0,
        input_scale: 1.0,
        mod_scale: 1.0,
        ap_mod_scale: 0.0,
        front: &[],
    };

    const fn voiced(
        scale: f64,
        input_scale: f64,
        ap_mod_scale: f64,
        front: &'static [FrontStage],
    ) -> Self {
        Self {
            scale,
            input_scale,
            mod_scale: VOICED_MOD_SCALE,
            ap_mod_scale,
            front,
        }
    }
}

/// What one of the four types that are not the Hall puts around the tank ([`Hall::tick_voiced`]).
#[derive(Clone, Copy, Debug)]
struct Voice {
    /// How much of the diffused input goes to the output diffusers at once, before it has been
    /// through the tank: what makes the sound begin when the pre-delay ends and not when the tank
    /// lets the first of it out.
    onset: Real,
    /// The tank's share of the sound.
    tank: Real,
    /// Early reflections, straight from the pre-delay ring to the output, apart from the output
    /// diffusers: they are to be heard one by one.
    reflections: Option<&'static [[Reflection; 9]; 2]>,
}

impl Voice {
    /// A type without reflections, whose tank plays in full.
    const fn onset(onset: Real) -> Self {
        Self {
            onset,
            tank: 1.0,
            reflections: None,
        }
    }
}

/// Acoustic profile of one of the five types: the Dattorro tank's topology constants plus the
/// calibrated RT60 relation and level trim of that type.
#[derive(Clone, Copy, Debug)]
struct AlgorithmProfile {
    geometry: Geometry,
    /// `None` for the Hall, which runs [`Hall::tick`] and whose sound is held bit for bit; the
    /// other four run [`Hall::tick_voiced`].
    voice: Option<Voice>,
    input_diff: [Real; 4],
    decay_diffusion_1: Real,
    decay_diffusion_2: Real,
    bandwidth_hz: f64,
    lfo_hz: f64,
    /// `K` and `loss` in `1 / rt60 ≈ −ln(decay) / (K · scale) + loss`: how fast the tank falls by
    /// its decay, and how fast by what its damping and its interpolation take at mid frequencies
    /// whatever the decay is, 1/s. Both measured on the stage's impulse response, at 48 kHz over
    /// the time slider; the Hall's one figure was taken at its own time.
    rt60_k: f64,
    rt60_loss: f64,
    level: Level,
}

/// A type's measured level: how its pink-noise power at unity output gain follows from the tank's
/// analytic one ([`custom_tank_gain_db`]).
#[derive(Clone, Copy, Debug)]
enum Level {
    /// That much more, dB.
    Trim(Real),
    /// `tank` of it, and `onset` of power that no decay changes: what goes around the tank
    /// ([`Voice`]). Measured over the time slider, on 30 s of pink noise at 48 kHz, against the
    /// Hall; the two numbers hold it within 0.15 dB.
    Around { tank: f64, onset: f64 },
}

impl Level {
    fn wet_path_db(self, decay: Real) -> Real {
        let tank_db = custom_tank_gain_db(decay);
        match self {
            Self::Trim(db) => tank_db + db,
            Self::Around { tank, onset } => {
                let power = tank * 10.0_f64.powf(f64::from(tank_db) / 10.0) + onset;
                (10.0 * power.log10()) as Real
            }
        }
    }
}

const fn algorithm_profile(algorithm: ReverbAlgorithm) -> AlgorithmProfile {
    match algorithm {
        ReverbAlgorithm::Room => AlgorithmProfile {
            geometry: Geometry::voiced(0.42, 0.42, 0.7, &SHORT_FRONT),
            voice: Some(Voice {
                onset: 0.60,
                tank: 0.80,
                reflections: Some(&ROOM_REFLECTIONS),
            }),
            input_diff: [0.70, 0.70, 0.60, 0.60],
            decay_diffusion_1: 0.60,
            decay_diffusion_2: 0.42,
            bandwidth_hz: 10_500.0,
            lfo_hz: VOICED_LFO_HZ,
            rt60_k: 1.319,
            rt60_loss: 0.0186,
            level: Level::Around {
                tank: 0.558,
                onset: 0.413,
            },
        },
        ReverbAlgorithm::Hall => AlgorithmProfile {
            geometry: Geometry::HALL,
            voice: None,
            input_diff: INPUT_DIFFUSER_G,
            decay_diffusion_1: DECAY_DIFFUSION_1,
            decay_diffusion_2: DECAY_DIFFUSION_2,
            bandwidth_hz: BANDWIDTH_HZ,
            lfo_hz: LFO_HZ,
            rt60_k: HALL_RT60_K,
            rt60_loss: 0.0,
            level: Level::Trim(-0.08),
        },
        ReverbAlgorithm::Plate => AlgorithmProfile {
            geometry: Geometry::voiced(0.72, 0.45, 0.7, &SHORT_FRONT),
            voice: Some(Voice::onset(0.80)),
            input_diff: [0.78, 0.78, 0.66, 0.66],
            decay_diffusion_1: 0.75,
            decay_diffusion_2: 0.58,
            bandwidth_hz: 14_500.0,
            lfo_hz: VOICED_LFO_HZ,
            rt60_k: 1.366,
            rt60_loss: 0.0133,
            level: Level::Around {
                tank: 1.042,
                onset: 0.274,
            },
        },
        ReverbAlgorithm::Ambient => AlgorithmProfile {
            geometry: Geometry::voiced(1.00, 1.00, 1.0, &LONG_FRONT),
            voice: Some(Voice::onset(0.45)),
            input_diff: [0.78, 0.78, 0.68, 0.68],
            decay_diffusion_1: 0.74,
            decay_diffusion_2: 0.56,
            bandwidth_hz: 6_500.0,
            lfo_hz: VOICED_LFO_HZ,
            rt60_k: 1.365,
            rt60_loss: 0.0172,
            level: Level::Around {
                tank: 1.067,
                onset: 0.0,
            },
        },
        ReverbAlgorithm::Cathedral => AlgorithmProfile {
            geometry: Geometry::voiced(1.08, 1.08, 0.7, &LONG_FRONT),
            voice: Some(Voice::onset(0.45)),
            input_diff: [0.66, 0.66, 0.56, 0.56],
            decay_diffusion_1: 0.76,
            decay_diffusion_2: 0.60,
            bandwidth_hz: 8_500.0,
            lfo_hz: VOICED_LFO_HZ,
            rt60_k: 1.466,
            rt60_loss: 0.0296,
            level: Level::Around {
                tank: 1.169,
                onset: 0.0,
            },
        },
    }
}

fn custom_decay_for_rt60(rt60_s: f32, profile: &AlgorithmProfile) -> Real {
    let rt60 = f64::from(rt60_s).clamp(0.2, 6.0);
    let k = profile.rt60_k * profile.geometry.scale;
    let raw = (-k / rt60 + k * profile.rt60_loss).exp();
    (raw as Real).clamp(CUSTOM_DECAY_MIN, CUSTOM_DECAY_MAX)
}

/// The tank's power gain on pink noise, dB, for a custom decay: the analytic figure-of-eight
/// power gain, `-10 log10(1 - d²) - 1.935`, which matches the Hall's measured table to 0.05 dB.
fn custom_tank_gain_db(decay: Real) -> Real {
    let d = f64::from(decay.clamp(0.0, 0.95));
    let power = (1.0 - d * d).max(1.0e-6);
    (-10.0 * power.log10() - 1.935) as Real
}

/// Pink-weighted power of the input high-pass and wet low-pass over 20 Hz–20 kHz, dB: the same
/// 48 log-spaced bands the browser's band correction sees, with the analog Butterworth squares
/// the Web Audio nodes approximate. Used to keep the wet's full-band level on its strength curve
/// when a cut slider moves.
fn pink_filter_db(hp_hz: f32, lp_hz: f32) -> Real {
    const BANDS: usize = 48;
    let hp = f64::from(hp_hz.max(10.0));
    let lp = f64::from(lp_hz.max(10.0));
    let bypass_lp = lp_hz >= reverb::LOW_PASS_OFF_HZ;
    let mut sum = 0.0_f64;
    for band in 0..BANDS {
        let t = (band as f64 + 0.5) / BANDS as f64;
        let f = 20.0 * 1000.0_f64.powf(t);
        let rh = (f / hp).powi(4);
        let hp2 = rh / (1.0 + rh);
        let lp2 = if bypass_lp {
            1.0
        } else {
            let rl = (f / lp).powi(4);
            1.0 / (1.0 + rl)
        };
        sum += hp2 * lp2;
    }
    (10.0 * (sum / BANDS as f64).log10()) as Real
}

/// What the cut sliders take from the wet's level against the type's own cuts, dB: the part that
/// is made good in front of the tank, and the part that is behind it.
///
/// The high-pass stands in front. For the four types so does its share: made good behind, a corner
/// moved up would raise what the tank still holds of the sound before it, a swell as long as the
/// tail. The Hall has all of it behind, as it always had.
fn cuts_db(params: ReverbDspParams, profile: &AlgorithmProfile) -> (Real, Real) {
    let defaults = crossfx_core::ReverbConfig::for_algorithm(params.algorithm);
    let own = pink_filter_db(defaults.hp_hz, defaults.lp_hz);
    let both = pink_filter_db(params.hp_hz, params.lp_hz) - own;
    if profile.voice.is_none() {
        return (0.0, both);
    }
    let front = pink_filter_db(params.hp_hz, defaults.lp_hz) - own;
    (front, both - front)
}

fn custom_wet_gain(params: ReverbDspParams, decay: Real, profile: &AlgorithmProfile) -> Real {
    let (_, filter_delta) = cuts_db(params, profile);
    let tank = profile.level.wet_path_db(decay) + filter_delta;
    (db_to_gain(params.wet_db - tank) * DRY_GAIN).clamp(0.0, 4.0)
}

/// The highest corner of [`wet_low_pass`], as a share of the rate: beyond it there is next to
/// nothing left to cut, and the poles close in on the unit circle.
const LOW_PASS_MAX_SHARE: f64 = 0.47;

/// The low-pass of the four types' wet: a second-order Butterworth whose −3 dB point is the corner
/// the slider names, at every rate. [`calc_butterworth_lowpass`] transforms without prewarping,
/// which is the original's and stays so for everything that is built on it, the Hall included, but
/// it puts "14 kHz" at 11.3 kHz on a 48 kHz device and somewhere else on every other one. A corner
/// at the end of the band is a bypass.
fn wet_low_pass(sample_rate: Real, hz: Real) -> BiquadCoeffs {
    let share = f64::from(hz) / f64::from(sample_rate);
    if !(share > 0.0 && share < LOW_PASS_MAX_SHARE) {
        return BiquadCoeffs::UNITY;
    }
    let w = (std::f64::consts::PI * share).tan();
    let w2 = w * w;
    let a0 = 1.0 + std::f64::consts::SQRT_2 * w + w2;
    let gain = (w2 / a0) as Real;
    BiquadCoeffs {
        b0: gain,
        b1: 2.0 * gain,
        b2: gain,
        a1: (2.0 * (w2 - 1.0) / a0) as Real,
        a2: ((1.0 - std::f64::consts::SQRT_2 * w + w2) / a0) as Real,
        on: true,
    }
}

fn coefficients_finite(coeffs: &BiquadCoeffs) -> bool {
    coeffs.b0.is_finite()
        && coeffs.b1.is_finite()
        && coeffs.b2.is_finite()
        && coeffs.a1.is_finite()
        && coeffs.a2.is_finite()
}

/// A Butterworth section that moves from one design to the next by crossfading the old and new
/// filters over a short glide, so dragging a slider never zippers the wet. Mirrors
/// [`crate::smooth::FadingSection`] but uses [`Section::tick_general`] for general biquads.
#[derive(Clone, Copy, Debug)]
struct SmoothSection {
    live: Section,
    previous: Section,
    left: u32,
    length: u32,
    inverse_length: Real,
    pending: Option<BiquadCoeffs>,
}

impl SmoothSection {
    const fn new() -> Self {
        Self {
            live: Section::new(),
            previous: Section::new(),
            left: 0,
            length: 1,
            inverse_length: 1.0,
            pending: None,
        }
    }

    fn design(&self) -> BiquadCoeffs {
        self.pending.unwrap_or(self.live.coeffs)
    }

    fn set_immediate(&mut self, design: BiquadCoeffs) {
        self.pending = None;
        self.left = 0;
        let mut fresh = Section::new();
        fresh.coeffs = design;
        self.live = fresh;
        self.previous = Section::new();
    }

    fn set_design(&mut self, design: BiquadCoeffs, frames: u32) {
        if design == self.design() || !coefficients_finite(&design) {
            return;
        }
        if self.left > 0 {
            self.pending = Some(design);
        } else {
            self.length = frames.max(1);
            self.inverse_length = 1.0 / self.length as Real;
            self.begin(design);
        }
    }

    fn begin(&mut self, design: BiquadCoeffs) {
        self.pending = None;
        if design == self.live.coeffs {
            return;
        }
        if !design.on && !self.live.coeffs.on {
            self.live.coeffs = design;
            return;
        }
        self.previous = self.live;
        self.live = if self.previous.coeffs.on && design.on {
            self.previous.continued_as(design)
        } else {
            let mut fresh = Section::new();
            fresh.coeffs = design;
            fresh
        };
        self.left = self.length;
    }

    fn settle(&mut self) {
        let design = self.design();
        self.pending = None;
        self.left = 0;
        self.live = if self.live.coeffs.on && design.on {
            self.live.continued_as(design)
        } else if design.on {
            let mut fresh = Section::new();
            fresh.coeffs = design;
            fresh
        } else {
            let mut off = self.live;
            off.coeffs = design;
            off
        };
    }

    fn reset(&mut self) {
        self.settle();
        self.live.reset();
        self.previous.reset();
    }

    #[inline(always)]
    fn tick_general(&mut self, channel: usize, x: Real) -> Real {
        if self.left == 0 {
            return if self.live.coeffs.on {
                self.live.tick_general(channel, x)
            } else {
                x
            };
        }
        self.left -= 1;
        let t = (self.length - self.left) as Real * self.inverse_length;
        let new = if self.live.coeffs.on {
            self.live.tick_general(channel, x)
        } else {
            x
        };
        let old = if self.previous.coeffs.on {
            self.previous.tick_general(channel, x)
        } else {
            x
        };
        let y = old + t * (new - old);
        if self.left == 0
            && let Some(design) = self.pending.take()
        {
            self.begin(design);
        }
        y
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

/// The Slowed + Reverb reverb stage: a modulated Dattorro plate (see the module documentation).
/// The legacy default Hall keeps its calibrated path; the other four types and any custom Hall
/// use the same tank with a per-type profile and the custom parameter controls.
pub struct Hall {
    /// Every line, sized for [`MAX_SAMPLE_RATE`]: ~685 kB plus the custom pre-delay ring. Empty
    /// for a stage built without one ([`Hall::absent`]), which never engages.
    arena: Box<[Real]>,
    pre_delay_ring: Box<[Real]>,
    /// How much of the ring this rate runs round in.
    pre_delay_len: usize,
    pre_delay_write: usize,
    /// How much of the ring, from its start, may hold anything but zeros, as `dirty_len` says of
    /// the arena.
    pre_delay_dirty: usize,
    lines: [Line; NUM_LINES],
    layout: Layout,

    tuning: HallTuning,
    sample_rate: Real,
    pre_delay: usize,
    high_pass: Section,
    hp_smooth: SmoothSection,
    low_pass: SmoothSection,
    bandwidth: Real,
    one_minus_bandwidth: Real,
    damping: Real,
    one_minus_damping: Real,
    input_diff: [Real; 4],
    decay_diffusion_1: Real,
    decay_diffusion_2: Real,
    custom_damping: Ramp,
    stereo_width: Ramp,
    /// What makes the high-pass's loss good in front of the tank ([`cuts_db`]); 1 for the Hall.
    makeup: Ramp,
    /// The constant-power norm of the width matrix, and the width it was worked out for.
    width_norm: (Real, Real),
    /// Custom pre-delay taps (frames): the active target, the tap it was moving from while the
    /// crossfade runs, the 0→1 crossfade itself, and the next target asked for mid-fade. Moving a
    /// single read pointer would sweep the delay at several samples per frame and chirp; reading
    /// two fixed taps and crossfading keeps a slider drag clean.
    pre_delay_tap: Real,
    pre_delay_previous: Real,
    pre_delay_mix: Ramp,
    pre_delay_pending: Option<Real>,
    geometry: Geometry,
    /// The configured type's voice; `None` for either Hall.
    voice: Option<Voice>,
    use_custom_pre_delay: bool,

    bandwidth_z: Real,
    damp1_z: Real,
    damp2_z: Real,
    /// The right half's last output, which feeds the left half one frame later.
    right_out: Real,
    /// The LFO: a unit phasor, `(cos, sin)`, turned by `rotation` every frame.
    lfo: (Real, Real),
    rotation: (Real, Real),
    /// The four types' second one, for decay diffusion 2.
    lfo_2: (Real, Real),
    rotation_2: (Real, Real),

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

    /// The last mode asked for ([`Hall::set_mode`]), the mode currently configured, and a
    /// pending switch whose old wet is fading out first.
    requested: ModeReverb,
    applied: ModeReverb,
    pending_switch: Option<ModeReverb>,
    /// True while the configured path is the legacy calibrated Hall (bit-exact with 1.1).
    legacy: bool,
    /// The resolved custom parameters currently configured, if the applied mode is Custom.
    custom_params: Option<ReverbDspParams>,

    glide_frames: u32,
    engage_frames: u32,
    stopped_frames: u32,
    moved_frames: u32,
    decay_glide_frames: u32,
    param_glide_frames: u32,
    switch_fade_frames: u32,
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
        let ring_len = pre_delay_ring_len(MAX_SAMPLE_RATE);
        let mut pre_delay_ring = vec![0.0; ring_len].into_boxed_slice();
        prefault(&mut pre_delay_ring);
        Self::build(sample_rate, tuning, arena, pre_delay_ring)
    }

    /// A stage with no arena, for an engine that never plays the reverb (a per-application route):
    /// it never engages, whatever it is told, and costs no memory.
    #[must_use]
    pub fn absent() -> Self {
        Self::build(
            MIN_SAMPLE_RATE,
            HallTuning::DEFAULT,
            Box::new([]),
            Box::new([]),
        )
    }

    fn build(
        sample_rate: Real,
        tuning: HallTuning,
        arena: Box<[Real]>,
        pre_delay_ring: Box<[Real]>,
    ) -> Self {
        let sample_rate = clamp_rate(sample_rate);
        let mut stage = Self {
            arena,
            pre_delay_ring,
            pre_delay_write: 0,
            pre_delay_len: 0,
            pre_delay_dirty: 0,
            lines: [Line::default(); NUM_LINES],
            layout: Layout::for_rate(sample_rate),
            tuning,
            sample_rate,
            pre_delay: 1,
            high_pass: Section::new(),
            hp_smooth: SmoothSection::new(),
            low_pass: SmoothSection::new(),
            bandwidth: 0.0,
            one_minus_bandwidth: 1.0,
            damping: 0.0,
            one_minus_damping: 1.0,
            input_diff: INPUT_DIFFUSER_G,
            decay_diffusion_1: DECAY_DIFFUSION_1,
            decay_diffusion_2: DECAY_DIFFUSION_2,
            custom_damping: Ramp::new(0.0),
            stereo_width: Ramp::new(1.0),
            makeup: Ramp::new(1.0),
            width_norm: (1.0, 1.0),
            pre_delay_tap: 0.0,
            pre_delay_previous: 0.0,
            pre_delay_mix: Ramp::new(1.0),
            pre_delay_pending: None,
            geometry: Geometry::HALL,
            voice: None,
            use_custom_pre_delay: false,
            bandwidth_z: 0.0,
            damp1_z: 0.0,
            damp2_z: 0.0,
            right_out: 0.0,
            lfo: (1.0, 0.0),
            rotation: (1.0, 0.0),
            lfo_2: (1.0, 0.0),
            rotation_2: (1.0, 0.0),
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
            requested: ModeReverb::Off,
            applied: ModeReverb::Off,
            pending_switch: None,
            legacy: false,
            custom_params: None,
            glide_frames: 1,
            engage_frames: 1,
            stopped_frames: 1,
            moved_frames: 1,
            decay_glide_frames: 1,
            param_glide_frames: 1,
            switch_fade_frames: 1,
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
        if matches!(self.applied, ModeReverb::Custom(_))
            && self.phase == Phase::Engaged
            && let Some(params) = self.custom_params
        {
            let profile = algorithm_profile(params.algorithm);
            self.apply_geometry(profile.geometry);
            self.apply_profile_and_filters(params, true);
            self.decay_target = custom_decay_for_rt60(params.rt60_s, &profile);
            self.wet_target = custom_wet_gain(params, self.decay_target, &profile);
            self.decay = self.decay_target;
            self.decay_frames_left = 0;
            self.clear_pending = true;
        }
    }

    /// Re-slice the arena and redesign everything rate-dependent. Restores the legacy Hall
    /// constants; a custom type active across a rate change is re-applied by
    /// [`Hall::set_sample_rate`].
    fn design(&mut self) {
        let fs = self.sample_rate;
        self.glide_frames = glide_frames(fs);
        self.engage_frames = frames_for(ENGAGE_SECONDS, fs);
        self.stopped_frames = frames_for(STOPPED_SECONDS, fs);
        self.moved_frames = frames_for(MOVED_SECONDS, fs);
        self.decay_glide_frames = frames_for(DECAY_GLIDE_SECONDS, fs);
        self.param_glide_frames = frames_for(PARAM_GLIDE_SECONDS, fs);
        self.switch_fade_frames = frames_for(SWITCH_FADE_SECONDS, fs);
        self.gate_frames = u64::from(frames_for(TAIL_GATE_SECONDS, fs));

        self.high_pass.coeffs = calc_butterworth_highpass(fs, self.tuning.hp_hz);
        self.bandwidth = one_pole(BANDWIDTH_HZ, fs);
        self.one_minus_bandwidth = 1.0 - self.bandwidth;
        self.damping = one_pole(f64::from(self.tuning.damp_hz), fs);
        self.one_minus_damping = 1.0 - self.damping;
        self.custom_damping = Ramp::new(self.damping);
        self.input_diff = INPUT_DIFFUSER_G;
        self.decay_diffusion_1 = DECAY_DIFFUSION_1;
        self.decay_diffusion_2 = DECAY_DIFFUSION_2;
        self.stereo_width = Ramp::new(1.0);
        self.use_custom_pre_delay = false;
        self.rotation = rotation_for(LFO_HZ, fs);

        if !self.has_arena() {
            return;
        }
        self.layout = Layout::for_rate(fs);
        self.pre_delay_len = pre_delay_ring_len(fs).min(self.pre_delay_ring.len());
        self.pre_delay_write = 0;
        debug_assert!(self.layout.total() <= self.arena.len());
        let mut start = 0;
        for (line, cap) in self.lines.iter_mut().zip(self.layout.lengths) {
            *line = Line {
                start,
                cap,
                len: cap,
                write: 0,
            };
            start += cap;
        }
        self.voice = None;
        self.apply_geometry(Geometry::HALL);
        let pre = ms_to_frames(f64::from(self.tuning.pre_ms), fs).round() as usize;
        self.pre_delay = pre.clamp(1, self.lines[PRE].len);
    }

    /// Set the active length of every line from the type's geometry, within the pre-allocated
    /// capacities.
    fn apply_geometry(&mut self, geometry: Geometry) {
        let fs = self.sample_rate;
        let scale = geometry.scale;
        let frames = |ms: f64| (ms_to_frames(ms * scale, fs).round() as usize).max(1);
        let excursion = ms_to_frames(EXCURSION_MS * geometry.mod_scale, fs);
        let ap_excursion = ms_to_frames(EXCURSION_MS * geometry.ap_mod_scale, fs);
        let changed = self.geometry != geometry;
        self.geometry = geometry;
        self.lines[PRE].len = self.lines[PRE].cap.max(1);
        for (line, ms) in [AP1, AP2, AP3, AP4].into_iter().zip(INPUT_DIFFUSER_MS) {
            let len = (ms_to_frames(ms * geometry.input_scale, fs).round() as usize).max(1);
            self.lines[line].len = len.clamp(1, self.lines[line].cap);
        }
        for (pair, &(left, right, _)) in self.lines[FRONT..]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(geometry.front)
        {
            for (line, ms) in pair.iter_mut().zip([left, right]) {
                line.len = (ms_to_frames(ms, fs).round() as usize).clamp(1, line.cap);
            }
        }
        for (half, (line, ms)) in [DD1, DD2].into_iter().zip(DECAY_DIFFUSER_1_MS).enumerate() {
            let centre = ms_to_frames(ms * scale, fs);
            self.layout.dd_centre[half] = centre as Real;
            self.lines[line].len =
                ((centre + excursion).ceil() as usize + 2).clamp(2, self.lines[line].cap);
        }
        for (line, ms) in [D1, D3].into_iter().zip(TANK_DELAY_1_MS) {
            self.lines[line].len = frames(ms).clamp(1, self.lines[line].cap);
        }
        for (half, (line, ms)) in [AP6, AP8].into_iter().zip(DECAY_DIFFUSER_2_MS).enumerate() {
            let centre = ms_to_frames(ms * scale, fs);
            self.layout.ap_centre[half] = centre as Real;
            let len = if geometry.ap_mod_scale > 0.0 {
                (centre + ap_excursion).ceil() as usize + 2
            } else {
                frames(ms)
            };
            self.lines[line].len = len.clamp(1, self.lines[line].cap);
        }
        for (line, ms) in [D2, D4].into_iter().zip(TANK_DELAY_2_MS) {
            self.lines[line].len = frames(ms).clamp(1, self.lines[line].cap);
        }
        self.layout.excursion = excursion as Real;
        self.layout.ap_excursion = ap_excursion as Real;
        for (slot, &(line, samples, _)) in self.layout.left_taps.iter_mut().zip(&LEFT_TAPS) {
            *slot = (dattorro_to_frames(samples * scale, fs).round() as usize)
                .clamp(1, self.lines[line].len.max(1));
        }
        for (slot, &(line, samples, _)) in self.layout.right_taps.iter_mut().zip(&RIGHT_TAPS) {
            *slot = (dattorro_to_frames(samples * scale, fs).round() as usize)
                .clamp(1, self.lines[line].len.max(1));
        }
        if changed {
            for line in &mut self.lines {
                line.write = 0;
            }
            self.clear_pending = true;
        }
    }

    /// Restore the legacy calibrated Hall constants and geometry (tuning's pre-delay, high-pass and
    /// damping; the original diffusers, diffusion, bandwidth and LFO).
    fn apply_legacy_preset(&mut self) {
        let fs = self.sample_rate;
        self.use_custom_pre_delay = false;
        self.voice = None;
        self.apply_geometry(Geometry::HALL);
        self.high_pass.coeffs = calc_butterworth_highpass(fs, self.tuning.hp_hz);
        self.bandwidth = one_pole(BANDWIDTH_HZ, fs);
        self.one_minus_bandwidth = 1.0 - self.bandwidth;
        self.damping = one_pole(f64::from(self.tuning.damp_hz), fs);
        self.one_minus_damping = 1.0 - self.damping;
        self.custom_damping = Ramp::new(self.damping);
        self.input_diff = INPUT_DIFFUSER_G;
        self.decay_diffusion_1 = DECAY_DIFFUSION_1;
        self.decay_diffusion_2 = DECAY_DIFFUSION_2;
        self.rotation = rotation_for(LFO_HZ, fs);
        let pre = ms_to_frames(f64::from(self.tuning.pre_ms), fs).round() as usize;
        self.pre_delay = pre.clamp(1, self.lines[PRE].len);
        self.stereo_width = Ramp::new(1.0);
        self.pre_delay_previous = self.pre_delay_tap;
        self.pre_delay_mix = Ramp::new(1.0);
        self.pre_delay_pending = None;
    }

    /// Apply a custom type's profile constants and filters. `immediate` lands every design and
    /// ramp at once (an engagement from silence); otherwise a slider drag crossfades and glides.
    fn apply_profile_and_filters(&mut self, params: ReverbDspParams, immediate: bool) {
        let fs = self.sample_rate;
        let profile = algorithm_profile(params.algorithm);
        self.voice = profile.voice;
        self.bandwidth = one_pole(profile.bandwidth_hz, fs);
        self.one_minus_bandwidth = 1.0 - self.bandwidth;
        self.input_diff = profile.input_diff;
        self.decay_diffusion_1 = profile.decay_diffusion_1;
        self.decay_diffusion_2 = profile.decay_diffusion_2;
        self.rotation = rotation_for(profile.lfo_hz, fs);
        self.rotation_2 = rotation_for(VOICED_LFO_2_HZ, fs);
        let hp = calc_butterworth_highpass(fs, params.hp_hz);
        let lp = if params.lp_hz >= reverb::LOW_PASS_OFF_HZ {
            BiquadCoeffs::UNITY
        } else if params.algorithm == ReverbAlgorithm::Hall {
            calc_butterworth_lowpass(fs, params.lp_hz)
        } else {
            wet_low_pass(fs, params.lp_hz)
        };
        let damp_pole = one_pole(f64::from(params.damping_hz), fs);
        let makeup = db_to_gain(-cuts_db(params, &profile).0);
        let cap = self.pre_delay_len.max(2);
        let mut pre_frames =
            ms_to_frames(f64::from(params.pre_delay_ms), fs).clamp(0.0, (cap - 2) as f64) as Real;
        if profile.voice.is_some() {
            // A whole number of frames: the interpolation of a fractional one is a low-pass, up to
            // 3 dB at 16 kHz where the rate does not divide the slider's milliseconds (44.1 kHz).
            // A slider's move is a crossfade of two taps, so nothing needs the fraction. The
            // Hall keeps it.
            pre_frames = pre_frames.round();
        }
        if immediate {
            self.hp_smooth.set_immediate(hp);
            self.low_pass.set_immediate(lp);
            self.custom_damping = Ramp::new(damp_pole);
            self.damping = damp_pole;
            self.one_minus_damping = 1.0 - damp_pole;
            self.settle_pre_delay(pre_frames);
            self.stereo_width = Ramp::new(params.stereo_width);
            self.makeup = Ramp::new(makeup);
        } else {
            self.hp_smooth.set_design(hp, self.param_glide_frames);
            self.low_pass.set_design(lp, self.param_glide_frames);
            self.custom_damping
                .glide_to(damp_pole, self.param_glide_frames);
            self.set_pre_delay_target(pre_frames);
            self.stereo_width
                .glide_to(params.stereo_width, self.param_glide_frames);
            self.makeup.glide_to(makeup, self.param_glide_frames);
        }
        self.use_custom_pre_delay = true;
    }

    /// Land the custom pre-delay on `tap` frames at once (engagement from silence, settle).
    fn settle_pre_delay(&mut self, tap: Real) {
        self.pre_delay_tap = tap;
        self.pre_delay_previous = tap;
        self.pre_delay_mix = Ramp::new(1.0);
        self.pre_delay_pending = None;
    }

    /// Ask for a new custom pre-delay tap while sounding: crossfade from the active tap over
    /// `param_glide_frames`. A target arriving mid-crossfade is applied after the one running.
    fn set_pre_delay_target(&mut self, tap: Real) {
        if self.pre_delay_mix.is_gliding() {
            if tap == self.pre_delay_tap {
                self.pre_delay_pending = None;
            } else {
                self.pre_delay_pending = Some(tap);
            }
        } else if tap != self.pre_delay_tap {
            self.begin_pre_delay_crossfade(tap);
        }
    }

    fn begin_pre_delay_crossfade(&mut self, tap: Real) {
        self.pre_delay_previous = self.pre_delay_tap;
        self.pre_delay_tap = tap;
        self.pre_delay_mix = Ramp::new(0.0);
        self.pre_delay_mix.glide_to(1.0, self.param_glide_frames);
        if !self.pre_delay_mix.is_gliding() {
            self.pre_delay_mix.settle();
        }
    }

    /// What went into the custom pre-delay ring `back` frames before the newest, `back` under its
    /// length.
    #[inline(always)]
    fn pre_delay_at(&self, back: usize) -> Real {
        // The newest sits just behind the write index.
        let back = back + 1;
        let index = if back <= self.pre_delay_write {
            self.pre_delay_write - back
        } else {
            (self.pre_delay_write + self.pre_delay_len).saturating_sub(back)
        };
        self.pre_delay_ring.get(index).copied().unwrap_or(0.0)
    }

    /// Read the custom pre-delay ring at a fractional delay in frames (`0` is the sample written
    /// this frame; the call runs just after that write and the write index has advanced past it).
    #[inline(always)]
    fn read_pre_delay(&self, delay: Real) -> Real {
        let cap = self.pre_delay_len;
        let delay = if delay.is_finite() {
            delay.clamp(0.0, (cap.saturating_sub(2)) as Real)
        } else {
            0.0
        };
        let whole = delay as usize;
        let fraction = delay - whole as Real;
        let a = self.pre_delay_at(whole);
        let b = self.pre_delay_at(whole + 1);
        a + (b - a) * fraction
    }

    /// Engage, disengage, change the type or move a slider: what a snapshot's
    /// [`crossfx_core::messages::DspParams::mode_reverb`] says. Repeating the current value
    /// changes nothing. Safe on the audio thread: no allocation, a handful of `powf`s.
    pub fn set_mode(&mut self, mode: ModeReverb) {
        let mode = mode.sanitised();
        if !self.has_arena() || mode == self.requested {
            return;
        }
        match mode {
            ModeReverb::Off => {
                self.requested = ModeReverb::Off;
                self.pending_switch = None;
                self.strength = None;
                if self.phase == Phase::Engaged {
                    self.disengage();
                } else if self.phase == Phase::Idle {
                    self.applied = ModeReverb::Off;
                }
                return;
            }
            ModeReverb::Hall { strength } => self.strength = Some(reverb::clamp_strength(strength)),
            ModeReverb::Custom(params) => self.strength = Some(params.strength),
        }
        self.requested = mode;
        if self.phase == Phase::Idle {
            self.switch_now(mode);
            return;
        }
        if self.pending_switch.is_some() {
            // The old wet is already fading out; the newest target starts after it.
            self.pending_switch = Some(mode);
            return;
        }
        match mode {
            ModeReverb::Off => unreachable!("handled above"),
            ModeReverb::Hall { strength } => {
                if self.legacy && matches!(self.applied, ModeReverb::Hall { .. }) {
                    self.applied = mode;
                    self.engage_legacy_strength(strength);
                } else {
                    self.start_switch(mode);
                }
            }
            ModeReverb::Custom(params) => {
                if !self.legacy
                    && matches!(self.applied, ModeReverb::Custom(_))
                    && self
                        .custom_params
                        .is_some_and(|old| old.algorithm == params.algorithm)
                {
                    self.applied = mode;
                    self.update_custom(params);
                } else {
                    self.start_switch(mode);
                }
            }
        }
    }

    /// Apply a target mode at once, when the wet is silent: from idle or after a switch fade.
    fn switch_now(&mut self, target: ModeReverb) {
        self.pending_switch = None;
        match target.sanitised() {
            ModeReverb::Off => {
                self.strength = None;
                self.disengage();
                if self.phase == Phase::Idle {
                    self.applied = ModeReverb::Off;
                }
            }
            ModeReverb::Hall { strength } => self.apply_legacy_mode(strength),
            ModeReverb::Custom(params) => self.apply_custom_mode(params),
        }
    }

    /// Change type (or legacy/custom path) while a tail sounds: fade the old wet to zero, then
    /// start the new type on an empty tank — no click.
    fn start_switch(&mut self, target: ModeReverb) {
        if self.phase == Phase::Idle
            || (self.gains.wet.value().abs() < 1.0e-7 && !self.gains.wet.is_gliding())
        {
            self.switch_now(target);
            return;
        }
        self.pending_switch = Some(target);
        self.ending = false;
        self.phase = Phase::Engaged;
        self.fade_wet_to_zero(self.switch_fade_frames);
        self.gains.feed.glide_to(0.0, self.glide_frames);
        self.gains.dry.glide_to(DRY_GAIN, self.glide_frames);
    }

    fn apply_legacy_mode(&mut self, strength: u8) {
        let strength = reverb::clamp_strength(strength);
        self.pending_switch = None;
        self.applied = ModeReverb::Hall { strength };
        self.legacy = true;
        self.custom_params = None;
        self.strength = Some(strength);
        self.parked = false;
        self.apply_legacy_preset();
        let decay = self.tuning.decay(strength);
        self.decay_target = decay;
        self.wet_target = wet_gain_for(self.tuning.wet_db(strength), decay);
        self.start_from_rest();
        self.gains.dry.glide_to(DRY_GAIN, self.glide_frames);
        self.phase = Phase::Engaged;
    }

    fn apply_custom_mode(&mut self, params: ReverbDspParams) {
        let params = params.sanitised();
        let profile = algorithm_profile(params.algorithm);
        self.pending_switch = None;
        self.applied = ModeReverb::Custom(params);
        self.legacy = false;
        self.custom_params = Some(params);
        self.strength = Some(params.strength);
        self.parked = false;
        self.apply_geometry(profile.geometry);
        self.apply_profile_and_filters(params, true);
        let decay = custom_decay_for_rt60(params.rt60_s, &profile);
        self.decay_target = decay;
        self.wet_target = custom_wet_gain(params, decay, &profile);
        self.start_from_rest();
        self.gains.dry.glide_to(DRY_GAIN, self.glide_frames);
        self.phase = Phase::Engaged;
    }

    /// Same custom type, new slider values or strength: glide every parameter without a restart.
    fn update_custom(&mut self, params: ReverbDspParams) {
        let params = params.sanitised();
        let profile = algorithm_profile(params.algorithm);
        self.custom_params = Some(params);
        self.strength = Some(params.strength);
        self.apply_profile_and_filters(params, false);
        let decay = custom_decay_for_rt60(params.rt60_s, &profile);
        let wet_target = custom_wet_gain(params, decay, &profile);
        self.wet_target = wet_target;
        let frames = self.glide_frames;
        match self.phase {
            Phase::Idle => self.apply_custom_mode(params),
            Phase::Engaged | Phase::Ringing(_) if self.ending => {
                self.decay_target = decay;
                self.decay_frames_left = 0;
                if self.phase != Phase::Engaged {
                    self.fade_wet_out(self.moved_frames);
                }
                self.gains.dry.glide_to(DRY_GAIN, frames);
                self.phase = Phase::Engaged;
            }
            Phase::Engaged | Phase::Ringing(_) => {
                self.glide_decay_to(decay);
                self.gains.wet.glide_to(self.wet_target, frames);
                self.gains.feed.glide_to(1.0, frames);
                self.gains.dry.glide_to(DRY_GAIN, frames);
                self.ending = false;
                self.parked = false;
                self.phase = Phase::Engaged;
            }
        }
    }

    /// Existing legacy Hall at a new strength while engaged or ringing: glides decay, wet and dry.
    fn engage_legacy_strength(&mut self, strength: u8) {
        self.strength = Some(strength);
        let decay = self.tuning.decay(strength);
        self.wet_target = wet_gain_for(self.tuning.wet_db(strength), decay);
        let frames = self.glide_frames;
        match self.phase {
            Phase::Idle => {
                self.apply_legacy_mode(strength);
                return;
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
        // Every type's tail after turning the mode off fades smoothly within 0.3 s, the same cap
        // as a pause; only the dry sound continues.
        self.fade_wet_to_zero(self.stopped_frames);
        let ring = self.stopped_frames.max(frames);
        self.phase = Phase::Ringing(u64::from(ring));
        if self.parked {
            // A stopped tank has nothing to ring out.
            self.parked = false;
            self.phase = Phase::Ringing(u64::from(frames));
        }
    }

    /// Fade the wet gain to zero from where it is over at most `frames`, keeping a shorter fade
    /// that is already heading to zero.
    fn fade_wet_to_zero(&mut self, frames: u32) {
        let frames = frames.max(1);
        if self.gains.wet.target() == 0.0 && self.gains.wet.frames_left() <= frames {
            return;
        }
        let current = self.gains.wet.value();
        self.gains.wet = Ramp::new(current);
        self.gains.wet.glide_to(0.0, frames);
    }

    /// Engaged on an empty tank, whatever it held: the wet and the feed fade in from nothing.
    fn start_from_rest(&mut self) {
        self.ending = false;
        self.clear_pending = true;
        self.decay = self.decay_target;
        self.decay_frames_left = 0;
        self.settle_pre_delay(self.pre_delay_tap);
        self.custom_damping.settle();
        self.stereo_width.settle();
        self.makeup.settle();
        self.hp_smooth.settle();
        self.low_pass.settle();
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
        self.fade_wet_to_zero(frames);
    }

    /// The lane stood still and starts again with a sound: what the tank holds stopped ringing in
    /// the middle, a while ago. Engaged, the stage starts from rest; ringing out, it goes idle.
    pub fn drop_tail(&mut self) {
        match self.phase {
            Phase::Idle => {}
            Phase::Engaged => {
                self.parked = false;
                self.start_waiting_switch_or_rest();
            }
            Phase::Ringing(_) => self.go_idle(),
        }
    }

    /// From rest on an empty tank, as the type asked for: a change of type that waited for the
    /// old wet to fade has nothing left to wait for. Raising the old type's wet instead would
    /// keep it from ever reaching the zero [`Hall::end_block`] waits for.
    fn start_waiting_switch_or_rest(&mut self) {
        match self.pending_switch.take() {
            Some(target) => self.switch_now(target),
            None => self.start_from_rest(),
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
        if self.ending || self.pending_switch.is_some() {
            self.start_waiting_switch_or_rest();
        }
        self.gains.settle();
        self.decay = self.decay_target;
        self.decay_frames_left = 0;
        let pending = self.pre_delay_pending.take().unwrap_or(self.pre_delay_tap);
        self.settle_pre_delay(pending);
        self.custom_damping.settle();
        self.stereo_width.settle();
        self.makeup.settle();
        self.hp_smooth.settle();
        self.low_pass.settle();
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
        self.pre_delay_write = 0;
        self.high_pass.reset();
        self.hp_smooth.reset();
        self.low_pass.reset();
        self.bandwidth_z = 0.0;
        self.damp1_z = 0.0;
        self.damp2_z = 0.0;
        self.right_out = 0.0;
        self.lfo = (1.0, 0.0);
        self.lfo_2 = (1.0, 0.0);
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
        let dirty = self.pre_delay_dirty.min(self.pre_delay_ring.len());
        if let Some(ring) = self.pre_delay_ring.get_mut(..dirty) {
            ring.fill(0.0);
        }
        self.pre_delay_dirty = 0;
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
        self.applied = ModeReverb::Off;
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
        let slot = self.lines[line].at(delay);
        self.arena.get(slot).copied().unwrap_or(0.0)
    }

    /// The line's content `delay` frames ago, `delay` fractional and at least one, by linear
    /// interpolation.
    #[inline(always)]
    fn read_fractional(&self, line: usize, delay: Real) -> Real {
        let whole = delay as usize;
        let fraction = delay - whole as Real;
        let a = self.read(line, whole);
        let b = self.read(line, whole + 1);
        a + (b - a) * fraction
    }

    #[inline(always)]
    fn write(&mut self, line: usize, value: Real) {
        let slot = self.lines[line].turn();
        if let Some(slot) = self.arena.get_mut(slot) {
            *slot = value;
        }
    }

    /// `y = d + g·(x − g·d)`, the input and output diffusers' and decay diffusion 2's lattice.
    #[inline(always)]
    fn allpass(&mut self, line: usize, x: Real, g: Real) -> Real {
        let slot = self.lines[line].turn();
        let Some(slot) = self.arena.get_mut(slot) else {
            return x;
        };
        let delayed = *slot;
        let fed = x - g * delayed;
        *slot = fed;
        delayed + g * fed
    }

    /// Decay diffusion 1: the lattice with its signs flipped, read at a modulated delay.
    #[inline(always)]
    fn modulated_allpass(&mut self, line: usize, x: Real, delay: Real) -> Real {
        let delayed = self.read_fractional(line, delay);
        let g = self.decay_diffusion_1;
        let fed = x + g * delayed;
        self.write(line, fed);
        delayed - g * fed
    }

    /// Decay diffusion 2 of the four types: [`Hall::allpass`] read at a modulated delay.
    #[inline(always)]
    fn modulated_allpass_2(&mut self, line: usize, x: Real, delay: Real) -> Real {
        let delayed = self.read_fractional(line, delay);
        let g = self.decay_diffusion_2;
        let fed = x - g * delayed;
        self.write(line, fed);
        delayed + g * fed
    }

    /// A plain delay: what went in `len` frames ago.
    #[inline(always)]
    fn delay(&mut self, line: usize, x: Real) -> Real {
        let slot = self.lines[line].turn();
        let Some(slot) = self.arena.get_mut(slot) else {
            return x;
        };
        std::mem::replace(slot, x)
    }

    /// The sum of Dattorro's output taps for either side, read before the frame writes anything.
    #[inline(always)]
    fn output_taps(&self) -> (Real, Real) {
        let mut left = 0.0;
        for (&(line, _, sign), &delay) in LEFT_TAPS.iter().zip(&self.layout.left_taps) {
            left += sign * self.read(line, delay);
        }
        let mut right = 0.0;
        for (&(line, _, sign), &delay) in RIGHT_TAPS.iter().zip(&self.layout.right_taps) {
            right += sign * self.read(line, delay);
        }
        (left, right)
    }

    /// The input's one-pole band limit.
    #[inline(always)]
    fn band_limited(&mut self, input: Real) -> Real {
        let banded = input * self.one_minus_bandwidth + self.bandwidth * self.bandwidth_z;
        self.bandwidth_z = banded;
        banded
    }

    /// Put a frame into the custom pre-delay ring, once a crossfade that waited has begun.
    #[inline(always)]
    fn write_pre_delay(&mut self, banded: Real) {
        if !self.pre_delay_mix.is_gliding()
            && let Some(tap) = self.pre_delay_pending.take()
        {
            self.begin_pre_delay_crossfade(tap);
        }
        let write = self.pre_delay_write;
        if let Some(slot) = self.pre_delay_ring.get_mut(write) {
            *slot = banded;
        }
        let next = write + 1;
        self.pre_delay_write = if next >= self.pre_delay_len { 0 } else { next };
    }

    /// The four input diffusers.
    #[inline(always)]
    fn diffused(&mut self, x: Real) -> Real {
        let mut x = self.allpass(AP1, x, self.input_diff[0]);
        x = self.allpass(AP2, x, self.input_diff[1]);
        x = self.allpass(AP3, x, self.input_diff[2]);
        self.allpass(AP4, x, self.input_diff[3])
    }

    /// One frame of the Hall's tank for a mono input already high-passed and biased; returns the
    /// wet pair at unity gain. The four other types run [`Hall::tick_voiced`].
    #[inline]
    fn tick(&mut self, input: Real, decay: Real) -> (Real, Real) {
        let (left, right) = self.output_taps();
        let banded = self.band_limited(input);
        let pre = if self.use_custom_pre_delay {
            self.write_pre_delay(banded);
            let current = self.read_pre_delay(self.pre_delay_tap);
            if self.pre_delay_mix.is_gliding() {
                let t = self.pre_delay_mix.advance();
                let previous = self.read_pre_delay(self.pre_delay_previous);
                previous + (current - previous) * t
            } else {
                current
            }
        } else {
            let out = self.read(PRE, self.pre_delay);
            self.write(PRE, banded);
            out
        };

        let diffused = self.diffused(pre);

        // The LFO, one turn of the phasor: sine for the left half, cosine for the right.
        let (c, s) = self.lfo;
        self.lfo = turned(self.lfo, self.rotation);
        let excursion = self.layout.excursion;

        // Left half, fed by the right half's last output.
        let mut a = diffused + decay * self.right_out;
        a = self.modulated_allpass(DD1, a, self.layout.dd_centre[0] + excursion * s);
        a = self.delay(D1, a);
        a = a * self.one_minus_damping + self.damping * self.damp1_z;
        self.damp1_z = a;
        a = self.allpass(AP6, a * decay, self.decay_diffusion_2);
        let left_out = self.delay(D2, a);

        // Right half, fed by the left half's.
        let mut b = diffused + decay * left_out;
        b = self.modulated_allpass(DD2, b, self.layout.dd_centre[1] + excursion * c);
        b = self.delay(D3, b);
        b = b * self.one_minus_damping + self.damping * self.damp2_z;
        self.damp2_z = b;
        b = self.allpass(AP8, b * decay, self.decay_diffusion_2);
        self.right_out = self.delay(D4, b);

        (left * OUTPUT_SCALE, right * OUTPUT_SCALE)
    }

    /// The early reflections of what went into the pre-delay ring `tap` frames ago, a pair.
    #[inline(always)]
    fn reflections(&self, tap: usize, voice: Voice) -> (Real, Real) {
        let Some(table) = voice.reflections else {
            return (0.0, 0.0);
        };
        let [left_gains, right_gains] = table;
        let [left_after, right_after] = &self.layout.reflections;
        let (mut left, mut right) = (0.0, 0.0);
        for n in 0..left_gains.len() {
            left += left_gains[n].1 * self.pre_delay_at(tap + left_after[n]);
            right += right_gains[n].1 * self.pre_delay_at(tap + right_after[n]);
        }
        (left, right)
    }

    /// One frame of a type other than the Hall: the same tank with all four of its all-passes
    /// modulated, and each side's sum of taps, single arrivals at first, blurred by the output
    /// diffusers, which the diffused input reaches at once as well.
    #[inline]
    fn tick_voiced(&mut self, input: Real, decay: Real, voice: Voice) -> (Real, Real) {
        let (left, right) = self.output_taps();
        let banded = self.band_limited(input);
        self.write_pre_delay(banded);
        let tap = self.pre_delay_tap as usize;
        let mut pre = self.pre_delay_at(tap);
        let mut early = self.reflections(tap, voice);
        if self.pre_delay_mix.is_gliding() {
            // The reflections move with the pre-delay, by the same crossfade of two fixed taps.
            let t = self.pre_delay_mix.advance();
            let tap = self.pre_delay_previous as usize;
            let previous = self.pre_delay_at(tap);
            pre = previous + (pre - previous) * t;
            let previous = self.reflections(tap, voice);
            early.0 = previous.0 + (early.0 - previous.0) * t;
            early.1 = previous.1 + (early.1 - previous.1) * t;
        }
        let diffused = self.diffused(pre);

        let (c, s) = self.lfo;
        self.lfo = turned(self.lfo, self.rotation);
        let (c2, s2) = self.lfo_2;
        self.lfo_2 = turned(self.lfo_2, self.rotation_2);
        let Layout {
            dd_centre,
            excursion,
            ap_centre,
            ap_excursion,
            ..
        } = self.layout;

        // Left half, fed by the right half's last output.
        let mut a = diffused + decay * self.right_out;
        a = self.modulated_allpass(DD1, a, dd_centre[0] + excursion * s);
        a = self.delay(D1, a);
        a = a * self.one_minus_damping + self.damping * self.damp1_z;
        self.damp1_z = a;
        a = self.modulated_allpass_2(AP6, a * decay, ap_centre[0] + ap_excursion * s2);
        let left_out = self.delay(D2, a);

        // Right half, fed by the left half's.
        let mut b = diffused + decay * left_out;
        b = self.modulated_allpass(DD2, b, dd_centre[1] + excursion * c);
        b = self.delay(D3, b);
        b = b * self.one_minus_damping + self.damping * self.damp2_z;
        self.damp2_z = b;
        b = self.modulated_allpass_2(AP8, b * decay, ap_centre[1] + ap_excursion * c2);
        self.right_out = self.delay(D4, b);

        let onset = diffused * voice.onset;
        let tank = OUTPUT_SCALE * voice.tank;
        let mut left = left * tank + onset;
        let mut right = right * tank + onset;
        for (stage, &(_, _, g)) in self.geometry.front.iter().enumerate() {
            left = self.allpass(FRONT + 2 * stage, left, g);
            right = self.allpass(FRONT + 2 * stage + 1, right, g);
        }
        (left + early.0, right + early.1)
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
        self.lfo = renormalised(self.lfo);
        self.lfo_2 = renormalised(self.lfo_2);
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
        if self.use_custom_pre_delay {
            self.pre_delay_dirty = self.pre_delay_dirty.max(self.pre_delay_len);
        }
        let previous = self.decay;
        self.begin_block(frames);
        // The Hall takes a gliding decay in one step per block, the four types across the block:
        // from their longest tail to their shortest a block's step is large enough to be heard.
        let (mut decay, decay_step, bias) = match self.voice {
            Some(_) => {
                let step = (self.decay - previous) / frames.max(1) as Real;
                (previous, step, VOICED_BIAS)
            }
            None => (self.decay, 0.0, DENORM_BIAS),
        };
        let mut wet_peak: Real = 0.0;

        if self.legacy {
            let gliding = self.gains.is_gliding();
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
        } else if channels == 1 {
            for sample in buffer.iter_mut() {
                if self.gains.is_gliding() {
                    self.gains.advance();
                }
                if self.stereo_width.is_gliding() {
                    self.stereo_width.advance();
                }
                self.damping = self.custom_damping.advance();
                self.one_minus_damping = 1.0 - self.damping;
                let dry = *sample;
                let fed = self
                    .hp_smooth
                    .tick_general(0, dry * self.gains.feed.value())
                    * self.makeup.advance()
                    + bias;
                decay += decay_step;
                let (l, r) = if let Some(voice) = self.voice {
                    self.tick_voiced(fed, decay, voice)
                } else {
                    self.tick(fed, decay)
                };
                let wl = self.low_pass.tick_general(0, l);
                let wr = self.low_pass.tick_general(1, r);
                // Mono folds both decorrelated wet sides; applying the stereo-width matrix
                // first would rescale the folded sum by width (about +3 dB at width 0 and
                // −4 dB at width 2) instead of keeping the configured wet_db level.
                let wet = (wl + wr) * MONO_FOLD * self.gains.wet.value();
                wet_peak = wet_peak.max(wet.abs());
                *sample = dry * self.gains.dry.value() + wet;
            }
        } else {
            for frame in buffer.chunks_exact_mut(channels) {
                if self.gains.is_gliding() {
                    self.gains.advance();
                }
                if self.stereo_width.is_gliding() {
                    self.stereo_width.advance();
                }
                self.damping = self.custom_damping.advance();
                self.one_minus_damping = 1.0 - self.damping;
                let centre_in = centre.and_then(|c| frame.get(c).copied()).unwrap_or(0.0);
                let Some((left, right)) = pair_mut(frame, li, ri) else {
                    continue;
                };
                let mono = (*left + *right) * 0.5 + centre_in * CENTRE_SEND;
                let fed = self
                    .hp_smooth
                    .tick_general(0, mono * self.gains.feed.value())
                    * self.makeup.advance()
                    + bias;
                decay += decay_step;
                let (l, r) = if let Some(voice) = self.voice {
                    self.tick_voiced(fed, decay, voice)
                } else {
                    self.tick(fed, decay)
                };
                let wl = self.low_pass.tick_general(0, l);
                let wr = self.low_pass.tick_general(1, r);
                let w = self.stereo_width.value();
                let (wl, wr) = if (w - 1.0).abs() < 1.0e-5 {
                    (wl, wr)
                } else {
                    if self.width_norm.0 != w {
                        // Only while the slider moves.
                        self.width_norm = (w, (0.5 * (1.0 + w * w)).sqrt().recip());
                    }
                    let norm = self.width_norm.1;
                    let mid = (wl + wr) * 0.5;
                    let side = (wl - wr) * 0.5 * w;
                    ((mid + side) * norm, (mid - side) * norm)
                };
                let wet_gain = self.gains.wet.value();
                let (wet_l, wet_r) = (wl * wet_gain, wr * wet_gain);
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
        if self.pending_switch.is_some()
            && self.gains.wet.value().abs() < 1.0e-9
            && !self.gains.wet.is_gliding()
        {
            let target = self.pending_switch.take().unwrap_or(ModeReverb::Off);
            self.switch_now(target);
            return;
        }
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
    fn a_type_changed_while_the_lane_stood_still_plays_when_it_starts_again() {
        let custom = |algorithm| {
            ModeReverb::Custom(ReverbDspParams {
                algorithm,
                ..ReverbDspParams::default()
            })
            .sanitised()
        };
        let hall_type = ModeReverb::Hall { strength: 60 };
        let types = [
            hall_type,
            custom(ReverbAlgorithm::Cathedral),
            custom(ReverbAlgorithm::Plate),
        ];
        let playing = |mode| {
            let mut hall = Hall::new(48_000.0);
            hall.set_mode(mode);
            for _ in 0..100 {
                hall.process(&mut music(480), 2);
            }
            assert_eq!(hall.applied, mode);
            hall
        };
        for from in types {
            for to in types {
                if from == to {
                    continue;
                }
                // A pause; the type is changed in it; the first block after it drops the tail.
                let mut hall = playing(from);
                hall.set_mode(to);
                hall.drop_tail();
                hall.process(&mut music(480), 2);
                assert_eq!(hall.applied, to);
                assert_eq!(hall.pending_switch, None);
                // From rest: the wet fades in, no step.
                assert!(hall.gains.wet.value() < hall.wet_target);
                for _ in 0..100 {
                    hall.process(&mut music(480), 2);
                }
                assert!((hall.gains.wet.value() - hall.wet_target).abs() < 1e-6);

                // The tail told to end during the change's own fade, then a reset or a settle.
                for settle in [false, true] {
                    let mut hall = playing(from);
                    hall.set_mode(to);
                    hall.end_tail(TailEnd::Moved);
                    if settle {
                        hall.settle();
                    } else {
                        hall.reset();
                    }
                    assert_eq!(hall.applied, to);
                    assert_eq!(hall.pending_switch, None);
                    assert!((hall.gains.wet.value() - hall.wet_target).abs() < 1e-6);
                }
            }
        }
        // Off chosen in the pause wins over the change before it.
        let mut hall = playing(hall_type);
        hall.set_mode(custom(ReverbAlgorithm::Plate));
        hall.set_mode(ModeReverb::Off);
        hall.drop_tail();
        assert!(!hall.is_engaged());
    }

    /// `|H|` of a section at `hz`, dB.
    fn response_db(c: &BiquadCoeffs, sample_rate: Real, hz: Real) -> f64 {
        let w = std::f64::consts::TAU * f64::from(hz) / f64::from(sample_rate);
        let power = |k0: Real, k1: Real, k2: Real| {
            let (k0, k1, k2) = (f64::from(k0), f64::from(k1), f64::from(k2));
            let re = k0 + k1 * w.cos() + k2 * (2.0 * w).cos();
            let im = k1 * w.sin() + k2 * (2.0 * w).sin();
            re * re + im * im
        };
        10.0 * (power(c.b0, c.b1, c.b2) / power(1.0, c.a1, c.a2)).log10()
    }

    #[test]
    fn the_wets_low_pass_cuts_where_the_slider_says_at_every_rate() {
        for rate in [44_100.0, 48_000.0, 96_000.0, 192_000.0] {
            for hz in [2_000.0, 5_200.0, 10_500.0, 14_000.0, 16_000.0, 19_499.0] {
                let design = wet_low_pass(rate, hz);
                assert!(design.on);
                let at_corner = response_db(&design, rate, hz);
                assert!(
                    (at_corner + 3.01).abs() < 0.02,
                    "{hz} Hz at {rate}: {at_corner:.2} dB"
                );
                assert!(response_db(&design, rate, 100.0).abs() < 0.01);
            }
        }
        // A corner a low rate cannot hold, and values no slider has.
        assert!(!wet_low_pass(16_000.0, 8_000.0).on);
        assert!(!wet_low_pass(16_000.0, 14_000.0).on);
        assert!(!wet_low_pass(48_000.0, Real::NAN).on);
        assert!(!wet_low_pass(48_000.0, 0.0).on);
    }

    #[test]
    fn the_arena_is_written_at_construction() {
        // Every page holds a written zero: nothing to observe but the values, which must be zero.
        let hall = Hall::new(48_000.0);
        assert!(hall.arena.iter().all(|s| *s == 0.0));
        assert_eq!(hall.dirty_len, 0);
    }
}
