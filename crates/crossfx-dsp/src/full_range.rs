//! The full-range correction (R-2): the signal that measures the front pair from 150 Hz to 16 kHz,
//! the decoder of its recording, and the few wide filters that follow from five places.
//!
//! **The signal** ([`sample`]), 8 s: a restart marker on `FL`, a 3.2 s sweep on `FL`, a third of a
//! second for the room to fall quiet, the same sweep on `FR`, and a closing marker on `FL`. One
//! speaker plays at a time, at the level of the other measurements.
//!
//! **The decoder** ([`decode`]) gives each speaker's power in twelfths of an octave on [`grid`],
//! through a window on its impulse response that keeps the room's early answer and drops the rest
//! of the recording's noise.
//!
//! **The correction** ([`analyse`]) only makes sense with the microphone's own response taken out
//! (`crossfx_core::mic_file`), and knows nothing outside the range of that file. It does not make
//! the speakers flat: their own even slope is the target, and what stands out of it by more than
//! [`DEAD_ZONE_DB`] is moved [`SHARE`] of the way back, by at most six wide filters a side. Where
//! the places differ much it is the room that is heard and not the speaker, and nothing is done.
//!
//! Everything but [`sample`] is the control side's, and allocates.

use crossfx_core::calibration::{
    FilterKind, FullReading, MOST_RESPONSE_FILTERS, MeasureFault, Position, RESPONSE_FC_HZ,
    RESPONSE_GAIN_DB, ResponseFilter, ResponseSpec,
};

use crate::correction::{Coeffs, filters_db};
use crate::measure::{
    self, Complex, MARKER_LENGTH_SECONDS, MAX_GAIN_MOVED_DB, SNR_HARD_DB, band_power, fit_markers,
    frames_ceil, frames_rounded, marker_sample, sweep_sample, transfer_spectrum, valid_rate,
};

pub const MARKER_START_SECONDS: f64 = 0.050;
/// The two sweeps, left first, and how long each lasts.
pub const LEFT_SWEEP_SECONDS: f64 = 0.600;
pub const RIGHT_SWEEP_SECONDS: f64 = 4.130;
pub const SWEEP_SECONDS: f64 = 3.200;
pub const MARKER_END_SECONDS: f64 = 7.660;
/// The whole signal.
pub const LENGTH_SECONDS: f64 = 8.000;
/// The sweeps' range, Hz.
pub const LOW_HZ: f64 = 150.0;
pub const HIGH_HZ: f64 = 16_000.0;

/// Whether the sweeps can be played at `rate`: a device of a low rate has no 16 kHz.
#[must_use]
pub fn fits(rate: f64) -> bool {
    HIGH_HZ <= 0.45 * rate
}

/// One sample of the signal on the channel at `position`, `frame` frames in: worked out from the
/// frame's number alone, for the audio thread.
#[must_use]
pub fn sample(position: Position, frame: u64, rate: f64) -> f32 {
    if rate <= 0.0 {
        return 0.0;
    }
    let t = frame as f64 / rate;
    let within = |start: f64, length: f64| (start..start + length).contains(&t);
    let sweep = match position {
        Position::FrontLeft => LEFT_SWEEP_SECONDS,
        Position::FrontRight => RIGHT_SWEEP_SECONDS,
        _ => return 0.0,
    };
    if within(sweep, SWEEP_SECONDS) {
        return sweep_sample(t - sweep, SWEEP_SECONDS, LOW_HZ, HIGH_HZ) as f32;
    }
    if position == Position::FrontLeft {
        for marker in [MARKER_START_SECONDS, MARKER_END_SECONDS] {
            if within(marker, MARKER_LENGTH_SECONDS) {
                return marker_sample(t - marker) as f32;
            }
        }
    }
    0.0
}

/// Points per octave of [`grid`].
const STEPS: usize = 12;
/// The points of [`grid`]: from 198 Hz to 15.1 kHz, inside the sweeps' own ends.
pub const GRID_POINTS: usize = 76;
const FIRST_STEP: i32 = -28;
/// The fewest points of a reading, up to 5.3 kHz: a recording of a low rate has no more.
const FEWEST_POINTS: usize = 58;

/// The frequencies of a [`FullReading`], Hz: twelve an octave, 1 kHz one of them, as the
/// microphone's file is kept.
#[must_use]
pub fn grid() -> Vec<f64> {
    (0..GRID_POINTS as i32)
        .map(|point| 1_000.0 * 2.0_f64.powf(f64::from(FIRST_STEP + point) / STEPS as f64))
        .collect()
}

/// A sweep's recording starts this long before it and goes on this long after it.
const BEFORE_SECONDS: f64 = 0.040;
const AFTER_SECONDS: f64 = 0.250;
/// The window on the impulse response, seconds from the marker's own arrival, on either side: up
/// to 20 ms earlier than it (the other speaker may be nearer), and the room's first 150 ms.
const WINDOW: [f64; 4] = [-0.030, -0.020, 0.150, 0.220];

fn window_at(t: f64) -> f64 {
    let half = |share: f64| 0.5 - 0.5 * (std::f64::consts::PI * share.clamp(0.0, 1.0)).cos();
    half((t - WINDOW[0]) / (WINDOW[1] - WINDOW[0]))
        * half((WINDOW[3] - t) / (WINDOW[3] - WINDOW[2]))
}

/// Half the width, in frames, of the interpolation of [`between_frames`].
const REACH: usize = 16;

/// `length` frames of `capture` from `start` on, `ratio` of its frames apart. A windowed sinc: the
/// straight line the other measurements use between two frames takes 2 dB off 10 kHz, which would
/// be taken for the speaker's.
fn between_frames(
    capture: &[f64],
    start: f64,
    ratio: f64,
    length: usize,
) -> Result<Vec<f64>, MeasureFault> {
    let end = start + ratio * length as f64 + REACH as f64;
    let whole = start.is_finite() && start >= 0.0 && ratio.is_finite() && ratio > 0.0;
    if !whole || end >= capture.len() as f64 {
        return Err(MeasureFault::Interrupted);
    }
    let pi = std::f64::consts::PI;
    Ok((0..length)
        .map(|frame| {
            let at = start + ratio * frame as f64;
            let (whole, part) = (at.floor() as usize, at.fract());
            if part < 1e-9 {
                return capture.get(whole).copied().unwrap_or(0.0);
            }
            let sine = (pi * part).sin() / pi;
            let mut sum = 0.0;
            for tap in 0..2 * REACH {
                // Frames `whole - REACH + 1 ..= whole + REACH`.
                let Some(&value) = (whole + 1 + tap)
                    .checked_sub(REACH)
                    .and_then(|index| capture.get(index))
                else {
                    continue;
                };
                let away = part + REACH as f64 - 1.0 - tap as f64;
                let window = 0.5 + 0.5 * (pi * away / REACH as f64).cos();
                // sin(π·away), which alternates from frame to frame.
                let sign = if (tap + REACH) % 2 == 1 { 1.0 } else { -1.0 };
                sum += value * window * sign * sine / away;
            }
            sum
        })
        .collect())
}

/// When a sweep passes `hz`, seconds from its start.
fn passes(hz: f64) -> f64 {
    SWEEP_SECONDS * (hz / LOW_HZ).ln() / (HIGH_HZ / LOW_HZ).ln()
}

/// One place's recording as both speakers' responses.
///
/// # Errors
/// [`MeasureFault`]: a clipped, noisy or incomplete recording, a clock out of limits, a gain that
/// moved.
pub fn decode(capture: &[f32], rate: f64) -> Result<FullReading, MeasureFault> {
    if capture.is_empty() || !valid_rate(rate) {
        return Err(MeasureFault::MarkerMissing);
    }
    measure::check_clipping(capture)?;
    let samples: Vec<f64> = capture.iter().map(|&value| f64::from(value)).collect();
    let nominal = [MARKER_START_SECONDS, MARKER_END_SECONDS];
    let fit = fit_markers(&samples, rate, &nominal, None)?;
    let [opening, closing] = fit.envs[..] else {
        return Err(MeasureFault::MarkerMissing);
    };
    // From here on the time is the opening marker's.
    let since = |seconds: f64| seconds - MARKER_START_SECONDS;
    let end = since(RIGHT_SWEEP_SECONDS) + SWEEP_SECONDS + AFTER_SECONDS + 0.01;
    let length = frames_ceil(end, rate).ok_or(MeasureFault::Interrupted)?;
    let y = between_frames(&samples, fit.a, fit.ratio, length)?;
    let part = |from: f64, to: f64| -> Result<&[f64], MeasureFault> {
        (frames_rounded(from, rate).zip(frames_rounded(to, rate)))
            .and_then(|(from, to)| y.get(from..to))
            .ok_or(MeasureFault::Interrupted)
    };
    // The silence is heard twice, before the left sweep and between the two, and each band takes the
    // quieter: in the first the room still rings with the marker's 1 kHz, in the second with the
    // left sweep's top. What rings grows with the volume, so taken for noise it would ask for more
    // of it without end. Before the marker there is no silence to rely on: music may play there.
    let quiet = [part(0.15, 0.50)?, part(3.80, 4.05)?];
    let grid = grid();
    let points = grid.iter().take_while(|&&hz| hz <= 0.45 * rate).count();
    if points < FEWEST_POINTS {
        return Err(MeasureFault::Interrupted);
    }
    let top = grid[points - 1].min(12_000.0);
    let mut snr_db = f64::INFINITY;
    let mut sides = [Vec::new(), Vec::new()];
    for (side, sweep) in sides
        .iter_mut()
        .zip([LEFT_SWEEP_SECONDS, RIGHT_SWEEP_SECONDS])
    {
        let sweep = since(sweep);
        // Each band while the sweep is in it, against the same band of the silence.
        for (low, high) in [(200.0, 800.0), (800.0, 3_000.0), (3_000.0, top)] {
            let heard = part(sweep + passes(low), sweep + passes(high) + 0.03)?;
            let noise = (quiet.map(|quiet| band_power(quiet, rate, low, high)))
                .into_iter()
                .fold(f64::INFINITY, f64::min)
                .max(1e-30);
            let signal = band_power(heard, rate, low, high);
            snr_db = snr_db.min(10.0 * ((signal - noise).max(1e-30) / noise).log10());
        }
        let heard = part(
            sweep - BEFORE_SECONDS,
            sweep + SWEEP_SECONDS + AFTER_SECONDS,
        )?;
        *side = response(heard, rate, &grid[..points]).ok_or(MeasureFault::Interrupted)?;
    }
    if !snr_db.is_finite() || snr_db < f64::from(SNR_HARD_DB) {
        return Err(MeasureFault::TooNoisy {
            snr_db: if snr_db.is_finite() {
                snr_db as f32
            } else {
                -60.0
            },
        });
    }
    let moved_db = 20.0 * (closing / opening).log10();
    if !moved_db.is_finite() || moved_db.abs() > MAX_GAIN_MOVED_DB {
        return Err(MeasureFault::GainMoved);
    }
    let [left_db, right_db] = sides;
    Ok(FullReading {
        left_db,
        right_db,
        snr_db: snr_db as f32,
    })
}

/// The power in twelfths of an octave, dB, of the sweep recorded in `heard`.
fn response(heard: &[f64], rate: f64, grid: &[f64]) -> Option<Vec<f32>> {
    let ideal: Vec<f64> = (0..frames_rounded(SWEEP_SECONDS, rate)?)
        .map(|frame| sweep_sample(frame as f64 / rate, SWEEP_SECONDS, LOW_HZ, HIGH_HZ))
        .collect();
    let room = frames_ceil(-WINDOW[0], rate)?;
    let (mut impulse, fft) = transfer_spectrum(heard, &ideal, heard.len().checked_add(room)?);
    fft.run(&mut impulse, true);
    let before = frames_rounded(BEFORE_SECONDS, rate)? as f64;
    let size = fft.n as f64;
    for (frame, value) in impulse.iter_mut().enumerate() {
        // Before the segment's own start the impulse response is at the transform's end.
        let frame = frame as f64;
        let frame = if frame > 0.5 * size {
            frame - size
        } else {
            frame
        };
        *value = Complex::new(value.re * window_at((frame - before) / rate), 0.0);
    }
    fft.run(&mut impulse, false);
    let half = 2.0_f64.powf(0.5 / STEPS as f64);
    let curve = grid.iter().map(|hz| {
        let bin = |hz: f64| (hz * size / rate).round() as usize;
        let band = impulse.get(bin(hz / half)..=bin(hz * half))?;
        let power = band.iter().map(|value| value.norm2()).sum::<f64>() / band.len() as f64;
        Some((10.0 * power.max(1e-30).log10()) as f32)
    });
    curve.collect()
}

/// What stands out of the target by less than this is left alone, dB; the rest is moved this
/// share of the way.
pub const DEAD_ZONE_DB: f64 = 1.5;
pub const SHARE: f64 = 0.7;
/// Where the places differ by more than this (one standard deviation, dB) nothing is done.
pub const MOST_SPREAD_DB: f64 = 4.0;
/// The target's slope, dB an octave: a speaker in a room falls by up to this much, and a target
/// that rises or falls steeper would keep a fault.
const SLOPE_DB: (f64, f64) = (-1.5, 0.0);
/// A correction has to take at least this much off a side's mean error, dB.
const LEAST_GAIN_DB: f64 = 0.2;
/// The least gain worth a filter, dB, and the widths tried.
const LEAST_FILTER_DB: f64 = 0.5;
const WIDTHS: [f64; 5] = [0.5, 0.7, 1.0, 1.4, 2.0];
/// The rate the filters are fitted at. The highest of them is at 10 kHz: other rates play them
/// nearly alike.
const FIT_RATE: f64 = 48_000.0;

/// What five places say of the front pair.
#[derive(Clone, Debug, PartialEq)]
pub struct Analysis {
    /// The filters, each side its own; [`ResponseSpec::is_neutral`] when there is nothing to do.
    pub spec: ResponseSpec,
    /// The range looked at, Hz, and its points.
    pub low_hz: f32,
    pub high_hz: f32,
    pub hz: Vec<f32>,
    /// Left and right against the target, dB, as measured and with the filters.
    pub before_db: [Vec<f32>; 2],
    pub after_db: [Vec<f32>; 2],
    /// Part of the range was left alone because the places differ too much there.
    pub places_differ: bool,
}

impl Analysis {
    /// Whether it changes anything.
    #[must_use]
    pub fn corrects(&self) -> bool {
        !self.spec.is_neutral()
    }
}

/// The mean of `values` within half an octave around `point`.
fn smooth(values: &[f64], point: usize) -> f64 {
    let around = STEPS / 4;
    let near = &values[point.saturating_sub(around)..(point + around + 1).min(values.len())];
    near.iter().sum::<f64>() / near.len() as f64
}

/// The correction `readings` ask for, one from each place, with `excess_db` of the microphone taken
/// off (`crossfx_core::mic_file::MicCalibration::excess_db`). `None` for readings that are not
/// whole, or with too little of the range between them and the microphone's file.
#[must_use]
pub fn analyse(
    readings: &[FullReading],
    excess_db: impl Fn(f32) -> Option<f32>,
) -> Option<Analysis> {
    let points = readings
        .iter()
        .flat_map(|reading| [reading.left_db.len(), reading.right_db.len()])
        .min()
        .filter(|points| (FEWEST_POINTS..=GRID_POINTS).contains(points))?;
    // What both the sweeps and the file know, and the part of it that may be corrected.
    let known: Vec<(usize, f64, f64)> = (grid().into_iter().take(points).enumerate())
        .filter_map(|(point, hz)| Some((point, hz, f64::from(excess_db(hz as f32)?))))
        .filter(|(_, _, excess)| excess.is_finite())
        .collect();
    let used: Vec<usize> = (known.iter().enumerate())
        .filter(|(_, (_, hz, _))| RESPONSE_FC_HZ.contains(&(*hz as f32)))
        .map(|(at, _)| at)
        .collect();
    // Two octaves at the least: less says nothing of a slope.
    if used.len() < 2 * STEPS {
        return None;
    }
    let hz: Vec<f64> = used.iter().map(|&at| known[at].1).collect();
    let mut curves = [Vec::new(), Vec::new()];
    let mut even = vec![true; hz.len()];
    for (side, curve) in curves.iter_mut().enumerate() {
        // Each place against its own mean: it is the shape that is compared.
        let places: Vec<Vec<f64>> = readings
            .iter()
            .map(|reading| {
                let heard = if side == 0 {
                    &reading.left_db
                } else {
                    &reading.right_db
                };
                let own: Vec<f64> = (known.iter())
                    .map(|&(point, _, excess)| f64::from(heard[point]) - excess)
                    .collect();
                let mean = used.iter().map(|&at| own[at]).sum::<f64>() / used.len() as f64;
                own.iter().map(|value| value - mean).collect()
            })
            .collect();
        if places.iter().flatten().any(|value| !value.is_finite()) {
            return None;
        }
        let count = places.len() as f64;
        let power: Vec<f64> = (0..known.len())
            .map(|at| {
                let sum: f64 = places.iter().map(|own| 10.0_f64.powf(own[at] / 10.0)).sum();
                sum / count
            })
            .collect();
        *curve = (used.iter())
            .map(|&at| 10.0 * smooth(&power, at).max(1e-30).log10())
            .collect();
        for (even, &at) in even.iter_mut().zip(&used) {
            let here: Vec<f64> = places.iter().map(|own| smooth(own, at)).collect();
            let mean = here.iter().sum::<f64>() / count;
            let spread = here.iter().map(|value| (value - mean).powi(2)).sum::<f64>() / count;
            *even &= spread.sqrt() <= MOST_SPREAD_DB;
        }
    }
    against_target(&mut curves, &hz, &even);
    let shapes = Shapes::new(&hz);
    let mut filters = [Vec::new(), Vec::new()];
    let mut after = curves.clone();
    for side in 0..2 {
        let wanted: Vec<f64> = (curves[side].iter().zip(&even))
            .map(|(&off, &even)| {
                if even && off.abs() > DEAD_ZONE_DB {
                    -SHARE * off
                } else {
                    0.0
                }
            })
            .collect();
        let found = shapes.fit(&wanted);
        let coeffs: Vec<Coeffs> = found.iter().map(coeffs_of).collect();
        let moved: Vec<f64> = (curves[side].iter().zip(&hz))
            .map(|(off, &hz)| off + filters_db(&coeffs, hz, FIT_RATE))
            .collect();
        // Better on the whole, or not at all.
        if error(&moved, &even) <= error(&curves[side], &even) - LEAST_GAIN_DB {
            filters[side] = found;
            after[side] = moved;
        }
    }
    let as_f32 = |curve: Vec<f64>| curve.into_iter().map(|value| value as f32).collect();
    Some(Analysis {
        spec: ResponseSpec::new(&filters[0], &filters[1])?,
        low_hz: *hz.first()? as f32,
        high_hz: *hz.last()? as f32,
        before_db: curves.map(as_f32),
        after_db: after.map(as_f32),
        places_differ: even.contains(&false),
        hz: hz.into_iter().map(|hz| hz as f32).collect(),
    })
}

/// The mean error, dB, over the points where the places agree.
fn error(off: &[f64], even: &[bool]) -> f64 {
    let (mut sum, mut count) = (0.0, 0.0);
    for (off, _) in off.iter().zip(even).filter(|(_, even)| **even) {
        sum += off * off;
        count += 1.0;
    }
    (sum / f64::max(count, 1.0)).sqrt()
}

/// Turn both `curves` into their distance from the target: a straight line over the logarithm of
/// the frequency, of one slope for both sides and each side's own height.
fn against_target(curves: &mut [Vec<f64>; 2], hz: &[f64], even: &[bool]) {
    let octaves: Vec<f64> = hz.iter().map(|hz| (hz / 1_000.0).log2()).collect();
    // Of an even part too small to stand for the whole, the whole is taken.
    let enough = even.iter().filter(|even| **even).count() >= STEPS;
    let counts = |point: usize| !enough || even[point];
    let mean = |values: &[f64]| {
        let kept: Vec<f64> = (0..values.len())
            .filter(|&point| counts(point))
            .map(|point| values[point])
            .collect();
        kept.iter().sum::<f64>() / kept.len().max(1) as f64
    };
    let middle = mean(&octaves);
    let heights = [mean(&curves[0]), mean(&curves[1])];
    let (mut along, mut across) = (0.0, 0.0);
    for (curve, height) in curves.iter().zip(heights) {
        for point in (0..hz.len()).filter(|&point| counts(point)) {
            let away = octaves[point] - middle;
            along += away * (curve[point] - height);
            across += away * away;
        }
    }
    let slope = if across > 0.0 { along / across } else { 0.0 };
    let slope = slope.clamp(SLOPE_DB.0, SLOPE_DB.1);
    for (curve, height) in curves.iter_mut().zip(heights) {
        for (value, octave) in curve.iter_mut().zip(&octaves) {
            *value -= height + slope * (octave - middle);
        }
    }
}

fn coeffs_of(filter: &ResponseFilter) -> Coeffs {
    let (fc, gain) = (f64::from(filter.fc), f64::from(filter.gain_db));
    Coeffs::design(FilterKind::Peak, fc, gain, f64::from(filter.q), FIT_RATE)
}

/// Every peak that may be used, and how much of its gain is felt at each point: a peak's response
/// in decibels is all but proportional to its gain.
struct Shapes {
    peaks: Vec<(ResponseFilter, Vec<f64>)>,
}

impl Shapes {
    fn new(hz: &[f64]) -> Self {
        /// Where the shapes are taken, dB: the middle of what is used.
        const AT_DB: f64 = 3.0;
        let peaks = hz
            .iter()
            .flat_map(|&fc| WIDTHS.map(|q| (fc, q)))
            .map(|(fc, q)| {
                // Three digits: what a person would write.
                let digit = 10.0_f64.powf(fc.log10().floor() - 2.0);
                let fc = (fc / digit).round() * digit;
                let peak = Coeffs::design(FilterKind::Peak, fc, AT_DB, q, FIT_RATE);
                let shape = (hz.iter())
                    .map(|&hz| filters_db(&[peak], hz, FIT_RATE) / AT_DB)
                    .collect();
                let filter = ResponseFilter {
                    fc: (fc as f32).clamp(*RESPONSE_FC_HZ.start(), *RESPONSE_FC_HZ.end()),
                    gain_db: 0.0,
                    q: q as f32,
                };
                (filter, shape)
            })
            .collect();
        Self { peaks }
    }

    /// The gain at which `shape` takes most off `rest`.
    fn gain(rest: &[f64], shape: &[f64]) -> f64 {
        let along: f64 = rest
            .iter()
            .zip(shape)
            .map(|(rest, reach)| rest * reach)
            .sum();
        let across: f64 = shape.iter().map(|reach| reach * reach).sum();
        let gain = if across > 0.0 { along / across } else { 0.0 };
        gain.clamp(
            f64::from(*RESPONSE_GAIN_DB.start()),
            f64::from(*RESPONSE_GAIN_DB.end()),
        )
    }

    /// At most six peaks whose sum comes close to `wanted`, and raises no point by more than one
    /// peak may.
    fn fit(&self, wanted: &[f64]) -> Vec<ResponseFilter> {
        let most = f64::from(*RESPONSE_GAIN_DB.end());
        let squares = |rest: &[f64]| rest.iter().map(|value| value * value).sum::<f64>();
        let mut chosen: Vec<(usize, f64)> = Vec::new();
        let rest_of = |chosen: &[(usize, f64)], without: Option<usize>| -> Vec<f64> {
            let mut rest = wanted.to_vec();
            for (at, &(peak, gain)) in chosen.iter().enumerate() {
                if Some(at) != without {
                    for (rest, reach) in rest.iter_mut().zip(&self.peaks[peak].1) {
                        *rest -= gain * reach;
                    }
                }
            }
            rest
        };
        while chosen.len() < MOST_RESPONSE_FILTERS {
            let rest = rest_of(&chosen, None);
            let best = (self.peaks.iter().enumerate())
                .map(|(peak, (_, shape))| {
                    let gain = Self::gain(&rest, shape);
                    let left: Vec<f64> = (rest.iter().zip(shape))
                        .map(|(rest, reach)| rest - gain * reach)
                        .collect();
                    (peak, gain, squares(&left))
                })
                .min_by(|a, b| a.2.total_cmp(&b.2));
            let Some((peak, gain, _)) = best.filter(|best| best.1.abs() >= LEAST_FILTER_DB) else {
                break;
            };
            chosen.push((peak, gain));
            // Together with the new one the others' best gains are other ones.
            for _ in 0..10 {
                for at in 0..chosen.len() {
                    let rest = rest_of(&chosen, Some(at));
                    chosen[at].1 = Self::gain(&rest, &self.peaks[chosen[at].0].1);
                }
            }
        }
        // Raises that add up are turned down together.
        let highest = (0..wanted.len())
            .map(|point| {
                (chosen.iter())
                    .map(|&(peak, gain)| gain * self.peaks[peak].1[point])
                    .sum::<f64>()
            })
            .fold(0.0, f64::max);
        let less = if highest > most { most / highest } else { 1.0 };
        chosen
            .into_iter()
            .map(|(peak, gain)| {
                let gain = if gain > 0.0 { gain * less } else { gain };
                // Towards nothing: rounding never raises a point further.
                let gain_db = ((gain * 10.0).trunc() / 10.0) as f32;
                ResponseFilter {
                    gain_db,
                    ..self.peaks[peak].0
                }
            })
            .filter(|filter| f64::from(filter.gain_db.abs()) >= 0.3)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::correction::filters_db;
    use crate::side_eq::verify_response;
    use crate::subwoofer::tests::{Path, record};

    const RATE: f64 = 48_000.0;

    /// A speaker and a room, or a microphone, as peaks: `(Hz, dB, Q)`.
    type Peaks = Vec<(f64, f64, f64)>;

    fn shape(peaks: &Peaks, hz: f64) -> f64 {
        crate::subwoofer::tests::peaks_db(peaks, hz)
    }

    struct Room {
        left: Peaks,
        right: Peaks,
        mic: Peaks,
        noise: f64,
        ppm: f64,
    }

    impl Room {
        /// What the microphone records at `place`, whose echoes differ from the others'.
        fn capture(&self, place: usize, rate: f64) -> Vec<f32> {
            let signal = |position: Position| -> Vec<f64> {
                (0..(LENGTH_SECONDS * rate) as u64)
                    .map(|frame| f64::from(sample(position, frame, rate)))
                    .collect()
            };
            let place = place as f64;
            let path = |side: f64| Path {
                echoes: vec![
                    (3.1 + 0.9 * place + 0.4 * side, 0.3),
                    (7.7 + 1.3 * place - 0.7 * side, -0.25),
                    (19.0 + 2.1 * place, 0.15),
                ],
                peaks: [
                    if side == 0.0 { &self.left } else { &self.right },
                    &self.mic,
                ]
                .into_iter()
                .flatten()
                .copied()
                .collect(),
                ..Path::plain(7.0 + 0.3 * side * place, -18.0)
            };
            record(
                &[
                    (signal(Position::FrontLeft), path(0.0)),
                    (signal(Position::FrontRight), path(1.0)),
                ],
                rate,
                self.ppm,
                self.noise,
                0.4,
            )
        }

        fn read(&self) -> Vec<FullReading> {
            (0..5)
                .map(|place| decode(&self.capture(place, RATE), RATE).expect("it reads"))
                .collect()
        }
    }

    fn whole(_: f32) -> Option<f32> {
        Some(0.0)
    }

    /// A reading of `left` and `right`, dB at each frequency.
    fn made_up(left: impl Fn(f64) -> f64, right: impl Fn(f64) -> f64) -> FullReading {
        FullReading {
            left_db: grid().iter().map(|&hz| left(hz) as f32).collect(),
            right_db: grid().iter().map(|&hz| right(hz) as f32).collect(),
            snr_db: 40.0,
        }
    }

    #[test]
    fn the_signal_is_one_speaker_at_a_time_and_as_long_and_loud_as_it_says() {
        for rate in [44_100.0, 48_000.0, 192_000.0] {
            assert!(fits(rate));
            let peak = 10.0_f64.powf(measure::SWEEP_PEAK_DBFS / 20.0);
            let frames = (LENGTH_SECONDS * rate).round() as u64;
            let mut sums = [0.0_f64; 2];
            for frame in 0..frames + 100 {
                let pair = [Position::FrontLeft, Position::FrontRight]
                    .map(|position| f64::from(sample(position, frame, rate)));
                assert!(pair[0] == 0.0 || pair[1] == 0.0);
                assert!(pair.iter().all(|value| value.abs() <= peak));
                assert_eq!(sample(Position::Lfe, frame, rate), 0.0);
                assert!(frame < frames || pair == [0.0; 2]);
                sums[0] += pair[0] * pair[0];
                sums[1] += pair[1] * pair[1];
            }
            let rms = 10.0 * (sums[1] / (SWEEP_SECONDS * rate)).log10();
            assert!((rms - measure::SWEEP_LEVEL_DBFS).abs() < 0.1, "{rms}");
            assert!(sums[0] > sums[1], "the markers too");
        }
        assert!(!fits(32_000.0) && !fits(0.0) && !fits(f64::NAN));
        assert!(LENGTH_SECONDS < crossfx_core::calibration::MEASURE_LONGEST.as_secs_f64());
    }

    #[test]
    fn between_two_frames_the_top_is_not_lost() {
        for hz in [1_000.0, 10_000.0, 16_000.0] {
            let step = std::f64::consts::TAU * hz / RATE;
            let tone: Vec<f64> = (0..2_000)
                .map(|frame| (step * f64::from(frame)).sin())
                .collect();
            for start in [100.0, 100.5, 100.123] {
                let ratio = 1.000_3;
                let read = between_frames(&tone, start, ratio, 1_500).expect("inside");
                for (frame, value) in read.iter().enumerate() {
                    let right = (step * (start + ratio * frame as f64)).sin();
                    assert!(
                        (value - right).abs() < 0.012,
                        "{hz} {start}: {value} {right}"
                    );
                }
            }
        }
        assert!(
            between_frames(&[0.0; 100], 0.0, 1.0, 90).is_err(),
            "past the end"
        );
        assert!(between_frames(&[0.0; 100], f64::NAN, 1.0, 9).is_err());
    }

    #[test]
    fn a_known_microphone_leaves_the_speakers_own_faults() {
        let room = Room {
            left: vec![(1_500.0, 6.0, 1.0)],
            right: vec![(4_000.0, -5.0, 1.0)],
            mic: vec![(8_000.0, 6.0, 0.8), (600.0, -2.0, 0.7)],
            noise: 1e-4,
            ppm: 90.0,
        };
        let readings = room.read();
        assert!(readings.iter().all(|reading| reading.snr_db > 25.0));
        let excess = |hz: f32| Some(shape(&room.mic, f64::from(hz)) as f32);
        let found = analyse(&readings, excess).expect("the whole range");
        assert!(found.corrects() && !found.places_differ, "{found:?}");
        let at = |hz: f32| {
            (found.hz.iter())
                .position(|&own| own >= hz)
                .expect("inside")
        };
        // What was measured is what each speaker does, within what a room adds.
        let [left, right] = &found.before_db;
        assert!((left[at(1_500.0)] - 4.5).abs() < 1.7, "{left:?}");
        assert!((right[at(4_000.0)] + 3.8).abs() < 1.7, "{right:?}");
        assert!(left[at(8_000.0)].abs() < 1.7 && right[at(8_000.0)].abs() < 1.7);
        // And it is moved back, most of the way and not all of it.
        let [left_after, right_after] = &found.after_db;
        assert!(left_after[at(1_500.0)] < 0.6 * left[at(1_500.0)]);
        assert!(right_after[at(4_000.0)] > 0.7 * right[at(4_000.0)]);
        verify_response(&found.spec).expect("it plays at every rate");

        // Without the file the microphone's own bump would be cut out of both speakers.
        let fooled = analyse(&readings, whole).expect("the whole range");
        assert!(
            fooled.before_db[0][at(8_000.0)] > 2.0,
            "{:?}",
            fooled.before_db
        );
    }

    #[test]
    fn even_speakers_and_a_gentle_slope_are_left_as_they_are() {
        for slope in [0.0, -0.8, -1.5] {
            let line = |hz: f64| slope * (hz / 1_000.0).log2() + (hz.ln() * 3.0).sin();
            let readings = vec![made_up(line, |hz| line(hz) - 4.0); 5];
            let found = analyse(&readings, whole).expect("the whole range");
            assert!(!found.corrects(), "{slope}: {:?}", found.spec);
            assert_eq!(found.before_db, found.after_db);
        }
    }

    #[test]
    fn nothing_is_done_outside_the_file_or_where_the_places_differ() {
        let bumps = |hz: f64| shape(&vec![(700.0, 6.0, 1.4), (6_000.0, 7.0, 1.4)], hz);
        let readings = vec![made_up(bumps, bumps); 5];
        let known = |hz: f32| (300.0..=3_000.0).contains(&hz).then_some(0.0);
        let found = analyse(&readings, known).expect("three octaves");
        assert!(found.high_hz <= 3_000.0 && found.low_hz >= 350.0);
        let filters = found.spec.left().iter().chain(found.spec.right());
        assert!(filters.clone().count() > 0);
        assert!(filters.clone().all(|filter| filter.fc <= 3_000.0));
        // A file that knows too little: nothing at all.
        assert!(
            analyse(&readings, |hz| (900.0..2_500.0)
                .contains(&hz)
                .then_some(0.0))
            .is_none()
        );
        assert!(analyse(&readings, |_| None).is_none());

        // At 6 kHz every place says something else.
        let differing: Vec<FullReading> = (0..5)
            .map(|place| {
                let off = f64::from(place - 2) * 6.0;
                let own = move |hz: f64| shape(&vec![(700.0, 6.0, 1.4), (6_000.0, off, 0.7)], hz);
                made_up(own, own)
            })
            .collect();
        let found = analyse(&differing, whole).expect("the whole range");
        assert!(found.places_differ);
        let at = |hz: f32| {
            (found.hz.iter())
                .position(|&own| own >= hz)
                .expect("inside")
        };
        for side in 0..2 {
            let moved = |hz| found.after_db[side][at(hz)] - found.before_db[side][at(hz)];
            assert!(moved(700.0) < -1.5, "{found:?}");
            assert!(moved(6_000.0).abs() < 0.7, "{found:?}");
        }
    }

    #[test]
    fn whatever_was_measured_the_filters_keep_to_their_limits() {
        let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
        let mut random = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1_u64 << 53) as f64
        };
        let mut corrected = 0;
        for round in 0..40 {
            let size = [6.0, 20.0, 60.0][round % 3];
            let mut speaker = || -> Peaks {
                (0..6)
                    .map(|_| {
                        let hz = 200.0 * 70.0_f64.powf(random());
                        (hz, size * (2.0 * random() - 1.0), 0.4 + 5.0 * random())
                    })
                    .collect()
            };
            let (left, right) = (speaker(), speaker());
            let reading = made_up(|hz| shape(&left, hz), |hz| shape(&right, hz));
            let found = analyse(&vec![reading; 5], whole).expect("the whole range");
            corrected += usize::from(found.corrects());
            assert!(found.spec.is_neutral() || verify_response(&found.spec).is_ok());
            for (side, filters) in [found.spec.left(), found.spec.right()]
                .into_iter()
                .enumerate()
            {
                assert!(filters.iter().all(ResponseFilter::is_valid));
                // The settings' form reads back to the same filter.
                for filter in filters {
                    assert_eq!(ResponseFilter::parse(&filter.text()), Some(*filter));
                }
                let coeffs: Vec<Coeffs> = filters.iter().map(coeffs_of).collect();
                let highest = (found.hz.iter())
                    .map(|&hz| filters_db(&coeffs, f64::from(hz), FIT_RATE))
                    .fold(f64::NEG_INFINITY, f64::max);
                assert!(highest <= 3.2, "{highest}: {filters:?}");
                let error = |curve: &[f32]| {
                    curve
                        .iter()
                        .map(|off| f64::from(off * off))
                        .sum::<f64>()
                        .sqrt()
                };
                assert!(error(&found.after_db[side]) <= error(&found.before_db[side]) + 1e-6);
            }
        }
        assert!(corrected > 20, "{corrected}");
    }

    #[test]
    fn readings_that_are_none_give_nothing() {
        let good = made_up(|_| 0.0, |_| 0.0);
        assert!(analyse(&[], whole).is_none());
        let mut short = good.clone();
        short.left_db.truncate(20);
        assert!(analyse(&[good.clone(), short], whole).is_none());
        let mut long = good.clone();
        long.right_db = vec![0.0; GRID_POINTS + 1];
        long.left_db = vec![0.0; GRID_POINTS + 1];
        assert!(analyse(&[long], whole).is_none());
        let mut broken = good.clone();
        broken.right_db[30] = f32::NAN;
        assert!(analyse(&[good.clone(), broken], whole).is_none());
        assert!(
            !analyse(std::slice::from_ref(&good), |_| Some(f32::NAN))
                .is_some_and(|found| found.corrects())
        );
        assert!(analyse(&[good], whole).is_some_and(|found| !found.corrects()));
    }

    #[test]
    fn the_marker_s_own_ring_in_the_room_is_no_noise() {
        let room = |noise| Room {
            left: Vec::new(),
            right: Vec::new(),
            mic: Vec::new(),
            noise,
            ppm: 0.0,
        };
        // Recorded 0.4 s before the signal, 7 ms away: where the opening marker is over.
        let over = 0.4 + 0.007 + MARKER_START_SECONDS + MARKER_LENGTH_SECONDS;
        let (silent, noisy) = (room(0.0).capture(0, RATE), room(0.004).capture(0, RATE));
        let snr_db = |capture: &[f32], rt60: f64| {
            let mut capture = capture.to_vec();
            for (frame, value) in capture.iter_mut().enumerate() {
                let t = frame as f64 / RATE - over;
                if (0.0..1.5).contains(&t) {
                    let ring = 0.015 * 10.0_f64.powf(-3.0 * t / rt60);
                    *value += (ring * (std::f64::consts::TAU * 1_000.0 * t).sin()) as f32;
                }
            }
            decode(&capture, RATE).expect("it reads").snr_db
        };
        for rt60 in [0.8, 1.2] {
            let found = snr_db(&silent, rt60);
            assert!(found >= measure::SNR_LOUDER_DB + 10.0, "{rt60}: {found}");
        }
        // Real noise is still heard, as much of it as without the ring.
        let (still, ringing) = (snr_db(&noisy, 0.01), snr_db(&noisy, 0.8));
        assert!(still < measure::SNR_LOUDER_DB, "{still}");
        assert!((still - ringing).abs() < 1.0, "{still} {ringing}");
    }

    #[test]
    fn a_bad_recording_is_refused() {
        let room = |noise| Room {
            left: Vec::new(),
            right: Vec::new(),
            mic: Vec::new(),
            noise,
            ppm: 0.0,
        };
        let good = room(1e-4).capture(0, RATE);
        assert!(decode(&good, RATE).is_ok());
        assert!(matches!(
            decode(&room(0.05).capture(0, RATE), RATE),
            Err(MeasureFault::TooNoisy { .. })
        ));
        assert_eq!(decode(&[], RATE), Err(MeasureFault::MarkerMissing));
        assert_eq!(decode(&good, f64::NAN), Err(MeasureFault::MarkerMissing));
        assert!(decode(&vec![0.0; good.len()], RATE).is_err());
        // Broken off in the second sweep.
        assert!(decode(&good[..good.len() / 2], RATE).is_err());
        // The gain turned up in the middle.
        let louder: Vec<f32> = (good.iter().enumerate())
            .map(|(frame, value)| {
                if frame > good.len() / 2 {
                    value * 1.3
                } else {
                    *value
                }
            })
            .collect();
        assert_eq!(decode(&louder, RATE), Err(MeasureFault::GainMoved));
        let clipped: Vec<f32> = good
            .iter()
            .map(|value| (value * 100.0).clamp(-1.0, 1.0))
            .collect();
        assert_eq!(decode(&clipped, RATE), Err(MeasureFault::Clipped));
    }
}
