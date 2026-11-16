//! CrossFX's acoustic echo canceller, for the microphone lane on Windows.
//!
//! On Linux the microphone lane gets its echo cancelled by PipeWire's `echo-cancel` module
//! (`crossfx-audio/src/aec.rs`), which runs WebRTC's AEC3 with the speakers' monitor as the far
//! end. Windows has no such module, so this crate runs the same algorithm in process: WebRTC AEC3
//! through [`sonora`], a pure-Rust port of WebRTC's audio processing (BSD-3-Clause). Only the echo
//! canceller is switched on; WebRTC's noise suppressor, gain controllers and pre-amplifier stay
//! off, because CrossFX's own voice chain (denoise, gate, compressor, ...) follows the canceller
//! and does that work. The canceller's mandatory high-pass filter (about 80 Hz, part of AEC3)
//! stays on.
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
//!   was given. Its output is the canceller's output delayed by exactly one frame
//!   ([`EchoCanceller::latency_frames`], `sample_rate / 100` frames: 480 at 48 kHz, 441 at
//!   44.1 kHz), whatever the chunk sizes are: every sample in leaves as a processed sample one
//!   frame later, and the first frame out after construction or [`EchoCanceller::reset`] is
//!   silence. The lane adds this to the latency it reports.
//! * [`EchoCanceller::analyze_render`] only reads. A partial frame waits in the framer until the
//!   next call completes it, so the far end reaches AEC3 up to one render frame late; AEC3's delay
//!   estimator measures the echo delay itself, so this costs nothing but is part of the delay it
//!   sees (see [`EchoCanceller::set_stream_delay_ms`]).
//!
//! # Threads and real time
//!
//! An [`EchoCanceller`] is `Send` and is meant to live on one thread: the microphone lane's stream
//! thread, which calls [`analyze_render`](EchoCanceller::analyze_render) with the far end it has
//! (after bringing it onto the microphone's clock) and then
//! [`process_capture`](EchoCanceller::process_capture) with the microphone's chunk. After
//! [`EchoCanceller::new`], `analyze_render`, `process_capture`, `set_stream_delay_ms` and
//! [`stats`](EchoCanceller::stats) allocate nothing, take no lock and make no system call; a test
//! holds the first two to that with a counting allocator. [`EchoCanceller::new`] and
//! [`EchoCanceller::reset`] allocate (AEC3's state is a few hundred kilobytes) and belong where the
//! lane already allocates: when a stream is opened or reopened.
//!
//! While a call runs, AEC3 sets flush-to-zero and denormals-are-zero on the calling thread (as
//! upstream WebRTC does) and restores the thread's previous setting before it returns.
//!
//! # Channels
//!
//! The canceller's policy, which the offline measurements (`tests/measurements.rs`) back:
//!
//! * **Far end: downmixed to mono.** What leaks into a headset microphone is the sum of both
//!   earcups, and a call's far end is mono anyway. AEC3's stereo render path costs about twice as
//!   much and, on real stereo content, gained nothing measurable over the mono reference.
//! * **Microphone: each channel cancelled on its own, up to [`MAX_PER_CHANNEL_CAPTURE`] channels**,
//!   so that a two-channel device whose second channel is silent or different keeps its level and
//!   its layout (the voice chain's own denoiser chooses its downmix later). A device with more
//!   channels, a microphone array, is downmixed by averaging to one cancelled channel that is
//!   copied to every output channel, which bounds the cost.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

use std::fmt;

use sonora::config::{EchoCanceller as EchoCancellerConfig, MaxProcessingRate, Pipeline};
use sonora::{AudioProcessing, Config, StreamConfig};

/// The most channels a stream may have on either side.
pub const MAX_CHANNELS: usize = 8;

/// The most microphone channels cancelled one by one; a microphone with more is downmixed.
pub const MAX_PER_CHANNEL_CAPTURE: usize = 2;

/// The lowest sample rate AEC3 takes, in Hz.
pub const MIN_SAMPLE_RATE: u32 = 8_000;

/// The highest sample rate this crate takes, in Hz (AEC3 resamples to 48 kHz inside).
pub const MAX_SAMPLE_RATE: u32 = 384_000;

/// AEC3's own ERLE estimate, in dB, at and above which [`AecStats::converged`] says so. The
/// estimate is that of the linear filter alone; the measurements put it at 10 to 25 dB once the
/// echo is gone, and under 4 dB before the filter has found the echo (see `tests/stats.rs`).
pub const CONVERGED_ERLE_DB: f32 = 6.0;

/// How long the far end may stay away, in milliseconds of microphone time, before
/// [`AecStats::render_stalled`] says so. Longer than a loopback period plus a scheduling hiccup,
/// far shorter than anything a user would notice.
pub const RENDER_STALL_MS: u32 = 200;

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
}

impl AecConfig {
    /// Both streams at `sample_rate`.
    pub fn new(sample_rate: u32, capture_channels: usize, render_channels: usize) -> Self {
        Self {
            sample_rate,
            capture_channels,
            render_sample_rate: sample_rate,
            render_channels,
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
    /// Whether the linear filter has found the echo: [`erle_db`](Self::erle_db) at
    /// [`CONVERGED_ERLE_DB`] or more. Without far end or without echo it stays `false`, and the
    /// canceller then passes the microphone through.
    pub converged: bool,
    /// Whether no far-end frame has arrived for [`RENDER_STALL_MS`] of microphone time: the
    /// loopback stopped delivering (a device lost, a stream stopped). Silence that does arrive is
    /// not a stall.
    pub render_stalled: bool,
    /// Microphone frames of 10 ms processed since construction or [`EchoCanceller::reset`].
    pub capture_frames: u64,
    /// Far-end frames of 10 ms analysed since construction or [`EchoCanceller::reset`].
    pub render_frames: u64,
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
    apm: AudioProcessing,
    capture: Framer,
    render: Framer,
    /// Where AEC3 writes the far end back (it is not used: the far end is only analysed).
    render_scratch: Vec<f32>,
    /// The microphone's channels as AEC3 sees them: all of them when they are cancelled one by
    /// one, else the downmix.
    capture_mono: bool,
    /// The downmix plane when [`capture_mono`](Self::capture_mono).
    mono_in: Vec<f32>,
    mono_out: Vec<f32>,
    delay_hint_ms: Option<u32>,
    stats: AecStats,
    /// Microphone frames processed since the last far-end frame.
    frames_since_render: u64,
}

impl fmt::Debug for EchoCanceller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EchoCanceller")
            .field("config", &self.config)
            .field("capture_mono", &self.capture_mono)
            .field("delay_hint_ms", &self.delay_hint_ms)
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

fn check_rate(rate: u32) -> Result<(), AecError> {
    if (MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&rate) && rate.is_multiple_of(100) {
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
        check_rate(config.sample_rate)?;
        check_rate(config.render_sample_rate)?;
        check_channels(config.capture_channels)?;
        check_channels(config.render_channels)?;
        let capture_mono = config.capture_channels > MAX_PER_CHANNEL_CAPTURE;
        let capture = Framer::new(config.sample_rate, config.capture_channels, true);
        let render = Framer::new(config.render_sample_rate, config.render_channels, false);
        let mono_len = if capture_mono { capture.len } else { 0 };
        let mut canceller = Self {
            config,
            apm: build(&config, capture_mono),
            render_scratch: vec![0.0; render.input.len()],
            capture,
            render,
            capture_mono,
            mono_in: vec![0.0; mono_len],
            mono_out: vec![0.0; mono_len],
            delay_hint_ms: None,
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

    /// How many microphone frames (samples per channel) [`process_capture`](Self::process_capture)
    /// delays its output by: one 10 ms frame, `sample_rate / 100`.
    pub fn latency_frames(&self) -> usize {
        self.capture.len
    }

    /// Tells AEC3 roughly how long a far-end sample takes from
    /// [`analyze_render`](Self::analyze_render) to the microphone's
    /// [`process_capture`](Self::process_capture), in milliseconds (clamped to 0..=500). AEC3
    /// measures the delay itself (up to about 500 ms); the hint only places its first alignment,
    /// after a [`reset`](Self::reset) included, and the measurements found no difference in
    /// convergence with or without it. Allocates nothing.
    pub fn set_stream_delay_ms(&mut self, delay_ms: u32) {
        let clamped = delay_ms.min(500);
        self.delay_hint_ms = Some(clamped);
        // Clamped above, so AEC3 has nothing to clamp and nothing to report.
        let _ = self.apm.set_stream_delay_ms(clamped as i32);
    }

    /// Forgets the echo path and every buffered sample, as when the devices changed: the next
    /// frame out of [`process_capture`](Self::process_capture) is silence again, and AEC3 has to
    /// find the echo anew. Allocates (AEC3 is rebuilt); see the crate's documentation.
    pub fn reset(&mut self) {
        self.apm = build(&self.config, self.capture_mono);
        if let Some(hint) = self.delay_hint_ms {
            let _ = self.apm.set_stream_delay_ms(hint as i32);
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
    /// ignored. Allocates nothing.
    pub fn analyze_render(&mut self, interleaved: &[f32]) {
        let channels = self.render.channels;
        debug_assert!(interleaved.len().is_multiple_of(channels));
        let len = self.render.len;
        for frame in interleaved.chunks_exact(channels) {
            let at = self.render.fill;
            for (c, &sample) in frame.iter().enumerate() {
                self.render.input[c * len + at] = sample;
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
    /// error and is left as it was. Allocates nothing.
    pub fn process_capture(&mut self, interleaved: &mut [f32]) {
        let channels = self.capture.channels;
        debug_assert!(interleaved.len().is_multiple_of(channels));
        let len = self.capture.len;
        for frame in interleaved.chunks_exact_mut(channels) {
            let at = self.capture.fill;
            for (c, sample) in frame.iter_mut().enumerate() {
                self.capture.input[c * len + at] = *sample;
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
        // The formats were checked when the canceller was built, so AEC3 has nothing to refuse.
        let _ = self
            .apm
            .process_render_f32(&src[..channels], &mut dst[..channels]);
        self.stats.render_frames += 1;
        self.frames_since_render = 0;
    }

    fn run_capture(&mut self) {
        let len = self.capture.len;
        let channels = self.capture.channels;
        if self.capture_mono {
            let scale = 1.0 / channels as f32;
            self.mono_in.fill(0.0);
            for plane in self.capture.input.chunks_exact(len) {
                for (sum, &x) in self.mono_in.iter_mut().zip(plane) {
                    *sum += x * scale;
                }
            }
            let _ = self
                .apm
                .process_capture_f32(&[&self.mono_in], &mut [&mut self.mono_out]);
            for plane in self.capture.output.chunks_exact_mut(len) {
                plane.copy_from_slice(&self.mono_out);
            }
        } else {
            let src = planes(&self.capture.input, len);
            let mut dst = planes_mut(&mut self.capture.output, len);
            let _ = self
                .apm
                .process_capture_f32(&src[..channels], &mut dst[..channels]);
        }
        self.stats.capture_frames += 1;
        self.frames_since_render = self.frames_since_render.saturating_add(1);
        self.refresh_stats();
    }

    fn refresh_stats(&mut self) {
        let raw = self.apm.statistics();
        let erle = raw.echo_return_loss_enhancement.map(|db| db as f32);
        self.stats.erle_db = erle;
        self.stats.erl_db = raw.echo_return_loss.map(|db| db as f32);
        self.stats.delay_ms = raw.delay_ms.map(|ms| ms.max(0) as u32);
        self.stats.converged = erle.is_some_and(|db| db >= CONVERGED_ERLE_DB);
        self.stats.render_stalled = self.frames_since_render * 10 >= u64::from(RENDER_STALL_MS);
    }
}

/// AEC3 alone, at the formats of `config`: the far end downmixed to mono, the microphone per
/// channel unless `capture_mono`, and the full band processed (48 kHz inside).
fn build(config: &AecConfig, capture_mono: bool) -> AudioProcessing {
    let capture_channels = if capture_mono {
        1
    } else {
        config.capture_channels
    };
    let apm_config = Config {
        pipeline: Pipeline {
            maximum_internal_processing_rate: MaxProcessingRate::Rate48kHz,
            multi_channel_render: false,
            multi_channel_capture: true,
            ..Pipeline::default()
        },
        echo_canceller: Some(EchoCancellerConfig::default()),
        ..Config::default()
    };
    AudioProcessing::builder()
        .config(apm_config)
        .capture_config(StreamConfig::new(
            config.sample_rate,
            capture_channels as u16,
        ))
        .render_config(StreamConfig::new(
            config.render_sample_rate,
            config.render_channels as u16,
        ))
        .build()
}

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
    fn the_latency_is_one_ten_millisecond_frame() {
        for (rate, frames) in [(48_000, 480), (44_100, 441), (16_000, 160), (96_000, 960)] {
            let aec = EchoCanceller::new(AecConfig::new(rate, 1, 1)).unwrap();
            assert_eq!(aec.latency_frames(), frames);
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
