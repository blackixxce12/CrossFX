//! The offline bench the measurements and the API tests share: deterministic speech-like
//! signals, echo paths, a scenario runner that feeds [`EchoCanceller`] in uneven chunks, and the
//! metrics. Pure Rust, no devices, fixed seeds.

#![allow(dead_code)]

use std::f64::consts::PI;

use crossfx_aec::{AecConfig, AecStats, EchoCanceller};
use realfft::RealFftPlanner;

/// xorshift64*, as the rest of the workspace's tests use for noise.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform in [0, 1).
    pub fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Uniform in [lo, hi).
    pub fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit()
    }

    /// Standard normal (Box-Muller).
    pub fn gauss(&mut self) -> f64 {
        let u = self.unit().max(1e-300);
        let v = self.unit();
        (-2.0 * u.ln()).sqrt() * (2.0 * PI * v).cos()
    }
}

/// A transposed direct-form-II biquad (RBJ cookbook designs).
#[derive(Clone, Copy)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [f64; 2],
}

impl Biquad {
    fn from(b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) -> Self {
        Self {
            b: [b0 / a0, b1 / a0, b2 / a0],
            a: [a1 / a0, a2 / a0],
            z: [0.0; 2],
        }
    }

    fn lowpass(rate: f64, hz: f64, q: f64) -> Self {
        let w = 2.0 * PI * hz / rate;
        let alpha = w.sin() / (2.0 * q);
        let c = w.cos();
        Self::from(
            (1.0 - c) / 2.0,
            1.0 - c,
            (1.0 - c) / 2.0,
            1.0 + alpha,
            -2.0 * c,
            1.0 - alpha,
        )
    }

    fn highpass(rate: f64, hz: f64, q: f64) -> Self {
        let w = 2.0 * PI * hz / rate;
        let alpha = w.sin() / (2.0 * q);
        let c = w.cos();
        Self::from(
            (1.0 + c) / 2.0,
            -(1.0 + c),
            (1.0 + c) / 2.0,
            1.0 + alpha,
            -2.0 * c,
            1.0 - alpha,
        )
    }

    /// A constant-peak-gain band-pass: a formant.
    fn bandpass(rate: f64, hz: f64, q: f64) -> Self {
        let w = 2.0 * PI * hz / rate;
        let alpha = w.sin() / (2.0 * q);
        let c = w.cos();
        Self::from(alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * c, 1.0 - alpha)
    }

    fn run(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.z[0];
        self.z[0] = self.b[1] * x - self.a[0] * y + self.z[1];
        self.z[1] = self.b[2] * x - self.a[1] * y;
        y
    }
}

/// A speech-like signal: phrases of three to eight syllables with pauses between them; each
/// syllable voiced (a glottal pulse train at a wandering pitch through two formants, with some
/// breath noise) or unvoiced (high-passed noise, a fricative), under a raised-cosine envelope;
/// the whole tilted like a long-term voice spectrum. Its active level is scaled to `dbfs` RMS.
/// Returns the signal and, per sample, whether a syllable is sounding.
pub fn speech(rate: u32, seconds: f64, seed: u64, dbfs: f64) -> (Vec<f32>, Vec<bool>) {
    let fs = rate as f64;
    let n = (seconds * fs) as usize;
    let mut rng = Rng::new(seed);
    let mut out = vec![0.0f64; n];
    let mut active = vec![false; n];
    let mut tilt_hp = Biquad::highpass(fs, 120.0, 0.707);
    let mut tilt_lp = Biquad::lowpass(fs, 3_400.0, 0.707);
    // Start a little into the signal, so that the first syllable is not cut.
    let mut at = (rng.range(0.05, 0.3) * fs) as usize;
    let mut phase = 0.0f64;
    while at < n {
        let syllables = 3 + (rng.next_u64() % 6) as usize;
        let base_pitch = rng.range(100.0, 210.0);
        for _ in 0..syllables {
            let len = (rng.range(0.12, 0.30) * fs) as usize;
            let voiced = rng.unit() < 0.7;
            let mut f1 = Biquad::bandpass(fs, rng.range(300.0, 800.0), 5.0);
            let mut f2 = Biquad::bandpass(fs, rng.range(900.0, 2_300.0), 6.0);
            let mut f3 = Biquad::bandpass(fs, rng.range(2_400.0, 3_200.0), 8.0);
            let mut fric = Biquad::highpass(fs, rng.range(2_500.0, 4_500.0), 0.9);
            let pitch_slope = rng.range(-0.3, 0.3);
            for i in 0..len {
                let t = at + i;
                if t >= n {
                    break;
                }
                let x = i as f64 / len as f64;
                // Raised-cosine attack and decay over the first and last 30 %.
                let env = if x < 0.3 {
                    0.5 - 0.5 * (PI * x / 0.3).cos()
                } else if x > 0.7 {
                    0.5 - 0.5 * (PI * (1.0 - x) / 0.3).cos()
                } else {
                    1.0
                };
                let sample = if voiced {
                    let pitch = base_pitch * (1.0 + pitch_slope * x) * (1.0 + 0.01 * rng.gauss());
                    phase += pitch / fs;
                    let pulse = if phase >= 1.0 {
                        phase -= 1.0;
                        1.0
                    } else {
                        0.0
                    };
                    let breath = 0.05 * rng.gauss();
                    let src = pulse + breath;
                    f1.run(src) * 1.0 + f2.run(src) * 0.5 + f3.run(src) * 0.25
                } else {
                    0.3 * fric.run(rng.gauss())
                };
                out[t] = env * sample;
                active[t] = env > 0.05;
            }
            at += len + (rng.range(0.03, 0.12) * fs) as usize;
            if at >= n {
                break;
            }
        }
        at += (rng.range(0.3, 0.9) * fs) as usize;
    }
    for x in out.iter_mut() {
        *x = tilt_lp.run(tilt_hp.run(*x));
    }
    let (sum, count) = out
        .iter()
        .zip(&active)
        .filter(|(_, a)| **a)
        .fold((0.0, 0usize), |(s, c), (x, _)| (s + x * x, c + 1));
    let rms = (sum / count.max(1) as f64).sqrt().max(1e-12);
    let gain = 10f64.powf(dbfs / 20.0) / rms;
    (out.iter().map(|x| (x * gain) as f32).collect(), active)
}

/// White noise at `dbfs` RMS.
pub fn noise(len: usize, seed: u64, dbfs: f64) -> Vec<f32> {
    let mut rng = Rng::new(seed);
    let g = 10f64.powf(dbfs / 20.0);
    (0..len).map(|_| (g * rng.gauss()) as f32).collect()
}

/// The shape of an echo path, after its pure delay.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Path {
    /// A small room through laptop speakers: a direct tap, then 200 ms of exponentially
    /// decaying, low-passed reflections (RT60 about 200 ms).
    Room,
    /// A headset's leak on a shared codec: an electrical crosstalk tap plus the earcup's short
    /// acoustic leak, a 1 to 3 kHz resonance that dies in a few milliseconds.
    Crosstalk,
}

/// The impulse response of `path` at `rate`, unscaled; `seed` varies the reflections.
pub fn impulse_response(path: Path, rate: u32, seed: u64) -> Vec<f64> {
    let fs = rate as f64;
    let mut rng = Rng::new(seed);
    match path {
        Path::Room => {
            let len = (0.2 * fs) as usize;
            let tau = 0.2 / 6.91 * fs;
            let mut lp = Biquad::lowpass(fs, 5_000.0, 0.707);
            let mut h: Vec<f64> = (0..len)
                .map(|i| lp.run(rng.gauss() * (-(i as f64) / tau).exp() * 0.3))
                .collect();
            h[0] += 1.0;
            h
        }
        Path::Crosstalk => {
            let len = (0.012 * fs) as usize;
            let tau = 0.0015 * fs;
            let mut bp = Biquad::bandpass(fs, rng.range(1_000.0, 3_000.0), 1.5);
            let mut h: Vec<f64> = (0..len)
                .map(|i| bp.run(rng.gauss() * (-(i as f64) / tau).exp()))
                .collect();
            h[0] += 0.5;
            h
        }
    }
}

/// `x` convolved with `h` delayed by `delay` samples, truncated to `x`'s length (FFT).
pub fn convolve(x: &[f32], h: &[f64], delay: usize) -> Vec<f64> {
    let n = x.len();
    let size = (n + h.len() + delay).next_power_of_two();
    let mut planner = RealFftPlanner::<f64>::new();
    let fwd = planner.plan_fft_forward(size);
    let inv = planner.plan_fft_inverse(size);
    let mut a = vec![0.0f64; size];
    for (d, s) in a.iter_mut().zip(x) {
        *d = *s as f64;
    }
    let mut b = vec![0.0f64; size];
    b[delay..delay + h.len()].copy_from_slice(h);
    let mut sa = fwd.make_output_vec();
    let mut sb = fwd.make_output_vec();
    fwd.process(&mut a, &mut sa).unwrap();
    fwd.process(&mut b, &mut sb).unwrap();
    for (p, q) in sa.iter_mut().zip(&sb) {
        *p *= *q;
    }
    let mut y = vec![0.0f64; size];
    inv.process(&mut sa, &mut y).unwrap();
    y.truncate(n);
    let scale = 1.0 / size as f64;
    y.iter_mut().for_each(|v| *v *= scale);
    y
}

/// `len` samples of `x` read at positions `n * ratio`: `x` as another clock samples it, one that
/// takes a sample for every `ratio` of `x`'s (a far end at 44.1 kHz heard by a 48 kHz microphone:
/// `44_100 / 48_000`; a far end whose clock runs `ppm` fast: `1 + ppm·1e-6`). A 32-tap
/// Blackman-windowed sinc tabulated at 1024 phases and interpolated between them; without a
/// low-pass, so for a `ratio` above 1 only by a few ppm.
pub fn resample(x: &[f64], ratio: f64, len: usize) -> Vec<f64> {
    if ratio == 1.0 {
        let mut y = x.to_vec();
        y.resize(len, 0.0);
        return y;
    }
    const HALF: isize = 16;
    const TAPS: usize = 2 * HALF as usize;
    const PHASES: usize = 1024;
    let kernel = |t: f64| {
        let sinc = if t.abs() < 1e-12 {
            1.0
        } else {
            (PI * t).sin() / (PI * t)
        };
        let w = (t + HALF as f64) / (2.0 * HALF as f64);
        sinc * (0.42 - 0.5 * (2.0 * PI * w).cos() + 0.08 * (4.0 * PI * w).cos())
    };
    // table[p][j]: the tap for x[base - HALF + 1 + j] at the fraction p / PHASES.
    let table: Vec<[f64; TAPS]> = (0..=PHASES)
        .map(|p| {
            let frac = p as f64 / PHASES as f64;
            std::array::from_fn(|j| kernel((j as isize - HALF + 1) as f64 - frac))
        })
        .collect();
    (0..len)
        .map(|n| {
            let pos = n as f64 * ratio;
            let base = pos.floor() as isize;
            let phase = (pos - base as f64) * PHASES as f64;
            let p = (phase as usize).min(PHASES - 1);
            let mix = phase - p as f64;
            let (a, b) = (&table[p], &table[p + 1]);
            let first = base - HALF + 1;
            let mut acc = 0.0;
            for j in 0..TAPS {
                let i = first + j as isize;
                if i >= 0 && (i as usize) < x.len() {
                    acc += x[i as usize] * (a[j] + (b[j] - a[j]) * mix);
                }
            }
            acc
        })
        .collect()
}

fn power(x: &[f64]) -> f64 {
    x.iter().map(|v| v * v).sum::<f64>() / x.len().max(1) as f64
}

/// A change of the echo path part way through.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change {
    /// The pure delay grows by this many milliseconds (a buffer slip).
    Delay(f64),
    /// Another impulse response of the same kind and coupling (the headset moved).
    Path,
}

/// One run of the bench.
#[derive(Clone, Debug)]
pub struct Scenario {
    pub rate: u32,
    pub seconds: f64,
    pub delay_ms: f64,
    pub path: Path,
    /// Echo power over far-end power, in dB.
    pub coupling_db: f64,
    pub noise_dbfs: f64,
    /// Near-end speech from this second on (`None`: none).
    pub near_from: Option<f64>,
    pub change: Option<(f64, Change)>,
    /// How much faster the far end's clock runs than the microphone's, in ppm: the two clocks
    /// free-running. The far end then delivers that much more than its nominal rate per second of
    /// microphone time, to the canceller and into the echo alike, so the canceller's two sides
    /// see unequal frame counts, as with two real devices.
    pub drift_ppm: f64,
    /// The far end's nominal rate (`None`: [`rate`](Self::rate)), as a device that refuses the
    /// conversion to the microphone's rate delivers it.
    pub render_rate: Option<u32>,
    pub capture_channels: usize,
    pub render_channels: usize,
    /// A two-channel far end carries different content on each side, each with its own path.
    pub stereo_content: bool,
    /// The microphone's second channel is silent (a left-only capsule).
    pub capture_left_only: bool,
    pub delay_hint_ms: Option<u32>,
    /// Chunk lengths drawn from 1..=this many milliseconds on each side (0: whole 10 ms).
    pub jitter_ms: u32,
    pub seed: u64,
    /// [`EchoCanceller::reset`] at this second (`None`: never).
    pub reset_at: Option<f64>,
}

impl Scenario {
    /// The far end's rate.
    pub fn render_rate(&self) -> u32 {
        self.render_rate.unwrap_or(self.rate)
    }

    /// Far-end samples per microphone sample: the two nominal rates and the drift.
    pub fn render_ratio(&self) -> f64 {
        self.render_rate() as f64 / self.rate as f64 * (1.0 + self.drift_ppm * 1e-6)
    }

    /// The far end's length in frames: as long as the microphone's run, on the far end's clock.
    pub fn render_frames(&self) -> usize {
        let n = (self.seconds * self.rate as f64) as usize;
        let ratio = self.render_ratio();
        if ratio == 1.0 {
            n
        } else {
            (n as f64 * ratio).ceil() as usize
        }
    }

    pub fn base(delay_ms: f64, path: Path, coupling_db: f64) -> Self {
        Self {
            rate: 48_000,
            seconds: 20.0,
            delay_ms,
            path,
            coupling_db,
            noise_dbfs: -90.0,
            near_from: None,
            change: None,
            drift_ppm: 0.0,
            render_rate: None,
            capture_channels: 1,
            render_channels: 1,
            stereo_content: false,
            capture_left_only: false,
            delay_hint_ms: None,
            jitter_ms: 7,
            seed: 1,
            reset_at: None,
        }
    }
}

/// What a run produced, all on the microphone's timeline, channel 0, the canceller's latency
/// taken out.
pub struct Outcome {
    pub rate: u32,
    pub out: Vec<f64>,
    pub echo: Vec<f64>,
    pub near: Vec<f64>,
    pub noise: Vec<f64>,
    pub near_active: Vec<bool>,
    /// The stats after each second.
    pub stats: Vec<AecStats>,
    /// [`EchoCanceller::delay_hint_ms`] after each second.
    pub hints: Vec<Option<u32>>,
    /// Wall time spent in the canceller's calls.
    pub cpu: std::time::Duration,
    pub frames: u64,
}

/// The signals of a run, interleaved as the canceller takes them, and their parts on the
/// microphone's timeline.
pub struct Signals {
    pub render: Vec<f32>,
    pub capture: Vec<f32>,
    pub echo: Vec<f64>,
    pub near: Vec<f64>,
    pub noise: Vec<f64>,
    pub near_active: Vec<bool>,
}

/// Builds the signals of `s`.
pub fn signals(s: &Scenario) -> Signals {
    let rate = s.rate;
    let fs = rate as f64;
    let n = (s.seconds * fs) as usize;
    let coupling = 10f64.powf(s.coupling_db / 10.0);

    // The far end on its own clock, as the canceller gets it, and as the microphone's clock hears
    // it played (what the echo is made of).
    let render_rate = s.render_rate();
    let nr = s.render_frames();
    let ratio = s.render_ratio();
    let far_seconds = if ratio == 1.0 {
        s.seconds
    } else {
        (nr as f64 + 0.5) / render_rate as f64
    };
    let (far_l, _) = speech(render_rate, far_seconds, s.seed, -20.0);
    let far_r = if s.stereo_content {
        speech(render_rate, far_seconds, s.seed + 100, -20.0).0
    } else {
        far_l.clone()
    };
    let heard = |far: &[f32]| -> Vec<f32> {
        let x: Vec<f64> = far.iter().map(|&v| v as f64).collect();
        resample(&x, ratio, n).iter().map(|&v| v as f32).collect()
    };
    let heard_l = heard(&far_l);
    let heard_r = if s.stereo_content {
        heard(&far_r)
    } else {
        heard_l.clone()
    };

    let delay = (s.delay_ms * fs / 1000.0).round() as usize;
    let h1 = impulse_response(s.path, rate, s.seed + 10);
    let h_other = impulse_response(s.path, rate, s.seed + 20);
    let echo_of = |far: &[f32], h: &[f64], delay: usize| -> Vec<f64> {
        let raw = convolve(far, h, delay);
        let g = (coupling * power(&far.iter().map(|&v| v as f64).collect::<Vec<_>>())
            / power(&raw).max(1e-30))
        .sqrt();
        raw.iter().map(|v| v * g).collect()
    };
    let mut echo = echo_of(&heard_l, &h1, delay);
    if s.stereo_content {
        // The right earcup leaks through another path; each side carries half the coupling.
        let right = echo_of(&heard_r, &h_other, delay + (0.0004 * fs) as usize);
        for (e, r) in echo.iter_mut().zip(&right) {
            *e = (*e + r) * std::f64::consts::FRAC_1_SQRT_2;
        }
    }
    if let Some((at, change)) = s.change {
        let after = match change {
            Change::Delay(ms) => {
                echo_of(&heard_l, &h1, delay + (ms * fs / 1000.0).round() as usize)
            }
            Change::Path => echo_of(&heard_l, &h_other, delay),
        };
        let from = (at * fs) as usize;
        echo[from..].copy_from_slice(&after[from..]);
    }

    let (near, near_active) = match s.near_from {
        Some(from) => {
            let (mut v, mut a) = speech(rate, s.seconds, s.seed + 1000, -20.0);
            let cut = (from * fs) as usize;
            v[..cut].fill(0.0);
            a[..cut].fill(false);
            (v.iter().map(|&x| x as f64).collect::<Vec<_>>(), a)
        }
        None => (vec![0.0; n], vec![false; n]),
    };
    let noise: Vec<f64> = noise(n, s.seed + 2000, s.noise_dbfs)
        .iter()
        .map(|&x| x as f64)
        .collect();

    let render: Vec<f32> = (0..nr)
        .flat_map(|i| {
            let frame = [far_l[i], far_r[i]];
            (0..s.render_channels).map(move |c| frame[c.min(1)])
        })
        .collect();
    let capture: Vec<f32> = (0..n)
        .flat_map(|i| {
            let mono = (echo[i] + near[i] + noise[i]) as f32;
            let left_only = s.capture_left_only;
            (0..s.capture_channels).map(move |c| if c > 0 && left_only { 0.0 } else { mono })
        })
        .collect();
    Signals {
        render,
        capture,
        echo,
        near,
        noise,
        near_active,
    }
}

/// Runs `s`.
pub fn run(s: &Scenario) -> Outcome {
    run_with(s, signals(s))
}

/// Runs `s` on `signals` (those of `s`, perhaps altered).
pub fn run_with(s: &Scenario, signals: Signals) -> Outcome {
    let rate = s.rate;
    let fs = rate as f64;
    let n = (s.seconds * fs) as usize;
    let Signals {
        render,
        mut capture,
        echo,
        near,
        noise,
        near_active,
    } = signals;
    let nr = render.len() / s.render_channels;
    let ratio = s.render_ratio();
    let mut config = AecConfig::new(rate, s.capture_channels, s.render_channels);
    config.render_sample_rate = s.render_rate();
    let mut aec = EchoCanceller::new(config).expect("a valid format");
    if let Some(hint) = s.delay_hint_ms {
        aec.set_stream_delay_ms(hint);
    }

    let mut rng = Rng::new(s.seed + 3000);
    let ten_ms = (rate / 100) as usize;
    let chunk = |rng: &mut Rng| -> usize {
        if s.jitter_ms == 0 {
            ten_ms
        } else {
            let max = (s.jitter_ms as usize * rate as usize / 1000).max(1);
            1 + (rng.next_u64() % max as u64) as usize
        }
    };
    let mut stats = Vec::new();
    let mut hints = Vec::new();
    let mut r_at = 0usize;
    let mut c_at = 0usize;
    let mut next_second = rate as usize;
    let started = std::time::Instant::now();
    while c_at < n {
        // The far end leads: everything up to the microphone's position plus a chunk, on the far
        // end's clock, as a loopback that delivers on its own schedule would.
        let ahead = c_at + chunk(&mut rng);
        let r_to = if ratio == 1.0 {
            ahead
        } else {
            (ahead as f64 * ratio).ceil() as usize
        }
        .min(nr);
        while r_at < r_to {
            let len = chunk(&mut rng).min(r_to - r_at);
            aec.analyze_render(&render[r_at * s.render_channels..(r_at + len) * s.render_channels]);
            r_at += len;
        }
        let len = chunk(&mut rng).min(n - c_at);
        aec.process_capture(
            &mut capture[c_at * s.capture_channels..(c_at + len) * s.capture_channels],
        );
        c_at += len;
        if let Some(at) = s.reset_at {
            let at = (at * fs) as usize;
            if c_at >= at && c_at - len < at {
                aec.reset();
            }
        }
        if c_at >= next_second {
            stats.push(aec.stats());
            hints.push(aec.delay_hint_ms());
            next_second += rate as usize;
        }
    }
    let cpu = started.elapsed();
    let latency = aec.latency_frames();
    let out: Vec<f64> = (0..n)
        .map(|i| {
            let j = i + latency;
            if j < n {
                capture[j * s.capture_channels] as f64
            } else {
                0.0
            }
        })
        .collect();
    Outcome {
        rate,
        out,
        echo,
        near,
        noise,
        near_active,
        stats,
        hints,
        cpu,
        frames: aec.stats().capture_frames,
    }
}

/// The window the metrics are taken over, in seconds.
pub const WINDOW: f64 = 0.25;

impl Outcome {
    fn window(&self) -> usize {
        (WINDOW * self.rate as f64) as usize
    }

    /// The span `[from, to)` seconds in samples, clipped to the run and to whole windows.
    fn span(&self, from: f64, to: f64) -> std::ops::Range<usize> {
        let w = self.window();
        let a = ((from * self.rate as f64) as usize / w) * w;
        let b = (((to * self.rate as f64) as usize).min(self.out.len()) / w) * w;
        a..b.max(a)
    }

    /// The windows of `range` in which the echo carries energy (within 15 dB of the run's
    /// loudest echo window) and no near-end speech sounds.
    fn echo_windows(&self, range: std::ops::Range<usize>) -> Vec<std::ops::Range<usize>> {
        let w = self.window();
        let all: Vec<_> = (0..self.out.len() / w)
            .map(|k| k * w..(k + 1) * w)
            .collect();
        let loudest = all
            .iter()
            .map(|r| power(&self.echo[r.clone()]))
            .fold(0.0, f64::max);
        all.into_iter()
            .filter(|r| r.start >= range.start && r.end <= range.end)
            .filter(|r| power(&self.echo[r.clone()]) > loudest * 10f64.powf(-1.5))
            .filter(|r| !self.near_active[r.clone()].iter().any(|&a| a))
            .collect()
    }

    /// ERLE in dB over `[from, to)` seconds: echo energy over output energy, in the windows where
    /// the echo sounds alone. Also the ceiling the noise floor puts on it.
    pub fn erle(&self, from: f64, to: f64) -> (f64, f64) {
        let windows = self.echo_windows(self.span(from, to));
        let (mut e, mut o, mut v) = (0.0, 0.0, 0.0);
        for r in windows {
            e += self.echo[r.clone()].iter().map(|x| x * x).sum::<f64>();
            o += self.out[r.clone()].iter().map(|x| x * x).sum::<f64>();
            v += self.noise[r].iter().map(|x| x * x).sum::<f64>();
        }
        (
            10.0 * (e / o.max(1e-30)).log10(),
            10.0 * (e / v.max(1e-30)).log10(),
        )
    }

    /// ERLE in each window of `[from, to)` where the echo sounds alone, as `(start s, dB)`.
    pub fn erle_track(&self, from: f64, to: f64) -> Vec<(f64, f64)> {
        self.echo_windows(self.span(from, to))
            .into_iter()
            .map(|r| {
                let e = power(&self.echo[r.clone()]);
                let o = power(&self.out[r.clone()]).max(1e-30);
                (r.start as f64 / self.rate as f64, 10.0 * (e / o).log10())
            })
            .collect()
    }

    /// How long after `from`, in seconds, the echo is down to stay: the end of the last 250 ms
    /// window from `from` to the end of the run where the echo sounds alone and comes out less
    /// than `db` under it, so that every such window after it reaches `db`; `0.0` when none falls
    /// short (the echo was down from its first window, [`first_echo_window`](Self::first_echo_window));
    /// `None` when the run's last such window still falls short.
    pub fn settles(&self, from: f64, db: f64) -> Option<f64> {
        let track = self.erle_track(from, self.out.len() as f64 / self.rate as f64);
        match track.iter().rposition(|&(_, v)| v < db) {
            None if track.is_empty() => None,
            None => Some(0.0),
            Some(i) if i + 1 < track.len() => Some(track[i].0 + WINDOW - from),
            Some(_) => None,
        }
    }

    /// [`settles`](Self::settles) smoothed: how long after `from` the echo-alone windows stay at
    /// `db` or more in 1 s blocks (energy-summed, one every 0.25 s), the end of the first block
    /// that reaches it and is followed only by blocks that do. `None` when the run ends before.
    /// The blocks make it at least 1 s (the end of the first block) and a multiple of 0.25 s.
    pub fn settles_in_blocks(&self, from: f64, db: f64) -> Option<f64> {
        let end = self.out.len() as f64 / self.rate as f64;
        let mut blocks = Vec::new();
        let mut t = from;
        while t + 1.0 <= end + 1e-9 {
            let windows = self.echo_windows(self.span(t, t + 1.0));
            if !windows.is_empty() {
                let (e, o) = windows.iter().fold((0.0, 0.0), |(e, o), r| {
                    (
                        e + self.echo[r.clone()].iter().map(|x| x * x).sum::<f64>(),
                        o + self.out[r.clone()].iter().map(|x| x * x).sum::<f64>(),
                    )
                });
                blocks.push((t + 1.0, 10.0 * (e / o.max(1e-30)).log10()));
            }
            t += 0.25;
        }
        let last_bad = blocks.iter().rposition(|&(_, v)| v < db);
        match last_bad {
            None => blocks.first().map(|&(t, _)| t - from),
            Some(i) if i + 1 < blocks.len() => Some(blocks[i + 1].0 - from),
            Some(_) => None,
        }
    }

    /// The start, in seconds after `from`, of the first 250 ms window where the echo sounds alone.
    pub fn first_echo_window(&self, from: f64) -> Option<f64> {
        self.erle_track(from, self.out.len() as f64 / self.rate as f64)
            .first()
            .map(|&(t, _)| t - from)
    }

    /// [`settles`](Self::settles) for the measurements' lines, with the first echo window and
    /// the 1 s blocks' figure: "1.25 s (250 ms windows; first echo window at 0.75 s; 1 s blocks
    /// <= 2.25 s)", or "0.00 s, no window under 20 dB (...)" when none fell short.
    pub fn settle_line(&self, from: f64, db: f64) -> String {
        let fmt = |v: Option<f64>| v.map_or("never".to_string(), |v| format!("{v:.2} s"));
        let detail = format!(
            "250 ms windows; first echo window at {}; 1 s blocks <= {}",
            fmt(self.first_echo_window(from)),
            fmt(self.settles_in_blocks(from, db)),
        );
        match self.settles(from, db) {
            None => format!("never ({detail})"),
            Some(0.0) => format!("0.00 s, no window under {db} dB ({detail})"),
            Some(t) => format!("{t:.2} s ({detail})"),
        }
    }

    /// The near end's level through the canceller in `[from, to)` seconds, in dB relative to the
    /// near-end speech alone, in windows where it sounds: `(with the far end sounding too,
    /// without)`, as output energy over near-end energy. `NaN` where there is no such window.
    pub fn near_level(&self, from: f64, to: f64) -> (f64, f64) {
        let w = self.window();
        let range = self.span(from, to);
        let loudest = (0..self.echo.len() / w)
            .map(|k| power(&self.echo[k * w..(k + 1) * w]))
            .fold(0.0, f64::max);
        let (mut dt, mut alone) = ((0.0, 0.0), (0.0, 0.0));
        for k in range.start / w..range.end / w {
            let r = k * w..(k + 1) * w;
            let near_frac =
                self.near_active[r.clone()].iter().filter(|&&a| a).count() as f64 / w as f64;
            if near_frac < 0.5 {
                continue;
            }
            let o = self.out[r.clone()].iter().map(|x| x * x).sum::<f64>();
            let s = self.near[r.clone()].iter().map(|x| x * x).sum::<f64>();
            if power(&self.echo[r]) > loudest * 10f64.powf(-1.5) {
                dt.0 += o;
                dt.1 += s;
            } else {
                alone.0 += o;
                alone.1 += s;
            }
        }
        let db = |(o, s): (f64, f64)| {
            if s > 0.0 {
                10.0 * (o / s).log10()
            } else {
                f64::NAN
            }
        };
        (db(dt), db(alone))
    }

    /// The near end's gain through the canceller where it sounds with the far end, by projection
    /// of the output on the near-end speech, in dB: what the residual echo does not inflate.
    pub fn near_gain(&self, from: f64, to: f64) -> f64 {
        let range = self.span(from, to);
        let (mut xy, mut yy) = (0.0, 0.0);
        for i in range {
            if self.near_active[i] {
                xy += self.out[i] * self.near[i];
                yy += self.near[i] * self.near[i];
            }
        }
        20.0 * (xy / yy.max(1e-30)).abs().max(1e-30).log10()
    }

    /// Wall time per 10 ms frame, in microseconds, and the real-time factor.
    pub fn cost(&self) -> (f64, f64) {
        let secs = self.cpu.as_secs_f64();
        (
            secs * 1e6 / self.frames.max(1) as f64,
            secs / (self.frames as f64 * 0.01),
        )
    }
}

impl Outcome {
    /// What is left of the echo in `[from, to)` seconds, by projection of the output on the echo
    /// over the windows where it sounds (near-end speech or not), at a lag of `lag` samples, in
    /// dB relative to the echo: an upper bound on the echo the canceller let through.
    pub fn echo_left(&self, from: f64, to: f64, lag: usize) -> f64 {
        let w = self.window();
        let range = self.span(from, to);
        let loudest = (0..self.echo.len() / w)
            .map(|k| power(&self.echo[k * w..(k + 1) * w]))
            .fold(0.0, f64::max);
        let (mut xy, mut yy) = (0.0, 0.0);
        for k in range.start / w..range.end / w {
            let r = k * w..(k + 1) * w;
            if power(&self.echo[r.clone()]) <= loudest * 10f64.powf(-1.5) {
                continue;
            }
            for i in r {
                let j = (i + lag).min(self.out.len() - 1);
                xy += self.out[j] * self.echo[i];
                yy += self.echo[i] * self.echo[i];
            }
        }
        20.0 * (xy / yy.max(1e-30)).abs().max(1e-30).log10()
    }
}

impl Outcome {
    pub fn near_gain_lag(&self, from: f64, to: f64, lag: usize) -> f64 {
        let range = self.span(from, to);
        let (mut xy, mut yy) = (0.0, 0.0);
        for i in range {
            if self.near_active[i] {
                let j = (i + lag).min(self.out.len() - 1);
                xy += self.out[j] * self.near[i];
                yy += self.near[i] * self.near[i];
            }
        }
        20.0 * (xy / yy.max(1e-30)).abs().max(1e-30).log10()
    }
}
