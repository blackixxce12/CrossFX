//! Microphone measurement math (K5, design §5.2–§5.3): the test signals the probe plays and the
//! pure, control-side analysis that turns a RAW mono capture into levels and arrival delays
//! ([`decode_timing`]) or a room bass response for one microphone position ([`decode_bass`],
//! [`analyse_room`]).
//!
//! **Test signals.** Both are closed-form sums of sines, generated from the frame index, so the
//! audio thread needs no state or allocation and the analyser uses the very same functions as
//! its ideal reference:
//!
//! * the **timing burst**: a 0.70 s lead-in (so a reverb tail of up to 0.4 s after the music fade
//!   has died away), then for each of up to [`TIMING_GROUP`] positions a 0.23 s restart marker (a
//!   2 ms click and a 30 ms gated 1 kHz burst at −14 dBFS RMS), a 1.0 s exponential sweep 200 Hz →
//!   8 kHz at −14 dBFS RMS (peak −10.99 dBFS, below the −3 dBFS ceiling), and a 0.05 s gap; a
//!   closing marker follows, then 0.05 s of tail. Three positions last 4.79 s, two 3.51 s, one
//!   2.23 s;
//!   two runs back to back at most 9.58 s, within
//!   [`crossfx_core::calibration::MEASURE_LONGEST`].
//! * the **bass burst**: a 0.6 s lead-in, a 4.0 s exponential sweep 20 Hz → 300 Hz at −14 dBFS RMS,
//!   and a 0.3 s closing part with its restart marker at 4.65 s (clear of the sweep's end at
//!   4.6 s), 4.9 s in all, generated once and scaled by the number of active bass-capable
//!   positions (`FL`, `FR`, `LFE`) so their coherent sum stays at the same RMS.
//!
//! **Analysis.** The decoder is pure: no devices, no threads, no `unsafe`; allocating is
//! allowed here. The capture is checked for clipping, its restart markers are found by matched
//! filtering against the analytic marker template, and the clock ratio and its residual are
//! fitted from the markers' spacing against the nominal timeline (rejecting |ratio − 1| > 2,000
//! ppm or a residual above 20 ppm; the timing residual span is `period × (runs − 1)`). The
//! capture is resampled by linear interpolation to the nominal rate, each channel's sweep is
//! deconvolved into its impulse response in the frequency domain with a water-level
//! regulariser, and the arrival is the **peak of the analytic envelope** of that impulse
//! response, parabolic-interpolated; the peak and the leading edge shift together, and the
//! peak's interpolation is free of the ripple a band-limited leading edge has near −20 dB
//! (the design's leading-edge wording was corrected to match). The level is the mean transfer
//! magnitude over 300–3,000 Hz. A second arrival within 3 ms of the direct one and within 4 dB
//! of its peak refuses the result, as do clipping, a clock out of limits, a missing marker, a
//! gain moved between runs (marker ratio above 0.5 dB), an SNR below 20 dB, or two runs
//! disagreeing by more than 1 dB in level or 0.1 ms in delay. Only relative levels and relative
//! arrival differences are reported: no absolute output or input latency is claimed.
//!
//! **Room bass.** For each of five positions [`decode_bass`] deconvolves the bass sweep and
//! returns the 1/6-octave-smoothed magnitude on [`bass_grid`]; [`analyse_room`] power-averages the
//! positions (not dB-averages), finds local maxima 30–300 Hz at least 3 dB above a 1-octave
//! baseline, keeps at most [`MOST_ROOM_CUTS`] strongest at least 1/3 octave apart, and turns
//! them into cuts of −min(12, round0.5(excess + 1 dB)) dB (never positive) with Q = 2.5 × fc /
//! −3 dB bandwidth clamped 0.5–8, Fc rounded to 0.5 Hz. Dips are ignored.

use std::cmp::Ordering;

use crossfx_core::calibration::{
    BassPosition, MOST_ROOM_CUTS, MeasureFault, MeasureKind, Position, ROOM_FC_HZ, ROOM_GAIN_DB,
    ROOM_Q, RoomCut, RoomSpec, TIMING_GROUP, TimingReading, TimingResult,
};

use crate::room::RoomDesigned;

/// Whether there is a signal for `kind` yet. The full-range sweeps have their place in the settings,
/// the blob and the lane, but no generator and no decoder: until they do, a request for one is
/// dropped unheard, by the lane and by the effect alike.
#[must_use]
pub const fn plays(kind: MeasureKind) -> bool {
    match kind {
        MeasureKind::Timing { .. } | MeasureKind::Bass | MeasureKind::Sub => true,
        MeasureKind::Full { .. } => false,
    }
}

// ---- shared signal constants -----------------------------------------------------------------

/// The RMS level of the sweeps and restart markers, dBFS: the same safe starting level as the
/// channel check ([`crate::probe::LEVEL_DBFS`], −14 dBFS), with the user's caps and steps
/// applied on top by the probe.
pub const SWEEP_LEVEL_DBFS: f64 = -14.0;
/// The peak ceiling the generated signals stay under, dBFS (the −14 dBFS sine peaks at
/// −10.99 dBFS, and a Hann-gated marker burst peaks lower still). It is a ceiling checked by the
/// generator tests, not a clipper applied to a sample.
pub const SWEEP_PEAK_DBFS: f64 = -3.0;
/// The click of a restart marker, seconds.
pub const MARKER_CLICK_SECONDS: f64 = 0.002;
/// The 1 kHz burst of a restart marker starts here, seconds from the marker's start.
pub const MARKER_BURST_OFFSET: f64 = 0.040;
/// How long the 1 kHz burst lasts.
pub const MARKER_BURST_SECONDS: f64 = 0.030;
/// How far a marker template reaches.
pub const MARKER_LENGTH_SECONDS: f64 = 0.070;
/// The marker carrier, Hz.
pub const MARKER_HZ: f64 = 1_000.0;

/// The timing burst's lead-in before its first marker: 0.70 s, enough for a ≤0.4 s reverb tail
/// left by the music fade to die away before the first restart marker.
pub const TIMING_LEAD_SECONDS: f64 = 0.700;
/// Where in the lead-in the noise is measured: from this long before a run's first marker,
/// seconds, once the tail of whatever sounded before has died away.
const TIMING_NOISE_FROM_SECONDS: f64 = 0.350;
/// And until this long before it.
const TIMING_NOISE_TO_SECONDS: f64 = 0.050;
/// One channel's marker window at the start of its slot.
pub const TIMING_MARKER_SECONDS: f64 = 0.230;
/// One channel's sweep.
pub const TIMING_SWEEP_SECONDS: f64 = 1.000;
/// The gap after a channel's sweep.
pub const TIMING_GAP_SECONDS: f64 = 0.050;
/// The closing marker after the last slot.
pub const TIMING_CLOSING_SECONDS: f64 = 0.200;
/// The tail after the closing marker.
pub const TIMING_TAIL_SECONDS: f64 = 0.050;
/// One channel's slot: marker window, sweep and gap.
pub const TIMING_SLOT_SECONDS: f64 =
    TIMING_MARKER_SECONDS + TIMING_SWEEP_SECONDS + TIMING_GAP_SECONDS;
/// The timing sweep's lower frequency, Hz.
pub const TIMING_SWEEP_LOW_HZ: f64 = 200.0;
/// The timing sweep's upper frequency, Hz.
pub const TIMING_SWEEP_HIGH_HZ: f64 = 8_000.0;
/// The band the relative level is averaged over, Hz.
pub const TIMING_LEVEL_LOW_HZ: f64 = 300.0;
/// The band the relative level is averaged over, Hz.
pub const TIMING_LEVEL_HIGH_HZ: f64 = 3_000.0;

/// The bass burst's lead-in.
pub const BASS_LEAD_SECONDS: f64 = 0.600;
/// The bass sweep's duration.
pub const BASS_SWEEP_SECONDS: f64 = 4.000;
/// The closing part's duration (its marker sits at its start).
pub const BASS_CLOSING_SECONDS: f64 = 0.300;
/// The whole bass burst.
pub const BASS_LENGTH_SECONDS: f64 = 4.900;
/// The bass burst's first restart marker, from the burst start.
pub const BASS_MARKER_START_SECONDS: f64 = 0.050;
/// The bass burst's closing marker, from the burst start: after the sweep's end at 4.600 s plus
/// one marker length, so the 40 ms post-sweep segment contains no click of the closing marker.
pub const BASS_MARKER_END_SECONDS: f64 = 4.650;
/// The bass sweep's lower frequency, Hz.
pub const BASS_SWEEP_LOW_HZ: f64 = 20.0;
/// The bass sweep's upper frequency, Hz.
pub const BASS_SWEEP_HIGH_HZ: f64 = 300.0;

/// The SNR below which a measurement is refused, dB.
pub const SNR_HARD_DB: f32 = 20.0;
/// The SNR below which the window offers "Louder", dB.
pub const SNR_LOUDER_DB: f32 = 30.0;
/// The largest tolerated clock ratio error, ppm.
pub const MAX_CLOCK_PPM: f64 = 2_000.0;
/// The largest tolerated residual after the clock fit, ppm.
pub const MAX_RESIDUAL_PPM: f64 = 20.0;
/// The largest tolerated level disagreement between the two runs, dB.
pub const MAX_REPEAT_LEVEL_DB: f64 = 1.0;
/// The largest tolerated delay disagreement between the two runs, ms.
pub const MAX_REPEAT_DELAY_MS: f64 = 0.1;
/// The largest tolerated change of the marker level between runs (and between the two markers
/// of one bass sweep), dB.
pub const MAX_GAIN_MOVED_DB: f64 = 0.5;
/// The largest marker-level spread tolerated between the five bass positions, dB, before the
/// curves are refused as incomparable. Moving the microphone around a seat changes the 1 kHz
/// level by more than 0.5 dB, so a naive 0.5 dB cross-position threshold would refuse honest
/// measurements; instead each position's curve is normalised to the median marker level (the
/// gain cancels) and only a gross spread beyond this bound is [`MeasureFault::GainMoved`].
pub const MAX_POSITION_MARKER_DB: f64 = 6.0;
/// How early the captured sweep segment starts before its nominal start, seconds: enough for a
/// channel up to 40 ms later or earlier than the first marker's channel.
pub const SEGMENT_PRE_SECONDS: f64 = 0.040;
/// How late it runs past the sweep's end.
pub const SEGMENT_POST_SECONDS: f64 = 0.040;
/// How long the sweep's edges fade in and out, seconds (click-free).
pub const SWEEP_FADE_SECONDS: f64 = 0.005;

/// The room analysis grid: 1/96 octave from 20 Hz for 377 points (ending just above 300 Hz,
/// so the last point is part of the analysis instead of being skipped at 299.87 Hz).
pub const BASS_GRID_LOW_HZ: f64 = 20.0;
/// Points per octave of the room analysis grid.
pub const BASS_GRID_STEPS_PER_OCTAVE: usize = 96;
/// The number of points of the room analysis grid.
pub const BASS_GRID_POINTS: usize = 377;

/// The lowest and highest capture rates the decoder accepts, Hz. Lower or higher (and any
/// non-finite value) is refused before any sample-index arithmetic.
pub const MIN_CAPTURE_RATE_HZ: f64 = 8_000.0;
/// The highest capture rate the decoder accepts, Hz.
pub const MAX_CAPTURE_RATE_HZ: f64 = 384_000.0;

/// Whether `rate` is a finite capture rate the decoder can index safely.
pub(crate) fn valid_rate(rate: f64) -> bool {
    rate.is_finite() && (MIN_CAPTURE_RATE_HZ..=MAX_CAPTURE_RATE_HZ).contains(&rate)
}

/// `seconds` converted to a rounded frame count, refusing overflow and non-finite values.
pub(crate) fn frames_rounded(seconds: f64, rate: f64) -> Option<usize> {
    if !valid_rate(rate) || !seconds.is_finite() || seconds < 0.0 {
        return None;
    }
    let frames = (seconds * rate).round();
    if !frames.is_finite() || frames < 0.0 || frames > usize::MAX as f64 {
        return None;
    }
    Some(frames as usize)
}

/// `seconds` converted to a ceiling frame count, refusing overflow and non-finite values.
pub(crate) fn frames_ceil(seconds: f64, rate: f64) -> Option<usize> {
    if !valid_rate(rate) || !seconds.is_finite() || seconds < 0.0 {
        return None;
    }
    let frames = (seconds * rate).ceil();
    if !frames.is_finite() || frames < 0.0 || frames > usize::MAX as f64 {
        return None;
    }
    Some(frames as usize)
}

/// The frequencies of the room analysis grid, Hz.
#[must_use]
pub fn bass_grid() -> Vec<f64> {
    (0..BASS_GRID_POINTS)
        .map(|i| BASS_GRID_LOW_HZ * 2.0_f64.powf(i as f64 / BASS_GRID_STEPS_PER_OCTAVE as f64))
        .collect()
}

fn dbfs_to_linear(db: f64) -> f64 {
    10.0_f64.powf(db / 20.0)
}

/// The peak amplitude of a sine at [`SWEEP_LEVEL_DBFS`] RMS.
fn sweep_amplitude() -> f64 {
    dbfs_to_linear(SWEEP_LEVEL_DBFS) * std::f64::consts::SQRT_2
}

/// The peak amplitude of the marker's 30 ms 1 kHz burst, chosen so that the Hann-gated burst's
/// RMS over its 30 ms is [`SWEEP_LEVEL_DBFS`] (−14 dBFS).
fn marker_burst_amplitude() -> f64 {
    dbfs_to_linear(SWEEP_LEVEL_DBFS) / (3.0_f64 / 8.0).sqrt()
}

/// A restart marker's waveform at `t` seconds from its start: a 2 ms Hann-windowed 1 kHz click
/// and a 30 ms Hann-gated 1 kHz burst at −14 dBFS RMS, starting at 40 ms.
#[must_use]
pub fn marker_sample(t: f64) -> f64 {
    let mut value = 0.0;
    if (0.0..MARKER_CLICK_SECONDS).contains(&t) {
        let w = 0.5 - 0.5 * (std::f64::consts::TAU * t / MARKER_CLICK_SECONDS).cos();
        value += 0.5 * w * (std::f64::consts::TAU * MARKER_HZ * t).sin();
    }
    let b = t - MARKER_BURST_OFFSET;
    if (0.0..MARKER_BURST_SECONDS).contains(&b) {
        let w = 0.5 - 0.5 * (std::f64::consts::TAU * b / MARKER_BURST_SECONDS).cos();
        value += marker_burst_amplitude() * w * (std::f64::consts::TAU * MARKER_HZ * b).sin();
    }
    value
}

/// One sample of an exponential sine sweep at `t` seconds within it: a peak amplitude at
/// [`SWEEP_LEVEL_DBFS`] RMS, raised-cosine edges of [`SWEEP_FADE_SECONDS`].
#[must_use]
pub fn sweep_sample(t: f64, duration: f64, f0: f64, f1: f64) -> f64 {
    if duration <= 0.0 || f0 <= 0.0 || f1 <= 0.0 || t < 0.0 || t >= duration {
        return 0.0;
    }
    let fade = SWEEP_FADE_SECONDS.min(duration / 2.0);
    let env = if t < fade {
        0.5 - 0.5 * (std::f64::consts::PI * t / fade).cos()
    } else if t > duration - fade {
        0.5 - 0.5 * (std::f64::consts::PI * (duration - t) / fade).cos()
    } else {
        1.0
    };
    let k = (f1 / f0).ln();
    let phase = if k.abs() < 1e-12 {
        std::f64::consts::TAU * f0 * t
    } else {
        std::f64::consts::TAU * f0 * duration / k * (((k / duration) * t).exp() - 1.0)
    };
    sweep_amplitude() * env * phase.sin()
}

/// How long one timing burst lasts with `channels` positions (1..=[`TIMING_GROUP`]).
#[must_use]
pub fn timing_burst_seconds(channels: usize) -> f64 {
    let count = channels.clamp(1, TIMING_GROUP) as f64;
    TIMING_LEAD_SECONDS + count * TIMING_SLOT_SECONDS + TIMING_CLOSING_SECONDS + TIMING_TAIL_SECONDS
}

/// How long one timing burst lasts for `kind`, in frames at `rate` (rounded).
#[must_use]
pub fn timing_burst_frames(channels: usize, rate: f64) -> u64 {
    (timing_burst_seconds(channels) * rate).round().max(1.0) as u64
}

/// The number of positions a timing plan plays on.
#[must_use]
pub fn plan_len(channels: &[Option<Position>; TIMING_GROUP]) -> usize {
    channels.iter().flatten().count()
}

/// The slot a position plays in, counting only the `Some` entries in order.
#[must_use]
pub fn slot_of(channels: &[Option<Position>; TIMING_GROUP], position: Position) -> Option<usize> {
    channels
        .iter()
        .flatten()
        .position(|named| *named == position)
}

/// One sample of the timing burst for slot `slot` (the slot order of the plan's `Some`
/// positions) at `frame` within one burst.
#[must_use]
pub fn timing_slot_sample(
    slot: usize,
    channels: &[Option<Position>; TIMING_GROUP],
    frame: u64,
    rate: f64,
) -> f32 {
    let count = plan_len(channels).min(TIMING_GROUP);
    if rate <= 0.0 || slot >= count {
        return 0.0;
    }
    let t = frame as f64 / rate;
    if t >= timing_burst_seconds(count) {
        return 0.0;
    }
    let slot_start = TIMING_LEAD_SECONDS + slot as f64 * TIMING_SLOT_SECONDS;
    if (slot_start..slot_start + TIMING_MARKER_SECONDS).contains(&t) {
        return marker_sample(t - slot_start) as f32;
    }
    let sweep_start = slot_start + TIMING_MARKER_SECONDS;
    if (sweep_start..sweep_start + TIMING_SWEEP_SECONDS).contains(&t) {
        return sweep_sample(
            t - sweep_start,
            TIMING_SWEEP_SECONDS,
            TIMING_SWEEP_LOW_HZ,
            TIMING_SWEEP_HIGH_HZ,
        ) as f32;
    }
    if slot == 0 {
        let closing = TIMING_LEAD_SECONDS + count as f64 * TIMING_SLOT_SECONDS;
        if (closing..closing + TIMING_CLOSING_SECONDS).contains(&t) {
            return marker_sample(t - closing) as f32;
        }
    }
    0.0
}

/// One sample of the timing burst for a lane channel at `position` at `frame` within one burst
/// (two runs are the same burst twice: take `frame % burst_frames`).
#[must_use]
pub fn timing_sample_for_position(
    position: Position,
    channels: &[Option<Position>; TIMING_GROUP],
    frame: u64,
    rate: f64,
) -> f32 {
    match slot_of(channels, position) {
        Some(slot) => timing_slot_sample(slot, channels, frame, rate),
        None => 0.0,
    }
}

/// Whether a position takes part in the bass sweep: `FL`, `FR` and `LFE`.
#[must_use]
pub const fn is_bass_position(position: Position) -> bool {
    matches!(
        position,
        Position::FrontLeft | Position::FrontRight | Position::Lfe
    )
}

/// One sample of the bass burst at `frame`, for a channel at `position`.
#[must_use]
pub fn bass_burst_sample(position: Position, frame: u64, rate: f64) -> f32 {
    if rate <= 0.0 || !is_bass_position(position) {
        return 0.0;
    }
    let t = frame as f64 / rate;
    if t >= BASS_LENGTH_SECONDS {
        return 0.0;
    }
    if (BASS_MARKER_START_SECONDS..BASS_MARKER_START_SECONDS + MARKER_LENGTH_SECONDS).contains(&t) {
        return marker_sample(t - BASS_MARKER_START_SECONDS) as f32;
    }
    if (BASS_LEAD_SECONDS..BASS_LEAD_SECONDS + BASS_SWEEP_SECONDS).contains(&t) {
        return sweep_sample(
            t - BASS_LEAD_SECONDS,
            BASS_SWEEP_SECONDS,
            BASS_SWEEP_LOW_HZ,
            BASS_SWEEP_HIGH_HZ,
        ) as f32;
    }
    if (BASS_MARKER_END_SECONDS..BASS_MARKER_END_SECONDS + MARKER_LENGTH_SECONDS).contains(&t) {
        return marker_sample(t - BASS_MARKER_END_SECONDS) as f32;
    }
    0.0
}

// ---- complex FFT ------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Complex {
    pub(crate) re: f64,
    pub(crate) im: f64,
}

impl Complex {
    pub(crate) const ZERO: Self = Self { re: 0.0, im: 0.0 };

    pub(crate) const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }

    pub(crate) fn add(self, other: Self) -> Self {
        Self::new(self.re + other.re, self.im + other.im)
    }

    pub(crate) fn sub(self, other: Self) -> Self {
        Self::new(self.re - other.re, self.im - other.im)
    }

    pub(crate) fn mul(self, other: Self) -> Self {
        Self::new(
            self.re * other.re - self.im * other.im,
            self.re * other.im + self.im * other.re,
        )
    }

    pub(crate) fn conj(self) -> Self {
        Self::new(self.re, -self.im)
    }

    pub(crate) fn norm2(self) -> f64 {
        self.re * self.re + self.im * self.im
    }

    pub(crate) fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }
}

pub(crate) fn next_pow2(n: usize) -> usize {
    n.next_power_of_two().max(2)
}

/// An iterative radix-2 FFT of a fixed power-of-two length, f64.
pub(crate) struct Fft {
    pub(crate) n: usize,
    rev: Vec<u32>,
    roots: Vec<Complex>,
}

impl Fft {
    pub(crate) fn new(n: usize) -> Self {
        let n = next_pow2(n);
        let bits = n.trailing_zeros();
        let rev = (0..n)
            .map(|i| (i as u32).reverse_bits() >> (32 - bits))
            .collect();
        let roots = (0..n / 2)
            .map(|k| {
                let angle = -std::f64::consts::TAU * k as f64 / n as f64;
                Complex::new(angle.cos(), angle.sin())
            })
            .collect();
        Self { n, rev, roots }
    }

    pub(crate) fn run(&self, buffer: &mut [Complex], inverse: bool) {
        debug_assert_eq!(buffer.len(), self.n);
        for (i, &reversed) in self.rev.iter().enumerate() {
            let j = reversed as usize;
            if i < j {
                buffer.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= self.n {
            let half = len / 2;
            let step = self.n / len;
            for start in (0..self.n).step_by(len) {
                for j in 0..half {
                    let mut w = self.roots[j * step];
                    if inverse {
                        w.im = -w.im;
                    }
                    let a = buffer[start + j];
                    let b = buffer[start + j + half].mul(w);
                    buffer[start + j] = a.add(b);
                    buffer[start + j + half] = a.sub(b);
                }
            }
            len <<= 1;
        }
        if inverse {
            let scale = 1.0 / self.n as f64;
            for value in buffer.iter_mut() {
                value.re *= scale;
                value.im *= scale;
            }
        }
    }
}

// ---- capture checks and marker detection ------------------------------------------------------

/// Refuses a capture that reached full scale: any non-finite sample or any sample at or above
/// 0.999 FS (design §5.3: "any sample ≥ 0.999 FS or ≥ 3 consecutive at FS"; the first catches the
/// latter too).
///
/// # Errors
/// [`MeasureFault::Clipped`] when it did.
pub fn check_clipping(capture: &[f32]) -> Result<(), MeasureFault> {
    for &sample in capture {
        let level = sample.abs();
        if !level.is_finite() || level >= 0.999 {
            return Err(MeasureFault::Clipped);
        }
    }
    Ok(())
}

/// The matched-filter envelope of the restart marker through `capture`: its length is
/// `capture.len() − marker_len + 1`; entry `k` is the analytic correlation of the marker
/// starting at sample `k`.
fn marker_envelope(capture: &[f64], rate: f64) -> Vec<f64> {
    let Some(m) = frames_rounded(MARKER_LENGTH_SECONDS, rate).map(|m| m.max(8)) else {
        return Vec::new();
    };
    if capture.len().checked_add(4).is_none_or(|len| len <= m) {
        return Vec::new();
    }
    let Some(total) = capture.len().checked_add(m) else {
        return Vec::new();
    };
    let Some(nfft) = total.checked_next_power_of_two() else {
        return Vec::new();
    };
    let fft = Fft::new(nfft);
    // Analytic marker template u = marker + i·Hilbert(marker), length m.
    let Some(p_len) = m.checked_mul(2).and_then(usize::checked_next_power_of_two) else {
        return Vec::new();
    };
    let p = p_len;
    let fft_p = Fft::new(p);
    let mut analytic = vec![Complex::ZERO; p];
    for (i, slot) in analytic.iter_mut().enumerate().take(m) {
        slot.re = marker_sample(i as f64 / rate);
    }
    fft_p.run(&mut analytic, false);
    for value in analytic.iter_mut().take(p / 2).skip(1) {
        *value = Complex::new(value.re * 2.0, value.im * 2.0);
    }
    for slot in analytic.iter_mut().skip(p / 2 + 1) {
        *slot = Complex::ZERO;
    }
    fft_p.run(&mut analytic, true);
    let mut template = vec![Complex::ZERO; nfft];
    template[..m].copy_from_slice(&analytic[..m]);
    fft.run(&mut template, false);
    for value in &mut template {
        value.im = -value.im; // conj(U)
    }
    let mut signal = vec![Complex::ZERO; nfft];
    for (slot, &value) in signal.iter_mut().zip(capture) {
        slot.re = value;
    }
    fft.run(&mut signal, false);
    for (slot, &factor) in signal.iter_mut().zip(&template) {
        *slot = slot.mul(factor);
    }
    fft.run(&mut signal, true);
    let count = capture.len() - m + 1;
    signal[..count].iter().map(|value| value.abs()).collect()
}

#[derive(Clone, Copy, Debug)]
struct Peak {
    pos: f64,
    env: f64,
}

/// Local maxima of `env` above a fifth of the strongest, with fractional positions, kept at
/// least 0.07 s apart (strongest first), sorted by time.
fn marker_candidates(env: &[f64], rate: f64) -> Vec<Peak> {
    let max_env = env.iter().fold(0.0_f64, |max, &value| max.max(value));
    if env.is_empty() || max_env.is_nan() || max_env <= 0.0 {
        return Vec::new();
    }
    let min_sep = 0.07 * rate;
    let mut locals = Vec::new();
    for i in 1..env.len().saturating_sub(1) {
        if env[i] > 0.2 * max_env && env[i] >= env[i - 1] && env[i] >= env[i + 1] {
            let denom = env[i - 1] - 2.0 * env[i] + env[i + 1];
            let delta = if denom.abs() > 1e-15 {
                (0.5 * (env[i - 1] - env[i + 1]) / denom).clamp(-0.5, 0.5)
            } else {
                0.0
            };
            locals.push(Peak {
                pos: i as f64 + delta,
                env: env[i],
            });
        }
    }
    locals.sort_by(|a, b| b.env.partial_cmp(&a.env).unwrap_or(Ordering::Equal));
    let mut kept: Vec<Peak> = Vec::new();
    for peak in locals {
        if kept
            .iter()
            .all(|other| (other.pos - peak.pos).abs() >= min_sep)
        {
            kept.push(peak);
        }
    }
    kept.sort_by(|a, b| a.pos.partial_cmp(&b.pos).unwrap_or(Ordering::Equal));
    kept
}

/// Where the restart markers were found: the capture position of the first nominal marker and
/// the capture-to-nominal sample ratio.
#[derive(Clone, Debug)]
pub(crate) struct MarkerFit {
    pub(crate) a: f64,
    pub(crate) ratio: f64,
    pub(crate) envs: Vec<f64>,
}

/// Find the restart markers expected at `nominal` seconds (first marker's nominal time is the
/// zero of the fit's timeline, so `nominal[0]` is subtracted) and check the clock ratio.
///
/// Every channel's markers carry that channel's own arrival delay, so the clock ratio is not
/// fitted across different channels: when `run_period` is given, `nominal` holds repeated runs of
/// the same markers and the ratio comes from each marker's distance to its copy in the next run
/// (the channel's delay cancels), with the residual across those ratios held to
/// [`MAX_RESIDUAL_PPM`] over the true span `period × (runs − 1)`. Without it a line through all
/// markers is fitted; that linear residual needs at least three markers (`expected >= 3`) to have
/// degrees of freedom — the bass burst deliberately has two markers on one path (start and
/// closing), whose straight-line fit is exact by construction, so for bass only marker presence,
/// the clock ratio limit and the opening/closing level ratio constrain the fit.
pub(crate) fn fit_markers(
    capture: &[f64],
    rate: f64,
    nominal: &[f64],
    run_period: Option<f64>,
) -> Result<MarkerFit, MeasureFault> {
    if nominal.len() < 2 || !valid_rate(rate) {
        return Err(MeasureFault::MarkerMissing);
    }
    let env = marker_envelope(capture, rate);
    if env.is_empty() {
        return Err(MeasureFault::MarkerMissing);
    }
    let candidates = marker_candidates(&env, rate);
    let expected = nominal.len();
    if candidates.len() < expected {
        return Err(MeasureFault::MarkerMissing);
    }
    let t0 = nominal[0];
    let mut best: Option<(f64, Vec<usize>)> = None;
    for start in 0..candidates.len() {
        let base = candidates[start].pos;
        let mut chosen = vec![start];
        let mut complete = true;
        for &time in nominal.iter().skip(1) {
            let delta_t = time - t0;
            let want = base + delta_t * rate;
            let tol = rate * (0.05 + delta_t.abs() * 0.0025);
            let mut nearest: Option<(f64, usize)> = None;
            for (index, candidate) in candidates.iter().enumerate() {
                if chosen.contains(&index) {
                    continue;
                }
                let distance = (candidate.pos - want).abs();
                if distance <= tol && nearest.is_none_or(|(best_d, _)| distance < best_d) {
                    nearest = Some((distance, index));
                }
            }
            if let Some((_, index)) = nearest {
                chosen.push(index);
            } else {
                complete = false;
                break;
            }
        }
        if complete {
            let score: f64 = chosen.iter().map(|&index| candidates[index].env).sum();
            if best.as_ref().is_none_or(|(top, _)| score > *top) {
                best = Some((score, chosen));
            }
        }
    }
    let Some((_, chosen)) = best else {
        return Err(MeasureFault::MarkerMissing);
    };
    let mut ts = Vec::with_capacity(expected);
    let mut ps = Vec::with_capacity(expected);
    let mut envs = Vec::with_capacity(expected);
    for (j, &index) in chosen.iter().enumerate() {
        ts.push(nominal[j] - t0);
        ps.push(candidates[index].pos);
        envs.push(candidates[index].env);
    }
    if let Some(period) = run_period {
        // The ratio from each marker's distance to its copy in the next run, where the channel's
        // own delay cancels. `nominal` is run after run of the same list, and the period must
        // match the nominal spacing between a marker and its copy.
        let per_run = nominal
            .iter()
            .take_while(|&&time| time - t0 < period - 1e-9)
            .count();
        if per_run == 0 || ps.len() % per_run != 0 {
            return Err(MeasureFault::MarkerMissing);
        }
        let runs = ps.len() / per_run;
        if runs < 2 {
            return Err(MeasureFault::MarkerMissing);
        }
        let nominal_period = nominal[per_run] - nominal[0];
        if (nominal_period - period).abs() > 1e-6 {
            return Err(MeasureFault::MarkerMissing);
        }
        let expected_delta = period * rate;
        let mut deltas = Vec::with_capacity((runs - 1) * per_run);
        for run in 0..runs - 1 {
            for index in 0..per_run {
                let first = ps[run * per_run + index];
                let second = ps[(run + 1) * per_run + index];
                deltas.push(second - first);
            }
        }
        let mean_delta = deltas.iter().sum::<f64>() / deltas.len() as f64;
        let ratio = mean_delta / expected_delta;
        if !ratio.is_finite() || (ratio - 1.0).abs() > MAX_CLOCK_PPM * 1e-6 {
            return Err(MeasureFault::Drift);
        }
        // Residual in seconds: samples between a marker and its copy minus the mean, over the
        // capture rate; against the whole span it is held to [`MAX_RESIDUAL_PPM`]. With `runs`
        // repeated runs the first marker to its last copy spans `(runs − 1) · period`, not
        // `runs · period`.
        let span = period * (runs - 1) as f64;
        let max_residual = deltas
            .iter()
            .map(|delta| ((delta - mean_delta) / (ratio * rate)).abs())
            .fold(0.0_f64, f64::max);
        if span > 0.0 && max_residual / span * 1e6 > MAX_RESIDUAL_PPM {
            return Err(MeasureFault::Drift);
        }
        // Anchor at the first marker's capture position.
        let a = ps[0];
        return Ok(MarkerFit { a, ratio, envs });
    }
    let count = expected as f64;
    let t_mean = ts.iter().sum::<f64>() / count;
    let p_mean = ps.iter().sum::<f64>() / count;
    let mut sxx = 0.0;
    let mut sxy = 0.0;
    for (&t, &p) in ts.iter().zip(&ps) {
        sxx += (t - t_mean) * (t - t_mean);
        sxy += (t - t_mean) * (p - p_mean);
    }
    if sxx <= 0.0 {
        return Err(MeasureFault::MarkerMissing);
    }
    let slope = sxy / sxx;
    let a = p_mean - slope * t_mean;
    let ratio = slope / rate;
    if !ratio.is_finite() || (ratio - 1.0).abs() > MAX_CLOCK_PPM * 1e-6 {
        return Err(MeasureFault::Drift);
    }
    // A straight line fits two markers exactly, so a residual exists only from three markers on.
    // The bass burst deliberately has two (start and closing): its clock fit is constrained by
    // the ratio limit and by the per-sweep marker level check, not by curvature. Timing bursts
    // always have repeated runs and take the `run_period` branch above, where the residual is
    // checked across every marker's copy.
    let span = nominal[expected - 1] - t0;
    if expected >= 3 && span > 0.0 {
        let mut max_residual = 0.0_f64;
        for (&t, &p) in ts.iter().zip(&ps) {
            let residual = (p - (a + slope * t)).abs() / slope;
            max_residual = max_residual.max(residual);
        }
        if max_residual / span * 1e6 > MAX_RESIDUAL_PPM {
            return Err(MeasureFault::Drift);
        }
    }
    Ok(MarkerFit { a, ratio, envs })
}

pub(crate) fn resample(
    capture: &[f64],
    a: f64,
    ratio: f64,
    len: usize,
) -> Result<Vec<f64>, MeasureFault> {
    if len == 0
        || capture.len() < 2
        || !a.is_finite()
        || a < 0.0
        || !ratio.is_finite()
        || ratio <= 0.0
    {
        return Err(MeasureFault::Interrupted);
    }
    let last = capture.len() as f64 - 1.0;
    let end = a + ratio * (len as f64 - 1.0);
    if !end.is_finite() || end > last {
        return Err(MeasureFault::Interrupted);
    }
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let p = a + ratio * i as f64;
        if !p.is_finite() || p < 0.0 {
            return Err(MeasureFault::Interrupted);
        }
        let index = p.floor() as usize;
        if index >= capture.len() {
            return Err(MeasureFault::Interrupted);
        }
        let frac = p - index as f64;
        let next = (index + 1).min(capture.len() - 1);
        let value = capture[index] + (capture[next] - capture[index]) * frac;
        if !value.is_finite() {
            return Err(MeasureFault::Interrupted);
        }
        out.push(value);
    }
    Ok(out)
}

// ---- spectral helpers -------------------------------------------------------------------------

/// Band power of `signal` between `low` and `high` Hz, Hann-windowed: `2·Σ|X_k|² /
/// (Nfft·Σw²)` over the positive bins of the band (Parseval with the window's power
/// normalisation; the extra `n/nfft` factor of an earlier version biased SNR by up to
/// 1.3–1.6 dB for non-power-of-two windows).
pub(crate) fn band_power(signal: &[f64], rate: f64, low: f64, high: f64) -> f64 {
    let n = signal.len();
    if n < 8 || !valid_rate(rate) {
        return 0.0;
    }
    let nfft = next_pow2(n);
    let fft = Fft::new(nfft);
    let mut buffer = vec![Complex::ZERO; nfft];
    let mut window_sum = 0.0;
    for (i, &value) in signal.iter().enumerate() {
        let w = 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / (n - 1) as f64).cos();
        window_sum += w * w;
        buffer[i].re = value * w;
    }
    fft.run(&mut buffer, false);
    let k_lo = ((low.max(0.0) * nfft as f64 / rate).ceil() as usize).max(1);
    let k_hi = ((high * nfft as f64 / rate).floor() as usize).min(nfft / 2);
    if k_hi < k_lo || window_sum <= 0.0 {
        return 0.0;
    }
    let sum: f64 = buffer[k_lo..=k_hi].iter().map(|value| value.norm2()).sum();
    2.0 * sum / (nfft as f64 * window_sum)
}

/// The transfer spectrum `Y·conj(S) / (|S|² + reg)` at `nfft` bins: the regularised inverse
/// filter of the ideal sweep applied to the captured segment. `reg` is a water level of 1e-5 of
/// the sweep's strongest bin.
pub(crate) fn transfer_spectrum(
    segment: &[f64],
    ideal: &[f64],
    nfft: usize,
) -> (Vec<Complex>, Fft) {
    let fft = Fft::new(nfft);
    let mut y = vec![Complex::ZERO; fft.n];
    for (slot, &value) in y.iter_mut().zip(segment) {
        slot.re = value;
    }
    let mut s = vec![Complex::ZERO; fft.n];
    for (slot, &value) in s.iter_mut().zip(ideal) {
        slot.re = value;
    }
    fft.run(&mut y, false);
    fft.run(&mut s, false);
    let strongest = s.iter().map(|value| value.norm2()).fold(0.0_f64, f64::max);
    let reg = strongest * 1e-5;
    let transfer: Vec<Complex> = y
        .iter()
        .zip(&s)
        .map(|(&yv, &sv)| {
            let denominator = sv.norm2() + reg;
            let num = yv.mul(sv.conj());
            Complex::new(num.re / denominator, num.im / denominator)
        })
        .collect();
    (transfer, fft)
}

/// The analytic envelope (magnitude of `real + i·Hilbert(real)`) of a real sequence padded to
/// `fft.n`.
fn analytic_envelope(real: &[f64], fft: &Fft) -> Vec<f64> {
    let mut buffer: Vec<Complex> = real
        .iter()
        .map(|&value| Complex::new(value, 0.0))
        .chain(std::iter::repeat_n(Complex::ZERO, fft.n - real.len()))
        .collect();
    fft.run(&mut buffer, false);
    let half = fft.n / 2;
    if fft.n.is_multiple_of(2) {
        for value in buffer.iter_mut().take(half).skip(1) {
            *value = Complex::new(value.re * 2.0, value.im * 2.0);
        }
        for value in buffer.iter_mut().skip(half + 1) {
            *value = Complex::ZERO;
        }
    } else {
        for value in buffer.iter_mut().take(half + 1).skip(1) {
            *value = Complex::new(value.re * 2.0, value.im * 2.0);
        }
        for value in buffer.iter_mut().skip(half + 1) {
            *value = Complex::ZERO;
        }
    }
    fft.run(&mut buffer, true);
    buffer.iter().map(|value| value.abs()).collect()
}

/// One timing slot's measured arrival (seconds relative to the sweep's nominal start) and level
/// (dB of the transfer magnitude over 300–3,000 Hz).
fn timing_slot(y: &[f64], rate: f64, sweep_start_seconds: f64) -> Result<(f64, f64), MeasureFault> {
    if !valid_rate(rate) {
        return Err(MeasureFault::Interrupted);
    }
    let pre_frames = frames_rounded(SEGMENT_PRE_SECONDS, rate).ok_or(MeasureFault::Interrupted)?;
    let post_frames =
        frames_rounded(SEGMENT_POST_SECONDS, rate).ok_or(MeasureFault::Interrupted)?;
    let ideal_len = frames_rounded(TIMING_SWEEP_SECONDS, rate).ok_or(MeasureFault::Interrupted)?;
    let seg_len = pre_frames
        .checked_add(ideal_len)
        .and_then(|len| len.checked_add(post_frames))
        .ok_or(MeasureFault::Interrupted)?;
    let sweep_start = frames_rounded(sweep_start_seconds, rate).ok_or(MeasureFault::Interrupted)?;
    let seg_start = sweep_start
        .checked_sub(pre_frames)
        .ok_or(MeasureFault::Interrupted)?;
    let seg_end = seg_start
        .checked_add(seg_len)
        .ok_or(MeasureFault::Interrupted)?;
    let segment = y.get(seg_start..seg_end).ok_or(MeasureFault::Interrupted)?;
    let ideal: Vec<f64> = (0..ideal_len)
        .map(|i| {
            sweep_sample(
                i as f64 / rate,
                TIMING_SWEEP_SECONDS,
                TIMING_SWEEP_LOW_HZ,
                TIMING_SWEEP_HIGH_HZ,
            )
        })
        .collect();
    let nfft = seg_len
        .checked_add(16)
        .and_then(usize::checked_next_power_of_two)
        .ok_or(MeasureFault::Interrupted)?;
    let (transfer, fft) = transfer_spectrum(segment, &ideal, nfft);
    let mut impulse = transfer.clone();
    fft.run(&mut impulse, true);
    let real: Vec<f64> = impulse.iter().map(|value| value.re).collect();
    let env = analytic_envelope(&real, &fft);
    let search_high = frames_rounded(SEGMENT_PRE_SECONDS + 0.085, rate)
        .ok_or(MeasureFault::Interrupted)?
        .min(nfft);
    let mut peak_index = 0;
    let mut peak = f64::NEG_INFINITY;
    for (index, &value) in env.iter().enumerate().take(search_high) {
        if value > peak {
            peak = value;
            peak_index = index;
        }
    }
    if !peak.is_finite() || peak <= 0.0 {
        return Err(MeasureFault::TooNoisy { snr_db: -60.0 });
    }
    // Two arrivals: a local maximum within 0.3–3 ms on either side at −4 dB of the peak or more.
    let near = frames_ceil(0.0003, rate)
        .ok_or(MeasureFault::Interrupted)?
        .max(2);
    let far = frames_ceil(0.003, rate)
        .ok_or(MeasureFault::Interrupted)?
        .max(near + 1);
    let threshold = peak * dbfs_to_linear(-4.0);
    let low = peak_index.saturating_sub(far).max(1);
    let high = (peak_index + far + 1).min(env.len().saturating_sub(1));
    for index in low..=high {
        if index.abs_diff(peak_index) >= near
            && env[index] >= env[index - 1]
            && env[index] >= env[index + 1]
            && env[index] >= threshold
        {
            return Err(MeasureFault::TwoArrivals);
        }
    }
    // Arrival: the direct impulse-response envelope's peak refined by parabolic interpolation
    // between its two neighbours. The design's −20 dB leading-edge wording is superseded: the
    // peak and the leading edge shift together, and the peak's interpolation is free of the
    // ripple a band-limited edge has near the −20 dB crossing.
    let neighbour_left = env[peak_index.saturating_sub(1)];
    let neighbour_right = env[(peak_index + 1).min(env.len() - 1)];
    let denominator = neighbour_left - 2.0 * peak + neighbour_right;
    let fraction = if peak_index > 0 && denominator.abs() > 1e-15 {
        (0.5 * (neighbour_left - neighbour_right) / denominator).clamp(-0.5, 0.5)
    } else {
        0.0
    };
    let arrival = (peak_index as f64 + fraction - pre_frames as f64) / rate;
    // Level: the mean transfer power over 300–3,000 Hz.
    let k_low = (TIMING_LEVEL_LOW_HZ * nfft as f64 / rate).ceil() as usize;
    let k_high = ((TIMING_LEVEL_HIGH_HZ * nfft as f64 / rate).floor() as usize).min(nfft / 2);
    if k_high < k_low {
        return Err(MeasureFault::Interrupted);
    }
    let power: f64 = transfer[k_low..=k_high]
        .iter()
        .map(|value| value.norm2())
        .sum::<f64>()
        / (k_high - k_low + 1) as f64;
    let level_db = 10.0 * power.max(1e-30).log10();
    Ok((arrival, level_db))
}

/// Decode a captured timing measurement (two runs back to back in one capture).
///
/// `kind` must be [`MeasureKind::Timing`] with at least one position; `runs` is the number of
/// bursts the capture holds (two for a full measurement).
///
/// # Errors
/// [`MeasureFault`] when the capture is clipped, too noisy, has missing markers, a clock out of
/// limits, a second arrival, a moved gain or the two runs disagree.
pub fn decode_timing(
    capture: &[f32],
    rate: f64,
    kind: MeasureKind,
    runs: usize,
) -> Result<TimingResult, MeasureFault> {
    let channels = match kind {
        MeasureKind::Timing { channels } => channels,
        MeasureKind::Bass | MeasureKind::Full { .. } | MeasureKind::Sub => {
            return Err(MeasureFault::MarkerMissing);
        }
    };
    let count = plan_len(&channels);
    // Two bursts are required for the repeat agreement; a single run cannot be judged and must
    // not silently pass as if the two runs had agreed.
    if runs < 2 || count == 0 || !valid_rate(rate) || capture.is_empty() {
        return Err(MeasureFault::MarkerMissing);
    }
    check_clipping(capture)?;
    let samples: Vec<f64> = capture.iter().map(|&value| f64::from(value)).collect();
    let burst_len = timing_burst_seconds(count);
    let mut nominal = Vec::new();
    for run in 0..runs {
        let start = run as f64 * burst_len;
        for slot in 0..count {
            nominal.push(start + TIMING_LEAD_SECONDS + slot as f64 * TIMING_SLOT_SECONDS);
        }
        nominal.push(start + TIMING_LEAD_SECONDS + count as f64 * TIMING_SLOT_SECONDS);
    }
    let fit = fit_markers(&samples, rate, &nominal, Some(burst_len))?;
    // The gain must not have moved within a run: the opening marker (slot 0, the reference
    // channel) and the closing marker, played on that same channel, must agree within 0.5 dB.
    // Together with the between-run check below this brackets both sweeps of a run.
    let per_run = count + 1;
    let mut marker_sum = 0.0_f64;
    for run in 0..runs {
        let opening = fit.envs[run * per_run];
        let closing = fit.envs[run * per_run + count];
        if !(opening > 0.0 && closing > 0.0) {
            return Err(MeasureFault::MarkerMissing);
        }
        let ratio_db = 20.0 * (closing / opening).log10();
        if !ratio_db.is_finite() || ratio_db.abs() > MAX_GAIN_MOVED_DB {
            return Err(MeasureFault::GainMoved);
        }
        marker_sum += (opening * closing).sqrt();
    }
    let marker_db = (20.0 * (marker_sum / runs as f64).log10()) as f32;
    // The gain must not have moved between runs: marker level ratio at most 0.5 dB.
    if runs >= 2 {
        for pair in 0..runs / 2 {
            let first = &fit.envs[pair * per_run * 2..pair * per_run * 2 + per_run];
            let second = &fit.envs[pair * per_run * 2 + per_run..pair * per_run * 2 + 2 * per_run];
            let mean_first = first.iter().sum::<f64>() / per_run as f64;
            let mean_second = second.iter().sum::<f64>() / per_run as f64;
            if mean_first > 0.0 && mean_second > 0.0 {
                let ratio_db = 20.0 * (mean_second / mean_first).log10();
                if ratio_db.abs() > MAX_GAIN_MOVED_DB {
                    return Err(MeasureFault::GainMoved);
                }
            }
        }
    }
    let rel_end = (runs - 1) as f64 * burst_len
        + (count - 1) as f64 * TIMING_SLOT_SECONDS
        + TIMING_MARKER_SECONDS
        + TIMING_SWEEP_SECONDS
        + TIMING_GAP_SECONDS;
    let len_y = frames_ceil(rel_end + 0.02, rate).ok_or(MeasureFault::Interrupted)?;
    let y = resample(&samples, fit.a, fit.ratio, len_y)?;
    let high_band = TIMING_SWEEP_HIGH_HZ.min(0.45 * rate);
    // Noise: the quiet lead-in before each run's first marker, the loudest run's. Never the gaps
    // after the sweeps: the room's own tail sounds there, and rises with the sweep that left it, so
    // that a quiet living room would be refused at any level.
    let lead_len = frames_rounded(TIMING_NOISE_FROM_SECONDS - TIMING_NOISE_TO_SECONDS, rate)
        .ok_or(MeasureFault::Interrupted)?;
    let mut noise = 1e-30_f64;
    for run in 0..runs {
        let from = run as f64 * burst_len - TIMING_NOISE_FROM_SECONDS;
        let lead = resample(
            &samples,
            fit.a + fit.ratio * from * rate,
            fit.ratio,
            lead_len,
        )?;
        noise = noise.max(band_power(&lead, rate, TIMING_SWEEP_LOW_HZ, high_band));
    }
    let mut arrivals = vec![Vec::with_capacity(runs); count];
    let mut levels = vec![Vec::with_capacity(runs); count];
    let mut slot_snrs = vec![f64::INFINITY; count];
    let mut worst_snr = f64::INFINITY;
    for run in 0..runs {
        for (slot, (slot_arrivals, slot_levels)) in
            arrivals.iter_mut().zip(levels.iter_mut()).enumerate()
        {
            let sweep_start =
                run as f64 * burst_len + slot as f64 * TIMING_SLOT_SECONDS + TIMING_MARKER_SECONDS;
            let (arrival, level_db) = timing_slot(&y, rate, sweep_start)?;
            // SNR of this slot's sweep segment: its band power against the lead-in's noise.
            let seg_start = frames_rounded(sweep_start - SEGMENT_PRE_SECONDS, rate)
                .ok_or(MeasureFault::Interrupted)?;
            let seg_len = frames_rounded(
                SEGMENT_PRE_SECONDS + TIMING_SWEEP_SECONDS + SEGMENT_POST_SECONDS,
                rate,
            )
            .ok_or(MeasureFault::Interrupted)?;
            let seg_end = seg_start
                .checked_add(seg_len)
                .ok_or(MeasureFault::Interrupted)?;
            let segment = y.get(seg_start..seg_end).ok_or(MeasureFault::Interrupted)?;
            let signal_band = band_power(segment, rate, TIMING_SWEEP_LOW_HZ, high_band);
            let snr = 10.0 * ((signal_band - noise).max(1e-30) / noise).log10();
            slot_snrs[slot] = slot_snrs[slot].min(snr);
            worst_snr = worst_snr.min(snr);
            slot_arrivals.push(arrival);
            slot_levels.push(level_db);
        }
    }
    if !worst_snr.is_finite() || worst_snr < f64::from(SNR_HARD_DB) {
        return Err(MeasureFault::TooNoisy {
            snr_db: if worst_snr.is_finite() {
                worst_snr as f32
            } else {
                -60.0
            },
        });
    }
    // The runs must agree: level within 1 dB, arrival within 0.1 ms.
    let mut final_arrivals = Vec::with_capacity(count);
    let mut final_levels = Vec::with_capacity(count);
    for slot in 0..count {
        let first = arrivals[slot][0];
        let first_level = levels[slot][0];
        let mut arrival = first;
        let mut level = first_level;
        for run in 1..runs {
            let other = arrivals[slot][run];
            let other_level = levels[slot][run];
            if (other_level - first_level).abs() > MAX_REPEAT_LEVEL_DB
                || (other - first).abs() * 1_000.0 > MAX_REPEAT_DELAY_MS
            {
                return Err(MeasureFault::RepeatMismatch);
            }
            arrival += other;
            level += other_level;
        }
        final_arrivals.push(arrival / runs as f64);
        final_levels.push(level / runs as f64);
    }
    // Common anchor: slot 0 is the reference channel, repeated in every timing group, so levels
    // and arrivals from different captures can be combined without per-group normalisation.
    let reference_level = final_levels[0];
    let reference_arrival = final_arrivals[0];
    let positions: Vec<Position> = channels.into_iter().flatten().collect();
    let readings = positions
        .into_iter()
        .enumerate()
        .map(|(slot, position)| TimingReading {
            position,
            level_db: (final_levels[slot] - reference_level) as f32,
            delay_ms: ((final_arrivals[slot] - reference_arrival) * 1_000.0) as f32,
            snr_db: slot_snrs[slot] as f32,
        })
        .collect();
    Ok(TimingResult {
        readings,
        snr_db: worst_snr as f32,
        marker_db,
    })
}

// ---- room bass analysis -----------------------------------------------------------------------

/// One position's smoothed magnitude response at [`bass_grid`], and its marker level (dB):
/// the raw material of [`analyse_room`].
#[derive(Clone, Debug, PartialEq)]
pub struct BassCurve {
    pub magnitude_db: Vec<f32>,
    pub snr_db: f32,
    pub marker_db: f32,
}

/// Decode one bass burst (one microphone position): returns the smoothed magnitude response on
/// [`bass_grid`] and the SNR of the 20–300 Hz sweep.
///
/// # Errors
/// [`MeasureFault`] for clipping, missing markers, clock out of limits or an SNR below 20 dB.
pub fn decode_bass(capture: &[f32], rate: f64) -> Result<BassPosition, MeasureFault> {
    let curve = decode_bass_curve(capture, rate)?;
    Ok(BassPosition {
        response_db: curve.magnitude_db,
        snr_db: curve.snr_db,
        marker_db: curve.marker_db,
    })
}

/// Like [`decode_bass`], also returning the marker level as a number the caller can compare
/// across positions (the same arbitrary dB scale).
fn decode_bass_curve(capture: &[f32], rate: f64) -> Result<BassCurve, MeasureFault> {
    if capture.is_empty() || !valid_rate(rate) {
        return Err(MeasureFault::MarkerMissing);
    }
    check_clipping(capture)?;
    let samples: Vec<f64> = capture.iter().map(|&value| f64::from(value)).collect();
    let nominal = [BASS_MARKER_START_SECONDS, BASS_MARKER_END_SECONDS];
    let fit = fit_markers(&samples, rate, &nominal, None)?;
    if fit.envs.len() != 2
        || fit
            .envs
            .iter()
            .any(|&value| value <= 0.0 || !value.is_finite())
    {
        return Err(MeasureFault::MarkerMissing);
    }
    let marker_db = (20.0 * (fit.envs.iter().sum::<f64>() / fit.envs.len() as f64).log10()) as f32;
    let sweep_rel = BASS_LEAD_SECONDS - BASS_MARKER_START_SECONDS;
    let len_y = frames_ceil(
        sweep_rel + BASS_SWEEP_SECONDS + SEGMENT_POST_SECONDS + 0.02,
        rate,
    )
    .ok_or(MeasureFault::Interrupted)?;
    let y = resample(&samples, fit.a, fit.ratio, len_y)?;
    let pre_frames = frames_rounded(SEGMENT_PRE_SECONDS, rate).ok_or(MeasureFault::Interrupted)?;
    let post_frames =
        frames_rounded(SEGMENT_POST_SECONDS, rate).ok_or(MeasureFault::Interrupted)?;
    let ideal_len = frames_rounded(BASS_SWEEP_SECONDS, rate).ok_or(MeasureFault::Interrupted)?;
    let seg_len = pre_frames
        .checked_add(ideal_len)
        .and_then(|len| len.checked_add(post_frames))
        .ok_or(MeasureFault::Interrupted)?;
    let sweep_start = frames_rounded(sweep_rel, rate).ok_or(MeasureFault::Interrupted)?;
    let seg_start = sweep_start
        .checked_sub(pre_frames)
        .ok_or(MeasureFault::Interrupted)?;
    let seg_end = seg_start
        .checked_add(seg_len)
        .ok_or(MeasureFault::Interrupted)?;
    let segment = y.get(seg_start..seg_end).ok_or(MeasureFault::Interrupted)?;
    let ideal: Vec<f64> = (0..ideal_len)
        .map(|i| {
            sweep_sample(
                i as f64 / rate,
                BASS_SWEEP_SECONDS,
                BASS_SWEEP_LOW_HZ,
                BASS_SWEEP_HIGH_HZ,
            )
        })
        .collect();
    // SNR: band power of the sweep segment against the quiet lead after the first marker.
    let low_band = BASS_SWEEP_LOW_HZ;
    let high_band = BASS_SWEEP_HIGH_HZ.min(0.45 * rate);
    let noise_start = frames_rounded(0.15, rate)
        .ok_or(MeasureFault::Interrupted)?
        .min(y.len());
    let noise_end = frames_rounded(0.50, rate)
        .ok_or(MeasureFault::Interrupted)?
        .min(y.len());
    let noise = y
        .get(noise_start..noise_end)
        .map_or(0.0, |quiet| band_power(quiet, rate, low_band, high_band))
        .max(1e-30);
    let signal_band = band_power(segment, rate, low_band, high_band);
    let snr = 10.0 * ((signal_band - noise).max(1e-30) / noise).log10();
    if !snr.is_finite() || snr < f64::from(SNR_HARD_DB) {
        return Err(MeasureFault::TooNoisy {
            snr_db: if snr.is_finite() { snr as f32 } else { -60.0 },
        });
    }
    // Mic gain must not move during the sweep either: the opening and closing markers are the
    // same signal on the same path 4.5 s apart.
    let marker_ratio_db = 20.0 * (fit.envs[1] / fit.envs[0]).log10();
    if !marker_ratio_db.is_finite() || marker_ratio_db.abs() > MAX_GAIN_MOVED_DB {
        return Err(MeasureFault::GainMoved);
    }
    let nfft = seg_len
        .checked_add(16)
        .and_then(usize::checked_next_power_of_two)
        .ok_or(MeasureFault::Interrupted)?;
    let (transfer, _fft) = transfer_spectrum(segment, &ideal, nfft);
    // Magnitude at the grid, linearly interpolated between the nearest FFT bins.
    let grid = bass_grid();
    let magnitudes: Vec<f64> = grid
        .iter()
        .map(|&frequency| {
            let bin = frequency * nfft as f64 / rate;
            let low_bin = (bin.floor() as usize).min(nfft / 2);
            let high_bin = (low_bin + 1).min(nfft / 2);
            let frac = (bin - low_bin as f64).clamp(0.0, 1.0);
            let low = transfer[low_bin].abs();
            let high = transfer[high_bin].abs();
            low + (high - low) * frac
        })
        .collect();
    // 1/6-octave boxcar smoothing of the magnitude on the 1/96-octave grid: ±8 points.
    let half = BASS_GRID_STEPS_PER_OCTAVE / 12;
    let mut smoothed = vec![0.0_f64; grid.len()];
    for (i, slot) in smoothed.iter_mut().enumerate() {
        let from = i.saturating_sub(half);
        let to = (i + half + 1).min(grid.len());
        let sum: f64 = magnitudes[from..to].iter().sum();
        *slot = sum / (to - from) as f64;
    }
    let magnitude_db: Vec<f32> = smoothed
        .iter()
        .map(|&magnitude| (20.0 * magnitude.max(1e-15).log10()) as f32)
        .collect();
    Ok(BassCurve {
        magnitude_db,
        snr_db: snr as f32,
        marker_db,
    })
}

/// The result of [`analyse_room`]: the cuts as a spec and a list, and the power-averaged
/// response before and after them on [`bass_grid`], dB.
#[derive(Clone, Debug, PartialEq)]
pub struct RoomAnalysis {
    pub spec: RoomSpec,
    pub cuts: Vec<RoomCut>,
    pub before_db: Vec<f32>,
    pub after_db: Vec<f32>,
}

fn round_half(value: f64) -> f64 {
    (value * 2.0).round() / 2.0
}

/// Combine the five positions' bass responses into room cuts ([`RoomSpec`], design §5.3):
/// power-average the positions, smooth a one-octave baseline, find local maxima 30–300 Hz at
/// least 3 dB above it, keep the strongest at most six at least 1/3 octave apart, and turn each
/// into a cut. Dips are ignored; no peaks means no cuts.
///
/// The positions must be comparable: every curve has one point per grid frequency and a finite
/// marker level. Because the microphone is physically moved between positions, a marker-level
/// difference of up to [`MAX_POSITION_MARKER_DB`] is treated as the move and normalised away
/// against the median marker level before power averaging; a larger spread, a missing marker or
/// a curve of the wrong length is refused (never averaged silently).
///
/// # Errors
/// [`MeasureFault::GainMoved`] when the microphone gain or marker level moved grossly between
/// positions or a marker is missing, and [`MeasureFault::Interrupted`] for a curve of the wrong
/// length.
pub fn analyse_room(positions: &[BassPosition], rate: f64) -> Result<RoomAnalysis, MeasureFault> {
    let grid = bass_grid();
    let count = grid.len();
    if positions.is_empty() {
        let spec = RoomSpec::NONE;
        return Ok(RoomAnalysis {
            spec,
            cuts: Vec::new(),
            before_db: vec![0.0; count],
            after_db: vec![0.0; count],
        });
    }
    if positions
        .iter()
        .any(|position| position.response_db.len() != count)
    {
        return Err(MeasureFault::Interrupted);
    }
    let mut markers: Vec<f64> = Vec::with_capacity(positions.len());
    for position in positions {
        let marker = f64::from(position.marker_db);
        if !marker.is_finite() || marker <= -119.0 {
            return Err(MeasureFault::GainMoved);
        }
        markers.push(marker);
    }
    let mut sorted = markers.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
    let median = sorted[sorted.len() / 2];
    if markers
        .iter()
        .any(|&marker| (marker - median).abs() > MAX_POSITION_MARKER_DB)
    {
        return Err(MeasureFault::GainMoved);
    }
    // Normalise each position's curve to the median marker level: the overall level difference
    // caused by moving the mic (or a small gain change) cancels, leaving room shape relative to
    // the marker.
    let normalised: Vec<Vec<f32>> = positions
        .iter()
        .zip(&markers)
        .map(|(position, &marker)| {
            let shift = (marker - median) as f32;
            position
                .response_db
                .iter()
                .map(|&value| value - shift)
                .collect()
        })
        .collect();
    // Power average across the positions at each grid point.
    let mut average_db = vec![0.0_f64; count];
    for (i, slot) in average_db.iter_mut().enumerate() {
        let power: f64 = normalised
            .iter()
            .map(|curve| 10.0_f64.powf(f64::from(curve[i]) / 10.0))
            .sum::<f64>()
            / normalised.len() as f64;
        *slot = 10.0 * power.max(1e-30).log10();
    }
    // Baseline: one-octave arithmetic moving average in dB (±48 points), clamped at the ends.
    // Half an octave to either side: a wider one stands well under the knee of a speaker's own
    // roll-off, and a sound speaker would be cut there.
    let half = BASS_GRID_STEPS_PER_OCTAVE / 2;
    let mut baseline = vec![0.0_f64; count];
    for (i, slot) in baseline.iter_mut().enumerate() {
        let from = i.saturating_sub(half);
        let to = (i + half + 1).min(count);
        *slot = average_db[from..to].iter().sum::<f64>() / (to - from) as f64;
    }
    let excess: Vec<f64> = average_db
        .iter()
        .zip(&baseline)
        .map(|(value, base)| value - base)
        .collect();
    // Local maxima at least 3 dB above the baseline, within 30–300 Hz.
    let mut candidates: Vec<(usize, f64)> = Vec::new();
    for i in 1..count.saturating_sub(1) {
        let frequency = grid[i];
        if !(f64::from(*ROOM_FC_HZ.start())..=f64::from(*ROOM_FC_HZ.end())).contains(&frequency) {
            continue;
        }
        if excess[i] >= 3.0 && excess[i] >= excess[i - 1] && excess[i] > excess[i + 1] {
            candidates.push((i, excess[i]));
        }
    }
    candidates.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal));
    let mut chosen: Vec<(usize, f64, f64)> = Vec::new(); // (index, excess_db, fc)
    for (index, peak_excess) in candidates {
        let denom = average_db[index - 1] - 2.0 * average_db[index] + average_db[index + 1];
        let delta = if denom.abs() > 1e-12 {
            (0.5 * (average_db[index - 1] - average_db[index + 1]) / denom).clamp(-0.5, 0.5)
        } else {
            0.0
        };
        let refined = grid[index] * 2.0_f64.powf(delta / BASS_GRID_STEPS_PER_OCTAVE as f64);
        let fc =
            round_half(refined).clamp(f64::from(*ROOM_FC_HZ.start()), f64::from(*ROOM_FC_HZ.end()));
        let apart = chosen
            .iter()
            .all(|&(_, _, other)| (fc / other).log2().abs() >= 1.0 / 3.0 - 1e-9);
        if apart {
            chosen.push((index, peak_excess, fc));
        }
        if chosen.len() == MOST_ROOM_CUTS {
            break;
        }
    }
    chosen.sort_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(Ordering::Equal));
    let mut cuts = Vec::with_capacity(chosen.len());
    for (index, peak_excess, fc) in chosen {
        let excess_at = excess[index];
        let lowest = f64::from(*ROOM_GAIN_DB.start()).abs();
        let gain_db = -round_half((excess_at + 1.0).min(lowest)).clamp(0.0, lowest);
        let gain_db = gain_db.clamp(
            f64::from(*ROOM_GAIN_DB.start()),
            f64::from(*ROOM_GAIN_DB.end()),
        );
        // −3 dB bandwidth of the peak above the baseline, interpolated on the octave grid.
        let threshold = peak_excess - 3.0;
        let mut low_index = index;
        while low_index > 0 && excess[low_index] > threshold {
            low_index -= 1;
        }
        let f_low = if excess[low_index] > threshold {
            grid[0]
        } else {
            let next = (low_index + 1).min(count - 1);
            let span = excess[next] - excess[low_index];
            let frac = if span.abs() > 1e-12 {
                ((threshold - excess[low_index]) / span).clamp(0.0, 1.0)
            } else {
                0.0
            };
            grid[low_index] * 2.0_f64.powf(frac / BASS_GRID_STEPS_PER_OCTAVE as f64)
        };
        let mut high_index = index;
        while high_index + 1 < count && excess[high_index] > threshold {
            high_index += 1;
        }
        let f_high = if excess[high_index] > threshold {
            grid[count - 1]
        } else {
            let prev = high_index.saturating_sub(1);
            let span = excess[high_index] - excess[prev];
            let frac = if span.abs() > 1e-12 {
                ((threshold - excess[high_index]) / span).clamp(-1.0, 0.0)
            } else {
                0.0
            };
            grid[high_index] * 2.0_f64.powf(frac / BASS_GRID_STEPS_PER_OCTAVE as f64)
        };
        let bandwidth = (f_high - f_low).max(1e-6);
        let q = (2.5 * fc / bandwidth).clamp(f64::from(*ROOM_Q.start()), f64::from(*ROOM_Q.end()));
        let q = (q * 100.0).round() / 100.0;
        cuts.push(RoomCut {
            fc: fc as f32,
            gain_db: gain_db as f32,
            q: q as f32,
        });
    }
    let cuts: Vec<RoomCut> = cuts
        .into_iter()
        .filter(|cut| cut.is_valid() && cut.gain_db < 0.0)
        .collect();
    let spec = RoomSpec::new(&cuts).unwrap_or(RoomSpec::NONE);
    let designed = RoomDesigned::for_rate(&spec, rate.max(1.0));
    let before_db: Vec<f32> = average_db.iter().map(|&value| value as f32).collect();
    let after_db: Vec<f32> = average_db
        .iter()
        .zip(&grid)
        .map(|(&value, &frequency)| (value + designed.response_db(frequency)) as f32)
        .collect();
    Ok(RoomAnalysis {
        spec,
        cuts,
        before_db,
        after_db,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossfx_core::calibration::{MeasureOutcome, delay_trim, level_trim};

    fn plan(positions: &[Position]) -> [Option<Position>; TIMING_GROUP] {
        let mut channels = [None; TIMING_GROUP];
        for (slot, &position) in positions.iter().enumerate().take(TIMING_GROUP) {
            channels[slot] = Some(position);
        }
        channels
    }

    /// Apply a linear-phase delay, a gain and an optional echo to a real sequence in the
    /// frequency domain.
    fn channel_filter(
        signal: &[f64],
        rate: f64,
        delay_ms: f64,
        gain_db: f64,
        echo: Option<(f64, f64)>,
    ) -> Vec<f64> {
        let extra_ms = delay_ms.max(0.0) + echo.map_or(0.0, |(delay, _)| delay.max(0.0));
        let extra = (extra_ms * 0.001 * rate).ceil() as usize + 64;
        let needed = signal.len() + extra;
        let nfft = next_pow2(needed + 64);
        let fft = Fft::new(nfft);
        let mut buffer = vec![Complex::ZERO; nfft];
        for (slot, &value) in buffer.iter_mut().zip(signal) {
            slot.re = value;
        }
        fft.run(&mut buffer, false);
        let gain = dbfs_to_linear(gain_db);
        let delay_samples = delay_ms * 0.001 * rate;
        for (k, value) in buffer.iter_mut().enumerate() {
            let f = if k <= nfft / 2 {
                k as f64
            } else {
                k as f64 - nfft as f64
            };
            let step = -std::f64::consts::TAU * f / nfft as f64;
            let mut re = (step * delay_samples).cos();
            let mut im = (step * delay_samples).sin();
            if let Some((echo_ms, echo_gain)) = echo {
                let echo_samples = (delay_ms + echo_ms) * 0.001 * rate;
                re += echo_gain * (step * echo_samples).cos();
                im += echo_gain * (step * echo_samples).sin();
            }
            *value = value.mul(Complex::new(re * gain, im * gain));
        }
        fft.run(&mut buffer, true);
        buffer.iter().take(needed).map(|value| value.re).collect()
    }

    struct Rng(u32);

    impl Rng {
        fn next(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 17;
            self.0 ^= self.0 << 5;
            f64::from(self.0) / f64::from(u32::MAX) * 2.0 - 1.0
        }
    }

    /// One channel's synthetic path: delay ms, gain dB and an optional echo (delay ms, gain).
    type DelaySim = (f64, f64, Option<(f64, f64)>);

    #[allow(clippy::too_many_arguments)]
    fn synth_timing_capture(
        rate: f64,
        channels: &[Option<Position>; TIMING_GROUP],
        runs: usize,
        sims: &[DelaySim],
        clock_ppm: f64,
        noise_amp: f64,
        offset_sec: f64,
    ) -> Vec<f32> {
        let count = plan_len(channels);
        let burst_frames = timing_burst_frames(count, rate) as usize;
        let timeline = runs * burst_frames;
        let mut mixed = vec![0.0_f64; timeline + 4096];
        for (slot, &(delay_ms, gain_db, echo)) in sims.iter().enumerate().take(count) {
            let raw: Vec<f64> = (0..timeline)
                .map(|frame| {
                    f64::from(timing_slot_sample(
                        slot,
                        channels,
                        (frame % burst_frames) as u64,
                        rate,
                    ))
                })
                .collect();
            let filtered = channel_filter(&raw, rate, delay_ms, gain_db, echo);
            if mixed.len() < filtered.len() {
                mixed.resize(filtered.len(), 0.0);
            }
            for (sum, value) in mixed.iter_mut().zip(&filtered) {
                *sum += value;
            }
            let _ = sims[slot];
        }
        let ratio = 1.0 + clock_ppm * 1e-6;
        let capture_secs = offset_sec + timeline as f64 / rate + 1.0;
        let capture_len = (capture_secs * rate) as usize;
        let mut rng = Rng(0x1234_5678);
        let mut capture = Vec::with_capacity(capture_len);
        for i in 0..capture_len {
            let position = i as f64 / ratio - offset_sec * rate;
            let sample = if position < 0.0 {
                0.0
            } else {
                let index = position.floor() as usize;
                let frac = position - index as f64;
                if index + 1 < mixed.len() {
                    mixed[index] + (mixed[index + 1] - mixed[index]) * frac
                } else if index < mixed.len() {
                    mixed[index]
                } else {
                    0.0
                }
            };
            capture.push((sample + noise_amp * rng.next()) as f32);
        }
        capture
    }

    fn synth_bass_capture(
        rate: f64,
        gain: &dyn Fn(f64) -> f64,
        clock_ppm: f64,
        noise_amp: f64,
        offset_sec: f64,
    ) -> Vec<f32> {
        let frames = (BASS_LENGTH_SECONDS * rate).round() as usize;
        let raw: Vec<f64> = (0..frames)
            .map(|frame| f64::from(bass_burst_sample(Position::FrontLeft, frame as u64, rate)))
            .collect();
        let nfft = next_pow2(frames + 512);
        let fft = Fft::new(nfft);
        let mut buffer = vec![Complex::ZERO; nfft];
        for (slot, &value) in buffer.iter_mut().zip(&raw) {
            slot.re = value;
        }
        fft.run(&mut buffer, false);
        for (k, value) in buffer.iter_mut().enumerate() {
            let f = if k <= nfft / 2 {
                k as f64
            } else {
                k as f64 - nfft as f64
            };
            let factor = gain(f.abs() * rate / nfft as f64);
            value.re *= factor;
            value.im *= factor;
        }
        fft.run(&mut buffer, true);
        let mixed: Vec<f64> = buffer
            .iter()
            .take(frames + 512)
            .map(|value| value.re)
            .collect();
        let ratio = 1.0 + clock_ppm * 1e-6;
        let capture_secs = offset_sec + BASS_LENGTH_SECONDS + 1.0;
        let capture_len = (capture_secs * rate) as usize;
        let mut rng = Rng(0x9abc_def1);
        let mut capture = Vec::with_capacity(capture_len);
        for i in 0..capture_len {
            let position = i as f64 / ratio - offset_sec * rate;
            let sample = if position < 0.0 {
                0.0
            } else {
                let index = position.floor() as usize;
                let frac = position - index as f64;
                if index + 1 < mixed.len() {
                    mixed[index] + (mixed[index + 1] - mixed[index]) * frac
                } else {
                    0.0
                }
            };
            capture.push((sample + noise_amp * rng.next()) as f32);
        }
        capture
    }

    fn flat_bass(_: f64) -> f64 {
        1.0
    }

    #[test]
    fn the_generator_stays_within_its_levels_durations_and_bands() {
        let rate = 48_000.0;
        let channels = plan(&[Position::FrontLeft, Position::FrontRight]);
        assert!((timing_burst_seconds(3) - 4.79).abs() < 1e-12);
        assert!((timing_burst_seconds(2) - 3.51).abs() < 1e-12);
        assert!(timing_burst_seconds(1) >= TIMING_LEAD_SECONDS + TIMING_MARKER_SECONDS);
        for count in 1..=TIMING_GROUP {
            assert!(2.0 * timing_burst_seconds(count) + 0.06 <= 10.0, "{count}");
        }
        let frames = timing_burst_frames(2, rate);
        let mut peak = 0.0_f64;
        let mut sum_sq = 0.0;
        let mut sweep_frames = 0;
        for frame in 0..frames {
            for slot in 0..2 {
                let sample = f64::from(timing_slot_sample(slot, &channels, frame, rate));
                peak = peak.max(sample.abs());
                let t = frame as f64 / rate;
                let slot_start = TIMING_LEAD_SECONDS + slot as f64 * TIMING_SLOT_SECONDS;
                let sweep_start = slot_start + TIMING_MARKER_SECONDS;
                if (sweep_start + 0.02..sweep_start + TIMING_SWEEP_SECONDS - 0.02).contains(&t) {
                    sum_sq += sample * sample;
                    sweep_frames += 1;
                }
            }
        }
        assert!(peak <= dbfs_to_linear(SWEEP_PEAK_DBFS), "{peak}");
        let rms_db = 10.0 * (sum_sq / sweep_frames as f64).log10();
        assert!((rms_db - SWEEP_LEVEL_DBFS).abs() < 0.5, "{rms_db}");
        assert_eq!(timing_slot_sample(0, &channels, frames, rate), 0.0);
        // The bass burst: 4.9 s, bass positions only, below the peak cap.
        let bass_frames = (BASS_LENGTH_SECONDS * rate).round() as u64;
        assert_eq!(
            bass_burst_sample(Position::FrontLeft, bass_frames, rate),
            0.0
        );
        assert_eq!(bass_burst_sample(Position::FrontCentre, 0, rate), 0.0);
        assert_eq!(
            bass_burst_sample(Position::Lfe, 0, rate),
            bass_burst_sample(Position::FrontLeft, 0, rate)
        );
        let bass_peak = (0..bass_frames)
            .map(|frame| f64::from(bass_burst_sample(Position::FrontLeft, frame, rate)))
            .fold(0.0_f64, |peak, value| peak.max(value.abs()));
        assert!(bass_peak > 0.0 && bass_peak <= dbfs_to_linear(SWEEP_PEAK_DBFS));
    }

    #[test]
    fn fractional_delays_and_levels_are_recovered() {
        let rate = 24_000.0;
        let channels = plan(&[Position::FrontLeft, Position::FrontRight]);
        let kind = MeasureKind::Timing { channels };
        let sims = [(0.0, 0.0, None), (2.35, -3.0, None)];
        let capture = synth_timing_capture(rate, &channels, 2, &sims, 0.0, 0.0, 0.4);
        let result: TimingResult =
            decode_timing(&capture, rate, kind, 2).expect("synthetic capture decodes");
        assert_eq!(result.readings.len(), 2);
        let left = result.readings[0];
        let right = result.readings[1];
        assert_eq!(left.position, Position::FrontLeft);
        assert!((left.level_db).abs() < 0.05, "{}", left.level_db);
        assert!((right.level_db + 3.0).abs() < 0.1, "{}", right.level_db);
        assert!(left.delay_ms.abs() < 0.02, "{}", left.delay_ms);
        assert!((right.delay_ms - 2.35).abs() < 0.02, "{}", right.delay_ms);
        // Derived trims: quietest at 0 dB cut by up to −6 dB on the front pair; the latest
        // (farther) arrival needs no delay, the earlier one is delayed to meet it.
        let (trim, capped) = level_trim(&result.readings, Position::FrontLeft).unwrap();
        assert!(!capped);
        assert!((trim - -3.0).abs() < 0.1, "{trim}");
        assert_eq!(
            level_trim(&result.readings, Position::FrontRight),
            Some((0.0, false))
        );
        assert_eq!(
            delay_trim(&result.readings, Position::FrontRight),
            Some((0.0, false))
        );
        let (delay, capped) = delay_trim(&result.readings, Position::FrontLeft).unwrap();
        assert!(!capped);
        assert!((delay - 2.35).abs() < 0.02, "{delay}");
        // The measurement reading is a later arrival, positive relative to the reference.
        assert!(result.readings[0].delay_ms.abs() < 0.02);
        assert!((result.readings[1].delay_ms - 2.35).abs() < 0.02);
    }

    #[test]
    fn a_small_clock_drift_is_handled_and_a_large_one_refused() {
        let rate = 24_000.0;
        let channels = plan(&[Position::FrontLeft, Position::FrontRight]);
        let kind = MeasureKind::Timing { channels };
        let sims = [(0.0, 0.0, None), (1.1, 0.0, None)];
        let drifted = synth_timing_capture(rate, &channels, 2, &sims, 150.0, 0.0, 0.4);
        let result = decode_timing(&drifted, rate, kind, 2).expect("150 ppm is within limits");
        assert!(
            (result.readings[1].delay_ms - 1.1).abs() < 0.02,
            "{:?}",
            result.readings
        );
        let far = synth_timing_capture(rate, &channels, 2, &sims, 3_000.0, 0.0, 0.4);
        assert_eq!(decode_timing(&far, rate, kind, 2), Err(MeasureFault::Drift));
    }

    #[test]
    fn a_marker_residual_above_twenty_ppm_refuses_the_clock_fit() {
        // Two runs of three markers on one path, nominal 0..5 s, period 3 s: the second run's
        // opening marker is displaced by 2 samples (18.5 ppm residual) and passes, by 3 samples
        // (27.8 ppm residual) and is refused, though both ratios stay far inside 2,000 ppm.
        let rate = 24_000.0;
        let nominal = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0];
        let period = 3.0;
        let marker_len = frames_rounded(MARKER_LENGTH_SECONDS, rate).expect("marker frames");
        // A margin before the first marker so it is inside the envelope's interior.
        let base = 1_000;
        let positions = [0usize, 24_000, 48_000, 72_000, 96_000, 120_000].map(|at| at + base);
        let capture = |shift: usize| -> Vec<f64> {
            let mut capture = vec![0.0_f64; (rate * 5.3) as usize];
            for (index, &position) in positions.iter().enumerate() {
                let at = position + if index == 3 { shift } else { 0 };
                for frame in 0..marker_len {
                    capture[at + frame] = marker_sample(frame as f64 / rate);
                }
            }
            capture
        };
        let fit = fit_markers(&capture(2), rate, &nominal, Some(period))
            .expect("18.5 ppm residual is within 20 ppm");
        assert!((fit.ratio - 1.0).abs() < 20e-6, "{}", fit.ratio);
        assert_eq!(
            fit_markers(&capture(3), rate, &nominal, Some(period)).unwrap_err(),
            MeasureFault::Drift
        );
    }

    #[test]
    fn noise_is_refused_below_twenty_db_and_a_quiet_capture_passes() {
        let rate = 24_000.0;
        let channels = plan(&[Position::FrontLeft, Position::FrontRight]);
        let kind = MeasureKind::Timing { channels };
        let sims = [(0.0, 0.0, None), (0.0, 0.0, None)];
        // White noise at amplitude 0.15 (uniform): band SNR around 11 dB, below the 20 dB hard line.
        let noisy = synth_timing_capture(rate, &channels, 2, &sims, 0.0, 0.15, 0.4);
        match decode_timing(&noisy, rate, kind, 2) {
            Err(MeasureFault::TooNoisy { snr_db }) => assert!(snr_db < SNR_HARD_DB),
            other => panic!("expected TooNoisy, got {other:?}"),
        }
        // A quiet capture: snr above the hard line (and plenty for agreement).
        let quiet = synth_timing_capture(rate, &channels, 2, &sims, 0.0, 0.002, 0.4);
        let result = decode_timing(&quiet, rate, kind, 2).expect("quiet capture decodes");
        assert!(result.snr_db >= SNR_HARD_DB);
    }

    /// `capture` as heard in a room: the direct sound and an exponentially decaying diffuse tail,
    /// the direct-to-reverberant ratio `drr_db`.
    fn in_a_room(capture: &[f32], rate: f64, rt60: f64, drr_db: f64) -> Vec<f32> {
        let mut rng = Rng(0x0bad_cafe);
        let mut tail: Vec<f64> = (0..(rt60 * rate) as usize)
            .map(|i| rng.next() * 10.0_f64.powf(-3.0 * i as f64 / (rt60 * rate)))
            .collect();
        let energy: f64 = tail.iter().map(|value| value * value).sum();
        let scale = (10.0_f64.powf(-drr_db / 10.0) / energy).sqrt();
        for value in &mut tail {
            *value *= scale;
        }
        tail[0] = 1.0;
        let nfft = next_pow2(capture.len() + tail.len());
        let fft = Fft::new(nfft);
        let spectrum = |values: &mut dyn Iterator<Item = f64>| {
            let mut buffer = vec![Complex::ZERO; nfft];
            for (slot, value) in buffer.iter_mut().zip(values) {
                slot.re = value;
            }
            fft.run(&mut buffer, false);
            buffer
        };
        let mut heard = spectrum(&mut capture.iter().map(|&value| f64::from(value)));
        let room = spectrum(&mut tail.iter().copied());
        for (value, room) in heard.iter_mut().zip(&room) {
            *value = value.mul(*room);
        }
        fft.run(&mut heard, true);
        heard
            .iter()
            .take(capture.len())
            .map(|value| value.re as f32)
            .collect()
    }

    #[test]
    fn a_room_s_own_tail_is_no_noise_and_noise_in_any_run_still_is() {
        let rate = 24_000.0;
        let channels = plan(&[Position::FrontLeft, Position::FrontRight]);
        let kind = MeasureKind::Timing { channels };
        let sims = [(0.0, 0.0, None), (0.0, 0.0, None)];
        let dry = synth_timing_capture(rate, &channels, 2, &sims, 0.0, 0.0, 0.4);
        for (rt60, drr_db) in [(0.3, 5.0), (0.4, 5.0), (0.4, 0.0)] {
            let room: Vec<f32> = in_a_room(&dry, rate, rt60, drr_db)
                .iter()
                .map(|value| value * 0.5)
                .collect();
            let with_noise = |amplitude: f64, from: usize| -> Vec<f32> {
                let mut rng = Rng(0x7357_1234);
                room.iter()
                    .enumerate()
                    .map(|(i, &value)| {
                        let noise = amplitude * rng.next();
                        if i < from {
                            value
                        } else {
                            value + noise as f32
                        }
                    })
                    .collect()
            };
            let result = decode_timing(&with_noise(0.0005, 0), rate, kind, 2)
                .unwrap_or_else(|fault| panic!("RT60 {rt60} s, {drr_db} dB: {fault:?}"));
            assert!(result.snr_db > 30.0, "{}", result.snr_db);
            // Noise of the background is refused as before, and so is one that only began after
            // the first run.
            let second_run = ((0.4 + timing_burst_seconds(2)) * rate) as usize;
            for from in [0, second_run] {
                let refused = decode_timing(&with_noise(0.04, from), rate, kind, 2);
                assert!(
                    matches!(refused, Err(MeasureFault::TooNoisy { .. })),
                    "RT60 {rt60} s, {drr_db} dB, noise from {from}: {refused:?}"
                );
            }
        }
        // A capture that begins inside the lead-in has no quiet to judge by.
        let cut = &dry[((0.4 + TIMING_LEAD_SECONDS - 0.2) * rate) as usize..];
        assert_eq!(
            decode_timing(cut, rate, kind, 2),
            Err(MeasureFault::Interrupted)
        );
    }

    #[test]
    fn clipping_and_a_second_arrival_are_refused() {
        let rate = 24_000.0;
        let channels = plan(&[Position::FrontLeft, Position::FrontRight]);
        let kind = MeasureKind::Timing { channels };
        let sims = [(0.0, 0.0, None), (0.0, 0.0, None)];
        let mut clipped = synth_timing_capture(rate, &channels, 2, &sims, 0.0, 0.0, 0.4);
        clipped[1000] = 1.0;
        assert_eq!(
            decode_timing(&clipped, rate, kind, 2),
            Err(MeasureFault::Clipped)
        );
        // An echo 2 ms after the direct arrival at −1 dB (two cycles of the 1 kHz marker, so the
        // marker itself is not cancelled).
        let echoed = synth_timing_capture(
            rate,
            &channels,
            2,
            &[(0.0, 0.0, None), (0.0, 0.0, Some((2.0, 0.89)))],
            0.0,
            0.0,
            0.4,
        );
        assert_eq!(
            decode_timing(&echoed, rate, kind, 2),
            Err(MeasureFault::TwoArrivals)
        );
    }

    #[test]
    fn a_gain_change_between_runs_and_a_run_mismatch_are_refused() {
        let rate = 24_000.0;
        let channels = plan(&[Position::FrontLeft, Position::FrontRight]);
        let kind = MeasureKind::Timing { channels };
        let sims = [(0.0, 0.0, None), (0.0, 0.0, None)];
        let capture = synth_timing_capture(rate, &channels, 2, &sims, 0.0, 0.0, 0.4);
        let burst_frames = timing_burst_frames(2, rate) as usize;
        let run2_start = (0.4 * rate) as usize + burst_frames;
        // Gain moved by 0.8 dB over the whole second run: its markers follow it.
        let mut moved = capture.clone();
        for sample in &mut moved[run2_start..] {
            *sample *= dbfs_to_linear(0.8) as f32;
        }
        assert_eq!(
            decode_timing(&moved, rate, kind, 2),
            Err(MeasureFault::GainMoved)
        );
        // The second run's sweeps 1.5 dB quieter, its markers unchanged: the runs disagree.
        let mut mismatch = capture.clone();
        let gain = dbfs_to_linear(-1.5) as f32;
        for slot in 0..2 {
            let sweep_from = run2_start
                + ((TIMING_LEAD_SECONDS
                    + slot as f64 * TIMING_SLOT_SECONDS
                    + TIMING_MARKER_SECONDS
                    + 0.01)
                    * rate) as usize;
            let sweep_to = run2_start
                + ((TIMING_LEAD_SECONDS
                    + slot as f64 * TIMING_SLOT_SECONDS
                    + TIMING_MARKER_SECONDS
                    + TIMING_SWEEP_SECONDS
                    - 0.01)
                    * rate) as usize;
            for sample in &mut mismatch[sweep_from..sweep_to] {
                *sample *= gain;
            }
        }
        assert_eq!(
            decode_timing(&mismatch, rate, kind, 2),
            Err(MeasureFault::RepeatMismatch)
        );
    }

    #[test]
    fn hostile_captures_and_rates_never_panic_and_refuse() {
        let rate = 24_000.0;
        let channels = plan(&[Position::FrontLeft, Position::FrontRight]);
        let kind = MeasureKind::Timing { channels };
        let mut rng = Rng(0xdead_beef);
        let random: Vec<f32> = (0..20_000).map(|_| (rng.next() * 0.5) as f32).collect();
        for capture in [
            Vec::<f32>::new(),
            vec![0.0; 10],
            vec![0.5; 5_000],
            vec![f32::NAN; 100],
            vec![f32::INFINITY; 100],
            random.clone(),
        ] {
            assert!(decode_timing(&capture, rate, kind, 2).is_err());
            assert!(decode_bass(&capture, rate).is_err());
            let _ = check_clipping(&capture);
        }
        for bad_rate in [
            0.0,
            -48_000.0,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            1.0,
            7_999.0,
            384_001.0,
            1e30,
        ] {
            assert_eq!(
                decode_timing(&random, bad_rate, kind, 2),
                Err(MeasureFault::MarkerMissing),
                "{bad_rate}"
            );
            assert_eq!(
                decode_bass(&random, bad_rate),
                Err(MeasureFault::MarkerMissing),
                "{bad_rate}"
            );
        }
        // One run cannot be checked for repeat agreement: refused, never treated as agreeing.
        let single = synth_timing_capture(
            rate,
            &channels,
            1,
            &[(0.0, 0.0, None), (0.0, 0.0, None)],
            0.0,
            0.0,
            0.4,
        );
        assert_eq!(
            decode_timing(&single, rate, kind, 1),
            Err(MeasureFault::MarkerMissing)
        );
        assert!(decode_timing(&single, rate, kind, 2).is_err());
    }

    #[test]
    fn band_power_matches_a_sine_and_white_noise_without_an_n_over_nfft_bias() {
        let rate = 24_000.0;
        // 5000 samples is not a power of two: the old extra n/nfft factor would be 0.61 (−2.1 dB).
        let n = 5_000;
        let amplitude = 0.25_f64;
        let frequency = 1_500.0;
        let sine: Vec<f64> = (0..n)
            .map(|i| amplitude * (std::f64::consts::TAU * frequency * i as f64 / rate).sin())
            .collect();
        let power = band_power(&sine, rate, 1_000.0, 2_000.0);
        let expected = amplitude * amplitude / 2.0;
        assert!(
            (10.0 * (power / expected).log10()).abs() < 0.15,
            "{power} vs {expected}"
        );
        // White noise over the whole band: the mean square (DC bin excluded is negligible).
        let mut rng = Rng(0x1357_9bdf);
        let noise: Vec<f64> = (0..n).map(|_| rng.next() * 0.3).collect();
        let mean_square = noise.iter().map(|x| x * x).sum::<f64>() / n as f64;
        let whole = band_power(&noise, rate, 0.0, rate / 2.0);
        assert!(
            (10.0 * (whole / mean_square).log10()).abs() < 0.25,
            "{whole} vs {mean_square}"
        );
    }

    #[test]
    fn the_bass_grid_reaches_past_three_hundred_hertz_and_the_closing_marker_clears_the_sweep() {
        let grid = bass_grid();
        assert_eq!(grid.len(), 377);
        assert!(grid[0] >= 20.0);
        assert!(
            *grid.last().expect("grid") > 300.0,
            "the old 376 points stopped at 299.87 Hz: {}",
            grid.last().unwrap()
        );
        const {
            assert!(BASS_MARKER_END_SECONDS >= 4.650);
            assert!(
                BASS_MARKER_END_SECONDS
                    >= BASS_LEAD_SECONDS + BASS_SWEEP_SECONDS + SEGMENT_POST_SECONDS,
                "the closing marker must start after the sweep and its 40 ms post segment"
            );
            assert!(
                BASS_MARKER_END_SECONDS + MARKER_LENGTH_SECONDS <= BASS_LENGTH_SECONDS,
                "the closing marker fits the burst"
            );
        }
        // Pure generator: the post-sweep segment has no closing-marker click before 4.65 s.
        for frame in 0..(BASS_LENGTH_SECONDS * 48_000.0) as u64 {
            let t = frame as f64 / 48_000.0;
            if (BASS_LEAD_SECONDS + BASS_SWEEP_SECONDS + SWEEP_FADE_SECONDS
                ..BASS_MARKER_END_SECONDS)
                .contains(&t)
            {
                assert_eq!(
                    bass_burst_sample(Position::FrontLeft, frame, 48_000.0),
                    0.0,
                    "{t}"
                );
            }
        }
    }

    #[test]
    fn a_reflection_outside_the_direct_arrival_window_leaves_the_peak_arrival_alone() {
        let rate = 24_000.0;
        let channels = plan(&[Position::FrontLeft, Position::FrontRight]);
        let kind = MeasureKind::Timing { channels };
        // A reflection 5 ms after the direct sound, 6 dB down: outside the 3 ms two-arrival
        // window, so it is not a competing direct arrival, and the direct envelope peak gives
        // the same arrival as without it.
        let direct = synth_timing_capture(
            rate,
            &channels,
            2,
            &[(0.0, 0.0, None), (2.35, 0.0, None)],
            0.0,
            0.0,
            0.4,
        );
        let reflected = synth_timing_capture(
            rate,
            &channels,
            2,
            &[(0.0, 0.0, Some((5.0, 0.5))), (2.35, 0.0, Some((5.0, 0.5)))],
            0.0,
            0.0,
            0.4,
        );
        let a = decode_timing(&direct, rate, kind, 2).expect("direct");
        let b = decode_timing(&reflected, rate, kind, 2).expect("reflection outside 3 ms");
        for (direct, reflected) in a.readings.iter().zip(&b.readings) {
            assert_eq!(direct.position, reflected.position);
            assert!(
                (direct.level_db - reflected.level_db).abs() < 0.3,
                "{} vs {}",
                direct.level_db,
                reflected.level_db
            );
            assert!(
                (direct.delay_ms - reflected.delay_ms).abs() < 0.05,
                "{} vs {}",
                direct.delay_ms,
                reflected.delay_ms
            );
        }
        // A whole capture with its polarity inverted measures the same: the analytic envelope
        // is insensitive to the direct sound's sign.
        let inverted: Vec<f32> = direct.iter().map(|&sample| -sample).collect();
        let c = decode_timing(&inverted, rate, kind, 2).expect("inverted polarity");
        for (original, flipped) in a.readings.iter().zip(&c.readings) {
            assert!((original.level_db - flipped.level_db).abs() < 0.02);
            assert!((original.delay_ms - flipped.delay_ms).abs() < 0.02);
        }
    }

    #[test]
    fn timing_readings_carry_their_own_snr_and_the_marker_level() {
        let rate = 24_000.0;
        let channels = plan(&[Position::FrontLeft, Position::FrontRight]);
        let kind = MeasureKind::Timing { channels };
        let sims = [(0.0, 0.0, None), (0.0, -6.0, None)];
        let mut capture = synth_timing_capture(rate, &channels, 2, &sims, 0.0, 0.0005, 0.4);
        // Add noise only around the second slot's sweeps, making that channel's SNR visibly
        // worse than the reference's.
        let mut rng = Rng(0x2468_ace1);
        for run in 0..2 {
            let slot_start = 0.4
                + run as f64 * timing_burst_seconds(2)
                + TIMING_LEAD_SECONDS
                + TIMING_SLOT_SECONDS
                + TIMING_MARKER_SECONDS;
            let start = (slot_start * rate) as usize;
            let end = (start + (TIMING_SWEEP_SECONDS * rate) as usize).min(capture.len());
            for sample in &mut capture[start..end] {
                *sample += (rng.next() * 0.03) as f32;
            }
        }
        let result = decode_timing(&capture, rate, kind, 2).expect("both slots decode");
        assert_eq!(result.readings.len(), 2);
        assert!(
            result.readings[1].snr_db < result.readings[0].snr_db - 1.0,
            "{:?}",
            result.readings
        );
        assert!(
            (result.snr_db - result.readings[1].snr_db).abs() < 0.01,
            "result carries worst: {} vs {:?}",
            result.snr_db,
            result.readings
        );
        assert!(result.marker_db.is_finite());
    }

    /// A Gaussian bump in octaves, in dB, added to a flat room response.
    fn bass_bump(f: f64, fc: f64, db: f64, width_oct: f64) -> f64 {
        if f <= 0.0 || fc <= 0.0 {
            return 0.0;
        }
        let x = (f / fc).log2() / width_oct;
        db * (-0.5 * x * x).exp()
    }

    #[test]
    fn bass_measurement_finds_a_room_peak_and_refuses_noise_and_drift() {
        let rate = 24_000.0;
        let room = |f: f64| -> f64 {
            let db = bass_bump(f, 62.0, 6.0, 0.12) + bass_bump(f, 185.0, 4.0, 0.10);
            10.0_f64.powf(db / 20.0)
        };
        let capture = synth_bass_capture(rate, &room, 120.0, 0.0, 0.4);
        let position = decode_bass(&capture, rate).expect("synthetic bass capture decodes");
        assert_eq!(position.response_db.len(), BASS_GRID_POINTS);
        assert!(position.snr_db >= SNR_HARD_DB);
        let analysis = analyse_room(
            &[
                position.clone(),
                position.clone(),
                position.clone(),
                position.clone(),
                position,
            ],
            rate,
        )
        .expect("comparable room curves");
        assert!(!analysis.cuts.is_empty() && analysis.cuts.len() <= MOST_ROOM_CUTS);
        let grid = bass_grid();
        let peak = analysis
            .cuts
            .iter()
            .min_by(|a, b| {
                (a.fc - 62.0)
                    .abs()
                    .partial_cmp(&(b.fc - 62.0).abs())
                    .unwrap()
            })
            .unwrap();
        assert!((peak.fc - 62.0).abs() < 6.0, "{:?}", analysis.cuts);
        assert!(peak.gain_db <= -4.0 && peak.gain_db >= -12.0, "{peak:?}");
        assert!(ROOM_Q.contains(&peak.q));
        // Cuts only: the after curve is never above the before curve by more than rounding.
        for (before, after) in analysis.before_db.iter().zip(&analysis.after_db) {
            assert!(*after <= *before + 0.01, "{before} -> {after}");
        }
        assert_eq!(analysis.before_db.len(), grid.len());
        // Noise: below the hard SNR line.
        let noisy = synth_bass_capture(rate, &flat_bass, 0.0, 0.8, 0.4);
        match decode_bass(&noisy, rate) {
            Err(MeasureFault::TooNoisy { .. }) | Err(MeasureFault::Clipped) => {}
            other => panic!("expected noise refusal, got {other:?}"),
        }
        // A clock far out of limits: refused.
        let far = synth_bass_capture(rate, &flat_bass, 3_000.0, 0.0, 0.4);
        assert_eq!(decode_bass(&far, rate), Err(MeasureFault::Drift));
        // The microphone gain moved between the opening and closing markers of one bass
        // sweep: the closing marker is louder, so the capture is refused rather than decoded.
        let mut moved = synth_bass_capture(rate, &flat_bass, 0.0, 0.0, 0.4);
        let closing_start = ((0.4 + BASS_MARKER_END_SECONDS) * rate) as usize;
        let gain = dbfs_to_linear(1.0) as f32;
        for sample in &mut moved[closing_start..] {
            *sample *= gain;
        }
        assert_eq!(decode_bass(&moved, rate), Err(MeasureFault::GainMoved));
    }

    #[test]
    fn a_speaker_s_own_roll_off_is_no_room_peak() {
        // A sound bass-reflex speaker: a fourth-order Butterworth high-pass, nothing resonating.
        for corner in [30.0, 45.0, 55.0, 65.0, 80.0, 100.0, 150.0] {
            let response_db = bass_grid()
                .iter()
                .map(|&f| (-10.0 * (1.0 + (corner / f).powi(8)).log10()) as f32)
                .collect();
            let position = BassPosition {
                response_db,
                snr_db: 35.0,
                marker_db: 0.0,
            };
            let analysis = analyse_room(&vec![position; 5], 48_000.0).expect("comparable curves");
            assert!(analysis.cuts.is_empty(), "{corner} Hz: {:?}", analysis.cuts);
        }
    }

    #[test]
    fn the_room_analyser_power_averages_positions_ignores_dips_and_spaces_cuts() {
        // Synthetic curves directly on the grid: one position has a +11 dB peak at 55 Hz, the
        // others a flat response; a dip at 110 Hz must be ignored, and two peaks closer than
        // 1/3 octave keep only the stronger.
        let grid = bass_grid();
        let curve = |peaks: &[(f64, f64, f64)]| -> BassPosition {
            let response_db = grid
                .iter()
                .map(|&f| {
                    let mut db = bass_bump(f, 55.0, 0.0, 0.1);
                    for &(fc, height, width) in peaks {
                        db += bass_bump(f, fc, height, width);
                    }
                    db as f32
                })
                .collect();
            BassPosition {
                response_db,
                snr_db: 35.0,
                marker_db: 0.0,
            }
        };
        let strong = curve(&[(55.0, 11.0, 0.10)]);
        let flat = curve(&[]);
        let positions = vec![strong, flat.clone(), flat.clone(), flat.clone(), flat];
        let analysis = analyse_room(&positions, 48_000.0).expect("comparable room curves");
        assert_eq!(analysis.cuts.len(), 1, "{:?}", analysis.cuts);
        assert!(
            (analysis.cuts[0].fc - 55.0).abs() < 3.0,
            "{:?}",
            analysis.cuts
        );
        assert!(analysis.cuts[0].gain_db <= -4.0 && analysis.cuts[0].gain_db >= -12.0);
        // Power average, not dB average: at the peak, 10·log10((10^1.1 + 4)/5) dB above flat.
        let index = grid
            .iter()
            .position(|&f| (f - 55.0).abs() < 0.2)
            .expect("grid has 55 Hz");
        let expected = 10.0 * ((10.0_f64.powf(1.1) + 4.0) / 5.0).log10();
        assert!(
            (f64::from(analysis.before_db[index]) - expected).abs() < 0.15,
            "{} vs {expected}",
            analysis.before_db[index]
        );
        // A dip is ignored.
        let dipped = curve(&[(85.0, -9.0, 0.12)]);
        let analysis = analyse_room(
            &[
                dipped.clone(),
                dipped.clone(),
                dipped.clone(),
                dipped.clone(),
                dipped,
            ],
            48_000.0,
        )
        .expect("comparable room curves");
        assert!(analysis.cuts.is_empty());
        // Two peaks closer than a third of an octave: only the stronger one is kept.
        let close = curve(&[(60.0, 6.0, 0.06), (68.0, 10.0, 0.06)]);
        let analysis = analyse_room(
            &[
                close.clone(),
                close.clone(),
                close.clone(),
                close.clone(),
                close,
            ],
            48_000.0,
        )
        .expect("comparable room curves");
        assert!(analysis.cuts.len() <= 1, "{:?}", analysis.cuts);
        if let Some(cut) = analysis.cuts.first() {
            assert!((cut.fc - 68.0).abs() < 3.0, "{cut:?}");
        }
        // Never more than six cuts, spaced at least 1/3 octave.
        let many_peaks = [
            (35.0, 8.0),
            (48.0, 7.0),
            (66.0, 9.0),
            (90.0, 6.0),
            (122.0, 7.0),
            (168.0, 8.0),
            (230.0, 6.0),
        ];
        let many = curve(&many_peaks.map(|(fc, h)| (fc, h, 0.045)));
        let analysis = analyse_room(
            &[many.clone(), many.clone(), many.clone(), many.clone(), many],
            48_000.0,
        )
        .expect("comparable room curves");
        assert!(analysis.cuts.len() <= MOST_ROOM_CUTS);
        for pair in analysis.cuts.windows(2) {
            assert!((pair[0].fc / pair[1].fc).log2().abs() >= 1.0 / 3.0 - 0.02);
        }
        for cut in &analysis.cuts {
            assert!(cut.gain_db <= 0.0 && cut.gain_db >= -12.0);
            assert!(ROOM_FC_HZ.contains(&cut.fc));
            assert!(ROOM_Q.contains(&cut.q));
        }
        // No response data: neutral, no panic.
        let empty = analyse_room(&[], 48_000.0).expect("no curves is neutral");
        assert!(empty.cuts.is_empty());
        // Marker levels moved by a physical step around the seat are normalised away, not
        // refused; a gross change or a missing marker refuses the curves.
        let shifted = |marker_db: f32, offset_db: f32| {
            let mut position = curve(&[]);
            position.marker_db = marker_db;
            for value in &mut position.response_db {
                *value += offset_db;
            }
            position
        };
        let mut walked = vec![
            shifted(0.0, 0.0),
            shifted(0.0, 0.0),
            shifted(0.0, 0.0),
            shifted(0.0, 0.0),
            shifted(0.0, 0.0),
        ];
        walked[2] = shifted(2.0, 2.0);
        walked[4] = shifted(-1.5, -1.5);
        let analysis = analyse_room(&walked, 48_000.0).expect("within the move tolerance");
        assert!(
            analysis.before_db.iter().all(|&value| value.abs() < 0.05),
            "the marker shift cancelled: {:?}",
            analysis.before_db[0]
        );
        let gross = [
            shifted(0.0, 0.0),
            shifted(0.0, 0.0),
            shifted(0.0, 0.0),
            shifted(0.0, 0.0),
            shifted(MAX_POSITION_MARKER_DB as f32 + 1.0, 7.0),
        ];
        assert_eq!(
            analyse_room(&gross, 48_000.0).unwrap_err(),
            MeasureFault::GainMoved
        );
        let missing = [
            shifted(f32::NAN, 0.0),
            shifted(0.0, 0.0),
            shifted(0.0, 0.0),
            shifted(0.0, 0.0),
            shifted(0.0, 0.0),
        ];
        assert_eq!(
            analyse_room(&missing, 48_000.0).unwrap_err(),
            MeasureFault::GainMoved
        );
        let mut wrong = shifted(0.0, 0.0);
        wrong.response_db.pop();
        assert_eq!(
            analyse_room(
                &[
                    wrong,
                    shifted(0.0, 0.0),
                    shifted(0.0, 0.0),
                    shifted(0.0, 0.0),
                    shifted(0.0, 0.0)
                ],
                48_000.0
            )
            .unwrap_err(),
            MeasureFault::Interrupted
        );
    }

    #[test]
    fn a_measurement_outcome_carries_readings() {
        // The core outcome type compiles with both variants; no device is touched.
        let channels = plan(&[Position::FrontLeft, Position::FrontRight]);
        let kind = MeasureKind::Timing { channels };
        let frame = 0_u64;
        let plan_channels = match kind {
            MeasureKind::Timing { channels } => channels,
            _ => [None; TIMING_GROUP],
        };
        let _ = timing_sample_for_position(Position::FrontLeft, &plan_channels, frame, 48_000.0);
        let outcome = MeasureOutcome::Timing(TimingResult {
            readings: Vec::new(),
            snr_db: 40.0,
            marker_db: -12.0,
        });
        assert!(matches!(outcome, MeasureOutcome::Timing(_)));
    }
}
