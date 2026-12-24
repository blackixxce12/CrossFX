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
//!   user's answer, in steps of 6 dB that only the user takes. A slider turned down while the sound
//!   plays turns it down too, within 20 ms ([`Probe::limit`]); turned up again, it never goes
//!   above the gains it was armed with.
//! * **Every sound ends by itself.** One sound lasts [`SOUND_SECONDS`] including a
//!   [`FADE_IN_SECONDS`] rise and a [`FADE_OUT_SECONDS`] fall; the phase page's two last
//!   [`PHASE_GAP_SECONDS`] apart. A request is a count of frames here and never lasts longer than
//!   [`LONGEST_SECONDS`], whatever comes after it. [`Probe::stop`] ends it with a 20 ms fade, and
//!   so does a new request that replaces it ([`Probe::arm`]).
//! * **The music is never moved up for it**: it fades out over 20 ms, 40 ms of silence follow, then
//!   the probe, then the music comes back over 300 ms. The chain and the volume run on underneath.
//!
//! The channel check's sounds join the output lane after the volume and before the speakers
//! stage, so a swap, a polarity and a level previewed in the window apply to them as they will to
//! music. A microphone measurement's signal is the exception (K5, design §3.4): the lane calls
//! [`Probe::process_split`], which fades the music but leaves it to pass through the speakers and
//! room stages calibrated, and returns the raw measurement signal for the lane to add after the
//! room stage, so saved calibration never feeds into a measurement and the music's fades incur
//! no restart step. No device's volume is ever written: the gains are worked out from the lane's
//! own volume.
//!
//! Real-time rules: fixed arrays, no allocation; [`Probe::set_rate`] computes the generator's
//! normalisation, a bounded loop, when the format changes.

use crossfx_core::calibration::{MEASURE_LONGEST, MeasureKind, Position, ProbeSound, TIMING_GROUP};

use crate::biquad::MAX_CHANNELS;
use crate::measure;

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

/// The gain, in dB, of a test sound the render APO plays, whose cap is [`cap_db`] of `listening` and
/// `step`; and whether "Louder" would change nothing.
///
/// The output lane plays behind the volume the user hears, at the lower of slider and cap. The
/// effect stands in front of the device's own volume, so at a low slider the cap alone would be
/// turned down once more, and the quiet sounds of the headphones' row could not be heard at all. It
/// is therefore turned up by what the volume takes away — but never over the headphones' highest
/// cap, the quietest limit there is, unless the cap itself allows more. Windows does not document
/// where in the engine a device's software volume stands: with that bound the sound keeps within the
/// lane's limits even if it stood in front of the effect, and whatever `volume_db` claims.
#[must_use]
pub fn effect_gain_db(listening: Listening, step: u8, volume_db: f32) -> (f32, bool) {
    let volume = if volume_db.is_finite() {
        volume_db.min(0.0)
    } else {
        0.0
    };
    let gain = |step: u8| {
        let cap = cap_db(listening, step);
        (cap - volume).min(cap.max(Listening::Headphones.highest_cap_db()))
    };
    let now = gain(step);
    (now, gain(listening.last_step()) <= now)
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

/// Each channel's gain for a microphone measurement probe: one equal gain across every channel,
/// `min(loudest slider, cap_db) × no Balance`, so Balance and per-channel volume ratios never
/// colour the measured relative levels. Still respects the same common slider limit and cap as a
/// channel check; muted or with every slider at 0, every gain is 0.
#[must_use]
pub fn measure_channel_gains(sliders: &[f32], cap_db: f32, muted: bool) -> [f32; MAX_CHANNELS] {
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
    for gain in gains.iter_mut().take(sliders.len().min(MAX_CHANNELS)) {
        *gain = level;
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
    /// A microphone measurement's signal (K5, design §5.2): the timing bursts or the bass sweep.
    /// Never offered to the channel check's pages.
    Measure(MeasureKind),
}

impl ProbeKind {
    /// Whether this is a microphone measurement's signal.
    #[must_use]
    pub const fn is_measure(self) -> bool {
        matches!(self, Self::Measure(_))
    }

    /// What `sound` plays on the channels at `positions`; `None` for a channel, a front pair or a
    /// position they do not have. Real-time safe.
    #[must_use]
    pub fn of(sound: ProbeSound, positions: &[Option<Position>]) -> Option<Self> {
        let index = |wanted: Position| positions.iter().position(|&at| at == Some(wanted));
        let front = index(Position::FrontLeft).zip(index(Position::FrontRight));
        match sound {
            ProbeSound::Channel(channel) => {
                let channel = usize::from(channel);
                (channel < positions.len()).then_some(Self::Channel(channel))
            }
            ProbeSound::Front => front.map(|_| Self::Front),
            ProbeSound::Phase {
                invert,
                inverted_first,
            } => {
                let invert = usize::from(invert);
                front
                    .filter(|&(left, right)| invert == left || invert == right)
                    .map(|_| Self::Phase {
                        invert,
                        inverted_first,
                    })
            }
            ProbeSound::Measure(kind) => match kind {
                MeasureKind::Timing { channels } => {
                    channels.iter().any(Option::is_some)
                        && (channels.iter().flatten()).all(|&named| index(named).is_some())
                }
                MeasureKind::Bass => (positions.iter().flatten())
                    .any(|&position| measure::is_bass_position(position)),
            }
            .then_some(Self::Measure(kind)),
        }
    }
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
    /// The gains the request was armed with: the most it ever plays at.
    gains: [f32; MAX_CHANNELS],
    /// What the volume allows now ([`Self::limit`]), at most [`Self::gains`]; the gain each
    /// channel plays at now, moving there; and how far it moves per frame (20 ms for the whole way).
    ceiling: [f32; MAX_CHANNELS],
    playing_at: [f64; MAX_CHANNELS],
    steps: [f64; MAX_CHANNELS],
    noise: Noise,
    /// A sound a new request replaced: faded out under the new one's lead ([`Outgoing`]).
    outgoing: Option<Outgoing>,
    /// Frames since the request was armed, and how many it may last in all.
    elapsed: u32,
    longest: u32,
    /// The longest a measurement request may last ([`MEASURE_LONGEST`] in frames).
    measure_longest: u32,
    /// The music's gain now, 0..=1.
    music: f64,
    /// Frames of the probe's own stop fade left, and its length: `None` while it is not stopping.
    stopping: Option<u32>,
    frames: Frames,
    /// The lane's channel positions, for the measurement signals keyed by position.
    positions: [Option<Position>; MAX_CHANNELS],
}

/// A sound that a new request replaced while it sounded: its generator goes on for
/// [`MUSIC_OUT_SECONDS`], faded out, under the new request's lead, which has no sound of its own.
/// The same fade as a stop, rather than a step between two samples.
#[derive(Clone, Copy, Debug)]
struct Outgoing {
    noise: Noise,
    kind: ProbeKind,
    gains: [f64; MAX_CHANNELS],
    which: u8,
    /// Its envelope when it was replaced, and the frames of its fade left.
    envelope: f64,
    left: u32,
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
            ceiling: [0.0; MAX_CHANNELS],
            playing_at: [0.0; MAX_CHANNELS],
            steps: [0.0; MAX_CHANNELS],
            noise: Noise::new(Band::Speaker, 48_000.0, 1.0),
            outgoing: None,
            elapsed: 0,
            longest: 1,
            measure_longest: 1,
            music: 1.0,
            stopping: None,
            frames: Frames::at(48_000.0),
            positions: [None; MAX_CHANNELS],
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
        self.measure_longest = (MEASURE_LONGEST.as_secs_f64() * rate) as u32;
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

    /// The position of each of the lane's channels, for the measurement signals.
    pub fn set_positions(&mut self, positions: &[Option<Position>]) {
        let mut named = [None; MAX_CHANNELS];
        for (slot, position) in named.iter_mut().zip(positions) {
            *slot = *position;
        }
        self.positions = named;
    }

    /// Play `kind` with these gains per channel ([`channel_gains`]). A request under way is
    /// replaced: the music's fade is already out, and a sound that sounds fades out over 20 ms
    /// under the new request's lead (`Outgoing`).
    pub fn arm(&mut self, kind: ProbeKind, gains: &[f32; MAX_CHANNELS]) {
        self.outgoing = if self.kind.is_measure() || kind.is_measure() {
            None
        } else {
            self.sounding().map(|(envelope, which)| Outgoing {
                noise: self.noise,
                kind: self.kind,
                gains: self.playing_at,
                which,
                envelope,
                left: self.frames.music_out,
            })
        };
        let band = match kind {
            ProbeKind::Channel(channel) if Some(channel) == self.lfe => Band::Subwoofer,
            ProbeKind::Channel(_) | ProbeKind::Front => Band::Speaker,
            ProbeKind::Phase { .. } => Band::Phase,
            ProbeKind::Measure(_) => Band::Speaker,
        };
        self.kind = kind;
        self.gains = gains.map(|gain| {
            if gain.is_finite() {
                gain.clamp(0.0, 1.0)
            } else {
                0.0
            }
        });
        self.ceiling = self.gains;
        self.playing_at = self.gains.map(f64::from);
        let frames = f64::from(self.frames.music_out);
        self.steps = self.gains.map(|gain| f64::from(gain) / frames);
        self.noise = Noise::new(band, self.rate, self.scales[band.index()]);
        self.elapsed = 0;
        self.stopping = None;
        self.stage = Stage::Playing;
    }

    /// What the lane's volume allows on each channel now ([`channel_gains`] with the same cap): a
    /// sound playing moves to it within 20 ms, never above the gains it was armed with. A slider
    /// turned down while it plays turns it down (design §4.1). Real-time safe.
    pub fn limit(&mut self, gains: &[f32; MAX_CHANNELS]) {
        for ((ceiling, &armed), &gain) in self.ceiling.iter_mut().zip(&self.gains).zip(gains) {
            *ceiling = if gain.is_finite() {
                gain.clamp(0.0, armed)
            } else {
                0.0
            };
        }
    }

    /// The envelope of the sound sounding now, its stop fade included, and which of the phase
    /// page's sounds it is; `None` when nothing sounds.
    fn sounding(&self) -> Option<(f64, u8)> {
        if self.stage != Stage::Playing {
            return None;
        }
        let stop = self.stopping.map_or(1.0, |left| {
            f64::from(left) / f64::from(self.frames.music_out)
        });
        self.envelope(self.elapsed)
            .map(|(envelope, which)| (envelope * stop, which))
            .filter(|(envelope, _)| *envelope > 0.0)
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
        self.outgoing = None;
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

    /// The frames the request plays in all, at most [`LONGEST_SECONDS`] (or [`MEASURE_LONGEST`]
    /// for a measurement signal).
    fn planned(&self) -> u32 {
        let lead = self.frames.music_out + self.frames.silence;
        match self.kind {
            ProbeKind::Measure(MeasureKind::Timing { channels }) => {
                let count = measure::plan_len(&channels).clamp(1, TIMING_GROUP);
                let sound = 2 * measure::timing_burst_frames(count, self.rate);
                lead.saturating_add(u32::try_from(sound).unwrap_or(u32::MAX))
                    .min(self.measure_longest)
            }
            ProbeKind::Measure(MeasureKind::Bass) => {
                let sound = (measure::BASS_LENGTH_SECONDS * self.rate).round() as u32;
                lead.saturating_add(sound.max(1)).min(self.measure_longest)
            }
            ProbeKind::Phase { .. } => {
                (lead + 2 * self.frames.sound + self.frames.gap).min(self.longest)
            }
            _ => (lead + self.frames.sound).min(self.longest),
        }
    }

    /// The envelope of the sound at `elapsed` frames and which of the phase page's sounds it is
    /// (0 or 1); `None` outside a sound.
    fn envelope(&self, elapsed: u32) -> Option<(f64, u8)> {
        if self.kind.is_measure() {
            return None;
        }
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

    /// The gain on `channel` of a sound `kind` playing at `gains`, for its sound `which`, signed:
    /// the phase page inverts one.
    fn channel_gain(
        &self,
        kind: ProbeKind,
        gains: &[f64; MAX_CHANNELS],
        channel: usize,
        which: u8,
    ) -> f64 {
        let on = match kind {
            ProbeKind::Channel(wanted) => channel == wanted,
            ProbeKind::Front | ProbeKind::Phase { .. } => self
                .front
                .is_some_and(|(left, right)| channel == left || channel == right),
            ProbeKind::Measure(_) => false,
        };
        if !on {
            return 0.0;
        }
        let gain = gains[channel];
        match kind {
            ProbeKind::Phase {
                invert,
                inverted_first,
            } if channel == invert && (which == 0) == inverted_first => -gain,
            _ => gain,
        }
    }

    /// How many bass-capable layout channels are actually sounding, for the coherent bass sweep's
    /// normalisation (at least one, so the divisor is never zero).
    fn active_bass_channels(&self, channels: usize) -> f64 {
        (0..channels.min(MAX_CHANNELS))
            .filter(|&channel| {
                self.playing_at[channel] > 0.0
                    && self.positions[channel].is_some_and(measure::is_bass_position)
            })
            .count()
            .max(1) as f64
    }

    /// One channel's sample of the measurement signal at `frame` frames into the sound, times
    /// the channel's gain and the stop fade. The identical bass sweep on several channels is
    /// divided by the number of active bass channels, so the coherent sum heard by the
    /// microphone stays at the generator's RMS rather than adding 3–9.5 dB.
    fn measure_sample(&self, channel: usize, frame: u64, stop: f64, bass_channels: f64) -> f64 {
        let gain = self.playing_at[channel];
        if gain == 0.0 || stop <= 0.0 {
            return 0.0;
        }
        let rate = self.rate;
        let position = self.positions[channel];
        let sample = match self.kind {
            ProbeKind::Measure(MeasureKind::Timing { channels }) => {
                let count = measure::plan_len(&channels).clamp(1, TIMING_GROUP);
                let burst = measure::timing_burst_frames(count, rate);
                if frame >= 2 * burst {
                    0.0
                } else {
                    position.map_or(0.0, |position| {
                        f64::from(measure::timing_sample_for_position(
                            position,
                            &channels,
                            frame % burst,
                            rate,
                        ))
                    })
                }
            }
            ProbeKind::Measure(MeasureKind::Bass) => position.map_or(0.0, |position| {
                f64::from(measure::bass_burst_sample(position, frame, rate)) / bass_channels
            }),
            _ => 0.0,
        };
        sample * gain * stop
    }

    /// One frame of a measurement request's shared state: changes `playing_at`, `music`,
    /// `elapsed`, `stop`, and advances the stage; returns the signal frame index and stop gain.
    fn advance_measure_frame(&mut self, channels: usize, planned: u32) -> (Option<u64>, f64) {
        let out_step = 1.0 / f64::from(self.frames.music_out);
        let back_step = 1.0 / f64::from(self.frames.music_back);
        let lead = self.frames.music_out + self.frames.silence;
        for channel in 0..channels {
            let (now, ceiling) = (self.playing_at[channel], f64::from(self.ceiling[channel]));
            if now != ceiling {
                let step = self.steps[channel];
                self.playing_at[channel] = if now > ceiling {
                    (now - step).max(ceiling)
                } else {
                    (now + step).min(ceiling)
                };
            }
        }
        let mut sound_frame: Option<u64> = None;
        let mut stop = 1.0_f64;
        match self.stage {
            Stage::Playing => {
                self.music = (self.music - out_step).max(0.0);
                if let Some(left) = &mut self.stopping {
                    *left = left.saturating_sub(1);
                    stop = f64::from(*left) / f64::from(self.frames.music_out);
                }
                if self.elapsed >= lead {
                    sound_frame = Some(u64::from(self.elapsed - lead));
                }
                self.elapsed += 1;
                // The music's fade is counted in whole frames; land it on exact silence at the
                // end rather than leaving a floating-point crumb that would leak into a measurement.
                if self.elapsed >= self.frames.music_out {
                    self.music = 0.0;
                }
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
        (sound_frame, stop)
    }

    /// The measurement signal's own path: the music faded around it, the signal per channel from
    /// [`crate::measure`], its stop fade of 20 ms, and the music's return (all in place in
    /// `buffer`, as [`Probe::process`]).
    fn process_measure(&mut self, buffer: &mut [f32], channels: usize) {
        let channels = channels.min(MAX_CHANNELS);
        let planned = self.planned();
        let bass_channels = self.active_bass_channels(channels);
        for frame in buffer.chunks_exact_mut(channels) {
            let (sound_frame, stop) = self.advance_measure_frame(channels, planned);
            for (channel, sample) in frame.iter_mut().enumerate() {
                let mut value = f64::from(*sample) * self.music;
                if let Some(frame_index) = sound_frame {
                    value += self.measure_sample(channel, frame_index, stop, bass_channels);
                }
                *sample = value as f32;
            }
        }
    }

    /// A measurement request split for the output lane: `music` is faded in place and keeps
    /// passing through the lane's calibrated stages, while `signal` receives only the raw
    /// measurement samples (zero outside the sound, zeroed here first). Non-measurement requests
    /// run through [`Self::process`] on `music` and leave `signal` zero.
    pub fn process_split(&mut self, music: &mut [f32], signal: &mut [f32], channels: usize) {
        signal.fill(0.0);
        if self.stage == Stage::Idle || channels == 0 {
            return;
        }
        if !self.kind.is_measure() {
            self.process(music, channels);
            return;
        }
        let channels = channels.min(MAX_CHANNELS);
        let frames = (music.len() / channels).min(signal.len() / channels);
        let planned = self.planned();
        let bass_channels = self.active_bass_channels(channels);
        for index in 0..frames {
            let base = index * channels;
            let (sound_frame, stop) = self.advance_measure_frame(channels, planned);
            for channel in 0..channels {
                let position = base + channel;
                music[position] = (f64::from(music[position]) * self.music) as f32;
                if let Some(frame_index) = sound_frame {
                    signal[position] =
                        self.measure_sample(channel, frame_index, stop, bass_channels) as f32;
                }
            }
        }
    }

    /// Run over one interleaved block in place, after the volume: the music faded around the
    /// probe, the probe added. Returns at once while idle.
    pub fn process(&mut self, buffer: &mut [f32], channels: usize) {
        if self.stage == Stage::Idle || channels == 0 {
            return;
        }
        if self.kind.is_measure() {
            self.process_measure(buffer, channels);
            return;
        }
        let channels = channels.min(MAX_CHANNELS);
        let planned = self.planned();
        let out_step = 1.0 / f64::from(self.frames.music_out);
        let back_step = 1.0 / f64::from(self.frames.music_back);
        for frame in buffer.chunks_exact_mut(channels) {
            let mut probe = None;
            for channel in 0..channels {
                let (now, ceiling) = (self.playing_at[channel], f64::from(self.ceiling[channel]));
                if now != ceiling {
                    let step = self.steps[channel];
                    self.playing_at[channel] = if now > ceiling {
                        (now - step).max(ceiling)
                    } else {
                        (now + step).min(ceiling)
                    };
                }
            }
            let outgoing = self.outgoing.as_mut().map(|outgoing| {
                outgoing.left = outgoing.left.saturating_sub(1);
                let fade = f64::from(outgoing.left) / f64::from(self.frames.music_out);
                (outgoing.noise.next() * outgoing.envelope * fade, *outgoing)
            });
            if self.outgoing.is_some_and(|outgoing| outgoing.left == 0) {
                self.outgoing = None;
            }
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
                    value += noise * self.channel_gain(self.kind, &self.playing_at, channel, which);
                }
                if let Some((noise, outgoing)) = &outgoing {
                    value += noise
                        * self.channel_gain(
                            outgoing.kind,
                            &outgoing.gains,
                            channel,
                            outgoing.which,
                        );
                }
                *sample = value as f32;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::measure::SWEEP_LEVEL_DBFS;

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
    fn a_request_plays_only_on_channels_that_are_there() {
        use Position as P;
        let stereo = [Some(P::FrontLeft), Some(P::FrontRight)];
        let rear = [Some(P::RearLeft), None];
        assert_eq!(
            ProbeKind::of(ProbeSound::Channel(1), &stereo),
            Some(ProbeKind::Channel(1))
        );
        assert_eq!(ProbeKind::of(ProbeSound::Channel(2), &stereo), None);
        assert_eq!(
            ProbeKind::of(ProbeSound::Front, &stereo),
            Some(ProbeKind::Front)
        );
        assert_eq!(ProbeKind::of(ProbeSound::Front, &rear), None);
        let phase = |invert| ProbeSound::Phase {
            invert,
            inverted_first: true,
        };
        assert!(ProbeKind::of(phase(0), &stereo).is_some());
        assert_eq!(ProbeKind::of(phase(5), &stereo), None);
        let timing = |channels| ProbeSound::Measure(MeasureKind::Timing { channels });
        let both = [Some(P::FrontLeft), Some(P::FrontRight), None];
        assert!(ProbeKind::of(timing(both), &stereo).is_some_and(ProbeKind::is_measure));
        assert_eq!(ProbeKind::of(timing([None; TIMING_GROUP]), &stereo), None);
        assert_eq!(ProbeKind::of(timing(both), &rear), None);
        let bass = ProbeSound::Measure(MeasureKind::Bass);
        assert!(ProbeKind::of(bass, &stereo).is_some());
        assert_eq!(ProbeKind::of(bass, &rear), None);
    }

    #[test]
    fn the_effect_s_gain_keeps_within_the_lane_s_limits_whatever_the_volume_claims() {
        for listening in [Listening::Headphones, Listening::Speakers] {
            let highest = listening.highest_cap_db();
            for step in 0..=u8::MAX {
                for volume in [
                    0.0,
                    -3.0,
                    -20.0,
                    -100.0,
                    f32::MIN,
                    40.0,
                    f32::NAN,
                    f32::NEG_INFINITY,
                ] {
                    let (gain, _) = effect_gain_db(listening, step, volume);
                    let cap = cap_db(listening, step);
                    assert!(gain <= highest, "{listening:?} {step} {volume}: {gain}");
                    assert!(gain <= cap.max(-28.0));
                    assert!(gain >= cap, "never quieter than the cap alone");
                    if volume.is_finite() {
                        assert!(gain + volume.min(0.0) <= cap + 1e-3, "what is heard");
                    }
                }
            }
        }
        // At full volume it is the cap; at −10 dB the headphones' first sound is heard as in a lane.
        assert_eq!(
            effect_gain_db(Listening::Headphones, 0, 0.0),
            (-46.0, false)
        );
        assert_eq!(
            effect_gain_db(Listening::Headphones, 0, -10.0),
            (-36.0, false)
        );
        // The bound reached: only the slider makes it louder.
        assert_eq!(
            effect_gain_db(Listening::Headphones, 0, -30.0),
            (-28.0, true)
        );
        assert_eq!(
            effect_gain_db(Listening::Speakers, 0, -30.0),
            (-28.0, false)
        );
        assert_eq!(effect_gain_db(Listening::Speakers, 200, -30.0), (0.0, true));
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

    fn peak(samples: impl Iterator<Item = f32>) -> f32 {
        samples.fold(0.0, |peak, sample| peak.max(sample.abs()))
    }

    #[test]
    fn a_sound_follows_the_volume_down_within_20_ms_and_never_above_its_arming() {
        let full = PEAK_DBFS as f32;
        let full = 10_f32.powf(full / 20.0);
        let mut probe = Probe::new(48_000.0);
        let gains = gains_at(-10.0, &[1.0, 1.0]);
        probe.arm(ProbeKind::Channel(0), &gains);
        // Past the lead and the rise: the sound at its level.
        let out = run(&mut probe, 14_400, 2, 480, 0.0);
        assert!(peak(out[2 * 13_440..].iter().step_by(2).copied()) > 0.3 * full * gains[0]);
        // The slider down by 20 dB: 20 ms later the sound is 20 dB down.
        probe.limit(&gains.map(|gain| gain / 10.0));
        let out = run(&mut probe, 4_800, 2, 480, 0.0);
        let after = peak(out[2 * 960..].iter().step_by(2).copied());
        assert!(after <= full * gains[0] / 10.0 + 1e-6, "{after}");
        assert!(after > 0.0);
        // Up again, and far above: no higher than it was armed at.
        probe.limit(&gains.map(|gain| gain * 10.0));
        let out = run(&mut probe, 4_800, 2, 480, 0.0);
        let back = peak(out.iter().step_by(2).copied());
        assert!(back <= full * gains[0] + 1e-6, "{back}");
        assert!(back > full * gains[0] / 10.0, "{back}");
    }

    #[test]
    fn a_sound_replaced_while_it_sounds_fades_out_in_20_ms_rather_than_stopping_dead() {
        let mut probe = Probe::new(48_000.0);
        let gains = gains_at(-10.0, &[1.0, 1.0]);
        probe.arm(ProbeKind::Channel(0), &gains);
        run(&mut probe, 24_000, 2, 480, 0.0);
        probe.arm(ProbeKind::Channel(1), &gains);
        let out = run(&mut probe, 2_400, 2, 64, 0.0);
        let left = |from: usize, to: usize| peak(out[2 * from..2 * to].iter().step_by(2).copied());
        assert!(
            out[0].abs() > 0.0,
            "the left sound goes on at the replacement"
        );
        assert!(
            left(0, 240) > 2.0 * left(720, 960),
            "and fades: {} then {}",
            left(0, 240),
            left(720, 960)
        );
        assert!(
            out[2 * 960..]
                .iter()
                .step_by(2)
                .all(|sample| *sample == 0.0),
            "silent after 20 ms"
        );
        // A request that replaces one in its silence has nothing to fade.
        let mut probe = Probe::new(48_000.0);
        probe.arm(ProbeKind::Channel(0), &gains);
        run(&mut probe, 960, 2, 480, 0.0);
        probe.arm(ProbeKind::Channel(1), &gains);
        let out = run(&mut probe, 960, 2, 64, 0.0);
        assert!(out.iter().all(|sample| *sample == 0.0));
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

    #[test]
    fn a_measurement_signal_ends_by_itself_within_ten_seconds_and_stops_in_twenty_milliseconds() {
        let mut probe = Probe::new(48_000.0);
        probe.set_positions(&[Some(Position::FrontLeft), Some(Position::FrontRight)]);
        let kind = ProbeKind::Measure(MeasureKind::Timing {
            channels: [Some(Position::FrontLeft), Some(Position::FrontRight), None],
        });
        assert!(kind.is_measure());
        probe.arm(kind, &gains_at(-32.0, &[1.0, 1.0]));
        let mut frames = 0;
        let mut block = vec![0.0_f32; 2 * 512];
        let mut peak = 0.0_f32;
        while probe.is_playing() {
            probe.process(&mut block, 2);
            peak = block
                .iter()
                .fold(peak, |peak, &sample| peak.max(sample.abs()));
            frames += 512;
            assert!(frames as f64 <= MEASURE_LONGEST.as_secs_f64() * 48_000.0 + 512.0);
        }
        assert!(
            peak <= 10_f32.powf(-32.0 / 20.0) * 0.6,
            "under the cap: {peak}"
        );
        assert!(!probe.is_playing());
        run(&mut probe, 48_000 / 2, 2, 512, 0.0);
        assert!(probe.is_idle(), "the music returns and the probe rests");
        // A stop fades the measurement signal out in 20 ms (silent from 961 frames on).
        probe.arm(kind, &gains_at(-32.0, &[1.0, 1.0]));
        run(&mut probe, 48_000, 2, 256, 0.0);
        assert!(probe.is_playing());
        probe.stop();
        let out = run(&mut probe, 1200, 2, 64, 0.0);
        assert!(out[2 * 961..].iter().all(|sample| *sample == 0.0));
        // The bass sweep plays on FL and FR and is the same length, 4.9 s plus lead.
        let bass = ProbeKind::Measure(MeasureKind::Bass);
        assert!(bass.is_measure());
        let mut probe = Probe::new(48_000.0);
        probe.set_positions(&[Some(Position::FrontLeft), Some(Position::RearLeft)]);
        probe.arm(bass, &gains_at(-32.0, &[1.0, 1.0]));
        run(&mut probe, 48_000, 2, 480, 0.0);
        let out = run(&mut probe, 48_000 * 6, 2, 480, 0.0);
        assert!(out.chunks(2).any(|frame| frame[0].abs() > 1e-4));
        assert!(out.chunks(2).all(|frame| frame[1].abs() == 0.0));
        assert!(probe.is_idle());
    }

    #[test]
    fn measurement_gains_are_equal_and_ignore_the_channel_ratios_and_balance() {
        let sliders = [1.0, 0.25, 0.5, 1.0];
        let gains = measure_channel_gains(&sliders, -18.0, false);
        let expected = 10.0_f32.powf(-18.0 / 20.0);
        for &gain in &gains[..4] {
            assert!((gain - expected).abs() < 1e-6, "{gain} vs {expected}");
        }
        assert_eq!(measure_channel_gains(&sliders, -18.0, true), [0.0; 8]);
        assert_eq!(measure_channel_gains(&[0.0, 0.0], 0.0, false), [0.0; 8]);
        // Even with very unequal channel sliders the gains stay equal to one another (the
        // measurement is relative, so common level cancels); the cap bounds the common level.
        let uneven = measure_channel_gains(&[0.01, 0.5], -18.0, false);
        assert!((uneven[0] - uneven[1]).abs() < 1e-7);
        assert!((uneven[0] - expected).abs() < 1e-6);
        let quiet = measure_channel_gains(&[0.01, 0.5], 0.0, false);
        assert!((quiet[0] - quiet[1]).abs() < 1e-7);
    }

    #[test]
    fn the_coherent_bass_sweep_is_scaled_by_active_bass_channels_and_stays_at_its_rms() {
        // Three bass-capable channels (FL, FR, LFE) plus a non-bass FC: the sum on FL+FR+LFE
        // has the same RMS as the single-channel generator (not +9.5 dB), and FC is silent.
        let rate = 48_000.0;
        let mut probe = Probe::new(rate);
        probe.set_positions(&[
            Some(Position::FrontLeft),
            Some(Position::FrontRight),
            Some(Position::Lfe),
            Some(Position::FrontCentre),
        ]);
        let gains = measure_channel_gains(&[1.0, 1.0, 1.0, 1.0], 0.0, false);
        probe.arm(ProbeKind::Measure(MeasureKind::Bass), &gains);
        let frames = (rate * 5.2) as usize;
        let mut sum_rms = 0.0_f64;
        let mut count = 0usize;
        let mut block = vec![0.0_f32; 4 * 480];
        let mut total = 0usize;
        let lead = (MUSIC_OUT_SECONDS + SILENCE_SECONDS) * rate;
        let sweep_start = lead + 0.6 * rate;
        let sweep_end = sweep_start + 3.9 * rate;
        while total < frames {
            probe.process(&mut block, 4);
            for (index, frame) in block.as_chunks::<4>().0.iter().enumerate() {
                let at = (total + index) as f64;
                if at >= sweep_start && at < sweep_end {
                    let mixed = f64::from(frame[0]) + f64::from(frame[1]) + f64::from(frame[2]);
                    assert_eq!(frame[3], 0.0, "FC is not a bass channel");
                    sum_rms += mixed * mixed;
                    count += 1;
                }
            }
            total += 480;
        }
        let rms_db = 10.0 * (sum_rms / count as f64).log10();
        assert!(
            (rms_db - SWEEP_LEVEL_DBFS).abs() < 0.5,
            "summed bass RMS {rms_db} dBFS vs {SWEEP_LEVEL_DBFS}"
        );
    }

    #[test]
    fn every_measurement_step_cap_mute_and_block_size_obeys_the_safety_limits() {
        // Measured signals use the same caps as the channel check: -46 dBFS..-28 dBFS for
        // headphones, -32..0 dBFS for speakers (the last step is 0 dB), in every block size,
        // and never above the lane volume; a muted lane plays nothing.
        let rate = 48_000.0;
        let peak = 10_f32.powf(PEAK_DBFS as f32 / 20.0);
        let timing = ProbeKind::Measure(MeasureKind::Timing {
            channels: [Some(Position::FrontLeft), Some(Position::FrontRight), None],
        });
        let bass = ProbeKind::Measure(MeasureKind::Bass);
        let positions = [
            Some(Position::FrontLeft),
            Some(Position::FrontRight),
            Some(Position::Lfe),
        ];
        for listening in [Listening::Headphones, Listening::Speakers] {
            for step in 0..=listening.last_step() {
                let cap = cap_db(listening, step);
                let cap_gain = 10_f32.powf(cap / 20.0);
                for slider in [0.3_f32, 1.0_f32] {
                    let sliders = [slider; 8];
                    let gains = measure_channel_gains(&sliders, cap, false);
                    for &gain in &gains[..3] {
                        assert!(gain <= cap_gain + 1e-7, "{listening:?} {step} {slider}");
                        assert!(gain <= slider + 1e-7, "{listening:?} {step} {slider}");
                    }
                    // One representative block size per step, both kinds on alternating caps,
                    // plus the 0 dB speaker cap explicitly.
                    if !(step == listening.last_step() || step == 0) {
                        continue;
                    }
                    let block = match step % 3 {
                        0 => 17,
                        1 => 480,
                        _ => 4096,
                    };
                    for kind in [timing, bass] {
                        let mut probe = Probe::new(rate);
                        probe.set_positions(&positions);
                        probe.arm(kind, &gains);
                        let frames = (MEASURE_LONGEST.as_secs_f64() * rate) as usize + 1;
                        let mut out = vec![0.0_f32; frames * 3];
                        for chunk in out.chunks_mut(block * 3) {
                            probe.process(chunk, 3);
                        }
                        for (frame_index, frame) in out.as_chunks::<3>().0.iter().enumerate() {
                            for (channel, &value) in frame.iter().enumerate() {
                                assert!(
                                    value.abs() <= peak * gains[channel] + 1e-5,
                                    "{listening:?} {cap} {slider} {block} {kind:?} frame {frame_index} ch {channel}: {value}"
                                );
                                assert!(
                                    value.is_finite(),
                                    "{listening:?} {cap} {kind:?} non-finite"
                                );
                            }
                        }
                        assert!(probe.is_idle(), "the measurement ended by itself");
                    }
                }
            }
        }
        // Muted or zero volume: no gain, hence no sound at all.
        assert_eq!(measure_channel_gains(&[1.0; 8], 0.0, true), [0.0; 8]);
        assert_eq!(measure_channel_gains(&[0.0; 8], 0.0, false), [0.0; 8]);
        // Zero dBFS cap is a legal speaker step: the loudest signal still stays under the peak
        // ceiling (-3 dBFS), not at full scale.
        let mut probe = Probe::new(rate);
        probe.set_positions(&positions);
        probe.arm(
            ProbeKind::Measure(MeasureKind::Bass),
            &measure_channel_gains(&[1.0; 8], 0.0, false),
        );
        let mut out = vec![0.0_f32; 3 * 5 * 48_000];
        for chunk in out.chunks_mut(3 * 480) {
            probe.process(chunk, 3);
        }
        let loudest = out
            .iter()
            .fold(0.0_f32, |peak, value| peak.max(value.abs()));
        assert!(loudest <= 1.0 / 3.0 + 1e-5, "{loudest}");
    }

    #[test]
    fn split_measurement_keeps_music_for_calibration_and_returns_the_raw_signal_separately() {
        let mut probe = Probe::new(48_000.0);
        probe.set_positions(&[Some(Position::FrontLeft), Some(Position::FrontRight)]);
        let gains = measure_channel_gains(&[0.5; 8], -20.0, false);
        probe.arm(
            ProbeKind::Measure(MeasureKind::Timing {
                channels: [Some(Position::FrontLeft), Some(Position::FrontRight), None],
            }),
            &gains,
        );
        let mut music = vec![0.4_f32; 2 * 480];
        let mut signal = vec![9.0_f32; 2 * 480];
        probe.process_split(&mut music, &mut signal, 2);
        // During the 20 ms music fade the music is attenuated, the raw signal is still zero
        // (the burst starts after the 60 ms lead), and `signal` was zeroed first.
        assert!(music[1] < 0.4 && music[1] > 0.0, "{}", music[1]);
        assert!(signal.iter().all(|&value| value == 0.0));
        // Finish the remaining 10 ms of the music's fade; the next blocks are past the burst's
        // 60 ms lead, where the raw signal is at its equal gain on both channels while the music
        // stays at exact zero.
        music.fill(0.4);
        probe.process_split(&mut music, &mut signal, 2);
        let mut seen = false;
        for step in 0..120 {
            music.fill(0.4);
            probe.process_split(&mut music, &mut signal, 2);
            assert!(
                music.iter().all(|&value| value == 0.0),
                "step {step}: stage={:?} music={} first={:?}",
                probe.stage,
                probe.music,
                &music[..4]
            );
            assert!(signal.iter().all(|&value| value.abs() <= 0.25));
            seen |= signal.iter().any(|&value| value.abs() > 0.01);
        }
        assert!(seen);
    }
}
