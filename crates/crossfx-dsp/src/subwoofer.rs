//! The subwoofer's alignment (R-4): the signal that lets one microphone hear the front pair and the
//! subwoofer on one clock, the decoder of the recording, and what follows from it — the delay, the
//! polarity and the level at which the two add up where both play.
//!
//! **The signal** ([`sample`]), 7.8 s: a restart marker on `FL`, a 3 s sweep of 20–300 Hz on the front
//! pair, half a second for the room to fall quiet, the same sweep on the subwoofer, and a closing
//! marker on `FL` again. The markers are the front speaker's alone, since a subwoofer plays no 1 kHz;
//! one path for both of them is what makes their distance a clock. Every channel sweeps at half the
//! amplitude of the other measurements: the pair together is then as loud as one of those, and the
//! subwoofer, which many receivers play 10 dB louder, is 6 dB quieter than one.
//!
//! **The decoder** ([`decode`]) gives both responses as complex numbers on [`grid`], each taken
//! through a window on its impulse response that keeps the sound and the room's first answers and
//! drops the rest of the recording's noise.
//!
//! **The alignment** ([`align`]) looks for the delay of the subwoofer against the fronts, and the
//! polarity, at which `|front + sub|` comes closest to `|front| + |sub|` over the frequencies both
//! play. The microphone's own response is in both and cancels, so any microphone that hears bass
//! will do. One place is measured, not the room: what is predicted is for that place.
//!
//! Everything but [`sample`] is the control side's, and allocates.

use crossfx_core::calibration::{DELAY_MS, MeasureFault, Position, SubReading};

use crate::measure::{
    self, Complex, MARKER_LENGTH_SECONDS, MAX_GAIN_MOVED_DB, SNR_HARD_DB, band_power, fit_markers,
    frames_ceil, frames_rounded, marker_sample, resample, sweep_sample, transfer_spectrum,
    valid_rate,
};

/// The opening marker, from the signal's start: the noise is listened to between it and the sweep.
pub const MARKER_START_SECONDS: f64 = 0.050;
/// The front pair's sweep.
pub const FRONT_SWEEP_SECONDS: f64 = 0.600;
/// How long a sweep lasts.
pub const SWEEP_SECONDS: f64 = 3.000;
/// The subwoofer's sweep: half a second after the front pair's has ended.
pub const SUB_SWEEP_SECONDS: f64 = 4.100;
/// The closing marker, clear of the subwoofer's last sound.
pub const MARKER_END_SECONDS: f64 = 7.450;
/// The whole signal.
pub const LENGTH_SECONDS: f64 = 7.800;
/// The sweeps' range, Hz: that of the room's bass.
pub const LOW_HZ: f64 = measure::BASS_SWEEP_LOW_HZ;
pub const HIGH_HZ: f64 = measure::BASS_SWEEP_HIGH_HZ;
/// Each channel's share of the other measurements' amplitude.
pub const SHARE: f64 = 0.5;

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
        Position::FrontLeft | Position::FrontRight => FRONT_SWEEP_SECONDS,
        Position::Lfe => SUB_SWEEP_SECONDS,
        _ => return 0.0,
    };
    if within(sweep, SWEEP_SECONDS) {
        return (SHARE * sweep_sample(t - sweep, SWEEP_SECONDS, LOW_HZ, HIGH_HZ)) as f32;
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
const GRID_STEPS: usize = 24;
/// The points of [`grid`], the last at 293 Hz.
pub const GRID_POINTS: usize = 94;

/// The frequencies of a [`SubReading`], Hz.
#[must_use]
pub fn grid() -> Vec<f64> {
    (0..GRID_POINTS)
        .map(|point| LOW_HZ * 2.0_f64.powf(point as f64 / GRID_STEPS as f64))
        .collect()
}

/// Where a crossover between fronts and a subwoofer can be, Hz: what is outside says nothing of how
/// the two meet.
const MEETING_HZ: std::ops::RangeInclusive<f64> = 40.0..=160.0;
/// Where a subwoofer must be heard, Hz, and how far over the noise, dB. A microphone that hears
/// nothing there (a headset's) leaves only the top of the subwoofer's range, whose phase says little
/// of the rest: a refusal, not a guess.
const DEEP_HZ: (f64, f64) = (40.0, 60.0);
const DEEP_SNR_DB: f64 = 10.0;

/// A sweep's recording starts this long before it: the subwoofer may be the nearer of the two.
const BEFORE_SECONDS: f64 = 0.060;
/// And goes on this long after it.
const AFTER_SECONDS: f64 = 0.300;
/// The window on the impulse response, seconds from the marker's own arrival: rises over the first
/// two, falls over the last two. Long enough for a subwoofer's own group delay and a late wireless
/// one, and wide enough before 0 for the ringing a band that ends at 20 Hz brings.
const WINDOW: [f64; 4] = [-0.100, -0.050, 0.200, 0.350];

fn window_at(t: f64) -> f64 {
    let half = |share: f64| 0.5 - 0.5 * (std::f64::consts::PI * share.clamp(0.0, 1.0)).cos();
    half((t - WINDOW[0]) / (WINDOW[1] - WINDOW[0]))
        * half((WINDOW[3] - t) / (WINDOW[3] - WINDOW[2]))
}

/// The complex response at [`grid`] of the sweep that starts at `sweep` seconds of `y`, and the
/// recording of it.
fn response(y: &[f64], rate: f64, sweep: f64) -> Option<(Vec<[f32; 2]>, &[f64])> {
    let before = frames_rounded(BEFORE_SECONDS, rate)?;
    let start = frames_rounded(sweep, rate)?.checked_sub(before)?;
    let length = frames_rounded(BEFORE_SECONDS + SWEEP_SECONDS + AFTER_SECONDS, rate)?;
    let segment = y.get(start..start.checked_add(length)?)?;
    let ideal: Vec<f64> = (0..frames_rounded(SWEEP_SECONDS, rate)?)
        .map(|frame| sweep_sample(frame as f64 / rate, SWEEP_SECONDS, LOW_HZ, HIGH_HZ))
        .collect();
    let (mut impulse, fft) = {
        let room = frames_ceil(-WINDOW[0], rate)?;
        transfer_spectrum(segment, &ideal, length.checked_add(room)?)
    };
    fft.run(&mut impulse, true);
    // The impulse response, windowed, from its first frame on; before the segment's own start it is
    // at the transform's end.
    let first = (WINDOW[0] * rate).floor() as i64;
    let last = (WINDOW[3] * rate).ceil() as i64;
    let size = i64::try_from(fft.n).ok()?;
    let kept: Vec<f64> = (first..=last)
        .map(|frame| {
            let at = (frame + before as i64).rem_euclid(size) as usize;
            impulse[at].re * window_at(frame as f64 / rate)
        })
        .collect();
    let at_grid = grid()
        .iter()
        .map(|&hz| {
            let step = -std::f64::consts::TAU * hz / rate;
            let turn = Complex::new(step.cos(), step.sin());
            let start = step * first as f64;
            let mut phase = Complex::new(start.cos(), start.sin());
            let mut sum = Complex::ZERO;
            for &value in &kept {
                sum.re += value * phase.re;
                sum.im += value * phase.im;
                phase = phase.mul(turn);
            }
            // Out goes what each channel was turned down by.
            [(sum.re / SHARE) as f32, (sum.im / SHARE) as f32]
        })
        .collect();
    Some((at_grid, segment))
}

fn snr_db(signal: f64, noise: f64) -> f64 {
    10.0 * ((signal - noise).max(1e-30) / noise.max(1e-30)).log10()
}

/// One run of the alignment's recording.
///
/// # Errors
/// [`MeasureFault`]: a clipped, noisy or incomplete recording, a clock out of limits, a gain that
/// moved, and [`MeasureFault::WeakBass`] for a subwoofer that is not heard under 60 Hz.
pub fn decode(capture: &[f32], rate: f64) -> Result<SubReading, MeasureFault> {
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
    let end = since(SUB_SWEEP_SECONDS) + SWEEP_SECONDS + AFTER_SECONDS + 0.01;
    let length = frames_ceil(end, rate).ok_or(MeasureFault::Interrupted)?;
    let y = resample(&samples, fit.a, fit.ratio, length)?;
    let quiet = frames_rounded(0.15, rate)
        .zip(frames_rounded(0.48, rate))
        .and_then(|(from, to)| y.get(from..to))
        .ok_or(MeasureFault::Interrupted)?;
    let part = |sweep: f64| response(&y, rate, since(sweep)).ok_or(MeasureFault::Interrupted);
    let (front, front_heard) = part(FRONT_SWEEP_SECONDS)?;
    let (sub, sub_heard) = part(SUB_SWEEP_SECONDS)?;
    let over_noise = |heard: &[f64], (low, high): (f64, f64)| {
        snr_db(
            band_power(heard, rate, low, high),
            band_power(quiet, rate, low, high),
        )
    };
    let whole = (*MEETING_HZ.start(), *MEETING_HZ.end());
    let front_snr = over_noise(front_heard, whole);
    let sub_snr = over_noise(sub_heard, whole);
    let noisy = |snr: f64| {
        if snr >= f64::from(SNR_HARD_DB) {
            Ok(())
        } else {
            Err(MeasureFault::TooNoisy {
                snr_db: if snr.is_finite() { snr as f32 } else { -60.0 },
            })
        }
    };
    noisy(front_snr)?;
    // Noise moves the markers' levels too: only once it is known to be low does this say anything.
    let moved_db = 20.0 * (closing / opening).log10();
    if !moved_db.is_finite() || moved_db.abs() > MAX_GAIN_MOVED_DB {
        return Err(MeasureFault::GainMoved);
    }
    let deep = over_noise(sub_heard, DEEP_HZ);
    if deep.is_nan() || deep < DEEP_SNR_DB {
        return Err(MeasureFault::WeakBass);
    }
    noisy(sub_snr)?;
    Ok(SubReading {
        front,
        sub,
        snr_db: front_snr.min(sub_snr) as f32,
    })
}

/// How far two runs from one place may differ: the subwoofer's arrival, ms, and either level, dB.
pub const MOST_REPEAT_MS: f64 = 1.0;
pub const MOST_REPEAT_DB: f64 = 1.0;

fn complex(values: &[[f32; 2]]) -> Vec<Complex> {
    values
        .iter()
        .map(|&[re, im]| Complex::new(f64::from(re), f64::from(im)))
        .collect()
}

/// Whether a reading is one: every point there, none of them out of numbers.
fn is_whole(reading: &SubReading) -> bool {
    [&reading.front, &reading.sub].iter().all(|part| {
        part.len() == GRID_POINTS && part.iter().flatten().all(|value| value.is_finite())
    })
}

/// The mean power, dB, of `part` over `band`, Hz.
fn level_db(part: &[Complex], band: &std::ops::RangeInclusive<f64>) -> f64 {
    let (mut sum, mut count) = (0.0, 0.0);
    for (hz, value) in grid().iter().zip(part) {
        if band.contains(hz) {
            sum += value.norm2();
            count += 1.0;
        }
    }
    10.0 * (sum / f64::max(count, 1.0)).max(1e-30).log10()
}

/// `value` heard `ms` later, at `hz`.
fn later(value: Complex, hz: f64, ms: f64) -> Complex {
    let angle = -std::f64::consts::TAU * hz * ms * 0.001;
    value.mul(Complex::new(angle.cos(), angle.sin()))
}

/// Two runs from one place as one reading.
///
/// # Errors
/// [`MeasureFault::RepeatMismatch`] when they disagree by more than [`MOST_REPEAT_MS`] or
/// [`MOST_REPEAT_DB`]: something moved, or one of them heard another sound.
pub fn combine(first: &SubReading, second: &SubReading) -> Result<SubReading, MeasureFault> {
    if !is_whole(first) || !is_whole(second) {
        return Err(MeasureFault::Interrupted);
    }
    let parts = |reading: &SubReading| (complex(&reading.front), complex(&reading.sub));
    let ((front_a, sub_a), (front_b, sub_b)) = (parts(first), parts(second));
    for (a, b) in [(&front_a, &front_b), (&sub_a, &sub_b)] {
        if (level_db(a, &MEETING_HZ) - level_db(b, &MEETING_HZ)).abs() > MOST_REPEAT_DB {
            return Err(MeasureFault::RepeatMismatch);
        }
    }
    // How much later the subwoofer came against the fronts in the second run: where the first's
    // subwoofer-against-fronts matches the second's best.
    let between = |front: &[Complex], sub: &[Complex]| -> Vec<(f64, Complex)> {
        (grid().iter().zip(front).zip(sub))
            .filter(|((hz, _), _)| MEETING_HZ.contains(hz))
            .map(|((&hz, front), sub)| (hz, sub.mul(front.conj())))
            .collect()
    };
    let (a, b) = (between(&front_a, &sub_a), between(&front_b, &sub_b));
    let likeness = |ms: f64| -> f64 {
        (a.iter().zip(&b))
            .map(|(&(hz, a), &(_, b))| later(a, hz, ms).mul(b.conj()).re)
            .sum()
    };
    let shift = (-200..=200)
        .map(|step| f64::from(step) * 0.05)
        .max_by(|&x, &y| likeness(x).total_cmp(&likeness(y)))
        .unwrap_or(f64::INFINITY);
    if shift.abs() > MOST_REPEAT_MS || likeness(shift) <= 0.0 {
        return Err(MeasureFault::RepeatMismatch);
    }
    let mean = |a: &[[f32; 2]], b: &[[f32; 2]]| -> Vec<[f32; 2]> {
        (a.iter().zip(b))
            .map(|(a, b)| [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])])
            .collect()
    };
    Ok(SubReading {
        front: mean(&first.front, &second.front),
        sub: mean(&first.sub, &second.sub),
        snr_db: first.snr_db.min(second.snr_db),
    })
}

/// How the subwoofer stands against the front pair in what is saved: the measurement went past it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Now {
    /// The subwoofer's delay less the fronts', ms.
    pub delay_ms: f32,
    /// One of the two has its polarity turned.
    pub turned: bool,
    /// The levels set, dB.
    pub front_db: f32,
    pub sub_db: f32,
}

/// The best delay with one polarity.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Fit {
    /// The subwoofer's delay less the fronts', ms: negative when the fronts have to wait.
    pub delay_ms: f32,
    /// What it makes the sum louder by where both play, against [`Now`], dB.
    pub gain_db: f32,
}

impl Fit {
    /// Whether the delays CrossFX has are long enough.
    #[must_use]
    pub fn in_reach(self) -> bool {
        self.delay_ms.abs() <= *DELAY_MS.end()
    }
}

/// What the measurement found.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Alignment {
    /// With both polarities as they are wired, and with the subwoofer's turned against the fronts'.
    pub wired: Fit,
    pub turned: Fit,
    /// How much louder the fronts are than the subwoofer with their own levels as saved and the
    /// subwoofer's level at 0, dB: negative for a subwoofer that is the louder.
    pub sub_needs_db: f32,
    /// A crossover for these fronts, Hz, one of [`CROSSOVERS_HZ`]; `None` when they play as low as
    /// the subwoofer.
    pub crossover_hz: Option<u16>,
}

/// The crossovers an amplifier's knob or a receiver's menu usually has, Hz.
pub const CROSSOVERS_HZ: [u16; 4] = [60, 80, 100, 120];

/// By how much, dB, a turned polarity must beat the best delay without it to be spoken of at all:
/// where the two meet in a narrow range, half a period of delay does as well, and is the smaller
/// change. And what it must gain over what plays now to be proposed.
pub const TURN_WORTH_NAMING_DB: f32 = 0.5;
pub const TURN_WORTH_DOING_DB: f32 = 3.0;
/// An alignment that gains less than this, dB, is none.
pub const WORTH_DOING_DB: f32 = 1.0;

impl Alignment {
    /// Whether turning the subwoofer's polarity is worth naming, and worth proposing.
    #[must_use]
    pub fn turn_helps(&self) -> bool {
        self.turned.gain_db - self.wired.gain_db >= TURN_WORTH_NAMING_DB
    }

    #[must_use]
    pub fn turn_proposed(&self) -> bool {
        self.turn_helps() && self.turned.gain_db >= TURN_WORTH_DOING_DB
    }
}

/// The power of `part` at each point of [`grid`], averaged over `around` points to either side: a
/// room's narrow dip or peak is not the speaker's range.
fn smoothed(part: &[Complex], around: usize) -> Vec<f64> {
    (0..part.len())
        .map(|point| {
            let near = &part[point.saturating_sub(around)..(point + around + 1).min(part.len())];
            near.iter().map(|value| value.norm2()).sum::<f64>() / near.len() as f64
        })
        .collect()
}

/// How far under its strongest a part still counts as playing, dB.
const PLAYS_DB: f64 = -10.0;
/// The fewest points both must play at: a third of an octave.
const FEWEST_SHARED: usize = GRID_STEPS / 3;
/// The delays looked through, in tenths of a ms either way: far past [`DELAY_MS`], so that a
/// subwoofer too late for it is found where it is, and not at the best of the wrong places.
const SEARCHED: i32 = 600;

/// The alignment `reading` asks for; `None` when the fronts and the subwoofer share too narrow a
/// range to tell, or the reading is not whole.
#[must_use]
pub fn align(reading: &SubReading, now: &Now) -> Option<Alignment> {
    if !is_whole(reading) {
        return None;
    }
    let grid = grid();
    let (front, sub) = (complex(&reading.front), complex(&reading.sub));
    let linear = |db: f64| 10.0_f64.powf(db / 20.0);
    // Where each of the two plays, by third-of-an-octave powers.
    let playing = |part: &[Complex]| -> Vec<bool> {
        let power = smoothed(part, GRID_STEPS / 6);
        let strongest = (grid.iter().zip(&power))
            .filter(|(hz, _)| MEETING_HZ.contains(hz))
            .fold(0.0, |most, (_, &power)| f64::max(most, power));
        let least = strongest * linear(PLAYS_DB).powi(2);
        (grid.iter().zip(&power).zip(part))
            .map(|((hz, &power), value)| {
                MEETING_HZ.contains(hz) && power >= least && value.abs() > 0.0
            })
            .collect()
    };
    let (front_plays, sub_plays) = (playing(&front), playing(&sub));
    let (front_gain, sub_gain) = (
        linear(f64::from(now.front_db)),
        linear(f64::from(now.sub_db)),
    );
    let scaled = |value: Complex, gain: f64| Complex::new(value.re * gain, value.im * gain);
    let shared: Vec<(f64, Complex, Complex)> = (0..grid.len())
        .filter(|&point| front_plays[point] && sub_plays[point])
        .map(|point| {
            (
                grid[point],
                scaled(front[point], front_gain),
                scaled(sub[point], sub_gain),
            )
        })
        .collect();
    if shared.len() < FEWEST_SHARED {
        return None;
    }
    // The sum's power against the most it could be, over the shared range.
    let score = |ms: f64, turned: bool| -> f64 {
        let sum: f64 = shared
            .iter()
            .map(|&(hz, front, sub)| {
                let sub = later(sub, hz, ms);
                let sum = if turned {
                    front.sub(sub)
                } else {
                    front.add(sub)
                };
                sum.norm2() / (front.abs() + sub.abs()).powi(2)
            })
            .sum();
        10.0 * (sum / shared.len() as f64).max(1e-6).log10()
    };
    let before = score(f64::from(now.delay_ms), now.turned);
    let best = |turned: bool| -> Fit {
        let at = |step: i32| score(f64::from(step) * 0.1, turned);
        let scores: Vec<f64> = (-SEARCHED - 1..=SEARCHED + 1).map(at).collect();
        // The tops, so that a near one as good as the best can be told from its own slope.
        let tops: Vec<(f64, f64)> = (1..scores.len() - 1)
            .filter(|&i| scores[i] >= scores[i - 1] && scores[i] > scores[i + 1])
            .map(|i| {
                let bend = scores[i - 1] - 2.0 * scores[i] + scores[i + 1];
                let off = if bend < -1e-12 {
                    (0.5 * (scores[i - 1] - scores[i + 1]) / bend).clamp(-0.5, 0.5)
                } else {
                    0.0
                };
                let step = i as f64 - f64::from(SEARCHED + 1);
                ((step + off) * 0.1, scores[i])
            })
            .collect();
        let most = (tops.iter().map(|top| top.1)).fold(f64::NEG_INFINITY, f64::max);
        let (ms, gain) = tops
            .into_iter()
            .filter(|top| top.1 >= most - f64::from(TURN_WORTH_NAMING_DB))
            .min_by(|a, b| a.0.abs().total_cmp(&b.0.abs()))
            .unwrap_or((f64::from(now.delay_ms), before));
        Fit {
            delay_ms: ms as f32,
            gain_db: (gain - before) as f32,
        }
    };
    let front_level = level_db(&front, &FRONT_LEVEL_HZ) + f64::from(now.front_db);
    Some(Alignment {
        wired: best(false),
        turned: best(true),
        sub_needs_db: (front_level - level_db(&sub, &SUB_LEVEL_HZ)) as f32,
        crossover_hz: crossover(&front),
    })
}

/// Where each part's level is taken, Hz: well inside its own range, whatever the crossover.
const FRONT_LEVEL_HZ: std::ops::RangeInclusive<f64> = 100.0..=250.0;
const SUB_LEVEL_HZ: std::ops::RangeInclusive<f64> = 40.0..=80.0;
/// Fronts that have not fallen by [`ROLLED_OFF_DB`] here are full-range ones, or a receiver sends
/// their bass to the subwoofer.
const AS_LOW_AS_A_SUB_HZ: f64 = 30.0;
const ROLLED_OFF_DB: f64 = -6.0;

/// A crossover for `front`: the next of [`CROSSOVERS_HZ`] over the frequency they have fallen by
/// 6 dB at.
fn crossover(front: &[Complex]) -> Option<u16> {
    let grid = grid();
    let level = level_db(front, &FRONT_LEVEL_HZ);
    let power = smoothed(front, GRID_STEPS / 6);
    let falls = (0..grid.len()).rev().find(|&point| {
        grid[point] <= *FRONT_LEVEL_HZ.start() * 1.5
            && 10.0 * power[point].max(1e-30).log10() < level + ROLLED_OFF_DB
    })?;
    if grid[falls] < AS_LOW_AS_A_SUB_HZ {
        return None;
    }
    Some(
        CROSSOVERS_HZ
            .into_iter()
            .find(|&hz| f64::from(hz) >= grid[falls])
            .unwrap_or(CROSSOVERS_HZ[CROSSOVERS_HZ.len() - 1]),
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::measure::{Fft, next_pow2};

    /// A synthetic path from one channel to the microphone.
    #[derive(Clone, Debug)]
    pub(crate) struct Path {
        pub delay_ms: f64,
        pub gain_db: f64,
        pub inverted: bool,
        /// Fourth-order Linkwitz-Riley slopes, Hz: phases and all, as real speakers have.
        pub high_pass: Option<f64>,
        pub low_pass: Option<f64>,
        /// Reflections: ms after the direct sound, and their share of it.
        pub echoes: Vec<(f64, f64)>,
        /// Bumps and dips of its response: Hz, dB, Q.
        pub peaks: Vec<(f64, f64, f64)>,
    }

    impl Path {
        pub(crate) fn plain(delay_ms: f64, gain_db: f64) -> Self {
            Self {
                delay_ms,
                gain_db,
                inverted: false,
                high_pass: None,
                low_pass: None,
                echoes: Vec::new(),
                peaks: Vec::new(),
            }
        }

        fn at(&self, hz: f64) -> Complex {
            // Butterworth of the second order at `s = j·hz/fc`, squared.
            let section = |fc: f64, high: bool| {
                let w = hz / fc;
                let (re, im) = (1.0 - w * w, std::f64::consts::SQRT_2 * w);
                let norm = re * re + im * im;
                let top = if high { -w * w } else { 1.0 };
                let one = Complex::new(top * re / norm, -top * im / norm);
                one.mul(one)
            };
            let gain_db = self.gain_db + peaks_db(&self.peaks, hz);
            let mut value = Complex::new(10.0_f64.powf(gain_db / 20.0), 0.0);
            if self.inverted {
                value.re = -value.re;
            }
            if let Some(fc) = self.high_pass {
                value = value.mul(section(fc, true));
            }
            if let Some(fc) = self.low_pass {
                value = value.mul(section(fc, false));
            }
            let mut room = Complex::new(1.0, 0.0);
            for &(ms, share) in &self.echoes {
                let echo = later(Complex::new(share, 0.0), hz, ms);
                room = room.add(echo);
            }
            later(value.mul(room), hz, self.delay_ms)
        }
    }

    /// The level at `hz` of peaks given as Hz, dB and Q, dB.
    pub(crate) fn peaks_db(peaks: &[(f64, f64, f64)], hz: f64) -> f64 {
        use crate::correction::{Coeffs, filters_db};
        use crossfx_core::calibration::FilterKind;
        let peaks: Vec<Coeffs> = peaks
            .iter()
            .map(|&(fc, gain, q)| Coeffs::design(FilterKind::Peak, fc, gain, q, 48_000.0))
            .collect();
        filters_db(&peaks, hz.min(23_999.0), 48_000.0)
    }

    /// What a microphone records of the channels' `signals` over their `paths`: started
    /// `offset` seconds early, by a clock `ppm` fast, with white noise of `noise` peak.
    pub(crate) fn record(
        signals: &[(Vec<f64>, Path)],
        rate: f64,
        ppm: f64,
        noise: f64,
        offset: f64,
    ) -> Vec<f32> {
        let frames = signals
            .iter()
            .map(|(signal, _)| signal.len())
            .max()
            .unwrap_or(0);
        let size = next_pow2(frames + rate as usize);
        let fft = Fft::new(size);
        let mut mixed = vec![Complex::ZERO; size];
        for (signal, path) in signals {
            let mut spectrum = vec![Complex::ZERO; size];
            for (slot, &value) in spectrum.iter_mut().zip(signal) {
                slot.re = value;
            }
            fft.run(&mut spectrum, false);
            for bin in 0..=size / 2 {
                let heard = spectrum[bin].mul(path.at(bin as f64 * rate / size as f64));
                mixed[bin] = mixed[bin].add(heard);
                if bin > 0 && bin < size / 2 {
                    mixed[size - bin] = mixed[bin].conj();
                }
            }
        }
        mixed[size / 2].im = 0.0;
        fft.run(&mut mixed, true);
        let mut seed = 0x1357_9bdf_u32;
        let mut random = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            f64::from(seed) / f64::from(u32::MAX) * 2.0 - 1.0
        };
        let length = ((offset + frames as f64 / rate + 1.0) * rate) as usize;
        (0..length)
            .map(|frame| {
                let at = frame as f64 / (1.0 + ppm * 1e-6) - offset * rate;
                let heard = if at < 0.0 {
                    0.0
                } else {
                    let (index, part) = (at.floor() as usize, at.fract());
                    let point = |index: usize| mixed.get(index).map_or(0.0, |value| value.re);
                    if part < 1e-9 {
                        point(index)
                    } else {
                        // A Blackman-windowed sinc: a straight line would lose the top octaves.
                        (0..48_usize)
                            .filter_map(|tap| Some((tap, (index + tap).checked_sub(23)?)))
                            .map(|(tap, index)| {
                                let x = std::f64::consts::PI * (part + 23.0 - tap as f64);
                                let w = x / 24.0;
                                let window = 0.42 + 0.5 * w.cos() + 0.08 * (2.0 * w).cos();
                                point(index) * window * x.sin() / x
                            })
                            .sum()
                    }
                };
                (heard + noise * random()) as f32
            })
            .collect()
    }

    const RATE: f64 = 24_000.0;

    fn signal(position: Position, rate: f64) -> Vec<f64> {
        (0..(LENGTH_SECONDS * rate) as u64)
            .map(|frame| f64::from(sample(position, frame, rate)))
            .collect()
    }

    struct Room {
        left: Path,
        right: Path,
        sub: Path,
        ppm: f64,
        noise: f64,
    }

    impl Room {
        /// Small fronts and a subwoofer that meet at 80 Hz, the subwoofer `delay` ms late.
        fn new(delay: f64) -> Self {
            let front = Path {
                high_pass: Some(80.0),
                ..Path::plain(8.0, -20.0)
            };
            Self {
                left: front.clone(),
                right: front,
                sub: Path {
                    low_pass: Some(80.0),
                    // As loud as the two fronts together.
                    ..Path::plain(8.0 + delay, -14.0)
                },
                ppm: 0.0,
                noise: 1e-4,
            }
        }

        fn capture(&self, rate: f64) -> Vec<f32> {
            record(
                &[
                    (signal(Position::FrontLeft, rate), self.left.clone()),
                    (signal(Position::FrontRight, rate), self.right.clone()),
                    (signal(Position::Lfe, rate), self.sub.clone()),
                ],
                rate,
                self.ppm,
                self.noise,
                0.4,
            )
        }

        fn read(&self) -> SubReading {
            decode(&self.capture(RATE), RATE).expect("the recording reads")
        }
    }

    #[test]
    fn the_signal_is_as_long_and_as_loud_as_it_says() {
        for rate in [44_100.0, 48_000.0, 192_000.0] {
            let frames = (LENGTH_SECONDS * rate).round() as u64;
            let mut sum = 0.0_f64;
            let mut most = [0.0_f64; 2];
            for frame in 0..frames + 100 {
                let left = f64::from(sample(Position::FrontLeft, frame, rate));
                let right = f64::from(sample(Position::FrontRight, frame, rate));
                let sub = f64::from(sample(Position::Lfe, frame, rate));
                assert_eq!(sample(Position::FrontCentre, frame, rate), 0.0);
                assert!(
                    sub == 0.0 || (left == 0.0 && right == 0.0),
                    "never together"
                );
                if frame >= frames {
                    assert_eq!((left, right, sub), (0.0, 0.0, 0.0));
                }
                most[0] = most[0].max((left + right).abs());
                most[1] = most[1].max(sub.abs());
                sum += sub * sub;
            }
            let peak = 10.0_f64.powf(measure::SWEEP_PEAK_DBFS / 20.0);
            assert!(most[0] <= peak && most[1] <= 0.5 * peak, "{most:?}");
            let rms = 10.0 * (sum / (SWEEP_SECONDS * rate)).log10();
            assert!(
                (rms + 20.0).abs() < 0.1,
                "the subwoofer at -20 dBFS RMS: {rms}"
            );
        }
        assert!(LENGTH_SECONDS < crossfx_core::calibration::MEASURE_LONGEST.as_secs_f64());
        assert_eq!(sample(Position::Lfe, 10, 0.0), 0.0);
        assert_eq!(sample(Position::Lfe, 10, f64::NAN), 0.0);
    }

    #[test]
    fn a_known_delay_and_polarity_come_back() {
        for (delay, inverted) in [
            (0.0, false),
            (3.4, false),
            (-2.7, false),
            (11.3, false),
            (5.2, true),
            (-6.1, true),
        ] {
            let mut room = Room::new(delay);
            room.sub.inverted = inverted;
            room.ppm = 120.0;
            let reading = room.read();
            assert!(reading.snr_db > 30.0, "{}", reading.snr_db);
            let found = align(&reading, &Now::default()).expect("they meet");
            let fit = if inverted { found.turned } else { found.wired };
            assert!(
                (f64::from(fit.delay_ms) + delay).abs() < 0.3,
                "{delay} {inverted}: {found:?}"
            );
            assert!(fit.in_reach());
            assert!(inverted || !found.turn_proposed(), "{delay}: {found:?}");
            assert_eq!(found.crossover_hz, Some(80));
            assert!(found.sub_needs_db.abs() < 2.0, "{found:?}");
        }
    }

    #[test]
    fn a_turned_polarity_is_proposed_where_a_delay_cannot_make_up_for_it() {
        // They meet over two octaves: half a period of delay is right at one frequency only.
        let mut wide = Room::new(1.0);
        wide.left.high_pass = None;
        wide.right.high_pass = None;
        wide.sub.low_pass = None;
        wide.sub.inverted = true;
        let found = align(&wide.read(), &Now::default()).unwrap();
        assert!(found.turn_proposed(), "{found:?}");
        assert!(found.turned.gain_db > 6.0, "{found:?}");
        assert!((found.turned.delay_ms - found.wired.delay_ms).abs() > 1.0);
        // A narrow meeting: the delay does nearly as well, and nothing is turned unasked.
        let mut narrow = Room::new(0.0);
        narrow.sub.inverted = true;
        let found = align(&narrow.read(), &Now::default()).unwrap();
        assert!(!found.turn_proposed(), "{found:?}");
        assert!(found.wired.gain_db > 6.0, "{found:?}");
    }

    #[test]
    fn reflections_unequal_fronts_and_another_rate_leave_it_near() {
        for rate in [16_000.0, 44_100.0] {
            let mut room = Room::new(4.0);
            room.right.delay_ms += 0.6;
            room.left.echoes = vec![(4.3, 0.4), (11.0, -0.3), (23.0, 0.2)];
            room.right.echoes = vec![(5.1, 0.35), (13.0, 0.25), (31.0, 0.2)];
            room.sub.echoes = vec![(6.0, 0.3), (17.0, 0.25), (37.0, -0.15)];
            room.noise = 1e-3;
            let reading = decode(&room.capture(rate), rate).expect("reads");
            let found = align(&reading, &Now::default()).expect("meet");
            assert!((found.wired.delay_ms + 3.7).abs() < 1.5, "{found:?}");
            assert!(
                found.wired.gain_db > 1.0 && !found.turn_proposed(),
                "{found:?}"
            );
        }
    }

    #[test]
    fn what_is_saved_is_what_the_gain_is_counted_from() {
        let reading = Room::new(5.0).read();
        let first = align(&reading, &Now::default()).unwrap();
        assert!(first.wired.gain_db > WORTH_DOING_DB, "{first:?}");
        // With the alignment in place there is nothing left, and the delay is the same: a second
        // measurement adds nothing to the first.
        let now = Now {
            delay_ms: first.wired.delay_ms,
            ..Now::default()
        };
        let again = align(&reading, &now).unwrap();
        assert!(again.wired.gain_db.abs() < 0.05, "{again:?}");
        assert!((again.wired.delay_ms - first.wired.delay_ms).abs() < 0.01);
        assert!(!again.turn_helps());
        // Levels as saved count too.
        let quieter = Now {
            front_db: -4.0,
            ..Now::default()
        };
        let lower = align(&reading, &quieter).unwrap();
        assert!((lower.sub_needs_db - first.sub_needs_db + 4.0).abs() < 0.01);
    }

    #[test]
    fn a_subwoofer_too_late_for_the_delays_is_found_late_and_not_placed() {
        for delay in [27.0, -26.0, 45.0] {
            let found = align(&Room::new(delay).read(), &Now::default()).unwrap();
            assert!(
                (f64::from(found.wired.delay_ms) + delay).abs() < 0.5,
                "{delay}: {found:?}"
            );
            assert!(!found.wired.in_reach());
        }
    }

    #[test]
    fn two_places_as_good_give_the_smaller_change() {
        // One narrow shared range: a period of it earlier or later is as good.
        let grid = grid();
        let at = |hz: f64, ms: f64| {
            let near = (hz / 80.0).log2().abs() < 0.2;
            let value = later(Complex::new(if near { 1.0 } else { 1e-3 }, 0.0), hz, ms);
            [value.re as f32, value.im as f32]
        };
        let reading = SubReading {
            front: grid.iter().map(|&hz| at(hz, 0.0)).collect(),
            sub: grid.iter().map(|&hz| at(hz, 6.0)).collect(),
            snr_db: 40.0,
        };
        let found = align(&reading, &Now::default()).unwrap();
        // 6 ms late, or half a period (6.25 ms) early with the polarity turned: about as good, and
        // then nothing is turned.
        assert!((found.wired.delay_ms + 6.0).abs() < 0.2, "{found:?}");
        assert!(!found.turn_proposed(), "{found:?}");
        assert!(found.turned.delay_ms.abs() < 0.5, "{found:?}");
    }

    #[test]
    fn a_silent_subwoofer_a_deaf_microphone_and_noise_are_refused() {
        let mut silent = Room::new(0.0);
        silent.sub.gain_db = -140.0;
        assert_eq!(
            decode(&silent.capture(RATE), RATE),
            Err(MeasureFault::WeakBass)
        );
        // A headset's microphone: nothing under 150 Hz.
        let mut deaf = Room::new(0.0);
        for path in [&mut deaf.left, &mut deaf.right, &mut deaf.sub] {
            path.high_pass = Some(260.0);
        }
        deaf.noise = 3e-4;
        assert_eq!(
            decode(&deaf.capture(RATE), RATE),
            Err(MeasureFault::WeakBass)
        );
        let mut noisy = Room::new(0.0);
        noisy.noise = 0.1;
        assert!(matches!(
            decode(&noisy.capture(RATE), RATE),
            Err(MeasureFault::TooNoisy { .. })
        ));
        let mut loud = Room::new(0.0);
        for path in [&mut loud.left, &mut loud.right, &mut loud.sub] {
            path.gain_db = 14.0;
        }
        assert_eq!(
            decode(&loud.capture(RATE), RATE),
            Err(MeasureFault::Clipped)
        );
        let mut fast = Room::new(0.0);
        fast.ppm = 3_000.0;
        assert_eq!(decode(&fast.capture(RATE), RATE), Err(MeasureFault::Drift));
    }

    #[test]
    fn a_broken_off_recording_and_a_moved_gain_are_refused() {
        let whole = Room::new(2.0).capture(RATE);
        let cut = |seconds: f64| &whole[..(seconds * RATE) as usize];
        for seconds in [0.0, 0.2, 1.0, 5.0, 7.0] {
            assert!(decode(cut(seconds), RATE).is_err(), "{seconds}");
        }
        let mut moved = whole.clone();
        for value in &mut moved[(5.0 * RATE) as usize..] {
            *value *= 1.2;
        }
        assert_eq!(decode(&moved, RATE), Err(MeasureFault::GainMoved));
        assert!(decode(&vec![0.0; whole.len()], RATE).is_err());
        assert!(decode(&vec![f32::NAN; whole.len()], RATE).is_err());
        for rate in [0.0, f64::NAN, 1e9, -48_000.0] {
            assert!(decode(&whole, rate).is_err());
        }
    }

    #[test]
    fn two_runs_agree_or_are_refused() {
        let first = Room::new(3.0).read();
        let mut near = Room::new(3.3);
        near.noise = 5e-4;
        let near = near.read();
        let both = combine(&first, &near).expect("0.3 ms apart");
        let found = align(&both, &Now::default()).unwrap();
        assert!((found.wired.delay_ms + 3.15).abs() < 0.3, "{found:?}");
        assert_eq!(
            combine(&first, &Room::new(5.0).read()),
            Err(MeasureFault::RepeatMismatch)
        );
        let mut louder = Room::new(3.0);
        louder.sub.gain_db += 2.0;
        assert_eq!(
            combine(&first, &louder.read()),
            Err(MeasureFault::RepeatMismatch)
        );
        let mut turned = Room::new(3.0);
        turned.sub.inverted = true;
        assert_eq!(
            combine(&first, &turned.read()),
            Err(MeasureFault::RepeatMismatch)
        );
        let mut short = first.clone();
        short.sub.pop();
        assert_eq!(combine(&first, &short), Err(MeasureFault::Interrupted));
        assert_eq!(align(&short, &Now::default()), None);
        let mut broken = first.clone();
        broken.front[3][0] = f32::NAN;
        assert_eq!(combine(&broken, &first), Err(MeasureFault::Interrupted));
        assert_eq!(align(&broken, &Now::default()), None);
    }

    #[test]
    fn fronts_that_play_as_low_as_a_subwoofer_and_ones_that_never_meet_it_are_told() {
        let mut large = Room::new(2.0);
        large.left.high_pass = None;
        large.right.high_pass = None;
        assert_eq!(
            align(&large.read(), &Now::default()).unwrap().crossover_hz,
            None
        );
        let mut tiny = Room::new(2.0);
        for path in [&mut tiny.left, &mut tiny.right] {
            path.high_pass = Some(150.0);
        }
        tiny.sub.low_pass = Some(50.0);
        let reading = tiny.read();
        if let Some(found) = align(&reading, &Now::default()) {
            assert_eq!(found.crossover_hz, Some(120));
        }
        // Nothing in common at all.
        let grid = grid();
        let only = |low: f64, high: f64| {
            (grid.iter())
                .map(|&hz| [if (low..high).contains(&hz) { 1.0 } else { 1e-4 }, 0.0])
                .collect()
        };
        let apart = SubReading {
            front: only(110.0, 300.0),
            sub: only(20.0, 90.0),
            snr_db: 40.0,
        };
        assert_eq!(align(&apart, &Now::default()), None);
        // A subwoofer 9 dB too loud says so.
        let mut loud = Room::new(2.0);
        loud.sub.gain_db += 9.0;
        let needs = align(&loud.read(), &Now::default()).unwrap().sub_needs_db;
        assert!((needs + 9.0).abs() < 2.0, "{needs}");
    }
}
