//! The Slowed + Reverb Hall (item 3.10, design §4 and the DSP tests of §8.1): its level and its
//! tail against the strength mapping, its switching, its gate, its stability, its layout and its
//! cost, driven through the public API, with no devices.
//!
//! Levels are measured as the design defines them: the wet's RMS on pink noise (band-limited to
//! 20 Hz–20 kHz, the same in both channels) relative to the dry's. RT60s are the usual "RT60, mid":
//! the mean of the T30 RT60s of the 500 Hz and 1 kHz octaves, from Schroeder's backward integral
//! of an impulse's energy.

use crossfx_core::Effect;
use crossfx_core::messages::{DspParams, ModeReverb, TailEnd};
use crossfx_core::reverb::{self, HallTuning};
use crossfx_dsp::biquad::{Section, calc_butterworth_highpass, calc_butterworth_lowpass};
use crossfx_dsp::effects::dynamic_boost::MAX_OUTPUT;
use crossfx_dsp::effects::hall::{DRY_GAIN, MONO_FOLD};
use crossfx_dsp::effects::{Chain, Hall};
use crossfx_dsp::{Effect as _, Engine};
use realfft::RealFftPlanner;
use realfft::num_complex::Complex;

const RATES: [f32; 4] = [44_100.0, 48_000.0, 96_000.0, 192_000.0];

/// A deterministic xorshift.
struct Noise(u64);

impl Noise {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1_u64 << 53) as f64
    }

    /// Uniform in −1..1.
    fn white(&mut self) -> f32 {
        (self.next() * 2.0 - 1.0) as f32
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
    let last = spectrum.len() - 1;
    for (bin, value) in spectrum.iter_mut().enumerate() {
        let hz = bin as f64 * bin_hz;
        let phase = noise.next() * std::f64::consts::TAU;
        *value = if (20.0..=20_000.0).contains(&hz) && bin < last {
            Complex::from_polar(1.0 / hz.sqrt(), phase)
        } else {
            Complex::new(0.0, 0.0)
        };
    }
    let mut out = inverse.make_output_vec();
    inverse
        .process(&mut spectrum, &mut out)
        .expect("an inverse FFT");
    let power = out.iter().map(|s| s * s).sum::<f64>() / frames as f64;
    let scale = f64::from(rms) / power.sqrt();
    out.iter().map(|s| (s * scale) as f32).collect()
}

fn sine(frames: usize, sample_rate: f32, hz: f32, amplitude: f32) -> Vec<f32> {
    (0..frames)
        .map(|n| amplitude * (std::f32::consts::TAU * hz * n as f32 / sample_rate).sin())
        .collect()
}

fn engaged(sample_rate: f32, strength: u8, tuning: HallTuning) -> Hall {
    let mut hall = Hall::with_tuning(sample_rate, tuning);
    hall.set_mode(ModeReverb::Hall { strength });
    hall.settle();
    hall
}

fn engaged_custom(
    sample_rate: f32,
    algorithm: crossfx_core::ReverbAlgorithm,
    strength: u8,
) -> Hall {
    let config = crossfx_core::ReverbConfig::for_algorithm(algorithm);
    let mut hall = Hall::new(sample_rate);
    hall.set_mode(config.to_mode_reverb(strength));
    hall.settle();
    hall
}

fn engaged_params(sample_rate: f32, mode: ModeReverb) -> Hall {
    let mut hall = Hall::new(sample_rate);
    hall.set_mode(mode);
    hall.settle();
    hall
}

fn interleave(mono: &[f32], channels: usize) -> Vec<f32> {
    mono.iter()
        .flat_map(|&s| std::iter::repeat_n(s, channels))
        .collect()
}

fn run(hall: &mut Hall, buffer: &mut [f32], channels: usize, block: usize) {
    for chunk in buffer.chunks_mut(block * channels) {
        hall.process(chunk, channels);
    }
}

fn channel(buffer: &[f32], channels: usize, index: usize) -> Vec<f32> {
    buffer
        .iter()
        .skip(index)
        .step_by(channels)
        .copied()
        .collect()
}

fn largest_step(signal: &[f32]) -> f32 {
    signal
        .windows(2)
        .fold(0.0, |most, pair| most.max((pair[1] - pair[0]).abs()))
}

fn peak(signal: &[f32]) -> f32 {
    signal.iter().fold(0.0, |most, s| most.max(s.abs()))
}

fn rms(signal: &[f32]) -> f64 {
    (signal
        .iter()
        .map(|&s| f64::from(s) * f64::from(s))
        .sum::<f64>()
        / signal.len() as f64)
        .sqrt()
}

/// The wet's RMS on pink noise relative to the dry's, dB: stereo, the same noise in both channels,
/// `seconds` long, the first two left out while the tail builds.
fn wet_level_db(sample_rate: f32, strength: u8, tuning: HallTuning, seconds: f32) -> f64 {
    let frames = (sample_rate * seconds) as usize;
    let input = pink(frames, sample_rate, 0.1, 7);
    let mut hall = engaged(sample_rate, strength, tuning);
    let mut buffer = interleave(&input, 2);
    run(&mut hall, &mut buffer, 2, 512);
    let skip = (sample_rate * 2.0) as usize;
    let (mut wet, mut dry) = (0.0_f64, 0.0_f64);
    for (n, &x) in input.iter().enumerate().skip(skip) {
        let d = f64::from(x) * f64::from(DRY_GAIN);
        for side in 0..2 {
            let w = f64::from(buffer[n * 2 + side]) - d;
            wet += w * w;
            dry += d * d;
        }
    }
    10.0 * (wet / dry).log10()
}

/// The stage's stereo impulse response, `seconds` long, the dry impulse taken out.
fn impulse_response(sample_rate: f32, strength: u8, tuning: HallTuning, seconds: f32) -> Vec<f32> {
    let frames = (sample_rate * seconds) as usize;
    let mut hall = engaged(sample_rate, strength, tuning);
    let mut buffer = vec![0.0_f32; frames * 2];
    buffer[0] = 1.0;
    buffer[1] = 1.0;
    run(&mut hall, &mut buffer, 2, 512);
    buffer[0] = 0.0;
    buffer[1] = 0.0;
    buffer
}

/// T30 RT60 of an interleaved stereo response in the octave around `centre`.
fn octave_rt60(response: &[f32], sample_rate: f32, centre: f32) -> f64 {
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
    let mut band = response.to_vec();
    for frame in band.as_chunks_mut::<2>().0 {
        for (side, sample) in frame.iter_mut().enumerate() {
            for filter in &mut filters {
                *sample = filter.tick_general(side, *sample);
            }
        }
    }
    schroeder_rt60(&band, sample_rate)
}

fn schroeder_rt60(response: &[f32], sample_rate: f32) -> f64 {
    let block = (sample_rate * 0.01) as usize;
    let energy: Vec<f64> = response
        .chunks(block * 2)
        .map(|chunk| chunk.iter().map(|&s| f64::from(s) * f64::from(s)).sum())
        .collect();
    let mut integral = vec![0.0; energy.len()];
    let mut sum = 0.0;
    for (slot, e) in integral.iter_mut().zip(&energy).rev() {
        sum += e;
        *slot = sum;
    }
    let points: Vec<(f64, f64)> = integral
        .iter()
        .enumerate()
        .map(|(i, &v)| (i as f64 * 0.01, 10.0 * (v / integral[0]).max(1e-30).log10()))
        .filter(|&(_, db)| (-35.0..=-5.0).contains(&db))
        .collect();
    assert!(points.len() > 10, "the tail is too short to measure");
    let n = points.len() as f64;
    let (mx, my) = points
        .iter()
        .fold((0.0, 0.0), |(a, b), &(x, y)| (a + x / n, b + y / n));
    let (sxy, sxx) = points.iter().fold((0.0, 0.0), |(a, b), &(x, y)| {
        (a + (x - mx) * (y - my), b + (x - mx) * (x - mx))
    });
    -60.0 / (sxy / sxx)
}

/// RT60, mid: the mean of the 500 Hz and 1 kHz octaves.
fn rt60_mid(sample_rate: f32, strength: u8, tuning: HallTuning) -> f64 {
    let response = impulse_response(sample_rate, strength, tuning, 6.0);
    (octave_rt60(&response, sample_rate, 500.0) + octave_rt60(&response, sample_rate, 1_000.0))
        / 2.0
}

// ---- level and tail against the mapping -------------------------------------------------------

#[test]
fn at_the_default_strength_the_tail_and_the_level_are_the_designs_at_every_rate() {
    for rate in RATES {
        let rt60 = rt60_mid(rate, 50, HallTuning::DEFAULT);
        assert!((2.3..=3.1).contains(&rt60), "{rate} Hz: RT60 {rt60:.3} s");
        let level = wet_level_db(rate, 50, HallTuning::DEFAULT, 6.0);
        assert!((level + 4.0).abs() <= 0.5, "{rate} Hz: wet {level:.2} dB");
        println!("50 %, {rate} Hz: RT60 {rt60:.3} s, wet {level:.2} dB");
    }
}

#[test]
fn at_the_ends_of_the_slider_the_tail_and_the_level_are_the_designs() {
    for (strength, wanted_rt60, wanted_db) in [(10, 2.2, -7.0), (100, 3.5, -0.25)] {
        let rt60 = rt60_mid(48_000.0, strength, HallTuning::DEFAULT);
        assert!(
            (rt60 - wanted_rt60).abs() <= 0.4,
            "{strength} %: RT60 {rt60:.3} s"
        );
        let level = wet_level_db(48_000.0, strength, HallTuning::DEFAULT, 6.0);
        assert!(
            (level - wanted_db).abs() <= 0.5,
            "{strength} %: wet {level:.2} dB"
        );
        println!("{strength} %, 48 kHz: RT60 {rt60:.3} s, wet {level:.2} dB");
    }
}

#[test]
fn the_measured_tail_follows_rt60_from_decay() {
    // The design's three points, and both ends of what the tuning can reach.
    let tuned = |decay| HallTuning {
        decay,
        ..HallTuning::DEFAULT
    };
    for (strength, tuning) in [
        (10, HallTuning::DEFAULT),
        (50, HallTuning::DEFAULT),
        (100, HallTuning::DEFAULT),
        (10, tuned(0.56)),
        (100, tuned(0.66)),
    ] {
        let decay = tuning.decay(strength);
        let measured = rt60_mid(48_000.0, strength, tuning);
        let mapped = reverb::rt60_from_decay(f64::from(decay));
        assert!(
            (measured - mapped).abs() <= 0.15,
            "decay {decay}: measured {measured:.3} s, mapped {mapped:.3} s"
        );
        println!("decay {decay}: measured {measured:.3} s, mapped {mapped:.3} s");
    }
}

#[test]
fn the_tuning_moves_the_centre_and_the_strength_moves_around_it() {
    let tuning = HallTuning::parse("decay=0.64,wet_db=-3").expect("parses");
    let level = wet_level_db(48_000.0, 50, tuning, 6.0);
    assert!((level + 3.0).abs() <= 0.5, "wet {level:.2} dB");
    let level = wet_level_db(48_000.0, 10, tuning, 6.0);
    assert!((level + 6.0).abs() <= 0.5, "wet {level:.2} dB");
    let rt60 = rt60_mid(48_000.0, 50, tuning);
    let mapped = reverb::rt60_from_decay(0.64);
    assert!(
        (rt60 - mapped).abs() <= 0.15,
        "{rt60:.3} against {mapped:.3}"
    );
}

#[test]
fn the_wet_starts_after_the_pre_delay_and_the_dry_is_never_delayed() {
    // The first wet sample comes when the pre-delay ends, from in front of the tank; the shortest
    // way through it to an output tap takes 9 ms more.
    let first = |pre_ms: f32| {
        let tuning = HallTuning {
            pre_ms,
            ..HallTuning::DEFAULT
        };
        let response = impulse_response(48_000.0, 100, tuning, 0.1);
        channel(&response, 2, 0)
            .iter()
            .position(|s| s.abs() > 1e-9)
            .expect("a wet tail")
    };
    let (at_20, at_25, at_30) = (first(20.0), first(25.0), first(30.0));
    assert!(
        (960..960 + 5).contains(&at_20),
        "first wet sample at {at_20}"
    );
    assert_eq!(at_25, at_20 + 240);
    assert_eq!(at_30, at_20 + 480);
    // The dry impulse is on the very first frame, at −1 dB.
    let mut hall = engaged(48_000.0, 50, HallTuning::DEFAULT);
    let mut buffer = vec![0.0; 2 * 64];
    buffer[0] = 1.0;
    buffer[1] = 1.0;
    hall.process(&mut buffer, 2);
    assert_eq!(buffer[0], DRY_GAIN);
    assert_eq!(buffer[1], DRY_GAIN);
    assert!(buffer[2..].iter().all(|s| s.abs() < 1e-9));
    assert_eq!(hall.latency_frames(), 0);
}

// ---- switching -------------------------------------------------------------------------------

/// The click tests' tone: 220 Hz at −6 dBFS, a cosine. Every fifth 480-frame block starts on a
/// whole number of its cycles, so a switch at such a block lands on the tone's **peak**: a gain
/// that stepped there instead of gliding would step the sample by the most it can. (A sine would
/// put every such switch on a zero crossing, where a gain step does not move the sample at all.)
fn peak_tone(frames: usize) -> Vec<f32> {
    (0..frames)
        .map(|n| 0.5 * (std::f32::consts::TAU * 220.0 * n as f32 / 48_000.0).cos())
        .collect()
}

/// [`peak_tone`] on both channels through a stage, `seconds` long in 480-frame blocks, `change`
/// called before each block with its index; the left channel out. The switches the tests make
/// (blocks 100, 200, 230, 300) all land on a peak; 230 is 2.3 s, 506 cycles.
fn tone_through(
    hall: &mut Hall,
    seconds: f32,
    mut change: impl FnMut(&mut Hall, usize),
) -> Vec<f32> {
    let frames = (48_000.0 * seconds) as usize;
    let mut out = interleave(&peak_tone(frames), 2);
    for (block, chunk) in out.chunks_mut(480 * 2).enumerate() {
        change(hall, block);
        hall.process(chunk, 2);
    }
    channel(&out, 2, 0)
}

/// The largest step a steady stretch has, with 5 % to spare: what a switch may not exceed.
fn step_bound(steady: &[f32]) -> f32 {
    largest_step(steady) * 1.05
}

#[test]
fn engaging_fades_the_reverb_in_without_a_click() {
    // Engaged after one second of tone. The bound is the steady sound's on either side of the
    // switch, so the switch adds no step the sound does not have anyway.
    let mut hall = Hall::new(48_000.0);
    let out = tone_through(&mut hall, 4.0, |hall, block| {
        if block == 100 {
            hall.set_mode(ModeReverb::DEFAULT_HALL);
        }
    });
    let before = &out[..48_000];
    let bound = step_bound(&out[48_000 * 3..]).max(step_bound(before));
    let transition = largest_step(&out[48_000 - 1..48_000 * 2]);
    assert!(
        transition <= bound,
        "engaging stepped by {transition}, the steady sounds by {bound}"
    );
    // Before the switch the stage did not touch the tone.
    assert_eq!(before, &peak_tone(48_000)[..]);
}

#[test]
fn disengaging_lets_the_tail_ring_out_without_a_click_and_stops_after_it() {
    let mut hall = engaged(48_000.0, 100, HallTuning::DEFAULT);
    let out = tone_through(&mut hall, 9.0, |hall, block| {
        if block == 300 {
            hall.set_mode(ModeReverb::Off);
        }
    });
    // The dry is back at 0 dB after 20 ms, the wet gone only after 300: in between, the sum may be
    // louder than the engaged sound by what the dry gained. That neither steps is
    // `no_slider_of_any_type_clicks`.
    let dry_back = largest_step(&peak_tone(480)) * (1.0 - DRY_GAIN);
    let bound = step_bound(&out[48_000..48_000 * 3]) + dry_back;
    let transition = largest_step(&out[48_000 * 3 - 1..48_000 * 4]);
    assert!(
        transition <= bound,
        "disengaging stepped by {transition}, the engaged sound by {bound}"
    );
    // The wet fades within 0.3 s; certainly by the old 1.5 × RT60 upper bound (3.46 s at 100 %),
    // from then on the tone is untouched: the dry gain is back on exactly 1.
    assert!(!hall.is_active());
    let ring = (1.5 * reverb::rt60_from_decay(f64::from(reverb::decay(100))) * 48_000.0) as usize;
    let after = 48_000 * 3 + ring + 480;
    assert_eq!(&out[after..], &peak_tone(48_000 * 9)[after..]);
}

#[test]
fn a_tail_in_silence_stops_by_its_cap_or_once_it_is_under_minus_120_dbfs() {
    let cap = 1.5 * reverb::rt60_from_decay(f64::from(reverb::decay(50)));
    // A loud tail stops by the cap.
    let mut hall = engaged(48_000.0, 50, HallTuning::DEFAULT);
    let mut music = interleave(&pink(48_000, 48_000.0, 0.2, 3), 2);
    run(&mut hall, &mut music, 2, 480);
    hall.set_mode(ModeReverb::Off);
    assert!(hall.is_active(), "the tail rings");
    let mut blocks = 0;
    while hall.is_active() {
        let mut silence = vec![0.0; 480 * 2];
        hall.process(&mut silence, 2);
        blocks += 1;
        assert!(blocks < 2_000, "the tail never stopped");
    }
    let seconds = f64::from(blocks) * 0.01;
    assert!(
        seconds <= cap + 0.02,
        "{seconds} s against the cap of {cap}"
    );

    // A quiet tail stops on the −120 dBFS test, well before the cap.
    let mut hall = engaged(48_000.0, 50, HallTuning::DEFAULT);
    let mut whisper = interleave(&pink(4_800, 48_000.0, 1e-5, 3), 2);
    run(&mut hall, &mut whisper, 2, 480);
    hall.set_mode(ModeReverb::Off);
    let mut blocks = 0;
    while hall.is_active() {
        let mut silence = vec![0.0; 480 * 2];
        hall.process(&mut silence, 2);
        assert!(peak(&silence) < 1e-4);
        blocks += 1;
        assert!(blocks < 2_000, "the tail never stopped");
    }
    assert!(
        f64::from(blocks) * 0.01 < cap / 2.0,
        "a whisper's tail rang {blocks} blocks"
    );
}

#[test]
fn engaged_again_while_the_tail_rings_the_tank_carries_on() {
    let mut hall = engaged(48_000.0, 50, HallTuning::DEFAULT);
    let out = tone_through(&mut hall, 4.0, |hall, block| match block {
        200 => hall.set_mode(ModeReverb::Off),
        230 => hall.set_mode(ModeReverb::DEFAULT_HALL),
        _ => {}
    });
    let bound = step_bound(&out[48_000..48_000 * 2]).max(step_bound(&out[48_000 * 3..]));
    let transition = largest_step(&out[48_000 * 2 - 1..48_000 * 3]);
    assert!(transition <= bound, "{transition} against {bound}");
    assert!(hall.is_engaged());
}

#[test]
fn a_new_strength_glides_the_wet_and_the_decay_without_a_click() {
    for (from, to) in [(10, 100), (100, 10), (50, 55)] {
        let mut hall = engaged(48_000.0, from, HallTuning::DEFAULT);
        let mut decays = Vec::new();
        let out = tone_through(&mut hall, 5.0, |hall, block| {
            decays.push(hall.decay());
            if block == 300 {
                hall.set_mode(ModeReverb::Hall { strength: to });
            }
        });
        decays.push(hall.decay());
        let bound = step_bound(&out[48_000..48_000 * 3]).max(step_bound(&out[48_000 * 4..]));
        let transition = largest_step(&out[48_000 * 3 - 1..48_000 * 4]);
        assert!(
            transition <= bound,
            "{from} -> {to} %: {transition} against {bound}"
        );
        // The decay: `decays[n]` is what block n - 1 ran on. 200 ms, a straight line,
        // monotonic, inside the stable range, landed.
        let target = engaged(48_000.0, to, HallTuning::DEFAULT).decay();
        let glide = &decays[300..=322];
        let (least, most) = (decays[0].min(target), decays[0].max(target));
        assert!(most < 0.72 && glide.iter().all(|d| (least..=most).contains(d)));
        assert!(glide.windows(2).all(|pair| if to > from {
            pair[1] >= pair[0]
        } else {
            pair[1] <= pair[0]
        }));
        assert_ne!(decays[311], target, "{from} -> {to}: landed after 100 ms");
        assert_eq!(decays[321], target, "{from} -> {to}: not landed by 200 ms");
        assert_eq!(hall.strength(), Some(to));
    }
}

// ---- the ramps themselves ---------------------------------------------------------------------
//
// The click tests above bound the largest step; these pin each ramp's length and shape, so that a
// ramp shortened to a jump fails here whatever the tone does at the switch.

/// The dry gain a stage plays on each of its first `frames` frames: a constant input, so the
/// output over the input is the gain while the wet has not arrived (the pre-delay alone is 25 ms,
/// 1 200 frames; the first wet sample comes about 9 ms after it).
fn dry_gains(hall: &mut Hall, frames: usize) -> Vec<f32> {
    let mut buffer = vec![0.5_f32; frames * 2];
    hall.process(&mut buffer, 2);
    channel(&buffer, 2, 0).iter().map(|s| s / 0.5).collect()
}

/// `gains` is a straight line from `from` to `to` over `frames` frames, landed from then on.
fn assert_linear(gains: &[f32], from: f32, to: f32, frames: usize, what: &str) {
    for (n, &gain) in gains.iter().enumerate() {
        let expected = if n + 1 >= frames {
            to
        } else {
            from + (to - from) * (n + 1) as f32 / frames as f32
        };
        // A frame's step is 1.1e-4; the ramp's own rounding over 960 steps stays well under it.
        assert!(
            (gain - expected).abs() < 5e-5,
            "{what}, frame {n}: {gain} against {expected}"
        );
    }
}

#[test]
fn the_dry_glides_in_a_straight_line_over_twenty_ms_both_ways() {
    let glide = crossfx_dsp::smooth::glide_frames(48_000.0) as usize;
    assert_eq!(glide, 960);
    // Engaging from rest: 0 dB down to −1 dB.
    let mut hall = Hall::new(48_000.0);
    hall.set_mode(ModeReverb::DEFAULT_HALL);
    assert_linear(
        &dry_gains(&mut hall, 1_100),
        1.0,
        DRY_GAIN,
        glide,
        "engaging",
    );
    // Disengaging, on a tank nothing has reached yet: −1 dB back up to 0 dB.
    let mut hall = engaged(48_000.0, 50, HallTuning::DEFAULT);
    hall.set_mode(ModeReverb::Off);
    assert_linear(
        &dry_gains(&mut hall, 1_100),
        DRY_GAIN,
        1.0,
        glide,
        "disengaging",
    );
}

/// Two stereo runs of one input in one block each: the second's wet over the first's, frame by
/// frame, wherever the first's is large enough to divide by, from frame `from` on.
fn wet_ratios(reference: &[f32], other: &[f32], from: usize) -> Vec<(usize, f32)> {
    channel(reference, 2, 0)
        .iter()
        .zip(channel(other, 2, 0))
        .enumerate()
        .skip(from)
        .filter(|(_, (r, _))| r.abs() > 1e-4)
        .map(|(n, (r, o))| (n, o / r))
        .collect()
}

#[test]
fn engaged_from_rest_the_wet_fades_in_over_a_hundred_ms() {
    // One impulse, into a stage engaged from rest and into one whose wet has landed, once the
    // feed's own 20 ms fade-in is over. Their tanks hear the same thing, so the ratio of their
    // outputs after the impulse is the wet's fade-in itself.
    let frames = 9_600;
    let mut impulse = vec![0.0_f32; frames * 2];
    impulse[1_920] = 1.0;
    impulse[1_921] = 1.0;
    let mut landed = engaged(48_000.0, 50, HallTuning::DEFAULT);
    let mut reference = impulse.clone();
    landed.process(&mut reference, 2);
    let mut fading = Hall::new(48_000.0);
    fading.set_mode(ModeReverb::DEFAULT_HALL);
    let mut faded = impulse;
    fading.process(&mut faded, 2);

    let engage = (48_000.0 * crossfx_dsp::effects::hall::ENGAGE_SECONDS).round() as usize;
    assert_eq!(engage, 4_800);
    let ratios = wet_ratios(&reference, &faded, 961);
    // Compared both while the fade is under way (the impulse's wet arrives about 34 ms after it,
    // at 54 ms) and after.
    assert!(ratios.iter().filter(|(n, _)| *n < 4_000).count() > 100);
    assert!(ratios.iter().filter(|(n, _)| *n >= engage).count() > 1_000);
    for (n, ratio) in ratios {
        let expected = ((n + 1) as f32 / engage as f32).min(1.0);
        assert!(
            (ratio - expected).abs() < 1e-3,
            "frame {n}: the wet at {ratio} of its level, {expected} wanted"
        );
    }
}

#[test]
fn disengaging_fades_the_feed_into_the_tank_over_twenty_ms() {
    // An impulse 480 frames after the switch, part way down the feed's fade, against the same
    // impulse into a stage still engaged: its tail is the feed's value there, while the wet gain
    // itself glides down over the stopped tail's 0.3 s.
    let frames = 9_600;
    let mut impulse = vec![0.0_f32; frames * 2];
    impulse[960] = 1.0;
    impulse[961] = 1.0;
    let mut on = engaged(48_000.0, 50, HallTuning::DEFAULT);
    let mut reference = impulse.clone();
    on.process(&mut reference, 2);
    let mut off = engaged(48_000.0, 50, HallTuning::DEFAULT);
    off.set_mode(ModeReverb::Off);
    let mut fed = impulse;
    off.process(&mut fed, 2);

    let feed = 1.0 - 481.0 / 960.0;
    let stop = (48_000.0 * crossfx_dsp::effects::hall::STOPPED_SECONDS).round() as usize;
    let ratios = wet_ratios(&reference, &fed, 481);
    assert!(ratios.len() > 1_000, "too little wet to compare");
    for (n, ratio) in ratios {
        let wet = (1.0 - (n + 1) as f32 / stop as f32).max(0.0);
        assert!(
            (ratio - feed * wet).abs() < 1e-3,
            "frame {n}: {ratio} of the engaged tail, the feed is at {feed} and the wet at {wet}"
        );
    }
}

#[test]
fn a_fast_stop_drops_the_tail_at_once_and_keeps_the_reverb_engaged() {
    for rate_change in [false, true] {
        let mut hall = engaged(48_000.0, 100, HallTuning::DEFAULT);
        let mut music = interleave(&pink(48_000, 48_000.0, 0.3, 5), 2);
        run(&mut hall, &mut music, 2, 480);
        if rate_change {
            hall.set_sample_rate(96_000.0);
        } else {
            hall.reset();
        }
        assert!(hall.is_engaged(), "rate change {rate_change}");
        let mut silence = vec![0.0; 2 * 9_600];
        run(&mut hall, &mut silence, 2, 480);
        assert!(
            peak(&silence) < 1e-20,
            "rate change {rate_change}: an old tail came back"
        );
    }
    // Ringing out when the stop comes: the tail is dropped and the stage goes idle.
    let mut hall = engaged(48_000.0, 100, HallTuning::DEFAULT);
    let mut music = interleave(&pink(48_000, 48_000.0, 0.3, 5), 2);
    run(&mut hall, &mut music, 2, 480);
    hall.set_mode(ModeReverb::Off);
    hall.reset();
    assert!(!hall.is_active());
}

#[test]
fn engaged_again_after_it_stopped_the_tank_starts_empty() {
    let mut hall = engaged(48_000.0, 100, HallTuning::DEFAULT);
    let mut music = interleave(&pink(48_000, 48_000.0, 0.3, 5), 2);
    run(&mut hall, &mut music, 2, 480);
    hall.set_mode(ModeReverb::Off);
    // Ringing for a moment, then stopped by a settle (a chain nobody has heard since).
    let mut silence = vec![0.0; 2 * 4_800];
    run(&mut hall, &mut silence, 2, 480);
    hall.settle();
    assert!(!hall.is_active());
    hall.set_mode(ModeReverb::DEFAULT_HALL);
    hall.settle();
    let mut silence = vec![0.0; 2 * 48_000];
    run(&mut hall, &mut silence, 2, 480);
    assert!(
        peak(&silence) < 1e-20,
        "the old engagement's tail came back"
    );
}

// ---- the end of the sound that feeds it -------------------------------------------------------

/// Pink noise for two seconds, then silence, with `act` called as it begins; the silence's
/// largest sample in each 10 ms.
fn tail_after(strength: u8, seconds: usize, act: impl FnOnce(&mut Hall)) -> (Vec<f32>, Hall) {
    let mut hall = engaged(48_000.0, strength, HallTuning::DEFAULT);
    let mut music = interleave(&pink(96_000, 48_000.0, 0.2, 5), 2);
    run(&mut hall, &mut music, 2, 480);
    act(&mut hall);
    let mut silence = vec![0.0; 2 * 48_000 * seconds];
    run(&mut hall, &mut silence, 2, 480);
    (silence.chunks(960).map(peak).collect(), hall)
}

/// The last 10 ms block at or above `db` dBFS, in seconds from the end of the sound.
fn heard_until(peaks: &[f32], db: f32) -> f32 {
    let level = 10.0_f32.powf(db / 20.0);
    let last = peaks.iter().rposition(|&peak| peak >= level);
    last.map_or(0.0, |block| (block + 1) as f32 * 0.01)
}

#[test]
fn a_stopped_sounds_tail_fades_away_in_three_tenths_of_a_second() {
    for strength in [10, 50, 100] {
        let (natural, _) = tail_after(strength, 6, |_| {});
        for disengaged in [false, true] {
            let (ended, hall) = tail_after(strength, 6, |hall| {
                hall.end_tail(TailEnd::Stopped);
                if disengaged {
                    hall.set_mode(ModeReverb::Off);
                }
            });
            println!(
                "{strength} %: heard over -70 dBFS for {:.2} s, {:.2} s once ended",
                heard_until(&natural, -70.0),
                heard_until(&ended, -70.0)
            );
            assert!(
                heard_until(&natural, -70.0) > 1.5,
                "a silence keeps its tail"
            );
            assert!(heard_until(&ended, -120.0) <= 0.31);
            // Smoothly: nothing is cut at once, and the first tenth is most of the tail.
            assert!(ended[9] > natural[9] * 0.5, "{} {}", ended[9], natural[9]);
            assert_eq!(hall.is_engaged(), !disengaged);
            assert_eq!(hall.is_active(), !disengaged);
        }
    }
    // The order of the two on the audio thread does not matter.
    let (ended, hall) = tail_after(50, 2, |hall| {
        hall.set_mode(ModeReverb::Off);
        hall.end_tail(TailEnd::Stopped);
    });
    assert!(heard_until(&ended, -120.0) <= 0.31);
    assert!(!hall.is_active());
}

#[test]
fn a_moved_sound_starts_with_an_empty_room_after_a_short_cross_fade() {
    let (moved, hall) = tail_after(100, 2, |hall| hall.end_tail(TailEnd::Moved));
    assert!(heard_until(&moved, -120.0) <= 0.07);
    assert!(hall.is_engaged());
    // Said again, and as a stop: neither makes it longer.
    let (moved, _) = tail_after(100, 2, |hall| {
        hall.end_tail(TailEnd::Moved);
        hall.end_tail(TailEnd::Stopped);
        hall.end_tail(TailEnd::Moved);
    });
    assert!(heard_until(&moved, -120.0) <= 0.07);
    // A pause, and playing on 100 ms later: the rest of the old tail is gone 60 ms after that.
    let mut hall = engaged(48_000.0, 100, HallTuning::DEFAULT);
    let mut music = interleave(&pink(96_000, 48_000.0, 0.2, 5), 2);
    run(&mut hall, &mut music, 2, 480);
    hall.end_tail(TailEnd::Stopped);
    hall.set_mode(ModeReverb::Off);
    let mut silence = vec![0.0; 2 * 4_800];
    run(&mut hall, &mut silence, 2, 480);
    assert!(peak(&silence[2 * 4_320..]) > 1e-2, "still fading");
    hall.set_mode(ModeReverb::Hall { strength: 100 });
    assert!(hall.is_engaged());
    let mut on = vec![0.0; 2 * 48_000];
    run(&mut hall, &mut on, 2, 480);
    assert!(peak(&on[2 * 3_360..]) < 1e-20, "the old tail came back");
    // And the reverb is at its level again: the music after it has the tail it always had.
    let mut again = interleave(&pink(96_000, 48_000.0, 0.2, 5), 2);
    run(&mut hall, &mut again, 2, 480);
    let mut silence = vec![0.0; 2 * 48_000];
    run(&mut hall, &mut silence, 2, 480);
    let (natural, _) = tail_after(100, 1, |_| {});
    let ratio = peak(&silence[..960]) / natural[0];
    assert!((0.5..2.0).contains(&ratio), "{ratio}");
}

#[test]
fn ending_a_tail_under_music_never_clicks() {
    for end in [TailEnd::Stopped, TailEnd::Moved] {
        let mut hall = engaged(48_000.0, 100, HallTuning::DEFAULT);
        let out = tone_through(&mut hall, 5.0, |hall, block| {
            if block == 200 {
                hall.end_tail(end);
            }
        });
        let bound = step_bound(&out[48_000..48_000 * 2]).max(step_bound(&out[48_000 * 4..]));
        let transition = largest_step(&out[48_000 * 2 - 1..48_000 * 3]);
        assert!(transition <= bound, "{end:?}: {transition} against {bound}");
        assert!(hall.is_engaged());
    }
}

#[test]
fn a_reset_or_a_settle_while_a_tail_fades_away_keeps_the_reverbs_level() {
    for settle in [false, true] {
        let mut hall = engaged(48_000.0, 50, HallTuning::DEFAULT);
        let mut music = interleave(&pink(48_000, 48_000.0, 0.2, 5), 2);
        run(&mut hall, &mut music, 2, 480);
        hall.end_tail(TailEnd::Stopped);
        if settle {
            hall.settle();
        } else {
            hall.reset();
        }
        let mut fresh = engaged(48_000.0, 50, HallTuning::DEFAULT);
        let mut a = interleave(&pink(24_000, 48_000.0, 0.2, 9), 2);
        let mut b = a.clone();
        run(&mut hall, &mut a, 2, 480);
        run(&mut fresh, &mut b, 2, 480);
        assert_eq!(a, b, "settled {settle}: as a stage just engaged");
    }
}

#[test]
fn a_dropped_tail_is_gone_at_once() {
    let (dropped, hall) = tail_after(100, 1, Hall::drop_tail);
    assert!(heard_until(&dropped, -200.0) == 0.0);
    assert!(hall.is_engaged());
    let (dropped, hall) = tail_after(100, 1, |hall| {
        hall.set_mode(ModeReverb::Off);
        hall.drop_tail();
    });
    assert!(heard_until(&dropped, -200.0) == 0.0);
    assert!(!hall.is_active());
}

// ---- the tail gate and silence ---------------------------------------------------------------

#[test]
fn the_tail_gate_stops_the_tank_in_silence_and_the_first_sound_wakes_it() {
    let mut hall = engaged(48_000.0, 50, HallTuning::DEFAULT);
    let mut music = interleave(&pink(48_000, 48_000.0, 0.2, 9), 2);
    run(&mut hall, &mut music, 2, 480);
    let mut blocks = 0;
    while !hall.is_parked() {
        let mut silence = vec![0.0; 480 * 2];
        hall.process(&mut silence, 2);
        blocks += 1;
        assert!(blocks < 1_500, "the gate never closed");
    }
    // The tail took a few seconds to fall under −120 dBFS, then one more second of quiet.
    assert!(blocks >= 300, "parked after {blocks} blocks");
    assert!(hall.is_engaged(), "the reverb itself stays engaged");

    // Parked, the stage plays the dry gain alone.
    let quiet = interleave(&sine(480, 48_000.0, 220.0, 1e-7), 2);
    let mut block = quiet.clone();
    hall.process(&mut block, 2);
    assert!(
        block
            .iter()
            .zip(&quiet)
            .all(|(out, x)| (out - x * DRY_GAIN).abs() < 1e-12)
    );
    assert!(hall.is_parked(), "a −140 dBFS tone does not wake it");

    // The first real sound wakes it, on an empty tank: the wet is the new sound's alone.
    let tone = sine(48_000, 48_000.0, 220.0, 0.5);
    let mut sound = interleave(&tone, 2);
    run(&mut hall, &mut sound, 2, 480);
    assert!(!hall.is_parked());
    let wet: Vec<f32> = channel(&sound, 2, 0)
        .iter()
        .zip(&tone)
        .map(|(out, x)| out - x * DRY_GAIN)
        .collect();
    assert!(peak(&wet[..1_000]) < 1e-6, "wet before the pre-delay");
    assert!(peak(&wet[24_000..]) > 0.01, "the reverb plays again");
}

#[test]
fn silence_in_is_silence_out_and_the_gate_closes_after_a_second() {
    for channels in [1, 2, 6] {
        let mut hall = engaged(48_000.0, 100, HallTuning::DEFAULT);
        hall.set_front_pair((channels >= 2).then_some((0, 1)));
        hall.set_centre_channel((channels == 6).then_some(2));
        let mut silence = vec![0.0; 48_000 * channels];
        run(&mut hall, &mut silence, channels, 480);
        assert!(
            peak(&silence) < 1e-20,
            "{channels} channels: {}",
            peak(&silence)
        );
        let mut more = vec![0.0; 960 * channels];
        run(&mut hall, &mut more, channels, 480);
        assert!(hall.is_parked(), "{channels} channels");
    }
}

// ---- stability -------------------------------------------------------------------------------

#[test]
fn the_tank_is_stable_at_every_strength_rate_and_layout() {
    for rate in RATES {
        for channels in [1_usize, 2, 6, 8] {
            for strength in [10, 50, 100] {
                stable(rate, channels, strength, 0.5);
            }
        }
    }
    for strength in (10..=100).step_by(5) {
        stable(48_000.0, 2, strength, 1.0);
    }
}

/// Noise for `seconds`, then as long again in silence: finite, bounded, and dying away.
fn stable(rate: f32, channels: usize, strength: u8, seconds: f32) {
    let mut hall = engaged(rate, strength, HallTuning::DEFAULT);
    hall.set_front_pair((channels >= 2).then_some((0, 1)));
    hall.set_centre_channel((channels >= 6).then_some(2));
    let frames = (rate * seconds) as usize;
    let mut noise = Noise(u64::from(strength) + 1);
    let mut buffer: Vec<f32> = (0..frames * channels)
        .map(|_| noise.white() * 0.5)
        .collect();
    run(&mut hall, &mut buffer, channels, 512);
    assert!(buffer.iter().all(|s| s.is_finite()));
    assert!(
        peak(&buffer) < 4.0,
        "{rate} Hz, {channels} ch, {strength} %"
    );
    let mut silence = vec![0.0; frames * channels];
    run(&mut hall, &mut silence, channels, 512);
    let head = rms(&silence[..silence.len() / 4]);
    let tail = rms(&silence[silence.len() * 3 / 4..]);
    assert!(
        tail < head * 0.5 || tail < 1e-6,
        "{rate} Hz, {channels} ch, {strength} %: {head} then {tail}"
    );
}

#[test]
fn full_feed_for_ten_seconds_at_full_strength_does_not_run_away() {
    let mut hall = engaged(48_000.0, 100, HallTuning::DEFAULT);
    let mut noise = Noise(11);
    let mut seconds = Vec::new();
    for _ in 0..10 {
        let mut buffer: Vec<f32> = (0..96_000).map(|_| noise.white()).collect();
        run(&mut hall, &mut buffer, 2, 480);
        assert!(buffer.iter().all(|s| s.is_finite()));
        seconds.push((rms(&buffer), peak(&buffer)));
    }
    let settled = seconds[3].0;
    for (n, &(level, top)) in seconds.iter().enumerate().skip(3) {
        assert!(
            level < settled * 1.1,
            "second {n}: {level} against {settled}"
        );
        assert!(top < 6.0, "second {n}: peak {top}");
    }
}

// ---- memory and format -----------------------------------------------------------------------

#[test]
fn the_arena_is_sized_for_the_highest_rate_and_never_grows() {
    let mut hall = Hall::new(16_000.0);
    let floats = hall.arena_len();
    // About 660 KiB of floats: the tank, the output diffusers and the room the modulation takes.
    assert!((160_000..180_000).contains(&floats), "{floats}");
    for rate in [192_000.0, 44_100.0, 96_000.0, 8_000.0, 500_000.0, f32::NAN] {
        hall.set_sample_rate(rate);
        hall.set_mode(ModeReverb::Hall { strength: 100 });
        let mut buffer = interleave(&pink(4_800, 48_000.0, 0.3, 1), 2);
        run(&mut hall, &mut buffer, 2, 480);
        assert!(buffer.iter().all(|s| s.is_finite()));
        assert_eq!(hall.arena_len(), floats);
    }
    assert_eq!(Hall::absent().arena_len(), 0);
    assert!(!Hall::absent().has_arena());
}

#[test]
fn a_stage_without_an_arena_never_engages() {
    let mut hall = Hall::absent();
    hall.set_sample_rate(48_000.0);
    hall.set_mode(ModeReverb::Hall { strength: 100 });
    assert!(!hall.is_active());
    let input = interleave(&pink(4_800, 48_000.0, 0.3, 1), 2);
    let mut buffer = input.clone();
    hall.process(&mut buffer, 2);
    assert_eq!(buffer, input);
}

#[test]
fn mono_folds_both_wet_sides_into_the_one_channel_at_the_strengths_level() {
    let input = pink(48_000 * 6, 48_000.0, 0.1, 13);
    for strength in [10, 50, 100] {
        let mut mono_hall = engaged(48_000.0, strength, HallTuning::DEFAULT);
        let mut mono = input.clone();
        run(&mut mono_hall, &mut mono, 1, 480);
        let mut stereo_hall = engaged(48_000.0, strength, HallTuning::DEFAULT);
        let mut stereo = interleave(&input, 2);
        run(&mut stereo_hall, &mut stereo, 2, 480);
        // The one channel is the dry and both wet sides at −3 dB each.
        for (n, (&m, &x)) in mono.iter().zip(&input).enumerate() {
            let dry = x * DRY_GAIN;
            let wet = (stereo[n * 2] - dry + stereo[n * 2 + 1] - dry) * MONO_FOLD;
            assert!(
                (m - (dry + wet)).abs() < 1e-5,
                "{strength} %, frame {n}: {m} against {}",
                dry + wet
            );
        }
        // The sides are decorrelated, so that sum plays at the level a stereo channel does: the
        // strength's, not 3 dB under it.
        let skip = 48_000 * 2;
        let wet: Vec<f32> = mono
            .iter()
            .zip(&input)
            .skip(skip)
            .map(|(m, x)| m - x * DRY_GAIN)
            .collect();
        let dry: Vec<f32> = input.iter().skip(skip).map(|x| x * DRY_GAIN).collect();
        let level = 20.0 * (rms(&wet) / rms(&dry)).log10();
        let wanted = f64::from(reverb::wet_db(strength));
        println!("mono, {strength} %: wet {level:.2} dB, {wanted:.2} wanted");
        assert!(
            (level - wanted).abs() <= 0.5,
            "mono, {strength} %: wet {level:.2} dB against {wanted:.2}"
        );
    }
}

#[test]
fn mono_custom_reverb_keeps_the_strengths_wet_level_at_every_width_and_type() {
    use crossfx_core::{ReverbAlgorithm, ReverbConfig};
    let frames = 48_000 * 4;
    let input = pink(frames, 48_000.0, 0.1, 29);
    let skip = 48_000 * 2;
    for algorithm in ReverbAlgorithm::ALL {
        let base = ReverbConfig::for_algorithm(algorithm);
        // The untouched default Hall is the legacy path; a changed rt60 makes it Custom while
        // every other slider stays at that type's defaults.
        let base = if algorithm == ReverbAlgorithm::Hall {
            ReverbConfig {
                rt60_s: 2.5,
                ..base
            }
        } else {
            base
        };
        let mut reference: Option<Vec<f32>> = None;
        for width in [0.0_f32, 1.0, 2.0, base.stereo_width] {
            let config = ReverbConfig {
                stereo_width: width,
                ..base
            };
            let mut hall = Hall::new(48_000.0);
            hall.set_mode(config.to_mode_reverb(50));
            hall.settle();
            let mut mono = input.clone();
            run(&mut hall, &mut mono, 1, 480);
            if let Some(first) = &reference {
                assert_eq!(
                    &mono, first,
                    "{algorithm:?} width {width}: mono output must not depend on stereo width"
                );
            } else {
                reference = Some(mono.clone());
            }
            let wet: Vec<f32> = mono
                .iter()
                .zip(&input)
                .skip(skip)
                .map(|(m, x)| m - x * DRY_GAIN)
                .collect();
            let dry: Vec<f32> = input.iter().skip(skip).map(|x| x * DRY_GAIN).collect();
            let level = 20.0 * (rms(&wet) / rms(&dry)).log10();
            let wanted = f64::from(HallTuning::DEFAULT.wet_db(50));
            assert!(
                (level - wanted).abs() <= 0.8,
                "{algorithm:?} width {width}: wet {level:.2} dB against {wanted:.2} dB"
            );
        }
    }
}

#[test]
fn custom_types_run_in_mono_5_1_and_7_1_keeping_surround_channels_dry() {
    use crossfx_core::{ReverbAlgorithm, ReverbConfig};
    const FL: usize = 0;
    const FR: usize = 1;
    const FC: usize = 2;
    let frames = 24_000;
    let mut noise = Noise(37);
    for algorithm in ReverbAlgorithm::ALL {
        let base = ReverbConfig::for_algorithm(algorithm);
        let config = if algorithm == ReverbAlgorithm::Hall {
            ReverbConfig {
                rt60_s: 2.2,
                ..base
            }
        } else {
            base
        };
        for (channels, surround) in [(1_usize, false), (6, true), (8, true)] {
            let mut hall = Hall::new(48_000.0);
            if surround {
                hall.set_front_pair(Some((FL, FR)));
                hall.set_centre_channel(Some(FC));
            }
            hall.set_mode(config.to_mode_reverb(65));
            hall.settle();
            let input: Vec<f32> = (0..frames * channels)
                .map(|_| noise.white() * 0.25)
                .collect();
            let mut buffer = input.clone();
            run(&mut hall, &mut buffer, channels, 480);
            assert!(
                buffer.iter().all(|s| s.is_finite()),
                "{algorithm:?}, {channels} ch: non-finite"
            );
            assert!(
                peak(&buffer) < 3.0,
                "{algorithm:?}, {channels} ch: peak {}",
                peak(&buffer)
            );
            assert_ne!(buffer, input, "{algorithm:?}, {channels} ch: no wet at all");
            if surround {
                assert_ne!(
                    channel(&buffer, channels, FL),
                    channel(&input, channels, FL),
                    "{algorithm:?}, {channels} ch: front left has wet"
                );
                for index in 2..channels {
                    assert_eq!(
                        channel(&buffer, channels, index),
                        channel(&input, channels, index),
                        "{algorithm:?}, {channels} ch: channel {index} was touched"
                    );
                }
            }
        }
    }
}

#[test]
fn extreme_custom_settings_stay_safe_in_mono_5_1_and_7_1() {
    use crossfx_core::{ReverbAlgorithm, ReverbConfig};
    let frames = 12_000;
    for algorithm in ReverbAlgorithm::ALL {
        for extreme in [
            ReverbConfig {
                algorithm,
                rt60_s: 0.2,
                pre_delay_ms: 0.0,
                damping_hz: 1_000.0,
                hp_hz: 1_000.0,
                lp_hz: 2_000.0,
                stereo_width: 0.0,
            },
            ReverbConfig {
                algorithm,
                rt60_s: 6.0,
                pre_delay_ms: 200.0,
                damping_hz: 16_000.0,
                hp_hz: 20.0,
                lp_hz: 20_000.0,
                stereo_width: 2.0,
            },
        ] {
            for (channels, surround) in [(1_usize, false), (6, true), (8, true)] {
                let mut hall = Hall::new(48_000.0);
                if surround {
                    hall.set_front_pair(Some((0, 1)));
                    hall.set_centre_channel(Some(2));
                }
                hall.set_mode(extreme.to_mode_reverb(if extreme.rt60_s < 1.0 { 100 } else { 10 }));
                hall.settle();
                let mut noise = Noise(51 + u64::from(algorithm.to_u8()) + channels as u64);
                let input: Vec<f32> = (0..frames * channels)
                    .map(|_| noise.white() * 0.2)
                    .collect();
                let mut buffer = input.clone();
                run(&mut hall, &mut buffer, channels, 480);
                assert!(
                    buffer.iter().all(|s| s.is_finite()),
                    "{algorithm:?}, {channels} ch, rt60 {}: non-finite",
                    extreme.rt60_s
                );
                assert!(
                    peak(&buffer) < 4.0,
                    "{algorithm:?}, {channels} ch, rt60 {}: peak {}",
                    extreme.rt60_s,
                    peak(&buffer)
                );
                if surround {
                    for index in 2..channels {
                        assert_eq!(
                            channel(&buffer, channels, index),
                            channel(&input, channels, index),
                            "{algorithm:?}, {channels} ch, rt60 {}: channel {index} touched",
                            extreme.rt60_s
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn on_surround_only_the_front_pair_gets_the_wet_and_the_centre_feeds_the_tank() {
    const FL: usize = 0;
    const FR: usize = 1;
    const FC: usize = 2;
    let frames = 24_000;
    let mut noise = Noise(17);
    let input: Vec<f32> = (0..frames * 6).map(|_| noise.white() * 0.3).collect();
    let mut hall = engaged(48_000.0, 50, HallTuning::DEFAULT);
    hall.set_front_pair(Some((FL, FR)));
    hall.set_centre_channel(Some(FC));
    let mut buffer = input.clone();
    run(&mut hall, &mut buffer, 6, 480);
    for index in 2..6 {
        assert_eq!(
            channel(&buffer, 6, index),
            channel(&input, 6, index),
            "channel {index} was touched"
        );
    }
    // A centre alone, the front pair silent: the fronts get its reverb, the centre stays as it is.
    let mut centre_only = vec![0.0; frames * 6];
    for frame in centre_only.as_chunks_mut::<6>().0 {
        frame[FC] = noise.white() * 0.3;
    }
    let mut hall = engaged(48_000.0, 50, HallTuning::DEFAULT);
    hall.set_front_pair(Some((FL, FR)));
    hall.set_centre_channel(Some(FC));
    let mut buffer = centre_only.clone();
    run(&mut hall, &mut buffer, 6, 480);
    assert!(peak(&channel(&buffer, 6, FL)) > 1e-3);
    assert_eq!(channel(&buffer, 6, FC), channel(&centre_only, 6, FC));
    // Without a centre named, it is not heard.
    let mut hall = engaged(48_000.0, 50, HallTuning::DEFAULT);
    let mut buffer = centre_only.clone();
    run(&mut hall, &mut buffer, 6, 480);
    assert!(peak(&channel(&buffer, 6, FL)) < 1e-20);
}

#[test]
fn a_front_pair_elsewhere_is_followed() {
    let frames = 24_000;
    let mut noise = Noise(19);
    let input: Vec<f32> = (0..frames * 3).map(|_| noise.white() * 0.3).collect();
    let mut hall = engaged(48_000.0, 50, HallTuning::DEFAULT);
    hall.set_front_pair(Some((1, 2)));
    let mut buffer = input.clone();
    run(&mut hall, &mut buffer, 3, 480);
    assert_eq!(channel(&buffer, 3, 0), channel(&input, 3, 0));
    assert_ne!(channel(&buffer, 3, 1), channel(&input, 3, 1));
}

// ---- in the chain ----------------------------------------------------------------------------

fn effects_up(params: &mut DspParams) {
    for (effect, amount) in [
        (Effect::Fidelity, 0.5),
        (Effect::Ambience, 0.4),
        (Effect::Surround, 0.6),
        (Effect::DynamicBoost, 0.7),
        (Effect::Bass, 0.6),
    ] {
        params.set_effect(effect, amount);
    }
}

#[test]
fn with_the_hall_off_the_chain_plays_bit_for_bit_the_five_effects_alone() {
    use crossfx_dsp::effects::{Ambience, Bass, DynamicBoost, Fidelity, Surround};
    let mut params = DspParams::default();
    effects_up(&mut params);
    let mut chain = Chain::new(48_000.0);
    chain.apply(&params);

    let mut fidelity = Fidelity::new(48_000.0);
    let mut ambience = Ambience::new(48_000.0);
    let mut surround = Surround::new(48_000.0);
    let mut bass = Bass::new(48_000.0);
    let mut boost = DynamicBoost::new(48_000.0);
    for (stage, effect) in [
        (
            &mut fidelity as &mut dyn crossfx_dsp::Effect,
            Effect::Fidelity,
        ),
        (&mut ambience, Effect::Ambience),
        (&mut surround, Effect::Surround),
        (&mut bass, Effect::Bass),
        (&mut boost, Effect::DynamicBoost),
    ] {
        stage.set_amount(params.effect(effect));
        stage.settle();
    }

    let input = interleave(&pink(48_000, 48_000.0, 0.2, 23), 2);
    let mut through_chain = input.clone();
    let mut by_hand = input;
    for (a, b) in through_chain.chunks_mut(960).zip(by_hand.chunks_mut(960)) {
        chain.process(a, 2);
        fidelity.process(b, 2);
        ambience.process(b, 2);
        surround.process(b, 2);
        bass.process(b, 2);
        boost.process(b, 2);
    }
    assert!(!chain.hall().is_active());
    assert!(
        through_chain
            .iter()
            .zip(&by_hand)
            .all(|(x, y)| x.to_bits() == y.to_bits()),
        "the chain with the Hall off is not the five effects bit for bit"
    );
}

#[test]
fn the_hall_adds_no_latency_and_follows_the_power_switch() {
    let mut params = DspParams::default();
    effects_up(&mut params);
    let mut chain = Chain::new(48_000.0);
    chain.apply(&params);
    let latency = chain.latency_frames();
    params.mode_reverb = ModeReverb::Hall { strength: 100 };
    chain.apply(&params);
    assert!(chain.hall().is_engaged());
    assert_eq!(chain.latency_frames(), latency);

    // Power off: the chain returns before any stage, the Hall included. Back on, the Hall is
    // engaged again on an empty tank.
    let mut music = interleave(&pink(48_000, 48_000.0, 0.2, 29), 2);
    chain.process(&mut music, 2);
    params.power = false;
    chain.apply(&params);
    let input = interleave(&pink(4_800, 48_000.0, 0.2, 31), 2);
    let mut bypassed = input.clone();
    chain.process(&mut bypassed, 2);
    assert_eq!(bypassed, input);
    params.power = true;
    chain.apply(&params);
    assert!(chain.hall().is_engaged());
    let mut silence = vec![0.0; 2 * 9_600];
    chain.process(&mut silence, 2);
    assert!(
        peak(&silence) < 1e-6,
        "an old tail after the power came back"
    );
}

#[test]
fn a_hall_engaged_before_anything_is_heard_lands_at_once() {
    let mut chain = Chain::new(48_000.0);
    chain.apply(&DspParams {
        mode_reverb: ModeReverb::DEFAULT_HALL,
        ..DspParams::default()
    });
    // No fade in: from the first frame the dry plays at −1 dB, and the wet has not arrived yet.
    let tone = interleave(&sine(960, 48_000.0, 220.0, 0.5), 2);
    let mut buffer = tone.clone();
    chain.process(&mut buffer, 2);
    let mut reference = Chain::new(48_000.0);
    let mut dry: Vec<f32> = tone.iter().map(|s| s * DRY_GAIN).collect();
    reference.process(&mut dry, 2);
    assert!(peak(&dry) > 0.4);
    assert!(
        buffer.iter().zip(&dry).all(|(a, b)| (a - b).abs() < 1e-6),
        "the Hall faded in on a chain nobody had heard"
    );
}

/// Two engines with the Hall engaged at 100 % play the same loud tone in 480-frame blocks; at
/// 2 s, `act` is done to the first one. Their left channels out, and the 2 s point in frames.
fn two_engines(act: impl FnOnce(&mut Engine)) -> (Vec<f32>, Vec<f32>, usize) {
    let params = DspParams {
        mode_reverb: ModeReverb::Hall { strength: 100 },
        ..DspParams::default()
    };
    let mut told = Engine::new(48_000.0, 1_024, 2);
    told.apply(&params);
    let mut untold = Engine::new(48_000.0, 1_024, 2);
    untold.apply(&params);
    let input = interleave(&peak_tone(48_000 * 4), 2);
    let (mut a, mut b) = (input.clone(), input);
    let mut act = Some(act);
    for (block, (x, y)) in a.chunks_mut(960).zip(b.chunks_mut(960)).enumerate() {
        if block == 200
            && let Some(act) = act.take()
        {
            act(&mut told);
        }
        told.process(x, 2);
        untold.process(y, 2);
    }
    (channel(&a, 2, 0), channel(&b, 2, 0), 96_000)
}

#[test]
fn reset_filter_state_leaves_the_halls_tail_ringing() {
    // The app sends `ResetFilterState` while music plays: a preset with another band count, the
    // band count edited, the power button's follow-up, a system wake. It clears the equalizer, the
    // leveller and the five effects as it always did, the limiter's look-ahead included, which
    // refills within 36 frames; the Hall keeps its tank. So from a few milliseconds after the
    // event on, the engine plays what an engine never told plays, the reverb included: no cut
    // tail, no stretch of dry sound while a new one builds.
    use crossfx_core::messages::DspEvent;
    let (told, untold, at) = two_engines(|engine| {
        engine.handle_event(DspEvent::ResetFilterState);
        assert!(engine.hall().is_engaged());
    });
    let wet_level = rms(&untold[at..at + 48_000]
        .iter()
        .zip(peak_tone(48_000 * 4)[at..].iter())
        .map(|(out, x)| out - x * DRY_GAIN)
        .collect::<Vec<f32>>());
    assert!(wet_level > 0.1, "the wet should be loud here: {wet_level}");
    let after = |a: &[f32], b: &[f32]| {
        let difference: Vec<f32> = a[at + 96..at + 48_000]
            .iter()
            .zip(&b[at + 96..at + 48_000])
            .map(|(x, y)| x - y)
            .collect();
        (rms(&difference), peak(&difference))
    };
    let (difference, largest) = after(&told, &untold);
    assert!(
        difference < wet_level * 1e-3 && largest < 1e-3,
        "the Hall's tail changed after ResetFilterState: {difference} RMS, {largest} peak, the wet \
         {wet_level}"
    );
    // The hard reset of a format change does drop it: the measure tells the two apart.
    let (dropped, untold, _) = two_engines(Engine::reset);
    let (difference, _) = after(&dropped, &untold);
    assert!(
        difference > wet_level * 0.1,
        "a hard reset should drop the tail: {difference} against the wet {wet_level}"
    );
}

#[test]
fn the_wake_drops_the_halls_tail_from_before_the_sleep() {
    // The audio engine sends `ResetAfterWake` on waking, while the lane is still silent. A device
    // that is back at once keeps its stream, so nothing else resets the chain, and the lane is
    // heard again as soon as its rules attach it: the tail frozen at the suspend must not be the
    // first thing heard. `ResetFilterState`, sent while music plays, keeps it; this drops it, for
    // an engaged Hall and for one ringing out alike.
    use crossfx_core::messages::DspEvent;
    let after = |event: DspEvent, engaged: bool| {
        let mut engine = Engine::new(48_000.0, 1_024, 2);
        let mut params = DspParams {
            mode_reverb: ModeReverb::Hall { strength: 50 },
            ..DspParams::default()
        };
        engine.apply(&params);
        let mut music = interleave(&pink(48_000 * 2, 48_000.0, 0.2, 53), 2);
        for chunk in music.chunks_mut(960) {
            engine.process(chunk, 2);
        }
        if !engaged {
            params.mode_reverb = ModeReverb::Off;
            engine.apply(&params);
        }
        // The suspend: the stream stands still, the tank holds the tail.
        engine.handle_event(event);
        assert_eq!(
            engine.hall().is_engaged(),
            engaged,
            "the event changes no switch"
        );
        let mut silence = vec![0.0; 2 * 9_600];
        for chunk in silence.chunks_mut(960) {
            engine.process(chunk, 2);
        }
        (peak(&silence), engine.hall().is_active())
    };
    for engaged in [true, false] {
        let (kept, _) = after(DspEvent::ResetFilterState, engaged);
        assert!(
            kept > 1e-3,
            "ResetFilterState should keep the tail (engaged {engaged}): {kept}"
        );
        let (dropped, active) = after(DspEvent::ResetAfterWake, engaged);
        assert!(
            dropped < 1e-6,
            "the wake kept the tail (engaged {engaged}): {dropped}"
        );
        assert_eq!(active, engaged, "a tail ringing out goes idle with it");
    }
}

#[test]
fn the_chain_clears_its_filter_history_without_the_hall_and_resets_it_with() {
    let mut chain = Chain::new(48_000.0);
    chain.apply(&DspParams {
        mode_reverb: ModeReverb::Hall { strength: 100 },
        ..DspParams::default()
    });
    let mut music = interleave(&pink(48_000, 48_000.0, 0.2, 47), 2);
    chain.process(&mut music, 2);
    chain.clear_filter_history();
    // The Hall still rings into silence, and a new strength glides rather than landing, the
    // Hall having been heard.
    chain.apply(&DspParams {
        mode_reverb: ModeReverb::Hall { strength: 10 },
        ..DspParams::default()
    });
    let landed = engaged(48_000.0, 10, HallTuning::DEFAULT).decay();
    assert_ne!(chain.hall().decay(), landed, "landed at once");
    let mut silence = vec![0.0; 2 * 4_800];
    chain.process(&mut silence, 2);
    assert!(peak(&silence) > 1e-3, "the tail was cut");
    // A reset drops it.
    chain.reset();
    let mut silence = vec![0.0; 2 * 4_800];
    chain.process(&mut silence, 2);
    assert!(peak(&silence) < 1e-6, "a reset kept the tail");
}

#[test]
fn the_limiter_holds_the_wet_sum_under_its_ceiling() {
    // Through the engine: 100 %, every effect up, a master reaching full scale.
    let loud = pink(48_000 * 6, 48_000.0, 0.35, 37);
    assert!(peak(&loud) > 0.9, "the master should reach full scale");
    let mut engine = Engine::new(48_000.0, 1_024, 2);
    let mut params = DspParams {
        mode_reverb: ModeReverb::Hall { strength: 100 },
        ..DspParams::default()
    };
    effects_up(&mut params);
    engine.apply(&params);
    let mut buffer = interleave(&loud, 2);
    for chunk in buffer.chunks_mut(2_048) {
        engine.process(chunk, 2);
    }
    assert!(engine.hall().is_engaged());
    let top = peak(&buffer);
    assert!(top <= MAX_OUTPUT * 1.000_1, "the sum left at {top}");

    // The loudest the tuning lets the Hall play — a wet level with the dry — into the stage that
    // follows it in the chain: the sum is far over full scale before the limiter, and under its
    // ceiling after it.
    let tuning = HallTuning::parse("wet_db=-2,decay=0.66").expect("parses");
    assert_eq!(tuning.wet_db(100), 0.0);
    let mut hall = engaged(48_000.0, 100, tuning);
    let mut buffer = interleave(&loud, 2);
    run(&mut hall, &mut buffer, 2, 512);
    assert!(peak(&buffer) > 1.0);
    let mut dynamic_boost = crossfx_dsp::effects::DynamicBoost::new(48_000.0);
    dynamic_boost.set_amount(0.7);
    dynamic_boost.settle();
    for chunk in buffer.chunks_mut(1_024) {
        dynamic_boost.process(chunk, 2);
    }
    let top = peak(&buffer);
    assert!(top <= MAX_OUTPUT * 1.000_1, "the loudest sum left at {top}");
}

#[test]
fn a_route_engine_without_the_hall_plays_a_hall_snapshot_as_off() {
    let mut params = DspParams::default();
    effects_up(&mut params);
    let mut off = Engine::without_hall(48_000.0, 1_024, 2);
    off.apply(&params);
    params.mode_reverb = ModeReverb::Hall { strength: 100 };
    let mut hall = Engine::without_hall(48_000.0, 1_024, 2);
    hall.apply(&params);
    assert!(!hall.hall().has_arena());
    let input = interleave(&pink(48_000, 48_000.0, 0.2, 41), 2);
    let (mut a, mut b) = (input.clone(), input);
    for (x, y) in a.chunks_mut(1_024).zip(b.chunks_mut(1_024)) {
        off.process(x, 2);
        hall.process(y, 2);
    }
    assert!(a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits()));
}

// ---- cost ------------------------------------------------------------------------------------

// ---- custom types and their sliders ----------------------------------------------------------

fn custom_impulse_response(
    sample_rate: f32,
    config: crossfx_core::ReverbConfig,
    strength: u8,
    seconds: f32,
) -> Vec<f32> {
    let frames = (sample_rate * seconds) as usize;
    let mut hall = Hall::new(sample_rate);
    hall.set_mode(config.to_mode_reverb(strength));
    hall.settle();
    let mut buffer = vec![0.0_f32; frames * 2];
    buffer[0] = 1.0;
    buffer[1] = 1.0;
    run(&mut hall, &mut buffer, 2, 512);
    buffer[0] = 0.0;
    buffer[1] = 0.0;
    buffer
}

fn custom_rt60_mid(sample_rate: f32, config: crossfx_core::ReverbConfig, strength: u8) -> f64 {
    let response = custom_impulse_response(sample_rate, config, strength, 10.0);
    (octave_rt60(&response, sample_rate, 500.0) + octave_rt60(&response, sample_rate, 1_000.0))
        / 2.0
}

fn custom_wet_level_db(
    sample_rate: f32,
    config: crossfx_core::ReverbConfig,
    strength: u8,
    seconds: f32,
) -> f64 {
    let frames = (sample_rate * seconds) as usize;
    let input = pink(frames, sample_rate, 0.1, 7);
    let mut hall = Hall::new(sample_rate);
    hall.set_mode(config.to_mode_reverb(strength));
    hall.settle();
    let mut buffer = interleave(&input, 2);
    run(&mut hall, &mut buffer, 2, 512);
    let skip = (sample_rate * 2.0) as usize;
    let (mut wet, mut dry) = (0.0_f64, 0.0_f64);
    for (n, &x) in input.iter().enumerate().skip(skip) {
        let d = f64::from(x) * f64::from(DRY_GAIN);
        for side in 0..2 {
            let w = f64::from(buffer[n * 2 + side]) - d;
            wet += w * w;
            dry += d * d;
        }
    }
    10.0 * (wet / dry).log10()
}

#[test]
fn the_five_types_measure_their_rt60_targets_and_order_from_room_to_cathedral() {
    use crossfx_core::{ReverbAlgorithm, ReverbConfig};
    let mut measured = Vec::new();
    for algorithm in ReverbAlgorithm::ALL {
        let config = ReverbConfig::for_algorithm(algorithm);
        let rt60 = custom_rt60_mid(48_000.0, config, 50);
        println!(
            "{algorithm:?}: target {:.2} s, measured {rt60:.2} s",
            config.rt60_s
        );
        assert!(
            (rt60 - f64::from(config.rt60_s)).abs() <= 0.2,
            "{algorithm:?}: measured {rt60:.2} s against target {:.2} s",
            config.rt60_s
        );
        measured.push((algorithm, rt60));
    }
    // Room < Plate < Hall < Ambient < Cathedral.
    let order = [
        ReverbAlgorithm::Room,
        ReverbAlgorithm::Plate,
        ReverbAlgorithm::Hall,
        ReverbAlgorithm::Ambient,
        ReverbAlgorithm::Cathedral,
    ];
    for pair in order.windows(2) {
        let a = measured.iter().find(|(alg, _)| *alg == pair[0]).unwrap().1;
        let b = measured.iter().find(|(alg, _)| *alg == pair[1]).unwrap().1;
        assert!(
            a < b,
            "{:?} {a:.2} not shorter than {:?} {b:.2}",
            pair[0],
            pair[1]
        );
    }
    // The RT60 slider moves the measured tail: Room set to 1.60 s lands near it.
    let longer = ReverbConfig {
        rt60_s: 1.6,
        ..ReverbConfig::for_algorithm(ReverbAlgorithm::Room)
    };
    let rt60 = custom_rt60_mid(48_000.0, longer, 50);
    assert!(
        (rt60 - 1.6).abs() <= 0.25,
        "Room at 1.6 s measured {rt60:.2}"
    );
}

#[test]
fn the_five_types_keep_the_strengths_wet_level_and_stay_bounded() {
    use crossfx_core::{ReverbAlgorithm, ReverbConfig};
    for algorithm in ReverbAlgorithm::ALL {
        let config = ReverbConfig::for_algorithm(algorithm);
        let level = custom_wet_level_db(48_000.0, config, 50, 4.0);
        println!("{algorithm:?}: wet {level:.2} dB at 50 %");
        assert!(
            (level + 4.0).abs() <= 0.8,
            "{algorithm:?}: wet level {level:.2} dB against -4 dB"
        );
    }
    // Moving the cut sliders keeps the full-band pink level on the wet_db target: the wet gain
    // compensates the high-pass and low-pass response (the same correction the page applies).
    let cut = ReverbConfig {
        hp_hz: 600.0,
        lp_hz: 4_000.0,
        ..ReverbConfig::for_algorithm(ReverbAlgorithm::Plate)
    };
    let level = custom_wet_level_db(48_000.0, cut, 50, 4.0);
    assert!(
        (level + 4.0).abs() <= 1.0,
        "cut sliders moved the wet level to {level:.2} dB"
    );
    // The strength slider spans its curve smoothly at the ends.
    let strong = custom_wet_level_db(
        48_000.0,
        ReverbConfig::for_algorithm(ReverbAlgorithm::Plate),
        100,
        4.0,
    );
    let weak = custom_wet_level_db(
        48_000.0,
        ReverbConfig::for_algorithm(ReverbAlgorithm::Room),
        10,
        4.0,
    );
    assert!((strong + 0.25).abs() <= 1.2, "100 % wet {strong:.2} dB");
    assert!((weak + 7.0).abs() <= 1.2, "10 % wet {weak:.2} dB");
}

#[test]
fn custom_sliders_steer_pre_delay_width_and_tail_independently() {
    use crossfx_core::{ReverbAlgorithm, ReverbConfig};
    let base = ReverbConfig::for_algorithm(ReverbAlgorithm::Room);
    let first_wet = |config: ReverbConfig| {
        let response = custom_impulse_response(48_000.0, config, 50, 0.4);
        channel(&response, 2, 0)
            .iter()
            .position(|s| s.abs() > 1e-9)
            .expect("a wet tail")
    };
    let short = first_wet(base);
    let late = first_wet(ReverbConfig {
        pre_delay_ms: 120.0,
        ..base
    });
    let delta = late as i64 - short as i64;
    let expected = ((120.0 - base.pre_delay_ms) * 48.0).round() as i64;
    assert!(
        (delta - expected).abs() <= 48,
        "pre-delay moved the wet by {delta} frames, expected ~{expected}"
    );
    // Width 0 gives a mono wet (identical sides); width 2 is wider than width 1 and finite.
    let mono = custom_impulse_response(
        48_000.0,
        ReverbConfig {
            stereo_width: 0.0,
            ..base
        },
        50,
        0.4,
    );
    let side_max = |response: &[f32]| {
        response
            .as_chunks::<2>()
            .0
            .iter()
            .map(|frame| (frame[0] - frame[1]).abs())
            .fold(0.0_f32, f32::max)
    };
    assert!(side_max(&mono) < 1e-5, "width 0 still has a stereo side");
    let natural = custom_impulse_response(48_000.0, base, 50, 0.4);
    let wide = custom_impulse_response(
        48_000.0,
        ReverbConfig {
            stereo_width: 2.0,
            ..base
        },
        50,
        0.4,
    );
    assert!(side_max(&wide) > side_max(&natural));
    assert!(wide.iter().all(|s| s.is_finite()));
}

#[test]
fn switching_between_all_five_types_is_click_free() {
    use crossfx_core::{ReverbAlgorithm, ReverbConfig};
    let sequence = [
        ReverbAlgorithm::Room,
        ReverbAlgorithm::Plate,
        ReverbAlgorithm::Ambient,
        ReverbAlgorithm::Cathedral,
        ReverbAlgorithm::Hall,
    ];
    let mut hall = engaged(48_000.0, 50, HallTuning::DEFAULT);
    let out = tone_through(&mut hall, 6.5, |hall, block| {
        if block >= 100 && block % 100 == 0 && block <= 500 {
            let algorithm = sequence[(block - 100) / 100];
            let mode = ReverbConfig::for_algorithm(algorithm).to_mode_reverb(50);
            hall.set_mode(mode);
        }
    });
    // Steady stretches: before the first switch and the last half-second of each type.
    let mut bound = step_bound(&out[..100 * 480]);
    for segment in 0..5 {
        let start = (segment * 100 + 50) * 480;
        bound = bound.max(step_bound(&out[start..start + 50 * 480]));
    }
    for switch in 1..=5 {
        let at = switch * 100 * 480;
        let transition = largest_step(&out[at - 1..at + 50 * 480]);
        assert!(
            transition <= bound * 1.05,
            "type switch {switch}: stepped by {transition} against steady {bound}"
        );
    }
    assert!(hall.is_engaged());
}

#[test]
fn dragging_each_slider_is_click_free() {
    use crossfx_core::{ReverbAlgorithm, ReverbConfig};
    let base = ReverbConfig::for_algorithm(ReverbAlgorithm::Plate);
    // A steady tone at one fixed setting tags its own largest per-frame step over the last
    // second: a pure 220 Hz tone plus its wet can have a steeper slope than another setting's.
    let steady_bound = |config: ReverbConfig, strength: u8| {
        let mut hall = engaged_params(48_000.0, config.to_mode_reverb(strength));
        let out = tone_through(&mut hall, 2.0, |_, _| {});
        step_bound(&out[48_000..])
    };
    let base_bound = steady_bound(base, 50);
    let changes = [
        (
            "rt60",
            ReverbConfig {
                rt60_s: 2.4,
                ..base
            },
            50,
        ),
        (
            "pre-delay",
            ReverbConfig {
                pre_delay_ms: 160.0,
                ..base
            },
            50,
        ),
        (
            "damping",
            ReverbConfig {
                damping_hz: 3_000.0,
                ..base
            },
            50,
        ),
        (
            "high-pass",
            ReverbConfig {
                hp_hz: 700.0,
                ..base
            },
            50,
        ),
        (
            "low-pass",
            ReverbConfig {
                lp_hz: 3_500.0,
                ..base
            },
            50,
        ),
        (
            "stereo width",
            ReverbConfig {
                stereo_width: 1.8,
                ..base
            },
            50,
        ),
        ("strength", base, 100),
    ];
    for (name, target, strength) in changes {
        let mut hall = engaged_params(48_000.0, base.to_mode_reverb(50));
        let out = tone_through(&mut hall, 3.5, |hall, block| {
            if block == 100 {
                hall.set_mode(target.to_mode_reverb(strength));
            }
        });
        let mut bound = base_bound.max(steady_bound(target, strength));
        if name == "high-pass" {
            // The two corners turn the tone's phase more than 50° apart, so on the way the wet
            // meets the dry, and its own tail from before, at angles neither steady sound has:
            // the sum is up to a sixth louder for a tenth of a second, and its slope with it.
            // That it is a swell and no step is `no_slider_of_any_type_clicks`.
            bound *= 1.2;
        }
        let transition = largest_step(&out[100 * 480 - 1..]);
        let at = out[100 * 480 - 1..]
            .windows(2)
            .enumerate()
            .max_by(|a, b| (a.1[1] - a.1[0]).abs().total_cmp(&(b.1[1] - b.1[0]).abs()))
            .map(|(n, _)| 100 * 480 - 1 + n)
            .unwrap_or(0);
        assert!(
            transition <= bound * 1.05,
            "{name}: stepped by {transition} against steady {bound} at frame {at} (block {})",
            at / 480
        );
        assert!(hall.is_engaged());
    }
    // A drag sends a new value every audio block: slide every slider to another value at once,
    // a block apart, while earlier glides are still running.
    let finish = ReverbConfig {
        rt60_s: 2.2,
        pre_delay_ms: 180.0,
        damping_hz: 2_800.0,
        hp_hz: 650.99,
        lp_hz: 3_200.0,
        stereo_width: 1.9,
        ..base
    };
    let mut hall = engaged_params(48_000.0, base.to_mode_reverb(50));
    let out = tone_through(&mut hall, 4.5, |hall, block| {
        if (100..130).contains(&block) {
            let t = (block - 100 + 1) as f32 / 30.0;
            let mix = |a: f32, b: f32| a + (b - a) * t;
            let config = ReverbConfig {
                rt60_s: mix(base.rt60_s, finish.rt60_s),
                pre_delay_ms: mix(base.pre_delay_ms, finish.pre_delay_ms),
                damping_hz: mix(base.damping_hz, finish.damping_hz),
                hp_hz: mix(base.hp_hz, finish.hp_hz),
                lp_hz: mix(base.lp_hz, finish.lp_hz),
                stereo_width: mix(base.stereo_width, finish.stereo_width),
                ..base
            };
            hall.set_mode(config.to_mode_reverb(50));
        }
    });
    // Moving the pre-delay and cuts at once sweeps the wet's phase against the dry tone, so the
    // sum's own slope can pass through constructive alignment steeper than either endpoint's
    // steady stretch. A click is an isolated jump: its second difference spikes. The waveform's
    // curvature stays at the tone's own scale throughout a smooth drag.
    let bend = |signal: &[f32]| {
        signal
            .windows(3)
            .map(|w| (w[2] - 2.0 * w[1] + w[0]).abs())
            .fold(0.0_f32, f32::max)
    };
    let steady_bend = {
        let mut hall = engaged_params(48_000.0, base.to_mode_reverb(50));
        let before = tone_through(&mut hall, 2.0, |_, _| {});
        let before = bend(&before[48_000..]);
        let mut hall = engaged_params(48_000.0, finish.to_mode_reverb(50));
        let after = tone_through(&mut hall, 2.0, |_, _| {});
        before.max(bend(&after[48_000..]))
    };
    let transition_bend = bend(&out[100 * 480 - 1..250 * 480]);
    assert!(
        transition_bend <= steady_bend * 1.25,
        "simultaneous slider drag bent by {transition_bend} against steady {steady_bend}"
    );
    assert!(hall.is_engaged());
}

#[test]
fn turning_off_any_type_or_the_legacy_hall_fades_the_tail_within_four_tenths() {
    use crossfx_core::{ReverbAlgorithm, ReverbConfig};
    let modes = ReverbAlgorithm::ALL
        .into_iter()
        .map(|algorithm| ReverbConfig::for_algorithm(algorithm).to_mode_reverb(70))
        .chain([ModeReverb::Hall { strength: 70 }]);
    for mode in modes {
        let mut hall = engaged_params(48_000.0, mode);
        let mut music = interleave(&pink(48_000, 48_000.0, 0.2, 5), 2);
        run(&mut hall, &mut music, 2, 480);
        hall.set_mode(ModeReverb::Off);
        assert!(hall.is_active());
        let frames = (48_000.0_f64 * 0.4).round() as usize;
        let mut block = vec![0.0_f32; 2 * 480];
        let mut elapsed = 0_usize;
        let mut last_sound = 0_usize;
        while hall.is_active() && elapsed < frames {
            hall.process(&mut block, 2);
            if block.iter().any(|s| *s != 0.0) {
                last_sound = elapsed + 480;
            }
            block.fill(0.0);
            elapsed += 480;
        }
        assert!(
            last_sound <= frames,
            "{mode:?}: tail still audible at {last_sound} frames"
        );
        assert!(!hall.is_active(), "{mode:?}: still active after 0.4 s");
    }
    // Through the click test with a tone: no step at the switch, and dry-only after 0.4 s.
    for custom in [false, true] {
        let mode = if custom {
            ReverbConfig::for_algorithm(ReverbAlgorithm::Cathedral).to_mode_reverb(100)
        } else {
            ModeReverb::Hall { strength: 100 }
        };
        let mut hall = engaged_params(48_000.0, mode);
        let out = tone_through(&mut hall, 3.0, |hall, block| {
            if block == 100 {
                hall.set_mode(ModeReverb::Off);
            }
        });
        let bound = step_bound(&out[..100 * 480]);
        let transition = largest_step(&out[100 * 480 - 1..140 * 480]);
        assert!(
            transition <= bound,
            "mode off stepped by {transition} against {bound} ({mode:?})"
        );
        let after = 140 * 480;
        let input = peak_tone(3 * 48_000);
        assert_eq!(
            &out[after..],
            &input[after..],
            "{mode:?}: dry-only after 0.4 s"
        );
    }
}

#[test]
fn every_type_is_stable_and_bounded_at_every_rate() {
    use crossfx_core::{ReverbAlgorithm, ReverbConfig};
    for algorithm in ReverbAlgorithm::ALL {
        for rate in [44_100.0_f32, 48_000.0, 96_000.0, 192_000.0] {
            let mut hall = engaged_custom(rate, algorithm, 70);
            let frames = (rate * 0.25) as usize;
            let mut noise = Noise(31 + u64::from(algorithm.to_u8()));
            let mut buffer: Vec<f32> = (0..frames * 2).map(|_| noise.white() * 0.4).collect();
            run(&mut hall, &mut buffer, 2, 512);
            assert!(
                buffer.iter().all(|s| s.is_finite()),
                "{algorithm:?} at {rate}: non-finite"
            );
            assert!(
                peak(&buffer) < 4.0,
                "{algorithm:?} at {rate}: peak {}",
                peak(&buffer)
            );
            let mut silence = vec![0.0_f32; frames * 2];
            run(&mut hall, &mut silence, 2, 512);
            assert!(silence.iter().all(|s| s.is_finite()));
        }
    }
    // Longest type at its longest slider and widest stereo remains bounded.
    let long = ReverbConfig {
        rt60_s: *crossfx_core::reverb::RT60_RANGE.end(),
        stereo_width: *crossfx_core::reverb::STEREO_WIDTH_RANGE.end(),
        ..ReverbConfig::for_algorithm(ReverbAlgorithm::Cathedral)
    };
    let mut hall = engaged_params(48_000.0, long.to_mode_reverb(100));
    let mut noise = Noise(7);
    let mut buffer: Vec<f32> = (0..48_000 * 2).map(|_| noise.white() * 0.3).collect();
    run(&mut hall, &mut buffer, 2, 512);
    assert!(buffer.iter().all(|s| s.is_finite()));
    assert!(peak(&buffer) < 4.0);
}

#[test]
fn the_stage_costs_a_small_share_of_a_block() {
    // 10 ms blocks at 48 kHz stereo, as the lanes run them. The research bench measured ~38 ns a
    // frame (0.18 % of the block); the assertion leaves room for a loaded machine and, in a debug
    // build, for the missing optimiser.
    let mut hall = engaged(48_000.0, 50, HallTuning::DEFAULT);
    let input = interleave(&pink(48_000, 48_000.0, 0.2, 43), 2);
    let mut block = vec![0.0; 960];
    let mut times = Vec::new();
    for chunk in input.as_chunks::<960>().0.iter().cycle().take(500) {
        block.copy_from_slice(chunk);
        let start = std::time::Instant::now();
        hall.process(&mut block, 2);
        times.push(start.elapsed().as_nanos() as f64);
    }
    times.sort_by(f64::total_cmp);
    let median_ns_per_frame = times[times.len() / 2] / 480.0;
    let share = median_ns_per_frame * 480.0 / 10_000_000.0 * 100.0;
    println!("Hall: {median_ns_per_frame:.1} ns a stereo frame, {share:.3} % of a 10 ms block");
    let budget = if cfg!(debug_assertions) { 50.0 } else { 1.0 };
    assert!(share < budget, "{share:.3} % of the block");
}

#[test]
fn custom_modes_cost_a_small_share_of_a_block() {
    use crossfx_core::{ReverbAlgorithm, ReverbConfig};
    let custom_hall = ReverbConfig {
        rt60_s: 2.5,
        ..ReverbConfig::for_algorithm(ReverbAlgorithm::Hall)
    };
    let mut modes: Vec<(String, ModeReverb)> = vec![
        ("legacy-hall".to_owned(), ModeReverb::Hall { strength: 50 }),
        ("custom-hall".to_owned(), custom_hall.to_mode_reverb(50)),
    ];
    for algorithm in ReverbAlgorithm::ALL {
        if algorithm != ReverbAlgorithm::Hall {
            let config = ReverbConfig::for_algorithm(algorithm);
            modes.push((format!("{algorithm:?}"), config.to_mode_reverb(50)));
        }
    }
    let wide = ReverbConfig {
        algorithm: ReverbAlgorithm::Cathedral,
        rt60_s: 6.0,
        pre_delay_ms: 200.0,
        damping_hz: 16_000.0,
        hp_hz: 20.0,
        lp_hz: 8_000.0,
        stereo_width: 2.0,
    };
    modes.push(("cathedral-extreme".to_owned(), wide.to_mode_reverb(100)));

    let input = interleave(&pink(48_000, 48_000.0, 0.2, 43), 2);
    let mut block = vec![0.0; 960];
    // The Room, the dearest, takes about 100 ns a frame (0.5 %) on a quiet development PC and
    // twice that while the other tests keep both threads of every core busy. The Hall, without
    // reflections, takes about 60.
    for (label, mode) in modes {
        let budget = match label.as_str() {
            _ if cfg!(debug_assertions) => 50.0,
            "legacy-hall" | "custom-hall" => 1.0,
            _ => 1.5,
        };
        let mut hall = engaged_params(48_000.0, mode);
        let mut times = Vec::new();
        for chunk in input.as_chunks::<960>().0.iter().cycle().take(250) {
            block.copy_from_slice(chunk);
            let start = std::time::Instant::now();
            hall.process(&mut block, 2);
            times.push(start.elapsed().as_nanos() as f64);
        }
        times.sort_by(f64::total_cmp);
        let median_ns_per_frame = times[times.len() / 2] / 480.0;
        let share = median_ns_per_frame * 480.0 / 10_000_000.0 * 100.0;
        println!(
            "{label}: {median_ns_per_frame:.1} ns a stereo frame, {share:.3} % of a 10 ms block"
        );
        assert!(share < budget, "{label}: {share:.3} % of the block");
    }
}

/// What of a signal that is a low tone and nothing else lies above 2 kHz: a fourth-order
/// high-pass. A step between two samples goes through it almost whole, however small it is against
/// the tone; the tone, and any glide of its level, stay under −75 dB.
fn above_the_tone(signal: &[f32]) -> Vec<f32> {
    let mut sections = [Section::new(), Section::new()];
    for section in &mut sections {
        section.coeffs = calc_butterworth_highpass(48_000.0, 2_000.0);
    }
    signal
        .iter()
        .map(|&x| sections.iter_mut().fold(x, |x, s| s.tick_general(0, x)))
        .collect()
}

#[test]
fn no_slider_of_any_type_clicks() {
    use crossfx_core::{ReverbAlgorithm, ReverbConfig};
    /// Puts one slider to its lowest or its highest.
    type Change = fn(&mut ReverbConfig, bool);
    // Faded in, so that no tail of the tone's own beginning is mistaken for a click.
    let tone: Vec<f32> = peak_tone(48_000 * 2)
        .iter()
        .enumerate()
        .map(|(n, x)| {
            x * 0.5 * (1.0 - (std::f32::consts::PI * (n as f32 / 24_000.0).min(1.0)).cos())
        })
        .collect();
    let at = 48_000;
    let heard = |out: &[f32]| peak(&above_the_tone(out)[at - 480..]);
    // The detector hears a single step of 0.0015, −50 dB under the tone's peak, five times over
    // the tone itself.
    let mut stepped = tone.clone();
    for x in &mut stepped[at..] {
        *x += 0.0015;
    }
    let click = heard(&stepped);
    assert!(click > 5.0 * heard(&tone), "{click}");
    let switched = |from: ModeReverb, to: ModeReverb| {
        let mut hall = engaged_params(48_000.0, from);
        let mut out = interleave(&tone, 2);
        for (block, chunk) in out.chunks_mut(480 * 2).enumerate() {
            if block * 480 == at {
                hall.set_mode(to);
            }
            hall.process(chunk, 2);
        }
        heard(&channel(&out, 2, 0)).max(heard(&channel(&out, 2, 1)))
    };
    // The Hall as it comes has a loop of its own in `process`, and no slider but the strength.
    let default = ReverbConfig::for_algorithm(ReverbAlgorithm::Hall);
    assert!(matches!(
        default.to_mode_reverb(50),
        ModeReverb::Hall { .. }
    ));
    for (from, to) in [
        (10, Some(100)),
        (100, Some(10)),
        (10, None),
        (50, None),
        (100, None),
    ] {
        let target = to.map_or(ModeReverb::Off, |strength| default.to_mode_reverb(strength));
        let most = switched(default.to_mode_reverb(from), target);
        assert!(
            most < click,
            "the Hall from {from} % to {to:?}: {most} against {click}"
        );
    }
    for algorithm in ReverbAlgorithm::ALL {
        let mut base = ReverbConfig::for_algorithm(algorithm);
        if algorithm == ReverbAlgorithm::Hall {
            // Untouched, it is the calibrated Hall, and any slider then changes the type.
            base.rt60_s = 2.5;
        }
        let with = |change: Change, high| {
            let mut config = base;
            change(&mut config, high);
            config
        };
        let sliders: [(&str, Change); 6] = [
            ("rt60", |c, high| c.rt60_s = if high { 6.0 } else { 0.2 }),
            ("pre-delay", |c, high| {
                c.pre_delay_ms = if high { 200.0 } else { 0.0 }
            }),
            ("damping", |c, high| {
                c.damping_hz = if high { 16_000.0 } else { 1_000.0 }
            }),
            ("high-pass", |c, high| {
                c.hp_hz = if high { 1_000.0 } else { 20.0 }
            }),
            ("low-pass", |c, high| {
                c.lp_hz = if high { 20_000.0 } else { 2_000.0 }
            }),
            ("width", |c, high| {
                c.stereo_width = if high { 2.0 } else { 0.0 }
            }),
        ];
        for high in [false, true] {
            let changes = sliders
                .iter()
                .map(|&(name, change)| (name, with(change, high).to_mode_reverb(50)))
                .chain([
                    ("strength", base.to_mode_reverb(if high { 100 } else { 10 })),
                    ("switch", ModeReverb::Off),
                ]);
            for (name, target) in changes {
                let most = switched(base.to_mode_reverb(50), target);
                assert!(
                    most < click,
                    "{algorithm:?}, {name} to its {}: {most} against a step's {click}",
                    if high { "highest" } else { "lowest" }
                );
            }
        }
    }
}

// ---- the voices of the five types --------------------------------------------------------------

/// The five types as they come, the Hall being the calibrated one, and the Hall with a slider
/// touched by a hair, which goes another way through the stage.
fn every_voice() -> Vec<crossfx_core::ReverbConfig> {
    use crossfx_core::{ReverbAlgorithm, ReverbConfig};
    let mut voices: Vec<_> = ReverbAlgorithm::ALL
        .into_iter()
        .map(ReverbConfig::for_algorithm)
        .collect();
    voices.push(touched_by_a_hair());
    voices
}

fn touched_by_a_hair() -> crossfx_core::ReverbConfig {
    let hall = crossfx_core::ReverbConfig::for_algorithm(crossfx_core::ReverbAlgorithm::Hall);
    let touched = crossfx_core::ReverbConfig {
        stereo_width: 1.001,
        ..hall
    };
    assert!(matches!(touched.to_mode_reverb(50), ModeReverb::Custom(_)));
    touched
}

/// Where a response begins: its first frame within 30 dB of its peak.
fn beginning(response: &[f32]) -> usize {
    let threshold = peak(response) * 0.031_62;
    response
        .as_chunks::<2>()
        .0
        .iter()
        .position(|f| f[0].abs().max(f[1].abs()) > threshold)
        .expect("a wet response")
}

/// Normalised echo density (Abel and Huang) of one side, a value a millisecond: the share of
/// samples outside one standard deviation in a 20 ms Hann window, 1 for Gaussian noise and near 0
/// for single arrivals.
fn echo_density(side: &[f32], sample_rate: f32, millis: usize) -> Vec<f64> {
    let half = (sample_rate * 0.01) as usize;
    let hop = (sample_rate / 1_000.0) as usize;
    (0..millis)
        .map(|ms| {
            let centre = ms * hop;
            let window = (0..=2 * half).filter_map(|n| {
                let x = f64::from(*side.get((centre + n).checked_sub(half)?)?);
                let w = 0.5 - 0.5 * (std::f64::consts::PI * n as f64 / half as f64).cos();
                Some((w, x))
            });
            let power: f64 = window.clone().map(|(w, x)| w * x * x).sum::<f64>() / half as f64;
            let deviation = power.sqrt();
            let outside: f64 = window
                .filter(|(_, x)| x.abs() > deviation)
                .map(|(w, _)| w)
                .sum::<f64>()
                / half as f64;
            outside / 0.3173
        })
        .collect()
}

/// How much a tail rings: the second moment of its power spectrum, 200 Hz to 5 kHz, against the
/// third-octave mean around each bin, its decay taken out. Gaussian noise has 2; a tail that is a
/// few separate resonances has more.
fn ringing(side: &[f32], sample_rate: f32, rt60: f64) -> f64 {
    let rate = f64::from(sample_rate);
    let from = (0.35 * rt60 * rate) as usize;
    let len = ((0.8 * rt60).clamp(0.35, 1.5) * rate) as usize;
    let size = (4 * len).next_power_of_two();
    let mut planner = RealFftPlanner::<f64>::new();
    let forward = planner.plan_fft_forward(size);
    let mut input = forward.make_input_vec();
    for (n, (slot, x)) in input.iter_mut().zip(&side[from..from + len]).enumerate() {
        let hann = 0.5 - 0.5 * (std::f64::consts::TAU * n as f64 / len as f64).cos();
        *slot = f64::from(*x) * 10.0_f64.powf(3.0 * n as f64 / rate / rt60) * hann;
    }
    let mut spectrum = forward.make_output_vec();
    forward
        .process(&mut input, &mut spectrum)
        .expect("an FFT of the tail");
    let mut sums = vec![0.0; spectrum.len() + 1];
    for (n, bin) in spectrum.iter().enumerate() {
        sums[n + 1] = sums[n] + bin.norm_sqr();
    }
    let bin_hz = rate / size as f64;
    let edge = 2.0_f64.powf(1.0 / 6.0);
    let (mut first, mut second, mut count) = (0.0, 0.0, 0.0);
    let (from, to) = ((200.0 / bin_hz) as usize, (5_000.0 / bin_hz) as usize);
    for (n, bin) in spectrum.iter().enumerate().take(to).skip(from) {
        let (a, b) = ((n as f64 / edge) as usize, (n as f64 * edge) as usize);
        let mean = (sums[b] - sums[a]) / (b - a) as f64;
        let share = bin.norm_sqr() / mean;
        first += share;
        second += share * share;
        count += 1.0;
    }
    second / count / (first / count).powi(2)
}

#[test]
fn every_type_begins_when_its_pre_delay_ends() {
    use crossfx_core::ReverbConfig;
    for own in every_voice() {
        let algorithm = own.algorithm;
        for rate in RATES {
            for pre_delay_ms in [None, Some(0.0), Some(120.0)] {
                let config = ReverbConfig {
                    pre_delay_ms: pre_delay_ms.unwrap_or(own.pre_delay_ms),
                    ..own
                };
                let response = custom_impulse_response(rate, config, 50, 0.5);
                let begins = beginning(&response) as f32 * 1_000.0 / rate;
                assert!(
                    begins >= config.pre_delay_ms - 0.05 && begins <= config.pre_delay_ms + 1.0,
                    "{algorithm:?} at {rate}: begins at {begins:.2} ms, pre-delay {:.0} ms",
                    config.pre_delay_ms
                );
            }
        }
    }
}

#[test]
fn every_type_is_dense_from_its_beginning_and_does_not_ring() {
    use crossfx_core::ReverbAlgorithm;
    for config in every_voice() {
        let algorithm = config.algorithm;
        let response = custom_impulse_response(48_000.0, config, 50, 7.0);
        let left = channel(&response[beginning(&response) * 2..], 2, 0);
        let density = echo_density(&left, 48_000.0, 200);
        let dense = density.iter().position(|d| *d >= 0.9).unwrap_or(usize::MAX);
        let rings = ringing(&left, 48_000.0, f64::from(config.rt60_s));
        println!("{algorithm:?}: dense after {dense} ms, rings {rings:.2}");
        // Before 1.3.0: 100, 171 (the Hall), 98, 114 and 150 ms. The Room's reflections are to be
        // heard one by one, so it is the last.
        let by = match algorithm {
            ReverbAlgorithm::Room => 40,
            ReverbAlgorithm::Plate => 20,
            _ => 35,
        };
        assert!(dense <= by, "{algorithm:?}: dense only after {dense} ms");
        // Before: 4.7 to 8.2.
        assert!(rings < 3.8, "{algorithm:?}: rings {rings:.2}");
    }
}

#[test]
fn the_room_falls_from_its_first_moment_and_its_reflections_come_when_the_table_says() {
    use crossfx_core::{ReverbAlgorithm, ReverbConfig};
    use crossfx_dsp::effects::hall::ROOM_REFLECTIONS;
    let config = ReverbConfig {
        // Every corner open, so that an arrival is one short pulse.
        hp_hz: 20.0,
        lp_hz: 20_000.0,
        stereo_width: 1.0,
        ..ReverbConfig::for_algorithm(ReverbAlgorithm::Room)
    };
    let response = custom_impulse_response(192_000.0, config, 50, 0.4);
    let pre = (config.pre_delay_ms * 192.0) as usize;
    for (side, table) in ROOM_REFLECTIONS.iter().enumerate() {
        let wet = channel(&response, 2, side);
        for &(ms, gain) in table {
            let at = pre + (ms * 192.0).round() as usize;
            // The band limit in front makes each arrival a jump and a fall: the largest rise from
            // one frame to the next in a tenth of a millisecond is on the very frame.
            let rise = |n: usize| wet[n] - wet[n - 1];
            let most = (at - 10..=at + 10)
                .max_by(|a, b| rise(*a).total_cmp(&rise(*b)))
                .expect("frames");
            assert_eq!(most, at, "side {side}: the reflection at {ms} ms of {gain}");
        }
    }
    let own = ReverbConfig::for_algorithm(ReverbAlgorithm::Room);
    let response = custom_impulse_response(48_000.0, own, 50, 0.4);
    let energy: Vec<f64> = response[beginning(&response) * 2..]
        .chunks(2 * 1_440)
        .map(|part| part.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>())
        .collect();
    // 30 ms parts. Before 1.3.0 the third was as loud as the first.
    let fall = |n: usize| 10.0 * (energy[n] / energy[0]).log10();
    println!(
        "the Room after 30, 60, 90 ms: {:.1} {:.1} {:.1} dB",
        fall(1),
        fall(2),
        fall(3)
    );
    assert!(fall(1) < -1.0 && fall(2) < -2.5 && fall(3) < -5.0);
}

#[test]
fn every_type_keeps_its_time_over_the_slider_and_at_every_rate() {
    use crossfx_core::{ReverbAlgorithm, ReverbConfig};
    let measured = |rate: f32, config: ReverbConfig| {
        let seconds = (config.rt60_s * 1.5).max(1.5);
        let response = custom_impulse_response(rate, config, 50, seconds);
        (octave_rt60(&response, rate, 500.0) + octave_rt60(&response, rate, 1_000.0)) / 2.0
    };
    let check = |rate: f32, config: ReverbConfig| {
        let rt60 = measured(rate, config);
        let wanted = f64::from(config.rt60_s);
        assert!(
            (rt60 / wanted - 1.0).abs() <= 0.05,
            "{:?} at {rate}: {rt60:.2} s against {wanted:.2} s",
            config.algorithm
        );
    };
    for own in every_voice() {
        let algorithm = own.algorithm;
        for rate in [44_100.0, 48_000.0, 192_000.0] {
            check(rate, own);
        }
        // No shorter than the type's tank can fall: its delays alone take that long.
        let shortest = match algorithm {
            ReverbAlgorithm::Room => 0.7,
            ReverbAlgorithm::Plate => 1.5,
            _ => 2.0,
        };
        for rt60_s in [shortest, 3.0, 6.0] {
            check(48_000.0, ReverbConfig { rt60_s, ..own });
        }
    }
}

#[test]
fn every_type_is_as_loud_as_the_calibrated_hall_at_every_time_and_rate() {
    use crossfx_core::ReverbConfig;
    let hall = wet_level_db(48_000.0, 50, HallTuning::DEFAULT, 10.0);
    for own in every_voice() {
        let algorithm = own.algorithm;
        for rt60_s in [0.2, 0.7, 1.5, 3.0, 6.0] {
            let level = custom_wet_level_db(48_000.0, ReverbConfig { rt60_s, ..own }, 50, 10.0);
            println!(
                "{algorithm:?} at {rt60_s} s: {:+.2} dB to the Hall",
                level - hall
            );
            assert!(
                (level - hall).abs() <= 0.3,
                "{algorithm:?} at {rt60_s} s: {:+.2} dB to the Hall",
                level - hall
            );
        }
    }
    for rate in [44_100.0, 96_000.0, 192_000.0] {
        let hall = wet_level_db(rate, 50, HallTuning::DEFAULT, 5.0);
        for own in every_voice() {
            let algorithm = own.algorithm;
            let level = custom_wet_level_db(rate, own, 50, 5.0);
            println!(
                "{algorithm:?} at {rate} Hz: {:+.2} dB to the Hall",
                level - hall
            );
            assert!(
                (level - hall).abs() <= 0.3,
                "{algorithm:?} at {rate} Hz: {:+.2} dB to the Hall",
                level - hall
            );
        }
    }
}

#[test]
fn every_types_top_end_is_the_same_at_every_rate() {
    use crossfx_core::ReverbConfig;
    // The energy of the octave around 10 kHz against that around 1 kHz.
    let top = |rate: f32, config: ReverbConfig| {
        let response = custom_impulse_response(rate, config, 50, 1.0);
        let size = (rate as usize).next_power_of_two();
        let mut planner = RealFftPlanner::<f64>::new();
        let forward = planner.plan_fft_forward(size);
        let mut power = [0.0_f64; 2];
        for side in 0..2 {
            let mut input = forward.make_input_vec();
            for (slot, x) in input.iter_mut().zip(channel(&response, 2, side)) {
                *slot = f64::from(x);
            }
            let mut spectrum = forward.make_output_vec();
            forward.process(&mut input, &mut spectrum).expect("an FFT");
            let bin_hz = f64::from(rate) / size as f64;
            for (sum, centre) in power.iter_mut().zip([1_000.0, 10_000.0]) {
                let from = (centre / 1.414 / bin_hz) as usize;
                let to = (centre * 1.414 / bin_hz) as usize;
                *sum += spectrum[from..to].iter().map(|c| c.norm_sqr()).sum::<f64>()
                    / (to - from) as f64;
            }
        }
        10.0 * (power[1] / power[0]).log10()
    };
    for config in every_voice() {
        let algorithm = config.algorithm;
        let tops = RATES.map(|rate| top(rate, config));
        println!("{algorithm:?}: {tops:.2?}");
        let spread = tops.iter().fold(f64::MIN, |a, b| a.max(*b))
            - tops.iter().fold(f64::MAX, |a, b| a.min(*b));
        assert!(spread < 1.0, "{algorithm:?}: {tops:.2?}");
    }
}

#[test]
fn a_slider_touched_by_a_hair_leaves_the_halls_sound_as_it_was() {
    // The calibrated Hall and the one with touched sliders go two ways through the stage: they
    // must not be two sounds.
    for rate in RATES {
        for strength in [10, 50, 100] {
            // The strength moves the calibrated Hall's time, a touched one has its slider's.
            let rt60_s = reverb::rt60_from_decay(f64::from(reverb::decay(strength))) as f32;
            let touched = crossfx_core::ReverbConfig {
                rt60_s,
                ..touched_by_a_hair()
            };
            let input = interleave(&pink(rate as usize, rate, 0.2, 5), 2);
            let (mut a, mut b) = (input.clone(), input.clone());
            let mut calibrated = engaged(rate, strength, HallTuning::DEFAULT);
            run(&mut calibrated, &mut a, 2, 480);
            let mut custom = engaged_params(rate, touched.to_mode_reverb(strength));
            run(&mut custom, &mut b, 2, 480);
            let wet: Vec<f32> = a
                .iter()
                .zip(&input)
                .map(|(y, x)| y - x * DRY_GAIN)
                .collect();
            let apart: Vec<f32> = a.iter().zip(&b).map(|(x, y)| x - y).collect();
            let db = 20.0 * (rms(&apart) / rms(&wet)).log10();
            println!("{rate} Hz, {strength} %: {db:.1} dB apart");
            assert!(db < -45.0, "{rate} Hz, {strength} %: {db:.1} dB apart");
        }
    }
}

#[test]
fn a_type_after_any_other_plays_as_it_does_from_rest() {
    // Nothing of the type before is left: not in the tank, not in the new lines around it, not in
    // the pre-delay ring, not in the modulators.
    let every = || {
        crossfx_core::ReverbAlgorithm::ALL
            .into_iter()
            .map(|a| crossfx_core::ReverbConfig::for_algorithm(a).to_mode_reverb(50))
    };
    let mut noise = Noise(77);
    let input: Vec<f32> = (0..48_000).map(|_| noise.white() * 0.25).collect();
    for from in every() {
        for to in every() {
            if from == to {
                continue;
            }
            // The change is asked for at block 30 and the new type starts at 35, once the old wet
            // has faded; the other stage starts there from idle.
            let mut changed = engaged_params(48_000.0, from);
            let mut fresh = Hall::new(48_000.0);
            for (n, block) in input.as_chunks::<960>().0.iter().enumerate() {
                if n == 30 {
                    changed.set_mode(to);
                }
                if n == 35 {
                    fresh.set_mode(to);
                }
                let (mut a, mut b) = (*block, *block);
                changed.process(&mut a, 2);
                fresh.process(&mut b, 2);
                // The dry of the fresh one takes two blocks down to its −1 dB.
                if n >= 37 {
                    assert!(a == b, "{from:?} to {to:?}: block {n} differs");
                }
            }
        }
    }
}

#[test]
fn a_reset_and_a_new_rate_leave_nothing_of_any_type() {
    for algorithm in crossfx_core::ReverbAlgorithm::ALL {
        for new_rate in [None, Some(44_100.0), Some(192_000.0)] {
            let mut hall = engaged_custom(96_000.0, algorithm, 80);
            let mut noise = Noise(5);
            let mut music: Vec<f32> = (0..96_000).map(|_| noise.white() * 0.25).collect();
            run(&mut hall, &mut music, 2, 480);
            match new_rate {
                Some(rate) => hall.set_sample_rate(rate),
                None => hall.reset(),
            }
            assert!(hall.is_engaged());
            let mut silence = vec![0.0_f32; 2 * 48_000];
            run(&mut hall, &mut silence, 2, 480);
            assert!(
                peak(&silence) < 1e-20,
                "{algorithm:?}, {new_rate:?}: {}",
                peak(&silence)
            );
        }
    }
}
