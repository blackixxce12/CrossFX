//! What the calibration wizard counts on the microphone's signal besides its level: how much of it
//! is rumble, and how much of it is clipped. Both only listen.
//!
//! Real-time safe: no allocation, no locks, a fixed handful of operations per sample.

use crate::biquad::{
    MAX_CHANNELS, Real, Section, calc_butterworth_highpass, calc_butterworth_lowpass,
};

/// Rumble is what lies between these two: the visualizer's two lowest bands. The lower one keeps a
/// converter's constant offset out of it.
const RUMBLE_HZ: (Real, Real) = (42.0, 133.0);

/// A phase with less energy than this over all its frames was digital zeros: what is in it then is
/// the bias that keeps the filters out of the subnormals.
const NOTHING: f64 = 1.0e-12;

/// The share of a signal's energy that is rumble.
#[derive(Debug)]
pub(super) struct RumbleMeter {
    highpass: Section,
    lowpass: Section,
    /// The energy over the lower corner, and the part of it under the upper one.
    total: f64,
    low: f64,
    /// Whether what comes now has been through the echo canceller's high-pass, and the frames
    /// counted so far and those of them that had.
    behind: bool,
    frames: u64,
    behind_frames: u64,
}

impl RumbleMeter {
    pub(super) fn new(sample_rate: Real) -> Self {
        let mut meter = Self {
            highpass: Section::new(),
            lowpass: Section::new(),
            total: 0.0,
            low: 0.0,
            behind: false,
            frames: 0,
            behind_frames: 0,
        };
        meter.set_sample_rate(sample_rate);
        meter
    }

    pub(super) fn set_sample_rate(&mut self, sample_rate: Real) {
        self.highpass = Section::new();
        self.lowpass = Section::new();
        self.highpass.coeffs = calc_butterworth_highpass(sample_rate, RUMBLE_HZ.0);
        self.lowpass.coeffs = calc_butterworth_lowpass(sample_rate, RUMBLE_HZ.1);
    }

    /// Count from here. The filters keep their history: the signal goes on.
    pub(super) const fn restart(&mut self) {
        self.total = 0.0;
        self.low = 0.0;
        self.frames = 0;
        self.behind_frames = 0;
    }

    /// Whether the frames from now on come through an echo canceller's high-pass (AEC3's, on the
    /// Windows microphone lane), which has taken most of the band's lower half out first.
    pub(super) const fn set_behind_canceller(&mut self, behind: bool) {
        self.behind = behind;
    }

    /// Whether most of what [`Self::share`] counted came through the canceller's high-pass.
    pub(super) const fn behind_canceller(&self) -> bool {
        self.behind_frames > self.frames / 2
    }

    /// One frame, its channels averaged.
    #[inline]
    pub(super) fn push(&mut self, x: Real) {
        let x = self.highpass.tick_general(0, x);
        let low = self.lowpass.tick_general(0, x);
        self.total += f64::from(x) * f64::from(x);
        self.low += f64::from(low) * f64::from(low);
        self.frames += 1;
        self.behind_frames += u64::from(self.behind);
    }

    /// `0.0..=1.0`, and zero while nothing has been heard.
    pub(super) fn share(&self) -> f32 {
        if self.total > NOTHING && self.total.is_finite() && self.low.is_finite() {
            (self.low / self.total).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }
}

/// A sample at or above this counts as clipped: full scale less a hair, because a driver that
/// clips hands over `0.99997` as often as `1.0`.
const CLIP_LEVEL: f32 = 0.999;

/// This many equal samples in a row at the top of the signal are a flat top: a converter that ran
/// out below full scale, as it looks once a volume under 100 % has been applied to it. At sixteen
/// bits the round top of a whole 60 Hz wave, deeper than any voice, holds one value for four.
const FLAT_SAMPLES: u32 = 5;

/// Nothing quieter than this is looked at for flat tops, -12 dBFS: the fewer steps a wave has, the
/// longer its round top stays on one.
const FLAT_LEVEL: f32 = 0.25;

/// One side of one channel's wave: the highest it has gone, and how many samples lie flat there.
#[derive(Debug, Clone, Copy, Default)]
struct Top {
    level: f32,
    flat: u64,
}

impl Top {
    /// `run` samples in a row at `level`. Only ones at the very top are flat tops: whatever went
    /// higher later was not stopped there.
    fn take(&mut self, level: f32, run: u32) {
        if level > self.level {
            self.level = level;
            self.flat = 0;
        }
        if run >= FLAT_SAMPLES && level == self.level && (FLAT_LEVEL..CLIP_LEVEL).contains(&level) {
            self.flat = self.flat.saturating_add(u64::from(run));
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Channel {
    /// The last sample, and how many in a row have had its value.
    value: f32,
    run: u32,
    /// Above zero, and below it: a microphone's amplifier seldom runs out on both at one level.
    tops: [Top; 2],
}

impl Channel {
    fn end_run(&mut self) {
        let side = usize::from(self.value < 0.0);
        if let Some(top) = self.tops.get_mut(side) {
            top.take(self.value.abs(), self.run);
        }
        self.run = 0;
    }
}

/// How many samples of a capture are clipped: those at full scale, and those in the flat tops of a
/// wave cut off below it.
#[derive(Debug, Default)]
pub(super) struct ClipCounter {
    full_scale: u64,
    channels: [Channel; MAX_CHANNELS],
}

impl ClipCounter {
    pub(super) fn restart(&mut self) {
        *self = Self::default();
    }

    pub(super) fn push(&mut self, block: &[f32], channels: usize) {
        for frame in block.chunks_exact(channels.max(1)) {
            for (&x, channel) in frame.iter().zip(&mut self.channels) {
                if x.abs() >= CLIP_LEVEL {
                    self.full_scale = self.full_scale.saturating_add(1);
                }
                if x == channel.value {
                    channel.run = channel.run.saturating_add(1);
                } else {
                    channel.end_run();
                    channel.value = x;
                    channel.run = 1;
                }
            }
        }
    }

    pub(super) fn clipped(&self) -> u64 {
        self.channels
            .iter()
            .flat_map(|channel| &channel.tops)
            .fold(self.full_scale, |sum, top| sum.saturating_add(top.flat))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::InputEngine;
    use crossfx_core::messages::InputDspParams;

    const FS: f32 = 48_000.0;

    fn at_unity(signal: Vec<f32>) -> Vec<f32> {
        let sum: f64 = signal.iter().map(|x| f64::from(x * x)).sum();
        let rms = (sum / signal.len() as f64).sqrt() as f32;
        signal.into_iter().map(|x| x / rms).collect()
    }

    fn white(frames: usize) -> Vec<f32> {
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        at_unity(
            (0..frames)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    (state >> 40) as f32 / 8_388_608.0 - 1.0
                })
                .collect(),
        )
    }

    /// White noise at minus three decibels an octave: what a quiet room mostly is.
    fn pink(frames: usize) -> Vec<f32> {
        const POLES: [(f32, f32); 3] = [
            (0.997_65, 0.099_046),
            (0.963, 0.296_516_4),
            (0.57, 1.052_691_3),
        ];
        let mut state = [0.0_f32; 3];
        at_unity(
            white(frames)
                .into_iter()
                .map(|x| {
                    for (state, (pole, gain)) in state.iter_mut().zip(POLES) {
                        *state = pole * *state + gain * x;
                    }
                    state.iter().sum::<f32>() + 0.1848 * x
                })
                .collect(),
        )
    }

    fn tone(hz: f32, amplitude: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|n| amplitude * (n as f32 / FS * hz * std::f32::consts::TAU).sin())
            .collect()
    }

    /// `signal` with a `hz` hum `db` decibels louder than its own RMS of one.
    fn humming(signal: &[f32], hz: f32, db: f32) -> Vec<f32> {
        let amplitude = 10.0_f32.powf(db / 20.0) * std::f32::consts::SQRT_2;
        signal
            .iter()
            .zip(tone(hz, amplitude, signal.len()))
            .map(|(x, hum)| x + hum)
            .collect()
    }

    /// The share an engine running `params` reads of `signal` at about -50 dBFS, once its filters
    /// have settled.
    fn share(signal: &[f32], offset: f32, params: &InputDspParams) -> f32 {
        let (share, behind) = read(signal, offset, params, false);
        assert!(!behind);
        share
    }

    /// The share, and whether the engine was told it came through a canceller, of `signal`
    /// (through AEC3's high-pass first when `canceller`, as the Windows microphone lane has it).
    fn read(signal: &[f32], offset: f32, params: &InputDspParams, canceller: bool) -> (f32, bool) {
        let mut engine = InputEngine::new(FS, 480, 1);
        engine.apply(params);
        let mut quiet: Vec<f32> = signal.iter().map(|x| x * 0.003 + offset).collect();
        if canceller {
            quiet = through_aec3_high_pass(&quiet);
        }
        for (index, block) in quiet.chunks_mut(480).enumerate() {
            if index == 50 {
                engine.reset_capture_stats();
            }
            engine.set_behind_canceller(canceller);
            engine.process(block, 1);
        }
        let meters = engine.meters();
        (meters.capture_low_share, meters.capture_low_cancelled)
    }

    /// The high-pass of the Windows lane's echo canceller: AEC3's three sections at 48 kHz, as
    /// `sonora` 0.3 has them (`high_pass_filter.rs`), `a` without its leading one.
    fn through_aec3_high_pass(signal: &[f32]) -> Vec<f32> {
        const SECTIONS: [([f64; 3], [f64; 2]); 3] = [
            (
                [
                    0.921_379_016_356_416_8,
                    -1.842_755_237_006_405,
                    0.921_379_016_356_416_8,
                ],
                [-1.960_450_006_107_897, 0.961_186_297_907_966_7],
            ),
            (
                [1.0, -1.999_978_907_843_208_2, 1.0],
                [-1.992_383_416_914_997_2, 0.992_600_111_294_115_7],
            ),
            (
                [1.0, -1.999_963_252_032_581, 1.0],
                [-1.998_357_034_014_523_6, 0.998_492_849_180_519_8],
            ),
        ];
        let mut out: Vec<f64> = signal.iter().map(|&x| f64::from(x)).collect();
        for (b, a) in SECTIONS {
            let (mut x1, mut x2, mut y1, mut y2) = (0.0, 0.0, 0.0, 0.0);
            for sample in &mut out {
                let x = *sample;
                let y = b[0] * x + b[1] * x1 + b[2] * x2 - a[0] * y1 - a[1] * y2;
                (x2, x1, y2, y1) = (x1, x, y1, y);
                *sample = y;
            }
        }
        out.into_iter().map(|x| x as f32).collect()
    }

    #[test]
    fn rumble_is_told_from_a_room_s_noise() {
        // The reference cases of the wizard's limits (`crossfx-app`'s calibration): 0.25 on the
        // signal as the microphone gave it, and LIMIT_BEHIND where the Windows lane's echo
        // canceller stands in front, whose high-pass has taken most of 42 to 80 Hz out first.
        // The last column is the verdict behind the canceller: a 50 Hz hum is gone by then, and
        // the voice chain needs no higher corner for it; a fan's 100 Hz is not.
        const LIMIT_BEHIND: f32 = 0.18;
        let flat = InputDspParams::default();
        let (white, pink) = (white(96_000), pink(96_000));
        for (name, signal, rumble, rumble_behind) in [
            ("hiss", white.clone(), false, false),
            ("a room", pink.clone(), false, false),
            (
                "hiss and a faint hum",
                humming(&white, 100.0, -9.0),
                false,
                false,
            ),
            ("a room and a hum", humming(&pink, 50.0, -6.0), true, false),
            ("a room and a fan", humming(&pink, 100.0, -6.0), true, true),
            (
                "hiss and as much hum",
                humming(&white, 50.0, 0.0),
                true,
                false,
            ),
            (
                "a voice's lowest note",
                humming(&white, 220.0, 6.0),
                false,
                false,
            ),
        ] {
            let share = share(&signal, 0.0, &flat);
            let (behind, cancelled) = read(&signal, 0.0, &flat, true);
            println!("{name}: {share:.3} plain, {behind:.3} behind the canceller");
            assert!(cancelled, "{name}");
            assert_eq!(share > 0.25, rumble, "{name}: {share}");
            assert!((share - 0.25).abs() > 0.03, "{name} is too near: {share}");
            assert_eq!(behind > LIMIT_BEHIND, rumble_behind, "{name}: {behind}");
            assert!(
                (behind - LIMIT_BEHIND).abs() > 0.03,
                "{name} is too near behind the canceller: {behind}"
            );
        }
        // A converter's offset is no rumble.
        let offset = share(&white, 0.02, &flat);
        assert!(offset < 0.05, "{offset}");
    }

    #[test]
    fn the_running_preset_does_not_change_what_is_measured() {
        // cal-4: the calibrated 120 Hz high-pass hid the rumble it was chosen for.
        let signal = humming(&pink(48_000), 60.0, 0.0);
        let calibrated = InputDspParams {
            power: true,
            highpass_hz: 120.0,
            highpass_order: 4,
            ..InputDspParams::default()
        };
        let bypassed = InputDspParams {
            power: false,
            ..InputDspParams::default()
        };
        assert_eq!(
            share(&signal, 0.0, &calibrated),
            share(&signal, 0.0, &bypassed)
        );
    }

    #[test]
    fn digital_zeros_hold_no_rumble() {
        assert_eq!(
            share(&vec![0.0; 48_000], 0.0, &InputDspParams::default()),
            0.0
        );
    }

    fn clipped(signal: &[f32]) -> u64 {
        let mut counter = ClipCounter::default();
        for block in signal.chunks(480) {
            counter.push(block, 1);
        }
        counter.clipped()
    }

    /// As a sixteen-bit converter hands it over.
    fn in_steps(signal: &[f32]) -> Vec<f32> {
        signal
            .iter()
            .map(|x| (x.clamp(-1.0, 32_767.0 / 32_768.0) * 32_768.0).round() / 32_768.0)
            .collect()
    }

    /// Two seconds of something like a loud vowel: a low voice's first harmonics, with the level
    /// going up and down, its highest peak at `peak`.
    fn vowel(peak: f32) -> Vec<f32> {
        let voice: Vec<f32> = (0..96_000)
            .map(|n| {
                let t = n as f32 / FS * std::f32::consts::TAU;
                let wave = [(95.0, 1.0), (190.0, 0.8), (285.0, 0.5), (570.0, 0.6)]
                    .iter()
                    .map(|(hz, level)| level * (t * hz).sin())
                    .sum::<f32>();
                wave * (0.8 + 0.2 * (t * 2.0).sin())
            })
            .collect();
        let top = voice.iter().fold(0.0_f32, |top, x| top.max(x.abs()));
        voice.into_iter().map(|x| x / top * peak).collect()
    }

    #[test]
    fn a_loud_but_whole_voice_is_not_clipped() {
        for peak in [0.2, 0.3, 0.5, 0.8, 0.99] {
            assert_eq!(clipped(&in_steps(&vowel(peak))), 0, "peak {peak}");
            // The roundest top there is: a steady tone under any voice.
            assert_eq!(
                clipped(&in_steps(&tone(60.0, peak, 96_000))),
                0,
                "peak {peak}"
            );
        }
    }

    #[test]
    fn a_cut_off_voice_is_clipped_at_full_scale_and_at_any_volume_behind_the_converter() {
        let cut = in_steps(&vowel(1.6));
        let full = clipped(&cut);
        assert!(full > 1_000, "{full}");
        for volume in [0.9, 0.8, 0.5, 0.3] {
            let behind: Vec<f32> = cut.iter().map(|x| x * volume).collect();
            let flat = clipped(&behind);
            assert!(
                flat > full * 8 / 10 && flat <= full + full / 10,
                "volume {volume}: {flat} of {full}"
            );
        }
    }

    #[test]
    fn a_flat_stretch_counts_only_at_the_top_of_the_signal() {
        let held = |level: f32| vec![level; 20];
        let signal = [held(0.5), vec![0.1], held(0.6), vec![0.7, 0.0]].concat();
        assert_eq!(clipped(&signal), 0, "it went on to 0.7");
        let signal = [held(0.6), vec![0.1], held(0.6), vec![0.5, 0.0]].concat();
        assert_eq!(clipped(&signal), 40);
        // Each side of the wave has a top of its own.
        let signal = [held(-0.4), vec![0.7, 0.0]].concat();
        assert_eq!(clipped(&signal), 20);
        assert_eq!(clipped(&held(0.2)), 0);
        assert_eq!(clipped(&[f32::NAN, 0.3, f32::NAN]), 0);
    }

    #[test]
    fn each_channel_is_watched_by_itself() {
        let mut counter = ClipCounter::default();
        let block: Vec<f32> = (0..20).flat_map(|_| [0.5, 0.4]).chain([0.0; 2]).collect();
        counter.push(&block, 2);
        assert_eq!(counter.clipped(), 40);
        counter.restart();
        assert_eq!(counter.clipped(), 0);
    }
}
