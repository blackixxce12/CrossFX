//! The Slowed + Reverb Hall (design 3.10 §4, tests of §8.1): its level and its tail against the
//! strength mapping, its switching, its gate, its stability and its layout, driven through the
//! public API, with no devices.

use crossfx_core::messages::{DspParams, ModeReverb};
use crossfx_core::reverb::{self, HallTuning};
use crossfx_dsp::effects::Hall;
use realfft::RealFftPlanner;

/// A deterministic xorshift.
struct Noise(u64);

impl Noise {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1_u64 << 53) as f64
    }
}

/// `frames` of pink noise band-limited to 20 Hz–20 kHz, built in the frequency domain, at an RMS
/// of `rms`.
fn pink(frames: usize, sample_rate: f32, rms: f32, seed: u64) -> Vec<f32> {
    let mut planner = RealFftPlanner::<f64>::new();
    let inverse = planner.plan_fft_inverse(frames);
    let mut spectrum = inverse.make_input_vec();
    let mut noise = Noise(seed);
    let bin_hz = f64::from(sample_rate) / frames as f64;
    for (bin, value) in spectrum.iter_mut().enumerate() {
        let hz = bin as f64 * bin_hz;
        let phase = noise.next() * std::f64::consts::TAU;
        *value = if (20.0..=20_000.0).contains(&hz) && bin + 1 < frames / 2 {
            realfft::num_complex::Complex::from_polar(1.0 / hz.sqrt(), phase)
        } else {
            realfft::num_complex::Complex::new(0.0, 0.0)
        };
    }
    let mut out = inverse.make_output_vec();
    inverse.process(&mut spectrum, &mut out).unwrap();
    let power: f64 = out.iter().map(|s| s * s).sum::<f64>() / frames as f64;
    let scale = f64::from(rms) / power.sqrt();
    out.iter().map(|s| (s * scale) as f32).collect()
}

fn engaged(sample_rate: f32, strength: u8, tuning: HallTuning) -> Hall {
    let mut hall = Hall::with_tuning(sample_rate, tuning);
    hall.set_mode(ModeReverb::Hall { strength });
    hall.settle();
    hall
}

fn interleave(mono: &[f32], channels: usize) -> Vec<f32> {
    mono.iter()
        .flat_map(|&s| std::iter::repeat_n(s, channels))
        .collect()
}

fn process_in_blocks(hall: &mut Hall, buffer: &mut [f32], channels: usize, block: usize) {
    for chunk in buffer.chunks_mut(block * channels) {
        hall.process(chunk, channels);
    }
}

/// The wet's RMS on pink noise relative to the dry's, dB, stereo, the same noise in both channels.
fn wet_level_db(sample_rate: f32, strength: u8, tuning: HallTuning) -> f64 {
    let seconds = 20.0;
    let frames = (sample_rate * seconds) as usize;
    let input = pink(frames, sample_rate, 0.1, 7);
    let mut hall = engaged(sample_rate, strength, tuning);
    let mut buffer = interleave(&input, 2);
    process_in_blocks(&mut hall, &mut buffer, 2, 512);
    let skip = (sample_rate * 5.0) as usize;
    let (mut wet, mut dry) = (0.0_f64, 0.0_f64);
    for (n, &x) in input.iter().enumerate().skip(skip) {
        let d = f64::from(x) * f64::from(crossfx_dsp::effects::hall::DRY_GAIN);
        for side in 0..2 {
            let w = f64::from(buffer[n * 2 + side]) - d;
            wet += w * w;
            dry += d * d;
        }
    }
    10.0 * (wet / dry).log10()
}

/// RT60 of the wet tail, seconds: Schroeder's backward integral of an impulse's energy in 10 ms
/// blocks, a least-squares line from −5 to −35 dB, extrapolated to −60 dB.
fn rt60(sample_rate: f32, strength: u8, tuning: HallTuning) -> f64 {
    rt60_in(sample_rate, strength, tuning, None)
}

fn rt60_in(sample_rate: f32, strength: u8, tuning: HallTuning, band: Option<f32>) -> f64 {
    let frames = (sample_rate * 14.0) as usize;
    let mut hall = engaged(sample_rate, strength, tuning);
    let mut buffer = vec![0.0_f32; frames * 2];
    buffer[0] = 1.0;
    buffer[1] = 1.0;
    process_in_blocks(&mut hall, &mut buffer, 2, 512);
    buffer[0] = 0.0;
    buffer[1] = 0.0;
    if let Some(centre) = band {
        use crossfx_dsp::biquad::{Section, calc_butterworth_highpass, calc_butterworth_lowpass};
        let mut filters = [
            Section::new(),
            Section::new(),
            Section::new(),
            Section::new(),
        ];
        filters[0].coeffs = calc_butterworth_highpass(sample_rate, centre / 1.414);
        filters[1].coeffs = calc_butterworth_highpass(sample_rate, centre / 1.414);
        filters[2].coeffs = calc_butterworth_lowpass(sample_rate, centre * 1.414);
        filters[3].coeffs = calc_butterworth_lowpass(sample_rate, centre * 1.414);
        for frame in buffer.chunks_exact_mut(2) {
            for (channel, sample) in frame.iter_mut().enumerate() {
                for f in &mut filters {
                    *sample = f.tick_general(channel, *sample);
                }
            }
        }
    }
    let block = (sample_rate * 0.01) as usize;
    let energy: Vec<f64> = buffer
        .chunks(block * 2)
        .map(|chunk| chunk.iter().map(|&s| f64::from(s) * f64::from(s)).sum())
        .collect();
    let mut integral = vec![0.0; energy.len()];
    let mut sum = 0.0;
    for (slot, e) in integral.iter_mut().zip(&energy).rev() {
        sum += e;
        *slot = sum;
    }
    let db: Vec<f64> = integral
        .iter()
        .map(|&v| 10.0 * (v / integral[0]).max(1e-30).log10())
        .collect();
    let points: Vec<(f64, f64)> = db
        .iter()
        .enumerate()
        .filter(|&(_, &d)| (-35.0..=-5.0).contains(&d))
        .map(|(i, &d)| (i as f64 * 0.01, d))
        .collect();
    assert!(points.len() > 10, "the tail is too short to measure");
    let n = points.len() as f64;
    let (sx, sy) = points
        .iter()
        .fold((0.0, 0.0), |(a, b), &(x, y)| (a + x, b + y));
    let (mx, my) = (sx / n, sy / n);
    let (sxy, sxx) = points.iter().fold((0.0, 0.0), |(a, b), &(x, y)| {
        (a + (x - mx) * (y - my), b + (x - mx) * (x - mx))
    });
    let slope = sxy / sxx;
    -60.0 / slope
}

#[test]
fn hall_calibration() {
    for decay in [0.53_f32, 0.55, 0.57, 0.60, 0.62, 0.65, 0.68, 0.70] {
        let tuning = HallTuning {
            decay,
            ..HallTuning::DEFAULT
        };
        let wanted = tuning.wet_db(50);
        for rate in [48_000.0, 192_000.0] {
            let level = wet_level_db(rate, 50, tuning);
            let t60 = rt60(rate, 50, tuning);
            let mid = (rt60_in(rate, 50, tuning, Some(500.0))
                + rt60_in(rate, 50, tuning, Some(1000.0)))
                / 2.0;
            println!(
                "decay {decay} rate {rate}: tank gain {:.3} dB, RT60 broadband {t60:.3} s, mid {mid:.3} s",
                level - f64::from(wanted)
            );
        }
    }
    let _ = (DspParams::default(), reverb::STRENGTH_DEFAULT);
}
