//! CrossFX's acoustic echo canceller, for the microphone lane on Windows.
//!
//! On Linux the microphone lane gets its echo cancelled by PipeWire's `echo-cancel` module
//! (`crossfx-audio/src/aec.rs`), which runs WebRTC's AEC3 with the speakers' monitor as the far
//! end. Windows has no such module, so this crate runs the same algorithm in process: WebRTC AEC3
//! through [`sonora`], a pure-Rust port of WebRTC's audio processing (BSD-3-Clause). Only the echo
//! canceller is switched on; WebRTC's noise suppressor, gain controllers and pre-amplifier stay
//! off, because CrossFX's own voice chain (denoise, gate, compressor, ...) follows the canceller
//! and does that work. AEC3's own high-pass filter (about 80 Hz, which AEC3 needs) stays on.
//!
//! ```text
//! microphone ─► EchoCanceller::process_capture ─► voice chain ─► cable
//!                         ▲
//! far end (loopback of the device the user hears) ─► EchoCanceller::analyze_render
//! ```
//!
//! # Chunks and latency
//!
//! AEC3 works on 10 ms frames. The lane hands this crate whatever the devices deliver, so both
//! sides go through an internal framer and accept a chunk of any length, empty included:
//!
//! * [`EchoCanceller::process_capture`] works in place and returns exactly as many samples as it
//!   was given, delayed by [`EchoCanceller::latency_frames`] whatever the chunk sizes are: one
//!   10 ms frame of the framer (`sample_rate / 100`) plus AEC3's own algorithmic delay (its
//!   64-sample blocks, its band-splitting filters and, at a rate other than 16, 32 or 48 kHz, its
//!   resampler), which the constructor locates with an impulse: 430 frames at 48 kHz, 427 at
//!   44.1 kHz, so 910 and 868 in all. A test holds that to the lag at which the output correlates
//!   with the input. The lane adds it to the latency it reports. The first 10 ms out, after
//!   construction and after [`EchoCanceller::reset`], are silence.
//! * [`EchoCanceller::analyze_render`] only reads. A partial frame waits in the framer until the
//!   next call completes it, so the far end reaches AEC3 up to one frame late; that is part of the
//!   delay AEC3 measures between the far end and its echo (see
//!   [`EchoCanceller::set_stream_delay_ms`]).
//!
//! # Threads and real time
//!
//! An [`EchoCanceller`] is `Send` and is meant to live on one thread: the microphone lane's stream
//! thread, which calls [`analyze_render`](EchoCanceller::analyze_render) with the far end it has
//! (after bringing it onto the microphone's clock) and then
//! [`process_capture`](EchoCanceller::process_capture) with the microphone's chunk. After
//! [`EchoCanceller::new`], `analyze_render`, `process_capture`, `set_stream_delay_ms` and
//! [`stats`](EchoCanceller::stats) allocate nothing, take no lock and make no system call
//! (`tests/no_allocation.rs` holds them to it with a counting allocator, through a delay jump and
//! an echo-path change). [`EchoCanceller::new`] and [`EchoCanceller::reset`] allocate (AEC3's
//! state is a few hundred kilobytes) and belong where the lane already allocates: when a stream is
//! opened or reopened. A 10 ms frame costs about 50 µs at 48 kHz for a mono microphone and 105 to 125
//! µs for a two-channel one, on a desktop x86-64 in release (a real-time factor of 0.005 to
//! 0.015, 44.1 kHz the dearest);
//! `tests/measurements.rs` measures it.
//!
//! While a call runs, AEC3 sets flush-to-zero and denormals-are-zero on the calling thread (as
//! upstream WebRTC does) and restores the thread's previous setting before it returns.
//!
//! # Bad samples and full scale
//!
//! * **A NaN or an infinity, on either side, is taken as silence** (a zero) before it reaches
//!   AEC3, and counted in [`AecStats::non_finite_samples`]. One would otherwise poison AEC3's
//!   filter, and every sample out would be NaN until a [`reset`](EchoCanceller::reset). Should
//!   AEC3 ever put one out all the same, it is passed on as a zero and counted too.
//! * **AEC3 clips at full scale**: it converts to 16-bit scale on the way in, clamping to ±1.0,
//!   so a microphone sample above 0 dBFS comes out at ±1.0. Anything that may raise the level
//!   above full scale (the lane's volume boost, a gain) belongs after the canceller, and the voice
//!   chain's limiter after that.
//!
//! # Tuning
//!
//! AEC3's defaults, with two choices that `tests/measurements.rs` backs:
//!
//! * **The HMM transparent mode** rather than the legacy one. Until AEC3 has seen a few seconds
//!   of far end, the legacy mode suppresses the microphone whenever the far end sounds, by 15 to
//!   40 dB, as if the echo were as loud as the far end; with a headset, where there is little or
//!   no echo, that lasted about twelve seconds of a call, during which the other side heard the
//!   user cut off whenever they spoke at once. The HMM mode keeps the user within about a decibel
//!   of a talking far end there, and removes the same echo where there is one. Music, which does
//!   not pause, is another matter: after its first block the HMM mode still needs about 2 s of it,
//!   and a voice over it went missing for 0.5 to 1 s live. Two changes to the vendored AEC3 are
//!   against that: a bound on the echo by what the microphone hears (`echo_path_bound.rs`), and,
//!   where the caller knows the user wears headphones ([`AecConfig::headphones`]), a start in the
//!   transparent state.
//! * **The full band at 48 kHz** inside rather than 32 kHz: no extra resampling (it is cheaper)
//!   and no 16 kHz low-pass on the voice.
//!
//! **Open the microphone at 48 kHz** (the lane asks Windows to convert, as it does today), and the
//! far end too where the device allows: AEC3 then resamples nothing. The targets of
//! `tests/measurements.rs` hold at 44.1 kHz as well, on either side (a far end left at 44.1 kHz
//! by a device that refuses the conversion, [`AecConfig::render_sample_rate`], or a 44.1 kHz
//! microphone): both settle within 1.25 s, but on the room path one 250 ms window at 1 s still lets
//! the echo through only 12 dB down, which at 48 kHz none does, and a frame costs about 40 % more.
//!
//! # Channels
//!
//! * **Far end: downmixed to mono.** What leaks into a headset microphone is the sum of both
//!   earcups, and a call's far end is mono anyway. AEC3's stereo render path gained 0.9 dB of ERLE
//!   on independent left and right content, for a fifth more time per frame; and it rebuilds its
//!   block processor, an allocation on the stream thread, when it detects stereo content.
//! * **Microphone: each channel cancelled by an AEC3 of its own, up to
//!   [`MAX_PER_CHANNEL_CAPTURE`] channels**, so that a two-channel device whose second channel is
//!   silent or different keeps its level and its layout (the voice chain's own denoiser chooses
//!   its downmix later). A downmix would take 6 dB off a microphone that has only its left
//!   channel; one AEC3 with two capture channels, which shares one suppression gain between them,
//!   took 4 dB off it in double talk (instead of about 1). A device with more channels, a
//!   microphone array, is downmixed by averaging to one cancelled channel that is copied to every
//!   output channel, which bounds the cost.
//!
//! # The far end's clock and delay
//!
//! AEC3 follows a delay that wanders a little, but not two clocks. In `tests/measurements.rs`
//! (`clock_drift`) the far end runs free against the microphone, fast or slow, and delivers that
//! much more or less to the canceller and into the echo alike: the echo stayed out through two
//! minutes of double talk at ±20 and ±50 ppm, and came back after about a minute at 100 ppm and
//! after about 45 s at 300 ppm, AEC3's alignment staying where it had found the echo while the
//! echo's delay crept away from it (by about 6 and 13.5 ms when the echo came back; 9 and 18 ms
//! at the end of the 90 s and 60 s runs). Within those runs the two sides' frame counts differ by
//! one 10 ms frame at most, so AEC3's own re-alignment when its far-end buffer creeps by many
//! frames (which free-running devices reach after minutes) is not what was measured. The lane
//! must bring the far end onto the microphone's clock (the ring's resampler) so that the frame
//! counts stay equal, the drift left over is 20 ppm or less and the delay between the two stays
//! within a few milliseconds.
//!
//! AEC3 finds the delay itself, up to about 500 ms, whenever the far end sounds alone for a moment.
//! If both sides talk at once from the start, it may not find a delay over its filter's 50 ms or
//! so, and leave the echo in; a hint ([`EchoCanceller::set_stream_delay_ms`]) within about 30 ms
//! early to 10 ms late of the true delay avoids that, and [`EchoCanceller::reset`] reuses the delay
//! AEC3 had found, once its filter had found the echo ([`EchoCanceller::delay_hint_ms`]).

#![forbid(unsafe_code)]
#![deny(missing_docs)]

extern crate self as crossfx_aec;

pub mod lane;

use std::fmt;

use sonora::config::{
    EchoCanceller as EchoCancellerConfig, MaxProcessingRate, Pipeline, TransparentModeType,
};
use sonora::{AudioProcessing, Config, StreamConfig};

/// The most channels a stream may have on either side.
pub const MAX_CHANNELS: usize = 8;

/// The most microphone channels cancelled one by one; a microphone with more is downmixed.
pub const MAX_PER_CHANNEL_CAPTURE: usize = 2;

/// The lowest sample rate AEC3 takes, in Hz.
pub const MIN_SAMPLE_RATE: u32 = 8_000;

/// The highest sample rate this crate takes, in Hz (AEC3 resamples to 48 kHz inside).
pub const MAX_SAMPLE_RATE: u32 = 384_000;

/// AEC3's own ERLE estimate, in dB, at and above which [`AecStats::converged`] says so.
///
/// The estimate is that of the linear filter alone, before AEC3's suppressor, and it is slow: it
/// gets there some seconds after the echo is gone from the output, which the suppressor sees to
/// first. In `tests/measurements.rs` it ends at 10 to 38 dB once the filter has found the echo
/// (9.9 dB on the room path at -40 dB coupling), at about 0 dB without echo, and it sinks under
/// residual clock drift while the output stays clean: with double talk and the far end ±20 or
/// ±50 ppm off the microphone's clock it ended two minutes at 5 to 7 dB, still falling (at -50
/// ppm `converged` was `false`), while the echo stayed at least 20 dB down (`clock_drift`). It
/// also dips at times without drift (0.9 dB at one instant of `a_reset_keeps_the_delay_it_had_found`).
/// So `converged` can turn `false` in a long call with no echo to hear: it is an indicator for
/// the status, not a gate, and [`AecStats::echo_found`] is its latched form, as slow as it.
pub const CONVERGED_ERLE_DB: f32 = 6.0;

/// How long the far end may stay away, in milliseconds of microphone time, before
/// [`AecStats::render_stalled`] says so. Longer than a loopback period plus a scheduling hiccup,
/// far shorter than anything a user would notice.
pub const RENDER_STALL_MS: u32 = 200;

/// What the canceller adds to the delay AEC3 had found ([`AecStats::delay_ms`] while
/// [`AecStats::converged`]) to make the hint a [`EchoCanceller::reset`] starts the new instance
/// with ([`EchoCanceller::delay_hint_ms`]). AEC3 starts its alignment 16 ms ahead of a hint, so
/// the new instance starts 8 ms ahead of the delay found. Measured with heavy double talk after a
/// reset, a hint of the delay found plus 16 ms early to 28 ms late found the echo and one 40 ms
/// late did not; the offset sits in the middle (`tests/measurements.rs`).
pub const LEARNED_HINT_OFFSET_MS: u32 = 8;

/// The longest delay hint AEC3 takes, in milliseconds; a longer one is clamped to it.
pub const MAX_DELAY_HINT_MS: u32 = 500;

/// The formats of the two streams.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AecConfig {
    /// The microphone's sample rate, in Hz.
    pub sample_rate: u32,
    /// The microphone's channels, interleaved in [`EchoCanceller::process_capture`].
    pub capture_channels: usize,
    /// The far end's sample rate, in Hz. The lane brings the far end onto the microphone's clock,
    /// so this is normally [`sample_rate`](Self::sample_rate); a different nominal rate is
    /// resampled inside AEC3, which cannot follow a drift between the two clocks.
    pub render_sample_rate: u32,
    /// The far end's channels, interleaved in [`EchoCanceller::analyze_render`].
    pub render_channels: usize,
    /// The user hears the far end in headphones: AEC3 starts by counting on no echo (the crate's
    /// documentation, "Tuning"). An echo that comes all the same is let through until AEC3 has
    /// found it, so this is not for speakers.
    pub headphones: bool,
}

impl AecConfig {
    /// Both streams at `sample_rate`.
    pub fn new(sample_rate: u32, capture_channels: usize, render_channels: usize) -> Self {
        Self {
            sample_rate,
            capture_channels,
            render_sample_rate: sample_rate,
            render_channels,
            headphones: false,
        }
    }
}

/// Why an [`EchoCanceller`] could not be built.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AecError {
    /// A rate outside [`MIN_SAMPLE_RATE`]..=[`MAX_SAMPLE_RATE`], or one that is not a whole
    /// number of samples per 10 ms (11 025 and 22 050 Hz are not): AEC3's frames are 10 ms.
    #[error("the echo canceller does not take a sample rate of {0} Hz")]
    SampleRate(u32),
    /// No channels, or more than [`MAX_CHANNELS`].
    #[error("the echo canceller does not take {0} channels")]
    Channels(usize),
}

/// Twice the measured allocation footprint of a freshly constructed [`EchoCanceller`] (the
/// headroom probe of [`probe_headroom`]).
pub const ECHO_HEADROOM_BYTES: usize = 4 * 1024 * 1024;

/// Reserve twice the measured footprint of a new [`EchoCanceller`] with `try_reserve_exact` and
/// free it: the capture APO calls this before [`EchoCanceller::new`] at its first lock, and
/// accepts the lock as pass-through with `out_of_memory` when the probe fails (design rev 4
/// §6.4). Residual (named in the design): the constructor itself still allocates infallibly
/// through `sonora`; a failure between the probe and its completion would abort `audiodg.exe`.
///
/// # Errors
/// The probe allocation failed.
#[allow(clippy::result_unit_err)]
pub fn probe_headroom() -> Result<(), ()> {
    let mut probe: Vec<u8> = Vec::new();
    probe
        .try_reserve_exact(ECHO_HEADROOM_BYTES)
        .map_err(|_| ())?;
    drop(probe);
    Ok(())
}

/// What the canceller reports, for the status and the user interface.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AecStats {
    /// AEC3's estimate of the echo return loss enhancement of its linear filter, in dB: how far
    /// the filter brings the echo down, before the suppressor that follows it. `None` before the
    /// first frame.
    pub erle_db: Option<f32>,
    /// AEC3's estimate of the echo return loss, in dB: how much weaker the echo is than the far
    /// end. `None` before the first frame.
    pub erl_db: Option<f32>,
    /// The echo delay AEC3 aligns the far end to, in milliseconds (in steps of 4 ms). `None`
    /// before the first frame.
    pub delay_ms: Option<u32>,
    /// Whether the linear filter has the echo now: [`erle_db`](Self::erle_db) at
    /// [`CONVERGED_ERLE_DB`] or more. Without far end or without echo it stays `false`, and the
    /// canceller then passes the microphone through. Slow, and it can turn `false` again under
    /// residual clock drift while the output stays clean (see [`CONVERGED_ERLE_DB`]): for the
    /// status, not a gate.
    pub converged: bool,
    /// Whether [`converged`](Self::converged) has been `true` at any time since construction or
    /// [`EchoCanceller::reset`]. Latched.
    ///
    /// `true` means the linear filter had the echo at some moment. `false` says nothing about
    /// the output: it follows the slow linear-filter estimate, which lags the echo's removal by
    /// seconds and under residual clock drift may never cross [`CONVERGED_ERLE_DB`]. Measured on
    /// a 120 ms crosstalk path at -25 dB with double talk from 6 s, the output's ERLE per 15 s:
    /// with both clocks equal, 32 to 36 dB from the first 15 s on, and `echo_found` turned on
    /// after 5 s; with the far end 20 ppm off (inside what the lane must hold), the same 32 to
    /// 36 dB, and `echo_found` after 17 s; at 100 ppm, 32 to 35 dB for the first 60 s, until the
    /// drift brought the echo back (16 and 6 dB in the last two windows), and `echo_found` never
    /// in the 90 s (it stays `false` at 100 and 300 ppm in `clock_drift` too).
    /// [`erle_db`](Self::erle_db) is the same estimate (7 to 9 dB from 20 s on at 20 ppm): its
    /// trend helps, its level is not the output's. What the output holds is the microphone's
    /// level into and out of [`EchoCanceller::process_capture`] while the far end plays, or what
    /// a listener hears. Gate nothing on this field.
    pub echo_found: bool,
    /// Whether no far-end frame has arrived for [`RENDER_STALL_MS`] of microphone time: the
    /// loopback stopped delivering (a device lost, a stream stopped). Silence that does arrive is
    /// not a stall.
    pub render_stalled: bool,
    /// Microphone frames of 10 ms processed since construction or [`EchoCanceller::reset`].
    pub capture_frames: u64,
    /// Far-end frames of 10 ms analysed since construction or [`EchoCanceller::reset`].
    pub render_frames: u64,
    /// Samples, on either side, that were NaN or infinite and went to AEC3 as silence, since
    /// construction or [`EchoCanceller::reset`]; plus any such sample AEC3 put out, which is passed
    /// on as silence (none is expected).
    pub non_finite_samples: u64,
}

/// A 10 ms framer over interleaved samples, with the frame kept as one plane per channel.
struct Framer {
    channels: usize,
    /// Frames per 10 ms frame.
    len: usize,
    /// How much of the current frame is filled.
    fill: usize,
    /// `channels` planes of `len` samples: the frame being filled.
    input: Vec<f32>,
    /// `channels` planes of `len` samples: the last frame processed (capture only).
    output: Vec<f32>,
}

impl Framer {
    fn new(sample_rate: u32, channels: usize, with_output: bool) -> Self {
        let len = (sample_rate / 100) as usize;
        Self {
            channels,
            len,
            fill: 0,
            input: vec![0.0; channels * len],
            output: if with_output {
                vec![0.0; channels * len]
            } else {
                Vec::new()
            },
        }
    }

    fn clear(&mut self) {
        self.fill = 0;
        self.input.fill(0.0);
        self.output.fill(0.0);
    }
}

/// The planes of `buffer` (`len` samples each) as the slices AEC3 takes, without allocating.
fn planes(buffer: &[f32], len: usize) -> [&[f32]; MAX_CHANNELS] {
    let mut out: [&[f32]; MAX_CHANNELS] = [&[]; MAX_CHANNELS];
    for (slot, plane) in out.iter_mut().zip(buffer.chunks_exact(len)) {
        *slot = plane;
    }
    out
}

/// The planes of `buffer` (`len` samples each), mutably.
fn planes_mut(buffer: &mut [f32], len: usize) -> [&mut [f32]; MAX_CHANNELS] {
    let mut out: [&mut [f32]; MAX_CHANNELS] = Default::default();
    for (slot, plane) in out.iter_mut().zip(buffer.chunks_exact_mut(len)) {
        *slot = plane;
    }
    out
}

/// WebRTC AEC3 between a microphone and the far end the user hears.
///
/// See the crate's documentation for the framing, the latency, the threading and the channel
/// policy.
pub struct EchoCanceller {
    config: AecConfig,
    /// One AEC3 per cancelled microphone channel, each with a mono capture and the whole far end:
    /// one per channel up to [`MAX_PER_CHANNEL_CAPTURE`], else one on the downmix.
    apms: Vec<AudioProcessing>,
    capture: Framer,
    render: Framer,
    /// Where AEC3 writes the far end back (it is not used: the far end is only analysed).
    render_scratch: Vec<f32>,
    /// Whether the microphone is downmixed to one cancelled channel.
    capture_mono: bool,
    /// The downmix plane when [`capture_mono`](Self::capture_mono).
    mono_in: Vec<f32>,
    mono_out: Vec<f32>,
    /// The hint the current instance started from and the next one starts from, unless AEC3
    /// finds a delay first: the last [`EchoCanceller::set_stream_delay_ms`], or a delay learned
    /// before the last reset.
    delay_hint_ms: Option<u32>,
    /// The delay AEC3 aligned to the last time it was converged, plus
    /// [`LEARNED_HINT_OFFSET_MS`]: the next instance's hint.
    learned_hint_ms: Option<u32>,
    /// AEC3's own delay from capture in to capture out, in microphone frames.
    aec3_delay: usize,
    stats: AecStats,
    /// Microphone frames processed since the last far-end frame.
    frames_since_render: u64,
}

impl fmt::Debug for EchoCanceller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EchoCanceller")
            .field("config", &self.config)
            .field("instances", &self.apms.len())
            .field("delay_hint_ms", &self.delay_hint_ms)
            .field("learned_hint_ms", &self.learned_hint_ms)
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

/// Whether [`EchoCanceller::new`] takes a stream at `rate` (see [`AecError::SampleRate`]): for a
/// caller that must know before it builds one.
#[must_use]
pub const fn takes_rate(rate: u32) -> bool {
    rate >= MIN_SAMPLE_RATE && rate <= MAX_SAMPLE_RATE && rate.is_multiple_of(100)
}

fn check_rate(rate: u32) -> Result<(), AecError> {
    if takes_rate(rate) {
        Ok(())
    } else {
        Err(AecError::SampleRate(rate))
    }
}

fn check_channels(channels: usize) -> Result<(), AecError> {
    if (1..=MAX_CHANNELS).contains(&channels) {
        Ok(())
    } else {
        Err(AecError::Channels(channels))
    }
}

impl EchoCanceller {
    /// A canceller for these formats. Allocates; see the crate's documentation.
    pub fn new(config: AecConfig) -> Result<Self, AecError> {
        Self::built(config, config.capture_channels > MAX_PER_CHANNEL_CAPTURE)
    }

    /// A canceller for these formats whose microphone channels all carry the same signal — a
    /// mono microphone the system opened as a pair — cancelled once, on their average, and copied
    /// to every channel: one AEC3 instead of one per channel, the same output (the average of
    /// equal samples is each of them) at half the cost on a pair. Allocates, as [`Self::new`].
    pub fn with_identical_capture_channels(config: AecConfig) -> Result<Self, AecError> {
        Self::built(config, config.capture_channels > 1)
    }

    fn built(config: AecConfig, capture_mono: bool) -> Result<Self, AecError> {
        check_rate(config.sample_rate)?;
        check_rate(config.render_sample_rate)?;
        check_channels(config.capture_channels)?;
        check_channels(config.render_channels)?;
        let capture = Framer::new(config.sample_rate, config.capture_channels, true);
        let render = Framer::new(config.render_sample_rate, config.render_channels, false);
        let mono_len = if capture_mono { capture.len } else { 0 };
        let mut canceller = Self {
            config,
            apms: instances(&config, capture_mono),
            render_scratch: vec![0.0; render.input.len()],
            capture,
            render,
            capture_mono,
            mono_in: vec![0.0; mono_len],
            mono_out: vec![0.0; mono_len],
            delay_hint_ms: None,
            learned_hint_ms: None,
            aec3_delay: algorithmic_delay(&config),
            stats: AecStats::default(),
            frames_since_render: 0,
        };
        canceller.refresh_stats();
        Ok(canceller)
    }

    /// The formats it was built for.
    pub fn config(&self) -> AecConfig {
        self.config
    }

    /// How many AEC3 instances cancel the microphone: one per channel up to
    /// [`MAX_PER_CHANNEL_CAPTURE`], else one on the downmix (see the crate's documentation, and
    /// [`Self::with_identical_capture_channels`]).
    pub fn cancelled_channels(&self) -> usize {
        self.apms.len()
    }

    /// How many microphone frames (samples per channel) [`process_capture`](Self::process_capture)
    /// delays its output by: one 10 ms frame (`sample_rate / 100`) plus AEC3's algorithmic delay
    /// (see the crate's documentation).
    pub fn latency_frames(&self) -> usize {
        self.capture.len + self.aec3_delay
    }

    /// Tells AEC3 roughly how long a far-end sample takes from
    /// [`analyze_render`](Self::analyze_render) to its echo's arrival in
    /// [`process_capture`](Self::process_capture), in milliseconds (clamped to 0..=500): the far
    /// end's buffering before this crate plus the output device's latency plus the microphone's.
    ///
    /// AEC3 measures the delay itself and the hint only places its first alignment, when the
    /// canceller starts (call this before the first frame) and after a [`reset`](Self::reset).
    /// It matters when both sides talk at once from the start: then a hint within about 30 ms
    /// early to 10 ms late of the true delay finds the echo and none may not; when the far end
    /// sounds alone for a moment, a wrong hint costs nothing. So it errs early.
    ///
    /// The newest word wins: this hint replaces a delay the canceller had learned (see
    /// [`delay_hint_ms`](Self::delay_hint_ms)) until AEC3 finds the echo again. Allocates nothing.
    pub fn set_stream_delay_ms(&mut self, delay_ms: u32) {
        let clamped = delay_ms.min(MAX_DELAY_HINT_MS);
        self.delay_hint_ms = Some(clamped);
        self.learned_hint_ms = None;
        for apm in &mut self.apms {
            // Clamped above, so AEC3 has nothing to clamp and nothing to report.
            let _ = apm.set_stream_delay_ms(clamped as i32);
        }
    }

    /// The hint, in milliseconds, that a [`reset`](Self::reset) starts the new instance with, and
    /// that the lane hands [`set_stream_delay_ms`](Self::set_stream_delay_ms) when it builds a
    /// new canceller for a new format of the same two devices (another far-end device or another
    /// microphone has another latency; see [`reset`](Self::reset)): the delay AEC3 aligned to the
    /// last time its filter had the echo ([`AecStats::converged`]), plus
    /// [`LEARNED_HINT_OFFSET_MS`]; else the last hint given or learned before; `None` if there is
    /// neither.
    ///
    /// AEC3's [`AecStats::delay_ms`] alone is not a delay found: before AEC3 has found the echo it
    /// is only where AEC3 placed its alignment from its default or from the hint, which is why
    /// nothing is learned from it until the filter has converged.
    pub fn delay_hint_ms(&self) -> Option<u32> {
        self.learned_hint_ms.or(self.delay_hint_ms)
    }

    /// Forgets the echo path and every buffered sample, as when a device or a format changed: the
    /// first 10 ms out are silence again, as after [`new`](Self::new), and AEC3 has to find the
    /// echo anew, starting from [`delay_hint_ms`](Self::delay_hint_ms), which carries over to every
    /// later reset until AEC3 learns another delay or the lane gives another hint. That delay
    /// holds the latencies of both devices, so it is a guide only while the far-end device and the
    /// microphone stay the same: after either changes, give the new pair's hint with
    /// [`set_stream_delay_ms`](Self::set_stream_delay_ms) after the reset. Not for a jump
    /// in the far end's delay: AEC3 follows one by itself, where a reset costs the user several
    /// decibels for seconds in double talk. Allocates (AEC3 is rebuilt); see the crate's
    /// documentation.
    pub fn reset(&mut self) {
        if let Some(learned) = self.learned_hint_ms.take() {
            self.delay_hint_ms = Some(learned);
        }
        self.apms = instances(&self.config, self.capture_mono);
        if let Some(hint) = self.delay_hint_ms {
            for apm in &mut self.apms {
                let _ = apm.set_stream_delay_ms(hint as i32);
            }
        }
        self.capture.clear();
        self.render.clear();
        self.mono_in.fill(0.0);
        self.mono_out.fill(0.0);
        self.stats = AecStats::default();
        self.frames_since_render = 0;
        self.refresh_stats();
    }

    /// Hands AEC3 the far end: `interleaved` holds whole frames of
    /// [`render_channels`](AecConfig::render_channels) samples, of any count. A trailing partial
    /// frame (a length that is not a multiple of the channel count) is a caller's error and is
    /// ignored. A NaN or an infinity is taken as silence (see the crate's documentation).
    /// Allocates nothing.
    pub fn analyze_render(&mut self, interleaved: &[f32]) {
        let channels = self.render.channels;
        debug_assert!(interleaved.len().is_multiple_of(channels));
        let len = self.render.len;
        for frame in interleaved.chunks_exact(channels) {
            let at = self.render.fill;
            for (c, &sample) in frame.iter().enumerate() {
                self.render.input[c * len + at] = finite(sample, &mut self.stats);
            }
            self.render.fill += 1;
            if self.render.fill == len {
                self.render.fill = 0;
                self.run_render();
            }
        }
    }

    /// Cancels the echo in the microphone's `interleaved` samples, in place: whole frames of
    /// [`capture_channels`](AecConfig::capture_channels) samples, of any count. What comes out is
    /// delayed by [`latency_frames`](Self::latency_frames). A trailing partial frame is a caller's
    /// error and is left as it was.
    ///
    /// A NaN or an infinity is taken as silence, and what comes out is clipped to ±1.0 (AEC3
    /// converts to 16-bit scale on the way in): any gain that may go above full scale belongs
    /// after the canceller (see the crate's documentation). Allocates nothing.
    pub fn process_capture(&mut self, interleaved: &mut [f32]) {
        let channels = self.capture.channels;
        debug_assert!(interleaved.len().is_multiple_of(channels));
        let len = self.capture.len;
        for frame in interleaved.chunks_exact_mut(channels) {
            let at = self.capture.fill;
            for (c, sample) in frame.iter_mut().enumerate() {
                self.capture.input[c * len + at] = finite(*sample, &mut self.stats);
                *sample = self.capture.output[c * len + at];
            }
            self.capture.fill += 1;
            if self.capture.fill == len {
                self.capture.fill = 0;
                self.run_capture();
            }
        }
    }

    /// What the canceller reports now. Allocates nothing.
    pub fn stats(&self) -> AecStats {
        self.stats
    }

    fn run_render(&mut self) {
        let len = self.render.len;
        let channels = self.render.channels;
        let src = planes(&self.render.input, len);
        let mut dst = planes_mut(&mut self.render_scratch, len);
        for apm in &mut self.apms {
            // The formats were checked when the canceller was built: AEC3 has nothing to refuse.
            let _ = apm.process_render_f32(&src[..channels], &mut dst[..channels]);
        }
        self.stats.render_frames += 1;
        self.frames_since_render = 0;
    }

    fn run_capture(&mut self) {
        let len = self.capture.len;
        if self.capture_mono {
            let scale = 1.0 / self.capture.channels as f32;
            self.mono_in.fill(0.0);
            for plane in self.capture.input.chunks_exact(len) {
                for (sum, &x) in self.mono_in.iter_mut().zip(plane) {
                    *sum += x * scale;
                }
            }
            let _ = self.apms[0].process_capture_f32(&[&self.mono_in], &mut [&mut self.mono_out]);
            for plane in self.capture.output.chunks_exact_mut(len) {
                plane.copy_from_slice(&self.mono_out);
            }
        } else {
            let planes_in = self.capture.input.chunks_exact(len);
            let planes_out = self.capture.output.chunks_exact_mut(len);
            for ((apm, src), dst) in self.apms.iter_mut().zip(planes_in).zip(planes_out) {
                let _ = apm.process_capture_f32(&[src], &mut [dst]);
            }
        }
        // Inputs are finite, so AEC3's output should be; should it not be, a NaN must not reach
        // the voice chain.
        for sample in &mut self.capture.output {
            *sample = finite(*sample, &mut self.stats);
        }
        self.stats.capture_frames += 1;
        self.frames_since_render = self.frames_since_render.saturating_add(1);
        self.refresh_stats();
    }

    /// The stats of the instance whose filter cancels the most: on a two-channel microphone, the
    /// channel that carries the echo.
    fn refresh_stats(&mut self) {
        let erle_of = |apm: &AudioProcessing| {
            apm.statistics()
                .echo_return_loss_enhancement
                .unwrap_or(f64::MIN)
        };
        let Some(best) = self
            .apms
            .iter()
            .max_by(|a, b| erle_of(a).total_cmp(&erle_of(b)))
        else {
            return;
        };
        let raw = best.statistics();
        let erle = raw.echo_return_loss_enhancement.map(|db| db as f32);
        self.stats.erle_db = erle;
        self.stats.erl_db = raw.echo_return_loss.map(|db| db as f32);
        self.stats.delay_ms = raw.delay_ms.map(|ms| ms.max(0) as u32);
        self.stats.converged = erle.is_some_and(|db| db >= CONVERGED_ERLE_DB);
        if self.stats.converged {
            self.stats.echo_found = true;
            if let Some(ms) = self.stats.delay_ms {
                self.learned_hint_ms = Some((ms + LEARNED_HINT_OFFSET_MS).min(MAX_DELAY_HINT_MS));
            }
        }
        self.stats.render_stalled = self.frames_since_render * 10 >= u64::from(RENDER_STALL_MS);
    }
}

/// `sample` if it is finite, else silence, counted in `stats`.
#[inline]
fn finite(sample: f32, stats: &mut AecStats) -> f32 {
    if sample.is_finite() {
        sample
    } else {
        stats.non_finite_samples += 1;
        0.0
    }
}

/// The AEC3 instances for `config`: one per microphone channel, or one on the downmix when
/// `capture_mono`.
fn instances(config: &AecConfig, capture_mono: bool) -> Vec<AudioProcessing> {
    let count = if capture_mono {
        1
    } else {
        config.capture_channels
    };
    (0..count).map(|_| build(config)).collect()
}

/// One AEC3 alone at the formats of `config`, with a mono microphone: the far end downmixed to
/// mono, the full band processed (48 kHz inside), the HMM transparent mode.
fn build(config: &AecConfig) -> AudioProcessing {
    let apm_config = Config {
        pipeline: Pipeline {
            maximum_internal_processing_rate: MaxProcessingRate::Rate48kHz,
            multi_channel_render: false,
            multi_channel_capture: false,
            ..Pipeline::default()
        },
        echo_canceller: Some(EchoCancellerConfig {
            transparent_mode: if config.headphones {
                TransparentModeType::HmmHeadphones
            } else {
                TransparentModeType::Hmm
            },
            ..EchoCancellerConfig::default()
        }),
        ..Config::default()
    };
    AudioProcessing::builder()
        .config(apm_config)
        .capture_config(StreamConfig::new(config.sample_rate, 1))
        .render_config(StreamConfig::new(
            config.render_sample_rate,
            config.render_channels as u16,
        ))
        .build()
}

/// AEC3's algorithmic delay on the capture side at the formats of `config`, in microphone frames:
/// where an impulse comes out of a fresh instance that hears no far end (the band-splitting
/// filters, AEC3's 64-sample blocks and, at a rate other than 16, 32 or 48 kHz, the resampler).
/// The peak of the impulse response is the delay, the tests check, of a correlation with noise.
fn algorithmic_delay(config: &AecConfig) -> usize {
    let mut mono = *config;
    mono.render_channels = 1;
    let mut apm = build(&mono);
    let len = (config.sample_rate / 100) as usize;
    let render_len = (config.render_sample_rate / 100) as usize;
    let silence = vec![0.0f32; render_len];
    let mut scratch = vec![0.0f32; render_len];
    let mut input = vec![0.0f32; len];
    let mut output = vec![0.0f32; len];
    let (mut best, mut at) = (0.0f32, 0usize);
    for frame in 0..CALIBRATION_FRAMES {
        input.fill(0.0);
        if frame == CALIBRATION_IMPULSE_FRAME {
            input[0] = 0.5;
        }
        let _ = apm.process_render_f32(&[&silence], &mut [&mut scratch]);
        let _ = apm.process_capture_f32(&[&input], &mut [&mut output]);
        for (i, &v) in output.iter().enumerate() {
            if v.abs() > best {
                best = v.abs();
                at = frame * len + i;
            }
        }
    }
    at.saturating_sub(CALIBRATION_IMPULSE_FRAME * len)
}

/// The frames the calibration runs and the one the impulse is in: late enough that AEC3 has
/// settled its start, with room after it for a delay of several frames.
const CALIBRATION_FRAMES: usize = 12;
const CALIBRATION_IMPULSE_FRAME: usize = 6;

#[cfg(test)]
mod tests {
    use super::*;

    const fn send<T: Send>() {}
    const _: () = send::<EchoCanceller>();

    #[test]
    fn formats_aec3_cannot_frame_are_refused() {
        for rate in [0, 7_999, 11_025, 22_050, 384_100, 400_000] {
            assert_eq!(
                EchoCanceller::new(AecConfig::new(rate, 1, 1)).unwrap_err(),
                AecError::SampleRate(rate)
            );
        }
        for channels in [0, MAX_CHANNELS + 1] {
            assert_eq!(
                EchoCanceller::new(AecConfig::new(48_000, channels, 1)).unwrap_err(),
                AecError::Channels(channels)
            );
            assert_eq!(
                EchoCanceller::new(AecConfig::new(48_000, 1, channels)).unwrap_err(),
                AecError::Channels(channels)
            );
        }
        let mut odd = AecConfig::new(48_000, 1, 1);
        odd.render_sample_rate = 22_050;
        assert_eq!(
            EchoCanceller::new(odd).unwrap_err(),
            AecError::SampleRate(22_050)
        );
        for rate in [8_000, 16_000, 32_000, 44_100, 48_000, 96_000, 192_000] {
            assert!(EchoCanceller::new(AecConfig::new(rate, 2, 2)).is_ok());
        }
    }

    #[test]
    fn the_latency_is_a_frame_and_aec3s_delay_whatever_the_channels() {
        // AEC3's delay as the impulse finds it: its 64-sample blocks at the band rate (8 ms at
        // 16 kHz), the band-splitting filters and, at 44.1 kHz, the resampler to 48 kHz.
        for (rate, framer, aec3) in [(48_000, 480, 430), (44_100, 441, 427), (16_000, 160, 128)] {
            for (capture, render) in [(1, 1), (2, 2), (4, 1)] {
                let aec = EchoCanceller::new(AecConfig::new(rate, capture, render)).unwrap();
                assert_eq!(
                    aec.latency_frames(),
                    framer + aec3,
                    "{rate} Hz, {capture} channels"
                );
            }
        }
    }

    #[test]
    fn the_stats_start_empty_and_count_frames() {
        let mut aec = EchoCanceller::new(AecConfig::new(48_000, 2, 2)).unwrap();
        let start = aec.stats();
        assert_eq!(start.capture_frames, 0);
        assert_eq!(start.render_frames, 0);
        assert!(!start.converged);
        assert!(!start.render_stalled);
        // 25 ms of each side in odd chunks: two whole frames each, the third waiting.
        let render = vec![0.0f32; 1200 * 2];
        for chunk in render.chunks(2 * 7) {
            aec.analyze_render(chunk);
        }
        let mut capture = vec![0.0f32; 1200 * 2];
        for chunk in capture.chunks_mut(2 * 13) {
            aec.process_capture(chunk);
        }
        assert_eq!(aec.stats().render_frames, 2);
        assert_eq!(aec.stats().capture_frames, 2);
        aec.reset();
        assert_eq!(aec.stats().capture_frames, 0);
    }

    #[test]
    fn a_far_end_that_stops_arriving_is_a_stall_and_silence_is_not() {
        let mut aec = EchoCanceller::new(AecConfig::new(16_000, 1, 1)).unwrap();
        let mut mic = vec![0.0f32; 160];
        let silence = vec![0.0f32; 160];
        for _ in 0..100 {
            aec.analyze_render(&silence);
            aec.process_capture(&mut mic);
        }
        assert!(!aec.stats().render_stalled);
        // The last pair left one microphone frame since the far end's last frame.
        let frames = (RENDER_STALL_MS / 10) as usize;
        for _ in 0..frames - 2 {
            aec.process_capture(&mut mic);
        }
        assert!(!aec.stats().render_stalled);
        aec.process_capture(&mut mic);
        assert!(aec.stats().render_stalled);
        aec.analyze_render(&silence);
        aec.process_capture(&mut mic);
        assert!(!aec.stats().render_stalled);
    }
}
