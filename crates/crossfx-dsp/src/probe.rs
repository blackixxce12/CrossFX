//! The test sound of the channel check (AGENTS.md 3.13, design §4): what the calibration window
//! plays on one speaker, on the front pair, or as the phase page's two sounds.
//!
//! **The rules of hearing** (design §4.1, not negotiable):
//!
//! * Pink noise, band-limited: 200–6,000 Hz on a speaker, 40–80 Hz on the subwoofer, 100–1,000 Hz
//!   for the phase. Generated at [`LEVEL_DBFS`] RMS, the level of ordinary music, its peaks
//!   clamped at [`PEAK_DBFS`].
//! * Its gain on each channel is [`channel_gains`]: the slider's ratio between the channels times
//!   `min(loudest slider, cap)` times CrossFX's Balance on that side. So it is never louder than
//!   ordinary music at the same slider, and what is centred on the page is centred in music. The
//!   cap is [`cap_db`]: very low for headphones (or no answer), higher only for speakers by the
//!   user's answer, in steps of 6 dB that only the user takes.
//! * **Every sound ends by itself.** One sound lasts [`SOUND_SECONDS`] including a
//!   [`FADE_IN_SECONDS`] rise and a [`FADE_OUT_SECONDS`] fall; the phase page's two last
//!   [`PHASE_GAP_SECONDS`] apart. A request is a count of frames here and never lasts longer than
//!   [`LONGEST_SECONDS`], whatever comes after it. [`Probe::stop`] ends it with a 20 ms fade.
//! * **The music is never moved up for it**: it fades out over 20 ms, 40 ms of silence follow, then
//!   the probe, then the music comes back over 300 ms. The chain and the volume run on underneath.
//!
//! It joins the output lane after the volume and before the speakers stage, so a swap, a polarity
//! and a level previewed in the window apply to it as they will to music. No device's volume is
//! ever written: the gains are worked out from the lane's own volume.
//!
//! Real-time rules: fixed arrays, no allocation; [`Probe::set_rate`] computes the generator's
//! normalisation, a bounded loop, when the format changes.

use crate::biquad::MAX_CHANNELS;

/// The generator's level, dBFS RMS.
pub const LEVEL_DBFS: f64 = -14.0;
/// Its peaks are clamped here, dBFS.
pub const PEAK_DBFS: f64 = -2.0;
/// One sound, including its fades.
pub const SOUND_SECONDS: f64 = 1.5;
/// Its rise.
pub const FADE_IN_SECONDS: f64 = 0.200;
/// Its fall.
pub const FADE_OUT_SECONDS: f64 = 0.100;
/// The silence between the phase page's two sounds.
pub const PHASE_GAP_SECONDS: f64 = 0.300;
/// The music's fade out before the probe, and the probe's fade on a stop.
pub const MUSIC_OUT_SECONDS: f64 = 0.020;
/// The silence between the music and the probe.
pub const SILENCE_SECONDS: f64 = 0.040;
/// The music's return after the probe.
pub const MUSIC_BACK_SECONDS: f64 = 0.300;
/// The longest a request can last, from its arming to the end of its sound.
pub const LONGEST_SECONDS: f64 = 3.6;

/// Who listens, by the user's answer (design §4.1). The device's type never decides it: a headset
/// can call itself speakers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listening {
    /// Headphones, or no answer yet.
    Headphones,
    /// Speakers, by the user's answer.
    Speakers,
}

impl Listening {
    /// The cap of the first sound, dB.
    #[must_use]
    pub const fn first_cap_db(self) -> f32 {
        match self {
            Self::Headphones => -46.0,
            Self::Speakers => -32.0,
        }
    }

    /// The highest cap, dB.
    #[must_use]
    pub const fn highest_cap_db(self) -> f32 {
        match self {
            Self::Headphones => -28.0,
            Self::Speakers => 0.0,
        }
    }

    /// How many steps "Louder" can take, the first sound being step 0.
    #[must_use]
    pub fn last_step(self) -> u8 {
        let steps = (self.highest_cap_db() - self.first_cap_db()) / STEP_DB;
        steps.ceil() as u8
    }
}

/// What "Louder" adds, dB.
pub const STEP_DB: f32 = 6.0;

/// The cap at `step`: the first sound's plus [`STEP_DB`] a step, never above the highest.
#[must_use]
pub fn cap_db(listening: Listening, step: u8) -> f32 {
    (listening.first_cap_db() + STEP_DB * f32::from(step)).min(listening.highest_cap_db())
}

/// Each channel's gain for the probe: `slider_ch / max(slider) × min(max(slider), cap) ×
/// balance_ch` (design §4.1). `sliders` are the lane's own volume per channel, linear, at most
/// unity; `balance` CrossFX's Balance on each channel's side. Muted, or with every slider at 0,
/// every gain is 0.
#[must_use]
pub fn channel_gains(
    sliders: &[f32],
    balance: &[f32],
    cap_db: f32,
    muted: bool,
) -> [f32; MAX_CHANNELS] {
    let mut gains = [0.0; MAX_CHANNELS];
    let loudest = sliders
        .iter()
        .take(MAX_CHANNELS)
        .map(|slider| slider.clamp(0.0, 1.0))
        .filter(|slider| slider.is_finite())
        .fold(0.0_f32, f32::max);
    if muted || loudest <= 0.0 || !cap_db.is_finite() {
        return gains;
    }
    let level = loudest.min(10_f32.powf(cap_db.min(0.0) / 20.0));
    for (channel, gain) in gains.iter_mut().enumerate().take(sliders.len()) {
        let slider = sliders[channel].clamp(0.0, 1.0);
        let side = balance.get(channel).copied().unwrap_or(1.0).clamp(0.0, 1.0);
        *gain = slider / loudest * level * side;
    }
    gains
}

/// What a request plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeKind {
    /// One channel alone: its band is the subwoofer's when it is the subwoofer.
    Channel(usize),
    /// The same sound from both front speakers ("In the middle").
    Front,
    /// The phase page: two sounds on the front pair, one with the channel `invert` inverted, the
    /// first when `inverted_first`.
    Phase { invert: usize, inverted_first: bool },
}

/// The bands of the noise.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Band {
    Speaker,
    Subwoofer,
    Phase,
}

impl Band {
    const fn hz(self) -> (f64, f64) {
        match self {
            Self::Speaker => (200.0, 6000.0),
            Self::Subwoofer => (40.0, 80.0),
            Self::Phase => (100.0, 1000.0),
        }
    }

    const fn index(self) -> usize {
        self as usize
    }
}

/// A second-order section in transposed direct form II, `f64`.
#[derive(Clone, Copy, Debug)]
struct Section {
    b: [f64; 3],
    a: [f64; 2],
    s: [f64; 2],
}

impl Section {
    /// Butterworth high pass (`high`) or low pass at `fc`.
    fn butterworth(fc: f64, rate: f64, high: bool) -> Self {
        let w0 = std::f64::consts::TAU * (fc / rate).min(0.49);
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / std::f64::consts::SQRT_2;
        let a0 = 1.0 + alpha;
        let (b0, b1) = if high {
            ((1.0 + cos) / 2.0, -(1.0 + cos))
        } else {
            ((1.0 - cos) / 2.0, 1.0 - cos)
        };
        Self {
            b: [b0 / a0, b1 / a0, b0 / a0],
            a: [-2.0 * cos / a0, (1.0 - alpha) / a0],
            s: [0.0; 2],
        }
    }

    #[inline]
    fn run(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.s[0];
        self.s[0] = self.b[1] * x - self.a[0] * y + self.s[1];
        self.s[1] = self.b[2] * x - self.a[1] * y;
        y
    }

    fn power_at(&self, frequency: f64, rate: f64) -> f64 {
        let w = std::f64::consts::TAU * frequency / rate;
        let (s1, c1) = w.sin_cos();
        let (s2, c2) = (2.0 * w).sin_cos();
        let (nr, ni) = (
            self.b[0] + self.b[1] * c1 + self.b[2] * c2,
            -(self.b[1] * s1 + self.b[2] * s2),
        );
        let (dr, di) = (
            1.0 + self.a[0] * c1 + self.a[1] * c2,
            -(self.a[0] * s1 + self.a[1] * s2),
        );
        (nr * nr + ni * ni) / (dr * dr + di * di).max(f64::MIN_POSITIVE)
    }
}

/// Paul Kellet's economy pink filter's three poles and weights, and its direct term.
const PINK: [(f64, f64); 3] = [
    (0.997_65, 0.099_046),
    (0.963, 0.296_516_4),
    (0.57, 1.052_691_3),
];
const PINK_DIRECT: f64 = 0.1848;

/// The noise source: white, pink, band-limited, normalised to [`LEVEL_DBFS`] RMS.
#[derive(Clone, Copy, Debug)]
struct Noise {
    seed: u32,
    pink: [f64; 3],
    high: Section,
    low: Section,
    scale: f64,
}

impl Noise {
    fn new(band: Band, rate: f64, scale: f64) -> Self {
        let (low, high) = band.hz();
        Self {
            seed: 0x9e37_79b9,
            pink: [0.0; 3],
            high: Section::butterworth(low, rate, true),
            low: Section::butterworth(high, rate, false),
            scale,
        }
    }

    /// The scale that brings the band's noise to [`LEVEL_DBFS`] RMS, from the filters' response:
    /// white noise uniform in [−1, 1) has a power of 1/3, spread evenly to half the rate.
    fn scale_for(band: Band, rate: f64) -> f64 {
        const POINTS: usize = 4096;
        let probe = Self::new(band, rate, 1.0);
        let (low, high) = (1.0_f64, rate / 2.0);
        let step = (high / low).ln() / (POINTS - 1) as f64;
        let mut power = 0.0;
        let mut previous: Option<(f64, f64)> = None;
        for point in 0..POINTS {
            let frequency = low * (step * point as f64).exp();
            let w = std::f64::consts::TAU * frequency / rate;
            let (sin, cos) = w.sin_cos();
            let (mut re, mut im) = (PINK_DIRECT, 0.0);
            for (pole, weight) in PINK {
                // weight / (1 − pole·e^{−jw})
                let (dr, di) = (1.0 - pole * cos, pole * sin);
                let norm = dr * dr + di * di;
                re += weight * dr / norm;
                im -= weight * di / norm;
            }
            let value = (re * re + im * im)
                * probe.high.power_at(frequency, rate)
                * probe.low.power_at(frequency, rate);
            if let Some((f0, v0)) = previous {
                power += 0.5 * (value + v0) * (frequency - f0);
            }
            previous = Some((frequency, value));
        }
        let rms = (power / (rate / 2.0) / 3.0).sqrt();
        10_f64.powf(LEVEL_DBFS / 20.0) / rms.max(f64::MIN_POSITIVE)
    }

    #[inline]
    fn next(&mut self) -> f64 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        let white = f64::from(self.seed) / f64::from(u32::MAX) * 2.0 - 1.0;
        let mut pink = white * PINK_DIRECT;
        for (state, (pole, weight)) in self.pink.iter_mut().zip(PINK) {
            *state = pole * *state + white * weight;
            pink += *state;
        }
        let sample = self.low.run(self.high.run(pink)) * self.scale;
        let peak = 10_f64.powf(PEAK_DBFS / 20.0);
        sample.clamp(-peak, peak)
    }
}

/// Where a request is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// Nothing armed: the music plays as it comes.
    Idle,
    /// Playing: the music is out (or going out) and the probe's frames are counted.
    Playing,
    /// The probe has ended: the music comes back.
    Returning,
}

/// The test sound and the music's way around it. See the module documentation.
#[derive(Clone, Debug)]
pub struct Probe {
    rate: f64,
    lfe: Option<usize>,
    front: Option<(usize, usize)>,
    scales: [f64; 3],
    stage: Stage,
    kind: ProbeKind,
    gains: [f32; MAX_CHANNELS],
    noise: Noise,
    /// Frames since the request was armed, and how many it may last in all.
    elapsed: u32,
    longest: u32,
    /// The music's gain now, 0..=1.
    music: f64,
    /// Frames of the probe's own stop fade left, and its length: `None` while it is not stopping.
    stopping: Option<u32>,
    frames: Frames,
}

/// The lengths of the request's parts at the rate, in frames.
#[derive(Clone, Copy, Debug)]
struct Frames {
    music_out: u32,
    silence: u32,
    sound: u32,
    fade_in: u32,
    fade_out: u32,
    gap: u32,
    music_back: u32,
}

impl Frames {
    fn at(rate: f64) -> Self {
        let frames = |seconds: f64| ((seconds * rate).round() as u32).max(1);
        Self {
            music_out: frames(MUSIC_OUT_SECONDS),
            silence: frames(SILENCE_SECONDS),
            sound: frames(SOUND_SECONDS),
            fade_in: frames(FADE_IN_SECONDS),
            fade_out: frames(FADE_OUT_SECONDS),
            gap: frames(PHASE_GAP_SECONDS),
            music_back: frames(MUSIC_BACK_SECONDS),
        }
    }
}

impl Probe {
    /// An idle probe at `rate`.
    #[must_use]
    pub fn new(rate: f64) -> Self {
        let mut probe = Self {
            rate: 0.0,
            lfe: None,
            front: Some((0, 1)),
            scales: [1.0; 3],
            stage: Stage::Idle,
            kind: ProbeKind::Front,
            gains: [0.0; MAX_CHANNELS],
            noise: Noise::new(Band::Speaker, 48_000.0, 1.0),
            elapsed: 0,
            longest: 1,
            music: 1.0,
            stopping: None,
            frames: Frames::at(48_000.0),
        };
        probe.set_rate(rate);
        probe
    }

    /// A new rate: the generator is normalised for it, and a request under way is dropped (a new
    /// format is a new pair, which drops it unheard: design §4.4).
    pub fn set_rate(&mut self, rate: f64) {
        let rate = rate.max(1.0);
        if rate == self.rate {
            return;
        }
        self.rate = rate;
        self.frames = Frames::at(rate);
        self.longest = ((LONGEST_SECONDS * rate) as u32).max(1);
        for band in [Band::Speaker, Band::Subwoofer, Band::Phase] {
            self.scales[band.index()] = Noise::scale_for(band, rate);
        }
        self.drop_unheard();
    }

    /// Name the subwoofer and the front pair of the layout.
    pub const fn set_layout(&mut self, lfe: Option<usize>, front: Option<(usize, usize)>) {
        self.lfe = lfe;
        self.front = front;
    }

    /// Play `kind` with these gains per channel ([`channel_gains`]). A request under way is
    /// replaced: its sound is cut where it is, under the music's fade, which is already out.
    pub fn arm(&mut self, kind: ProbeKind, gains: &[f32; MAX_CHANNELS]) {
        let band = match kind {
            ProbeKind::Channel(channel) if Some(channel) == self.lfe => Band::Subwoofer,
            ProbeKind::Channel(_) | ProbeKind::Front => Band::Speaker,
            ProbeKind::Phase { .. } => Band::Phase,
        };
        self.kind = kind;
        self.gains = gains.map(|gain| {
            if gain.is_finite() {
                gain.clamp(0.0, 1.0)
            } else {
                0.0
            }
        });
        self.noise = Noise::new(band, self.rate, self.scales[band.index()]);
        self.elapsed = 0;
        self.stopping = None;
        self.stage = Stage::Playing;
    }

    /// End the sound with a 20 ms fade; the music then comes back. Nothing when idle.
    pub fn stop(&mut self) {
        if self.stage == Stage::Playing && self.stopping.is_none() {
            self.stopping = Some(self.frames.music_out);
        }
    }

    /// Drop the request unheard and give the music back at once: a new pair, another device, a
    /// new format.
    pub const fn drop_unheard(&mut self) {
        self.stage = Stage::Idle;
        self.music = 1.0;
        self.stopping = None;
    }

    /// Whether a request is playing (its sound, or the music's fade around it).
    #[must_use]
    pub fn is_playing(&self) -> bool {
        self.stage == Stage::Playing
    }

    /// Whether a block would leave the stage untouched.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.stage == Stage::Idle
    }

    /// The frames the request plays in all, at most [`LONGEST_SECONDS`].
    fn planned(&self) -> u32 {
        let lead = self.frames.music_out + self.frames.silence;
        let sounds = match self.kind {
            ProbeKind::Phase { .. } => 2 * self.frames.sound + self.frames.gap,
            _ => self.frames.sound,
        };
        (lead + sounds).min(self.longest)
    }

    /// The envelope of the sound at `elapsed` frames and which of the phase page's sounds it is
    /// (0 or 1); `None` outside a sound.
    fn envelope(&self, elapsed: u32) -> Option<(f64, u8)> {
        let lead = self.frames.music_out + self.frames.silence;
        let mut at = elapsed.checked_sub(lead)?;
        let mut which = 0;
        if at >= self.frames.sound {
            if !matches!(self.kind, ProbeKind::Phase { .. }) {
                return None;
            }
            at = at.checked_sub(self.frames.sound + self.frames.gap)?;
            which = 1;
            if at >= self.frames.sound {
                return None;
            }
        }
        let rise = f64::from(at) / f64::from(self.frames.fade_in);
        let fall = f64::from(self.frames.sound - at) / f64::from(self.frames.fade_out);
        Some((rise.min(fall).min(1.0), which))
    }

    /// The probe's gain on `channel` for the sound `which`, signed: the phase page inverts one.
    fn channel_gain(&self, channel: usize, which: u8) -> f64 {
        let on = match self.kind {
            ProbeKind::Channel(wanted) => channel == wanted,
            ProbeKind::Front | ProbeKind::Phase { .. } => self
                .front
                .is_some_and(|(left, right)| channel == left || channel == right),
        };
        if !on {
            return 0.0;
        }
        let gain = f64::from(self.gains[channel]);
        match self.kind {
            ProbeKind::Phase {
                invert,
                inverted_first,
            } if channel == invert && (which == 0) == inverted_first => -gain,
            _ => gain,
        }
    }

    /// Run over one interleaved block in place, after the volume: the music faded around the
    /// probe, the probe added. Returns at once while idle.
    pub fn process(&mut self, buffer: &mut [f32], channels: usize) {
        if self.stage == Stage::Idle || channels == 0 {
            return;
        }
        let channels = channels.min(MAX_CHANNELS);
        let planned = self.planned();
        let out_step = 1.0 / f64::from(self.frames.music_out);
        let back_step = 1.0 / f64::from(self.frames.music_back);
        for frame in buffer.chunks_exact_mut(channels) {
            let mut probe = None;
            match self.stage {
                Stage::Playing => {
                    self.music = (self.music - out_step).max(0.0);
                    let stop = match &mut self.stopping {
                        Some(left) => {
                            *left = left.saturating_sub(1);
                            f64::from(*left) / f64::from(self.frames.music_out)
                        }
                        None => 1.0,
                    };
                    probe = self
                        .envelope(self.elapsed)
                        .map(|(envelope, which)| (self.noise.next() * envelope * stop, which));
                    self.elapsed += 1;
                    if self.elapsed >= planned || self.stopping == Some(0) {
                        self.stage = Stage::Returning;
                        self.stopping = None;
                    }
                }
                Stage::Returning => {
                    self.music = (self.music + back_step).min(1.0);
                    if self.music >= 1.0 {
                        self.stage = Stage::Idle;
                    }
                }
                Stage::Idle => {}
            }
            for (channel, sample) in frame.iter_mut().enumerate() {
                let mut value = f64::from(*sample) * self.music;
                if let Some((noise, which)) = probe {
                    value += noise * self.channel_gain(channel, which);
                }
                *sample = value as f32;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gains_at(cap: f32, sliders: &[f32]) -> [f32; MAX_CHANNELS] {
        channel_gains(sliders, &[1.0; MAX_CHANNELS], cap, false)
    }

    fn run(
        probe: &mut Probe,
        frames: usize,
        channels: usize,
        block: usize,
        music: f32,
    ) -> Vec<f32> {
        let mut out = vec![music; frames * channels];
        for chunk in out.chunks_mut(block * channels) {
            probe.process(chunk, channels);
        }
        out
    }

    #[test]
    fn the_caps_follow_the_table() {
        assert_eq!(cap_db(Listening::Headphones, 0), -46.0);
        assert_eq!(cap_db(Listening::Headphones, 3), -28.0);
        assert_eq!(cap_db(Listening::Headphones, 9), -28.0);
        assert_eq!(Listening::Headphones.last_step(), 3);
        assert_eq!(cap_db(Listening::Speakers, 0), -32.0);
        assert_eq!(cap_db(Listening::Speakers, 5), -2.0);
        assert_eq!(cap_db(Listening::Speakers, 6), 0.0);
        assert_eq!(Listening::Speakers.last_step(), 6);
    }

    /// Audibility and safety in numbers (design §4.1, §7), on its models: laptop speakers about
    /// 90 dB SPL at full scale, ordinary headphones about 105, the most sensitive earphones about
    /// 132; the device at −20 dB and the slider full.
    #[test]
    fn the_designs_models_hear_the_top_step_and_the_most_sensitive_earphones_stay_safe() {
        let level = LEVEL_DBFS as f32;
        let top = |listening: Listening| cap_db(listening, listening.last_step());
        let laptop = 90.0 + level + top(Listening::Speakers) - 20.0;
        assert!(laptop >= 45.0, "{laptop}");
        let headphones = 105.0 + level + top(Listening::Headphones) - 20.0;
        assert!(headphones >= 40.0, "{headphones}");
        let first = 132.0 + level + cap_db(Listening::Headphones, 0);
        let loudest = 132.0 + level + top(Listening::Headphones);
        assert!(first <= 72.0 && loudest <= 90.0, "{first} {loudest}");
    }

    #[test]
    fn the_generator_plays_at_its_level_and_never_above_its_peak_in_every_band_and_rate() {
        for rate in [44_100.0, 48_000.0, 96_000.0, 192_000.0] {
            for band in [Band::Speaker, Band::Subwoofer, Band::Phase] {
                let mut noise = Noise::new(band, rate, Noise::scale_for(band, rate));
                let frames = (rate * 2.0) as usize;
                let samples: Vec<f64> = (0..frames).map(|_| noise.next()).collect();
                let settled = &samples[frames / 4..];
                let rms = 10.0
                    * (settled.iter().map(|x| x * x).sum::<f64>() / settled.len() as f64).log10();
                assert!((rms - LEVEL_DBFS).abs() < 1.0, "{band:?} {rate}: {rms}");
                let peak = samples.iter().fold(0.0_f64, |peak, x| peak.max(x.abs()));
                assert!(peak <= 10_f64.powf(PEAK_DBFS / 20.0) + 1e-12);
            }
        }
    }

    /// Design §7, the most important: for every slider, step, answer and block size, what is
    /// sent stays below the cap and below music at that slider, from the first sample to the
    /// last, and the music is never raised.
    #[test]
    fn what_is_sent_stays_below_the_cap_and_below_music_at_the_slider() {
        let peak = 10_f32.powf(PEAK_DBFS as f32 / 20.0);
        for listening in [Listening::Headphones, Listening::Speakers] {
            for step in 0..=listening.last_step() + 2 {
                let cap = cap_db(listening, step);
                let cap_gain = 10_f32.powf(cap / 20.0);
                for slider in [0.0, 0.01, 0.1, 0.3, 0.7, 1.0] {
                    let sliders = [slider, slider * 0.5];
                    let gains = gains_at(cap, &sliders);
                    for (channel, gain) in gains.iter().enumerate().take(2) {
                        assert!(*gain <= cap_gain + 1e-7);
                        assert!(*gain <= sliders[channel] + 1e-7, "never above music");
                    }
                    // Every kind and block size once per cap, at the loudest and a middle slider:
                    // the stream is the slow part.
                    if slider != 1.0 && slider != 0.3 {
                        continue;
                    }
                    let kinds = [
                        ProbeKind::Channel(0),
                        ProbeKind::Front,
                        ProbeKind::Phase {
                            invert: 1,
                            inverted_first: true,
                        },
                    ];
                    let index = usize::from(step);
                    for block in [[1, 480, 4096][index % 3]] {
                        for kind in [kinds[index % 3], kinds[(index + 1) % 3]] {
                            let mut probe = Probe::new(48_000.0);
                            probe.arm(kind, &gains);
                            // Silence underneath, so the output is the probe alone.
                            let out = run(&mut probe, 48_000 * 4, 2, block, 0.0);
                            for frame in out.chunks(2) {
                                for (channel, value) in frame.iter().enumerate() {
                                    assert!(
                                        value.abs() <= peak * gains[channel] + 1e-6,
                                        "{listening:?} {step} {slider} {block}"
                                    );
                                }
                            }
                            assert!(probe.is_idle(), "ended by itself");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn the_music_is_never_raised_and_comes_back_over_300_ms() {
        let mut probe = Probe::new(48_000.0);
        probe.arm(ProbeKind::Channel(0), &gains_at(-46.0, &[0.5, 0.5]));
        let out = run(&mut probe, 48_000 * 4, 2, 256, 0.25);
        // The right channel carries only the music: never above it, out during the sound.
        assert!(out.chunks(2).all(|frame| frame[1] <= 0.25 + 1e-7));
        assert!(out[2 * 960 + 1].abs() < 1e-7, "out after 20 ms");
        let end = (0.060 + SOUND_SECONDS) * 48_000.0;
        let mid_return = (end + 0.150 * 48_000.0) as usize;
        assert!((out[2 * mid_return + 1] - 0.125).abs() < 0.01);
        assert_eq!(out[2 * (48_000 * 4 - 1) + 1], 0.25);
    }

    #[test]
    fn no_request_lasts_longer_than_3_6_seconds_and_a_stop_fades_in_20_ms() {
        let mut probe = Probe::new(48_000.0);
        let gains = gains_at(-28.0, &[1.0, 1.0]);
        let phase = ProbeKind::Phase {
            invert: 1,
            inverted_first: false,
        };
        probe.arm(phase, &gains);
        let mut frames = 0;
        let mut block = vec![0.0_f32; 2 * 512];
        while probe.is_playing() {
            probe.process(&mut block, 2);
            frames += 512;
            // Re-arming is a new request; one request never outlives its count.
            assert!(frames as f64 <= LONGEST_SECONDS * 48_000.0 + 512.0);
        }
        // A stop in the middle of a sound: silent 20 ms later.
        probe.arm(ProbeKind::Front, &gains);
        run(&mut probe, 48_000 / 2, 2, 256, 0.0);
        probe.stop();
        let out = run(&mut probe, 1200, 2, 64, 0.0);
        assert!(out[..2 * 64].iter().any(|x| x.abs() > 1e-4));
        assert!(out[2 * 961..].iter().all(|x| *x == 0.0));
        assert!(!probe.is_playing());
    }

    /// Design §4.1 and §7, "Audibility, in numbers": with the device itself at -20 dB and the
    /// slider full, the highest step reaches 45 dB SPL on laptop speakers (about 90 dB SPL at full
    /// scale) and 40 dB in ordinary headphones (about 105 dB SPL at full scale); and the first
    /// sound in the most sensitive earphones (about 132 dB SPL at full scale) stays near 72 dB,
    /// the top near 90.
    #[test]
    fn the_highest_step_is_audible_and_the_first_sound_in_sensitive_earphones_is_moderate() {
        let spl = |full_scale_spl: f64, device_db: f64, cap: f32| {
            let level = channel_gains(&[1.0], &[1.0], cap, false)[0];
            full_scale_spl + device_db + 20.0 * f64::from(level).log10() + LEVEL_DBFS
        };
        let speakers = Listening::Speakers;
        let headphones = Listening::Headphones;
        let top = |listening: Listening| cap_db(listening, listening.last_step());
        assert!(spl(90.0, -20.0, top(speakers)) >= 45.0);
        assert!(spl(105.0, -20.0, top(headphones)) >= 40.0);
        let first = spl(132.0, 0.0, cap_db(headphones, 0));
        assert!((first - 72.0).abs() <= 1.0, "{first}");
        assert!(spl(132.0, 0.0, top(headphones)) <= 90.5);
        // And a slider below the cap is what sets the level: never louder than music there.
        let quiet = channel_gains(&[0.01], &[1.0], top(speakers), false)[0];
        assert!((quiet - 0.01).abs() < 1e-6);
    }

    #[test]
    fn the_gains_keep_the_sliders_ratio_and_the_balance_and_obey_the_mute() {
        let gains = channel_gains(&[1.0, 0.5], &[0.5, 1.0], -20.0, false);
        assert!((gains[0] - 0.05).abs() < 1e-6);
        assert!((gains[1] - 0.05).abs() < 1e-6);
        assert_eq!(channel_gains(&[1.0, 1.0], &[1.0; 2], 0.0, true), [0.0; 8]);
        assert_eq!(channel_gains(&[0.0, 0.0], &[1.0; 2], 0.0, false), [0.0; 8]);
        assert_eq!(
            channel_gains(&[f32::NAN, 1.0], &[1.0; 2], f32::NAN, false),
            [0.0; 8]
        );
    }

    #[test]
    fn the_phase_pages_sounds_differ_only_in_the_inverted_side() {
        let mut probe = Probe::new(48_000.0);
        probe.arm(
            ProbeKind::Phase {
                invert: 1,
                inverted_first: true,
            },
            &gains_at(-28.0, &[1.0, 1.0]),
        );
        let out = run(&mut probe, 48_000 * 4, 2, 512, 0.0);
        let first = (0.060 + 0.7) * 48_000.0;
        let second = (0.060 + SOUND_SECONDS + PHASE_GAP_SECONDS + 0.7) * 48_000.0;
        let (a, b) = (&out[2 * first as usize..], &out[2 * second as usize..]);
        assert!(
            a[0] != 0.0 && (a[0] + a[1]).abs() < 1e-7,
            "first: right inverted"
        );
        assert!(
            b[0] != 0.0 && (b[0] - b[1]).abs() < 1e-7,
            "second: in phase"
        );
    }

    #[test]
    fn a_new_format_drops_the_request_and_gives_the_music_back() {
        let mut probe = Probe::new(48_000.0);
        probe.arm(ProbeKind::Front, &gains_at(-46.0, &[1.0, 1.0]));
        run(&mut probe, 4800, 2, 256, 0.5);
        probe.set_rate(44_100.0);
        assert!(probe.is_idle());
        assert!(run(&mut probe, 16, 2, 16, 0.5).iter().all(|x| *x == 0.5));
    }
}
