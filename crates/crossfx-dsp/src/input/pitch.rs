//! How high the voice in the microphone's signal is, for the calibration wizard: a high-pass must
//! stay under a voice's fundamental. It only listens.
//!
//! Every 25 ms the signal, thinned out to about 4 kHz, is compared with itself a little earlier:
//! a voiced sound repeats once a period, also where the microphone or a canceller's high-pass has
//! left little of the fundamental itself. The median over a phase, weighted by energy, is the
//! voice's pitch.
//!
//! A hum under a high voice can spoil the likeness at the voice's own period and not at twice or
//! three times it, which then reads as a low voice. The voice's own period still shows as a lesser
//! peak there, and the meter says so ([`PitchMeter::is_doubtful`]).
//!
//! Real-time safe: no allocation, no locks. One comparison is at most some 25 000 multiplications.
//! The meter listens for [`LISTEN_SECONDS`] after the wizard's reset, and costs nothing otherwise:
//! an engine put in place of another in the middle of a phase hears no pitch before the next one.

use crate::biquad::{Real, Section, calc_butterworth_highpass, calc_butterworth_lowpass};

/// The fundamentals looked for: under a bass's lowest notes, over a child's voice.
const PITCH_HZ: (Real, Real) = (60.0, 400.0);

/// What is compared: the first harmonics of any voice, without a converter's offset.
const BAND_HZ: (Real, Real) = (50.0, 900.0);

/// The rate the signal is thinned out to, about: the nearest whole fraction of its own.
const THINNED_HZ: Real = 4_000.0;

/// Room for two periods of the lowest pitch and one more to look back by, at the highest rate the
/// thinning leaves from 8 kHz up (5 kHz).
const HISTORY: usize = 256;

/// The longest of the wizard's phases is five seconds; the rest is for a window that stood still.
const LISTEN_SECONDS: Real = 12.0;

/// How alike two neighbouring periods must be to count as voiced.
const VOICED: Real = 0.75;

/// The shortest period that repeats nearly as well as the best one is the pitch: twice the period
/// repeats just as well.
const NEARLY: Real = 0.9;

/// A peak this high beside the best one, at a half or a third of the period taken, may be the voice's
/// own; and the share of the energy with one from which the whole pitch is in doubt. Voices of 165
/// to 300 Hz over a hum of 50 to 120 Hz lie well over both, and lower ones mostly under; voices
/// about twice as high as a loud 60 Hz hum may not.
const OWN_PERIOD: Real = 0.5;
const DOUBTFUL_SHARE: f64 = 0.35;

/// Half a second of voiced sound, or there is no pitch to speak of.
const ENOUGH: u32 = 20;

const PER_OCTAVE: Real = 24.0;
/// The octaves from 60 to 400 Hz, in steps of a quarter tone.
const BINS: usize = 66;

#[derive(Debug)]
pub(super) struct PitchMeter {
    highpass: Section,
    lowpass: [Section; 2],
    /// Every how many samples one is kept, and how many have gone by since the last one kept.
    thin: usize,
    skipped: usize,
    /// The rate behind the thinning, hertz.
    rate: Real,
    /// The newest samples behind the thinning, in a ring.
    history: [Real; HISTORY],
    next: usize,
    since_look: usize,
    /// Samples still to be taken before the meter falls silent.
    left: usize,
    looks: u32,
    power_sum: f64,
    voiced: u32,
    /// The energy heard at each pitch.
    heard: [f64; BINS],
    /// The part of it that may have been a voice two or three times as high.
    doubtful: f64,
}

impl PitchMeter {
    pub(super) fn new(sample_rate: Real) -> Self {
        let mut meter = Self {
            highpass: Section::new(),
            lowpass: [Section::new(); 2],
            thin: 1,
            skipped: 0,
            rate: THINNED_HZ,
            history: [0.0; HISTORY],
            next: 0,
            since_look: 0,
            left: 0,
            looks: 0,
            power_sum: 0.0,
            voiced: 0,
            heard: [0.0; BINS],
            doubtful: 0.0,
        };
        meter.set_sample_rate(sample_rate);
        meter
    }

    pub(super) fn set_sample_rate(&mut self, sample_rate: Real) {
        self.thin = ((sample_rate / THINNED_HZ).round() as usize).max(1);
        self.rate = sample_rate / self.thin as Real;
        self.highpass = Section::new();
        self.highpass.coeffs = calc_butterworth_highpass(sample_rate, BAND_HZ.0);
        self.lowpass = [Section::new(); 2];
        for section in &mut self.lowpass {
            section.coeffs = calc_butterworth_lowpass(sample_rate, BAND_HZ.1);
        }
        let listening = self.left > 0;
        self.restart();
        if !listening {
            self.left = 0;
        }
    }

    /// Listen afresh from here.
    pub(super) fn restart(&mut self) {
        for section in self.lowpass.iter_mut().chain([&mut self.highpass]) {
            let coeffs = section.coeffs;
            *section = Section::new();
            section.coeffs = coeffs;
        }
        self.skipped = 0;
        self.next = 0;
        // The first look waits until the history is full.
        self.since_look = 0;
        self.left = (self.rate * LISTEN_SECONDS) as usize;
        self.looks = 0;
        self.power_sum = 0.0;
        self.voiced = 0;
        self.heard = [0.0; BINS];
        self.doubtful = 0.0;
        self.history = [0.0; HISTORY];
    }

    /// One frame, its channels averaged.
    #[inline]
    pub(super) fn push(&mut self, x: Real) {
        if self.left == 0 {
            return;
        }
        let mut x = self.highpass.tick_general(0, x);
        for section in &mut self.lowpass {
            x = section.tick_general(0, x);
        }
        self.skipped += 1;
        if self.skipped < self.thin {
            return;
        }
        self.skipped = 0;
        self.left -= 1;
        if let Some(slot) = self.history.get_mut(self.next) {
            *slot = x;
        }
        self.next = (self.next + 1) % HISTORY;
        self.since_look += 1;
        let hop = if self.looks == 0 {
            HISTORY
        } else {
            (self.rate / 40.0) as usize
        };
        if self.since_look >= hop {
            self.since_look = 0;
            self.look();
        }
    }

    /// One comparison over the newest 64 ms, or 50 at the highest rate.
    fn look(&mut self) {
        // Oldest first.
        let mut signal = [0.0 as Real; HISTORY];
        let (new, old) = self.history.split_at(self.next);
        for (to, from) in signal.iter_mut().zip(old.iter().chain(new)) {
            *to = *from;
        }
        let longest = ((self.rate / PITCH_HZ.0) as usize + 1).min(HISTORY / 3);
        let shortest = ((self.rate / PITCH_HZ.1) as usize).max(2);
        let length = (2 * longest).min(HISTORY - longest - 1);

        let energy = |from: usize| -> Real {
            signal
                .iter()
                .skip(from)
                .take(length)
                .map(|x| x * x)
                .sum::<Real>()
        };
        let now = energy(0);
        let power = f64::from(now) / length as f64;
        self.looks = self.looks.saturating_add(1);
        if !power.is_finite() {
            return;
        }
        self.power_sum += power;
        // Under half the phase's mean are the pauses, where a hum has a pitch of its own.
        if power <= 1.0e-12 || power * 2.0 * f64::from(self.looks) < self.power_sum {
            return;
        }

        // How alike the signal is to itself `lag` samples on, for every lag and one on either side.
        let mut alike = [0.0 as Real; HISTORY];
        let mut best: Real = 0.0;
        for lag in shortest - 1..=longest + 1 {
            let product: Real = signal
                .iter()
                .take(length)
                .zip(signal.iter().skip(lag))
                .map(|(a, b)| a * b)
                .sum();
            let value = product / (now * energy(lag)).sqrt().max(Real::MIN_POSITIVE);
            if let Some(slot) = alike.get_mut(lag) {
                *slot = value;
            }
        }
        let peak = |lag: usize| -> Option<(Real, Real)> {
            let (before, at, after) =
                (*alike.get(lag - 1)?, *alike.get(lag)?, *alike.get(lag + 1)?);
            (at > before && at >= after).then(|| {
                // The top of the parabola through the three.
                let bend = before - 2.0 * at + after;
                let shift = 0.5 * (before - after) / bend;
                (at, lag as Real + shift.clamp(-0.5, 0.5))
            })
        };
        for lag in shortest..=longest {
            if let Some((height, _)) = peak(lag) {
                best = best.max(height);
            }
        }
        if best < VOICED {
            return;
        }
        let Some((_, period)) =
            (shortest..=longest).find_map(|lag| peak(lag).filter(|(at, _)| *at >= NEARLY * best))
        else {
            return;
        };
        let own_period = |part: Real| {
            (shortest..=longest).filter_map(peak).any(|(at, lag)| {
                at >= OWN_PERIOD * best && (lag * part / period - 1.0).abs() < 0.12
            })
        };
        if own_period(2.0) || own_period(3.0) {
            self.doubtful += power;
        }
        let hz = self.rate / period;
        let bin = ((hz / PITCH_HZ.0).log2() * PER_OCTAVE).max(0.0) as usize;
        if let Some(slot) = self.heard.get_mut(bin.min(BINS - 1)) {
            *slot += power;
            self.voiced = self.voiced.saturating_add(1);
        }
    }

    /// Whether [`Self::hz`] may be a half or a third of the voice's pitch. A steady hum under the
    /// voice does that; without one the pitch is right all the same.
    pub(super) fn is_doubtful(&self) -> bool {
        self.doubtful > DOUBTFUL_SHARE * self.heard.iter().sum::<f64>()
    }

    /// The voice's pitch since the restart, hertz; zero where too little of what was heard has one.
    pub(super) fn hz(&self) -> f32 {
        if self.voiced < ENOUGH {
            return 0.0;
        }
        let half = self.heard.iter().sum::<f64>() / 2.0;
        let mut sum = 0.0;
        for (bin, energy) in self.heard.iter().enumerate() {
            sum += energy;
            if sum >= half {
                return PITCH_HZ.0 * ((bin as Real + 0.5) / PER_OCTAVE).exp2();
            }
        }
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::InputEngine;
    use crossfx_core::messages::InputDspParams;
    use std::f32::consts::TAU;

    /// Something like speech: words of 300 ms with 150 ms between them, their pitch gliding a
    /// sixth of an octave about `hz`, the harmonics weighted by a vowel's first formant.
    fn speech(fs: f32, hz: f32, seconds: f32) -> Vec<f32> {
        let mut phase = 0.0_f32;
        (0..(fs * seconds) as usize)
            .map(|n| {
                let t = n as f32 / fs;
                let word = t % 0.45;
                let glide = ((word / 0.3 - 0.5) / 6.0).exp2();
                phase = (phase + hz * glide / fs) % 1.0;
                if word > 0.3 {
                    return 0.0;
                }
                let envelope = (word / 0.3 * TAU / 2.0).sin();
                let wave: f32 = (1..=12)
                    .map(|k| {
                        let at = hz * k as f32;
                        let formant = 1.0 / (1.0 + ((at - 500.0) / 150.0).powi(2)) + 0.15;
                        formant / k as f32 * (phase * k as f32 * TAU).sin()
                    })
                    .sum();
                0.1 * envelope * wave
            })
            .collect()
    }

    fn noise(frames: usize, level: f32) -> Vec<f32> {
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        (0..frames)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                level * ((state >> 40) as f32 / 8_388_608.0 - 1.0)
            })
            .collect()
    }

    fn heard(fs: f32, signal: &[f32]) -> f32 {
        let mut meter = PitchMeter::new(fs);
        meter.restart();
        for &x in signal {
            meter.push(x);
        }
        meter.hz()
    }

    fn assert_near(got: f32, hz: f32, what: &str) {
        assert!((got / hz).log2().abs() < 0.12, "{what}: {got} for {hz}");
    }

    #[test]
    fn a_voice_s_pitch_is_heard_at_every_rate() {
        for fs in [8_000.0, 16_000.0, 44_100.0, 48_000.0, 96_000.0, 192_000.0] {
            for hz in [75.0, 107.0, 140.0, 210.0, 300.0] {
                assert_near(heard(fs, &speech(fs, hz, 5.0)), hz, &format!("{fs} Hz"));
            }
        }
    }

    #[test]
    fn a_hum_in_the_pauses_is_not_the_voice() {
        for (hz, hum) in [(210.0, 100.0), (107.0, 60.0), (107.0, 180.0)] {
            let voice = speech(48_000.0, hz, 5.0);
            let level = (voice.iter().map(|x| x * x).sum::<f32>() / voice.len() as f32).sqrt();
            // Twelve decibels under the voice, and half a second of it before the first word.
            let amplitude = level * std::f32::consts::SQRT_2 * 0.25;
            let signal: Vec<f32> = std::iter::repeat_n(0.0, 24_000)
                .chain(voice)
                .enumerate()
                .map(|(n, x)| x + amplitude * (n as f32 / 48_000.0 * hum * TAU).sin())
                .collect();
            assert_near(heard(48_000.0, &signal), hz, &format!("over {hum} Hz"));
        }
    }

    #[test]
    fn what_has_no_pitch_gives_none() {
        assert_eq!(heard(48_000.0, &vec![0.0; 240_000]), 0.0);
        assert_eq!(heard(48_000.0, &noise(240_000, 0.1)), 0.0);
        assert_eq!(heard(48_000.0, &[f32::NAN; 48_000]), 0.0);
        // A word is not enough.
        assert_eq!(heard(48_000.0, &speech(48_000.0, 107.0, 0.4)), 0.0);
    }

    #[test]
    fn the_engine_publishes_it_whatever_the_running_preset_cuts() {
        let voice = speech(48_000.0, 107.0, 5.0);
        let read = |params: &InputDspParams| {
            let mut engine = InputEngine::new(48_000.0, 480, 1);
            engine.apply(params);
            engine.reset_capture_stats();
            for block in voice.clone().chunks_mut(480) {
                engine.process(block, 1);
            }
            engine.meters().capture_pitch_hz
        };
        let plain = read(&InputDspParams::default());
        assert_near(plain, 107.0, "the engine");
        let cut = InputDspParams {
            power: true,
            highpass_hz: 300.0,
            highpass_order: 4,
            ..InputDspParams::default()
        };
        assert_eq!(read(&cut), plain);
    }

    #[test]
    fn a_restart_forgets_the_voice_before_it_and_the_meter_falls_silent() {
        let mut meter = PitchMeter::new(48_000.0);
        for x in speech(48_000.0, 107.0, 5.0) {
            meter.push(x);
        }
        assert_eq!(meter.looks, 0, "nobody has asked yet");
        meter.restart();
        for x in speech(48_000.0, 107.0, 5.0) {
            meter.push(x);
        }
        assert_near(meter.hz(), 107.0, "asked");
        // What no filter gets over by itself.
        meter.push(f32::MAX);
        meter.push(f32::MAX);
        meter.restart();
        assert_eq!(meter.hz(), 0.0);
        for x in speech(48_000.0, 210.0, 13.0) {
            meter.push(x);
        }
        assert_near(meter.hz(), 210.0, "after a restart");
        assert_eq!(meter.left, 0);
        let looks = meter.looks;
        for x in speech(48_000.0, 107.0, 2.0) {
            meter.push(x);
        }
        assert_eq!(meter.looks, looks, "nothing to do outside a calibration");
    }
}
