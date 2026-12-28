//! Real-time capture DSP shell for the capture APO "CrossFX microphone" (design rev 4 §6.4,
//! plan W12-B).
//!
//! One persistent shell per COM object. Non-RT (`LockForProcess`) builds or keeps the heavy state
//! (the `EchoCanceller` once per format, the `InputEngine`, the `Presence` test, the `FarFifo`,
//! the delay lines) with fallible allocations; `APOProcess` never allocates, locks, logs or makes
//! a syscall.
//!
//! * The canceller and the voice chain always run at 48 kHz ([`CORE_RATE`]), where the noise
//!   suppression exists and the thresholds were voiced. A microphone at another rate goes through
//!   a [`RateBridge`] there and back, whose latency is constant and part of the one reported. At
//!   48 kHz there is no bridge and the sound is that of 1.2.2 to the bit.
//! * Engaged lock (blob live and `engaged && power` at `LockForProcess`, format in scope): the
//!   locked latency is `EchoCanceller::latency_frames() + InputEngine::latency_frames()`, constant
//!   for the lock. Sources switched with the dip (10 ms out / 20 ms in): full (canceller + presence
//!   + voice chain, `echo_cancel` on), voice-only (voice chain, no canceller: `echo_cancel` off, or
//!     a reference stream in a format the canceller does not take) and delayed bit-exact
//!     pass-through at the same latency (disengaged, budget expired, mid-lock disengage). All
//!     three have the same latency at any moment. It is the one told to Windows at the lock,
//!     unless the denoiser or the dereverberation is switched within the lock.
//! * Disengaged/stale lock: direct bit-exact pass-through with latency 0 for the whole lock; an
//!   engage arriving during it takes effect at the next lock.
//! * Out-of-scope formats (not float32 8–384 kHz 1–8 channels) and non-processing modes: direct
//!   bit-exact pass-through with latency 0 (the lock is accepted S_OK).

#![allow(dead_code)]

use crossfx_aec::lane::far_end::{FarFeed, FarFifo, FarStats, delay_hint_ms};
use crossfx_aec::lane::presence::{Presence, Verdict};
use crossfx_aec::{AecConfig, EchoCanceller};
use crossfx_core::apo::{
    APO_CAPTURE_BLOB_KNOWN_MINOR, APO_CAPTURE_BLOB_MAJOR, APO_CAPTURE_MAX_CHANNELS,
    APO_CAPTURE_MAX_RATE, APO_CAPTURE_MIN_RATE, ApoCaptureBlob, ApoCaptureMeters, CaptureAlignment,
    EchoVerdict,
};
use crossfx_core::messages::{ECHO_GAIN_POLICY, InputDspParams};
use crossfx_dsp::input::InputEngine;

use crate::resample::RateBridge;

/// Largest frames per APOProcess chunk the shell processes in one pass.
pub(crate) const MAX_QUANTUM_FRAMES: usize = 2048;
/// Largest microphone channel count in scope.
pub(crate) const MAX_MIC_CHANNELS: usize = APO_CAPTURE_MAX_CHANNELS as usize;
/// The most channels the voice is taken from and processed in.
const MAX_VOICE_CHANNELS: usize = 2;
/// The most frames a delay line holds: the canceller and every stage of the chain take under
/// 60 ms together, which is 23 000 frames at 384 kHz.
pub(crate) const MAX_LATENCY_FRAMES: usize = 32_768;
/// Smallest accepted microphone sample rate.
pub(crate) const MIN_RATE: f32 = APO_CAPTURE_MIN_RATE as f32;
/// Largest accepted microphone sample rate.
pub(crate) const MAX_RATE: f32 = APO_CAPTURE_MAX_RATE as f32;
/// The rate the canceller and the voice chain run at, whatever the microphone's.
pub(crate) const CORE_RATE: u32 = 48_000;

const FADE_OUT_SECONDS: f32 = 0.010;
const FADE_IN_SECONDS: f32 = 0.020;
const MUTE_SECONDS: f32 = 0.020;

/// Render-device latency assumed at the capture APO's position for the AEC delay hint: two
/// default shared-mode periods, the same fallback the WASAPI lane uses when the playback
/// device's period cannot be read. The APO has no handle on the render endpoint; live M4 data
/// can refine this constant without touching the rest of the hint formula.
const CAPTURE_RENDER_LATENCY: core::time::Duration = core::time::Duration::from_millis(20);

/// Format state of the locked stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum FormatState {
    /// Float32 8–384 kHz, 1–8 channels.
    #[default]
    InScope,
    /// Outside the supported scope: direct pass-through, latency 0, `unsupported_format`.
    Unsupported,
}

/// Which sound source the shell produces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Bypass,
    VoiceOnly,
    Full,
}

/// `SPEAKER_FRONT_LEFT`, `SPEAKER_FRONT_RIGHT` and `SPEAKER_FRONT_CENTER` of a channel mask.
const FRONT_LEFT: u32 = 0x1;
const FRONT_RIGHT: u32 = 0x2;
pub(crate) const FRONT_CENTER: u32 = 0x4;

/// Which of a device's channels the voice is taken from: one, or a left and a right one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct VoiceChannels {
    left: usize,
    right: Option<usize>,
}

impl VoiceChannels {
    /// One and two channels are the voice themselves. Of more, the front pair the channel mask
    /// names, or the one front channel it names; without either, the first two.
    fn of(channels: usize, mask: u32) -> Self {
        // A mask's bits stand for the channels in their order.
        let place = |speaker: u32| {
            let index = (mask & (speaker - 1)).count_ones() as usize;
            (mask & speaker != 0 && index < channels).then_some(index)
        };
        if channels <= 2 {
            return Self {
                left: 0,
                right: (channels == 2).then_some(1),
            };
        }
        match (place(FRONT_LEFT), place(FRONT_RIGHT), place(FRONT_CENTER)) {
            (Some(left), Some(right), _) => Self {
                left,
                right: Some(right),
            },
            (_, _, Some(only)) | (Some(only), None, None) | (None, Some(only), None) => Self {
                left: only,
                right: None,
            },
            (None, None, None) => Self {
                left: 0,
                right: Some(1),
            },
        }
    }

    const fn count(self) -> usize {
        if self.right.is_some() { 2 } else { 1 }
    }

    /// Whether the voice is the whole device, channel for channel.
    const fn is_all_of(self, channels: usize) -> bool {
        self.count() == channels
    }

    /// Take the voice out of a device's interleaved frames.
    fn take(self, channels: usize, device: &[f32], voice: &mut [f32]) {
        let count = self.count();
        let frames = device.chunks_exact(channels);
        for (from, to) in frames.zip(voice.chunks_exact_mut(count)) {
            to[0] = from[self.left];
            if let Some(right) = self.right {
                to[1] = from[right];
            }
        }
    }

    /// Put the voice into every channel of the device: whichever of them a program records, it
    /// gets the voice. Left and right keep their own; the others get the middle of the two.
    fn put(self, channels: usize, voice: &[f32], device: &mut [f32]) {
        let count = self.count();
        let frames = device.chunks_exact_mut(channels);
        for (to, from) in frames.zip(voice.chunks_exact(count)) {
            match self.right {
                Some(right) => {
                    to.fill((from[0] + from[1]) * 0.5);
                    to[self.left] = from[0];
                    to[right] = from[1];
                }
                None => to.fill(from[0]),
            }
        }
    }
}

/// The oldest a packet's time stamp is believed to be, in seconds.
const OLDEST_STAMP: f64 = 0.5;
/// How far in the future a packet may seem to end: the reading of the clock and the rounding.
const STAMP_SLACK: f64 = 1e-3;
/// This many implausible stamps in a row, or one before any plausible, and the stream's stamps
/// are not used any more in this lock.
const BAD_STAMPS: u32 = 3;
/// This many reference packets in a row that were partly dropped while the reads around them went
/// short, and the stamps are not used any more in this lock ([`CaptureShell::watch_starving`]).
const STARVED_PACKETS: u32 = 10;

/// One stream's time stamps (`APO_CONNECTION_PROPERTY_V2::u64QPCTime`), checked before use.
///
/// Microsoft documents the stamp as that "for an audio buffer" and does not say of which frame.
/// Taken for the first one, as in WASAPI, a buffer that has been recorded ends before now. A
/// stamp that meant the last frame would put that end in the future, and is caught here.
#[derive(Debug, Clone, Copy, Default)]
struct StampedStream {
    /// Whether a plausible stamp has come in this lock.
    seen: bool,
    /// Implausible or missing stamps in a row.
    bad: u32,
    /// When the frame after the last packet was recorded, if the stream went on without a gap.
    next: Option<f64>,
    /// How long before now the packets' first frames lie by their stamps, in seconds, averaged:
    /// for the diagnostics, implausible stamps included.
    age: Option<f64>,
}

impl StampedStream {
    /// The stamp of a packet's first frame, if its last one, `length` seconds later, lies in a
    /// time the packet can have been recorded in. For a single stamp that does not, the time the
    /// stream had come to: taken for just recorded instead, the packet would put the far end's
    /// FIFO ahead by the stream's age, and the good stamps after it would be too old for it.
    fn check(&mut self, now: f64, first: Option<f64>, length: f64) -> Option<f64> {
        let first = first.filter(|at| at.is_finite());
        if let Some(first) = first {
            let age = now - first;
            self.age = Some(self.age.map_or(age, |old| old + (age - old) * 0.01));
        }
        let recorded = |first: &f64| {
            let ended = now - (first + length);
            (-STAMP_SLACK..=OLDEST_STAMP).contains(&ended)
        };
        let plausible = first.filter(recorded);
        if plausible.is_some() {
            self.seen = true;
            self.bad = 0;
        } else {
            self.bad = self.bad.saturating_add(1);
        }
        let expected = self.next.filter(|_| !self.given_up()).filter(recorded);
        let first = plausible.or(expected);
        self.next = first.map(|first| first + length);
        first
    }

    const fn given_up(&self) -> bool {
        self.bad >= BAD_STAMPS || (self.bad > 0 && !self.seen)
    }
}

/// How the reference and the microphone meet, for `--status` and the live check of the stamps.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct FarDiagnostics {
    /// Both streams are placed by their stamps; otherwise by when they came, as in 1.2.
    pub(crate) stamps_used: bool,
    /// Seconds between the stamp of a packet and the time it was processed, averaged.
    pub(crate) mic_age: Option<f64>,
    pub(crate) far_age: Option<f64>,
    pub(crate) stats: FarStats,
}

/// An interleaved delay line of `depth` frames, which may change while it runs: the line keeps
/// everything of the last [`MAX_LATENCY_FRAMES`], so a new depth reads real sound at once.
struct DelayLine {
    buf: Vec<f32>,
    channels: usize,
    depth: usize,
    frame: usize,
}

impl DelayLine {
    fn try_new(channels: usize) -> Result<Self, ()> {
        let channels = channels.clamp(1, MAX_MIC_CHANNELS);
        let buf = crossfx_aec::lane::try_filled(MAX_LATENCY_FRAMES * channels, 0.0_f32)?;
        Ok(Self {
            buf,
            channels,
            depth: 0,
            frame: 0,
        })
    }

    /// Start a stream of `channels`, at most as many as the line was made for.
    fn clear(&mut self, channels: usize, depth: usize) {
        self.channels = channels.clamp(1, self.buf.len() / MAX_LATENCY_FRAMES);
        self.set_depth(depth);
        self.frame = 0;
        self.buf.fill(0.0);
    }

    /// Change the depth within a stream, keeping what the line holds.
    fn set_depth(&mut self, depth: usize) {
        self.depth = depth.min(MAX_LATENCY_FRAMES - 1);
    }

    /// Transform `frames` interleaved frames in place into the signal delayed by `depth` frames.
    fn process_in_place(&mut self, data: &mut [f32], frames: usize) {
        let ch = self.channels;
        for frame in data.chunks_exact_mut(ch).take(frames) {
            let write = self.frame * ch;
            let read = (self.frame + MAX_LATENCY_FRAMES - self.depth) % MAX_LATENCY_FRAMES * ch;
            self.buf[write..write + ch].copy_from_slice(frame);
            frame.copy_from_slice(&self.buf[read..read + ch]);
            self.frame = (self.frame + 1) % MAX_LATENCY_FRAMES;
        }
    }
}

/// What configuring a lock returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct LockInfo {
    pub(crate) unsupported_format: bool,
    pub(crate) out_of_memory: bool,
    pub(crate) latency_frames: usize,
    /// Whether the lock runs the processing path (engaged at lock, in scope, processing mode).
    pub(crate) locked_engaged: bool,
}

#[derive(Debug, Clone, Copy, Default)]
struct RtBlobState {
    has_blob: bool,
    last_generation: u32,
    last_renewed_at: u64,
    last_engaged: bool,
    last_power: bool,
    last_echo_cancel: bool,
    budget_left: u64,
}

pub(crate) struct CaptureShell {
    channels: usize,
    voice: VoiceChannels,
    sample_rate: f32,
    in_scope: bool,
    processing_mode: bool,
    locked_engaged: bool,
    locked_latency: usize,
    canceller: Option<EchoCanceller>,
    /// The voice's channels, the reference stream's rate and whether it counts on headphones: what
    /// the canceller was built for.
    canceller_format: Option<(usize, u32, bool)>,
    engine: Option<InputEngine>,
    engine_channels: Option<usize>,
    /// The way to 48 kHz and back; `None` for a microphone that is there already.
    bridge: Option<RateBridge>,
    presence: Option<Presence>,
    fifo: Option<FarFifo>,
    far_feed: FarFeed,
    far_rate: u32,
    mic_stamps: StampedStream,
    far_stamps: StampedStream,
    /// The stamps are not used in this lock any more: one of the streams has none to rely on,
    /// and one stream placed by its stamps and the other by its arrival would not meet.
    stamps_off: bool,
    /// What the FIFO had counted when [`Self::watch_starving`] last saw a new packet, and how
    /// many packets in a row have starved it.
    far_watched: FarStats,
    starved: u32,
    /// When the next microphone frame was recorded, while its stream is stamped.
    mic_next: Option<f64>,
    ref_bad: bool,
    /// Whether this lock can cancel echo at all: see [`Self::can_cancel`].
    can_cancel: bool,
    reference_expected: bool,
    ref_present: bool,
    /// The microphone as it came, at the device's rate.
    raw_buf: Vec<f32>,
    /// The voice at 48 kHz: what the canceller and the chain work on.
    core_buf: Vec<f32>,
    /// The processed voice back at the device's rate.
    voice_buf: Vec<f32>,
    /// What leaves, at the device's rate.
    out_buf: Vec<f32>,
    bypass: DelayLine,
    voice_pad: DelayLine,
    current: Source,
    target: Source,
    gain: f32,
    fade_out_step: f32,
    fade_in_step: f32,
    mute_gain: f32,
    mute_step: f32,
    applied_params: Option<InputDspParams>,
    applied_capped: bool,
    rt: RtBlobState,
    frames_total: u64,
    processed_frames: u64,
    echo_cancel_on: bool,
    echo_verdict: EchoVerdict,
    cap_held: bool,
    applied_major: u16,
    applied_minor: u16,
    last_generation: u32,
}

fn fade_frames(rate: f32, seconds: f32) -> usize {
    ((rate.max(1.0) * seconds).round() as usize).max(1)
}

impl CaptureShell {
    /// Allocate the RT-only buffers (non-RT, fallible).
    pub(crate) fn try_new() -> Result<Self, ()> {
        // For more channels, `make_room` allocates at the lock that needs it.
        let len = MAX_QUANTUM_FRAMES * MAX_VOICE_CHANNELS;
        let raw_buf = crossfx_aec::lane::try_filled(len, 0.0_f32)?;
        let core_buf = crossfx_aec::lane::try_filled(len, 0.0_f32)?;
        let voice_buf = crossfx_aec::lane::try_filled(len, 0.0_f32)?;
        let out_buf = crossfx_aec::lane::try_filled(len, 0.0_f32)?;
        let bypass = DelayLine::try_new(MAX_VOICE_CHANNELS)?;
        let voice_pad = DelayLine::try_new(MAX_VOICE_CHANNELS)?;
        Ok(Self {
            channels: 2,
            voice: VoiceChannels::of(2, 0),
            sample_rate: 48_000.0,
            in_scope: true,
            processing_mode: false,
            locked_engaged: false,
            locked_latency: 0,
            canceller: None,
            canceller_format: None,
            engine: None,
            engine_channels: None,
            bridge: None,
            presence: None,
            fifo: None,
            far_feed: FarFeed::new(48_000, 48_000),
            far_rate: CORE_RATE,
            mic_stamps: StampedStream::default(),
            far_stamps: StampedStream::default(),
            stamps_off: false,
            far_watched: FarStats::default(),
            starved: 0,
            mic_next: None,
            ref_bad: false,
            can_cancel: true,
            reference_expected: true,
            ref_present: false,
            raw_buf,
            core_buf,
            voice_buf,
            out_buf,
            bypass,
            voice_pad,
            current: Source::Bypass,
            target: Source::Bypass,
            gain: 1.0,
            fade_out_step: 1.0,
            fade_in_step: 1.0,
            mute_gain: 1.0,
            mute_step: 1.0,
            applied_params: None,
            applied_capped: false,
            rt: RtBlobState::default(),
            frames_total: 0,
            processed_frames: 0,
            echo_cancel_on: false,
            echo_verdict: EchoVerdict::Unknown,
            cap_held: true,
            applied_major: 0,
            applied_minor: 0,
            last_generation: 0,
        })
    }

    /// Configure a lock (non-RT, not processing). `ref_info` is
    /// `(reference present, reference is float32, reference rate, reference channels)`.
    pub(crate) fn lock_format(
        &mut self,
        rate: f32,
        channels: usize,
        mask: u32,
        processing_mode: bool,
        locked_engaged: bool,
        blob: Option<&ApoCaptureBlob>,
        ref_info: (bool, bool, u32, usize),
    ) -> LockInfo {
        let rate_ok = rate.is_finite() && (MIN_RATE..=MAX_RATE).contains(&rate);
        let channels_ok = (1..=MAX_MIC_CHANNELS).contains(&channels);
        let rate = if rate.is_finite() && rate > 0.0 {
            rate
        } else {
            48_000.0
        };
        let rate_u32 = rate.round().max(1.0) as u32;
        let channels = channels.clamp(1, MAX_MIC_CHANNELS);
        let room = self.make_room(channels);
        // Without the room this lock ends below, before anything is processed.
        self.channels = if room { channels } else { 1 };
        self.voice = VoiceChannels::of(self.channels, mask);
        let voice_channels = self.voice.count();
        self.sample_rate = rate;
        self.processing_mode = processing_mode;
        self.in_scope = rate_ok && channels_ok;
        self.locked_engaged = false;
        self.locked_latency = 0;
        self.rt = RtBlobState::default();
        self.applied_params = None;
        self.applied_capped = false;
        self.echo_cancel_on = false;
        self.echo_verdict = EchoVerdict::Unknown;
        self.cap_held = true;
        self.frames_total = 0;
        self.processed_frames = 0;
        self.last_generation = 0;
        self.applied_major = 0;
        self.applied_minor = 0;
        self.fifo = None;
        self.presence = None;
        self.raw_buf.fill(0.0);
        self.core_buf.fill(0.0);
        self.voice_buf.fill(0.0);
        self.bridge = None;
        self.out_buf.fill(0.0);
        self.bypass.clear(self.channels, 0);
        self.voice_pad.clear(voice_channels, 0);
        self.current = Source::Bypass;
        self.target = Source::Bypass;
        self.gain = 1.0;
        self.mute_gain = 1.0;
        self.fade_out_step = 1.0 / fade_frames(rate, FADE_OUT_SECONDS) as f32;
        self.fade_in_step = 1.0 / fade_frames(rate, FADE_IN_SECONDS) as f32;
        self.mute_step = 1.0 / fade_frames(rate, MUTE_SECONDS) as f32;

        let (ref_present, ref_float32, ref_rate, ref_channels) = ref_info;
        self.ref_present = ref_present;
        // The stream is asked for at 48 kHz in one channel. Another rate the canceller can take
        // is no loss; anything else never reaches it.
        let ref_usable =
            ref_present && ref_float32 && ref_channels == 1 && crossfx_aec::takes_rate(ref_rate);
        self.ref_bad = ref_present && !ref_usable;
        self.can_cancel = !self.ref_bad && (ref_present || self.reference_expected);
        let far_rate = if ref_usable { ref_rate } else { CORE_RATE };
        self.far_feed = FarFeed::new(far_rate, CORE_RATE);
        self.far_rate = far_rate;
        self.mic_stamps = StampedStream::default();
        self.far_stamps = StampedStream::default();
        self.stamps_off = false;
        self.far_watched = FarStats::default();
        self.starved = 0;
        self.mic_next = None;

        if !self.in_scope {
            return LockInfo {
                unsupported_format: true,
                ..LockInfo::default()
            };
        }
        if !processing_mode || !locked_engaged {
            return LockInfo::default();
        }

        if !room {
            return LockInfo {
                out_of_memory: true,
                ..LockInfo::default()
            };
        }

        // Build/reuse the echo canceller once per format (headroom probe first).
        let headphones = blob.is_some_and(|blob| blob.headphones);
        if self.canceller_format != Some((voice_channels, far_rate, headphones)) {
            #[cfg(feature = "test-hooks")]
            if crate::test_hooks::take_oom_arm() {
                return LockInfo {
                    out_of_memory: true,
                    ..LockInfo::default()
                };
            }
            if crossfx_aec::probe_headroom().is_err() {
                return LockInfo {
                    out_of_memory: true,
                    ..LockInfo::default()
                };
            }
            let config = AecConfig {
                render_sample_rate: far_rate,
                headphones,
                ..AecConfig::new(CORE_RATE, voice_channels, 1)
            };
            match EchoCanceller::new(config) {
                Ok(c) => {
                    self.canceller = Some(c);
                    self.canceller_format = Some((voice_channels, far_rate, headphones));
                }
                Err(_) => {
                    self.canceller = None;
                    self.canceller_format = None;
                    return LockInfo {
                        out_of_memory: true,
                        ..LockInfo::default()
                    };
                }
            }
        }
        if self.engine_channels != Some(voice_channels) {
            match InputEngine::try_new(CORE_RATE as f32, MAX_QUANTUM_FRAMES, voice_channels) {
                Ok(e) => {
                    self.engine = Some(e);
                    self.engine_channels = Some(voice_channels);
                }
                Err(()) => {
                    self.engine = None;
                    self.engine_channels = None;
                    return LockInfo {
                        out_of_memory: true,
                        ..LockInfo::default()
                    };
                }
            }
        }
        if rate_u32 != CORE_RATE {
            let most = MAX_QUANTUM_FRAMES;
            match RateBridge::try_new(rate_u32, CORE_RATE, voice_channels, most, most) {
                Ok(bridge) => self.bridge = Some(bridge),
                Err(()) => {
                    return LockInfo {
                        out_of_memory: true,
                        ..LockInfo::default()
                    };
                }
            }
        }
        let aec_latency = self
            .canceller
            .as_ref()
            .map_or(0, EchoCanceller::latency_frames);
        if let (Some(engine), Some(blob)) = (self.engine.as_mut(), blob) {
            let params = capped_params(&blob.params, true, true);
            engine.apply(&params);
            self.applied_params = Some(params);
            self.applied_capped = true;
        }
        let total_latency = self.chain_latency();
        if total_latency >= MAX_LATENCY_FRAMES {
            return LockInfo {
                unsupported_format: true,
                ..LockInfo::default()
            };
        }
        let packet = (far_rate / 100) as usize;
        let read = (CORE_RATE / 100) as usize;
        let far_fifo = match FarFifo::try_new(1, far_rate, packet, read, false) {
            Ok(f) => f,
            Err(()) => {
                return LockInfo {
                    out_of_memory: true,
                    ..LockInfo::default()
                };
            }
        };
        // The same delay hint for the canceller and the presence test's initial lag: the far
        // FIFO's fill and the packed reference format set it; a device or reference change
        // (new lock) updates it with `set_stream_delay_ms` without resetting the canceller.
        let hint = delay_hint_ms(
            CAPTURE_RENDER_LATENCY,
            far_fifo.set_point() / self.far_feed.nominal(),
            CORE_RATE,
        );
        if let Some(canceller) = self.canceller.as_mut() {
            canceller.set_stream_delay_ms(hint);
            match Presence::try_new(CORE_RATE, voice_channels, far_rate, 1, aec_latency, hint) {
                Ok(p) => self.presence = Some(p),
                Err(()) => {
                    return LockInfo {
                        out_of_memory: true,
                        ..LockInfo::default()
                    };
                }
            }
        }
        self.fifo = Some(far_fifo);
        self.echo_cancel_on = false;
        self.cap_held = self.can_cancel;
        self.echo_verdict = EchoVerdict::Unknown;
        self.bypass.clear(channels, total_latency);
        self.voice_pad.clear(voice_channels, aec_latency);
        self.locked_latency = total_latency;
        self.locked_engaged = true;
        self.current = match blob {
            Some(b) => self.source_for(b.echo_cancel),
            None => Source::Bypass,
        };
        self.target = self.current;
        self.gain = 1.0;
        LockInfo {
            unsupported_format: false,
            out_of_memory: false,
            latency_frames: total_latency,
            locked_engaged: true,
        }
    }

    /// Buffers for a device of `channels` channels (non-RT); `false` when there is no memory.
    fn make_room(&mut self, channels: usize) -> bool {
        let len = MAX_QUANTUM_FRAMES * channels;
        if self.raw_buf.len() >= len {
            return true;
        }
        let room = (|| {
            let raw_buf = crossfx_aec::lane::try_filled(len, 0.0_f32)?;
            let out_buf = crossfx_aec::lane::try_filled(len, 0.0_f32)?;
            Ok::<_, ()>((raw_buf, out_buf, DelayLine::try_new(channels)?))
        })();
        let Ok((raw_buf, out_buf, bypass)) = room else {
            return false;
        };
        (self.raw_buf, self.out_buf, self.bypass) = (raw_buf, out_buf, bypass);
        true
    }

    /// The latency of the canceller, of the voice chain as it is set now and of the way to their
    /// rate and back, in frames of the device.
    fn chain_latency(&self) -> usize {
        let canceller = self.canceller.as_ref();
        let engine = self.engine.as_ref();
        let core = canceller.map_or(0, EchoCanceller::latency_frames)
            + engine.map_or(0, InputEngine::latency_frames);
        match self.bridge.as_ref() {
            Some(bridge) => bridge.latency() + bridge.device_frames(core),
            None => core,
        }
    }

    /// The source an engaged blob asks for. A reference stream that is missing or that the
    /// canceller cannot take costs the echo cancelling only: the voice chain runs without it.
    const fn source_for(&self, echo_cancel: bool) -> Source {
        if echo_cancel && self.can_cancel {
            Source::Full
        } else {
            Source::VoiceOnly
        }
    }

    /// The most frames one [`Self::process_raw`] takes at the locked rate.
    pub(crate) fn most_frames(&self) -> usize {
        self.bridge
            .as_ref()
            .map_or(MAX_QUANTUM_FRAMES, RateBridge::max_device)
    }

    /// Run one chunk of up to [`Self::most_frames`] frames from `input` to `output` through the
    /// engaged lock. The caller guarantees the buffers hold `frames * channels` f32 samples and
    /// that this is an engaged, in-scope lock (`locked_engaged()`), so the chunk is processed
    /// internally and the output written without aliasing input. Returns whether any output
    /// sample is non-zero (the silent-input tail rule).
    pub(crate) unsafe fn process_raw(
        &mut self,
        input: *const f32,
        output: *mut f32,
        frames: usize,
        silent: bool,
        blob: &ApoCaptureBlob,
        now_secs: f64,
    ) -> bool {
        let ch = self.channels.max(1);
        let total = frames * ch;
        if total == 0 {
            return false;
        }
        // RT lease budget (plain arithmetic).
        if !self.rt.has_blob
            || blob.generation != self.rt.last_generation
            || blob.renewed_at != self.rt.last_renewed_at
            || blob.engaged != self.rt.last_engaged
            || blob.params.power != self.rt.last_power
            || blob.echo_cancel != self.rt.last_echo_cancel
        {
            self.rt.has_blob = true;
            self.rt.last_generation = blob.generation;
            self.rt.last_renewed_at = blob.renewed_at;
            self.rt.last_engaged = blob.engaged;
            self.rt.last_power = blob.params.power;
            self.rt.last_echo_cancel = blob.echo_cancel;
            self.rt.budget_left = blob.budget_frames;
        }
        self.last_generation = blob.generation;
        self.applied_major = APO_CAPTURE_BLOB_MAJOR;
        self.applied_minor = APO_CAPTURE_BLOB_KNOWN_MINOR;

        let want_processing = blob.engaged && blob.params.power;
        let desired = want_processing && self.rt.budget_left >= frames as u64;
        if desired {
            self.rt.budget_left -= frames as u64;
        } else if want_processing {
            self.rt.budget_left = 0;
        }
        self.echo_cancel_on = desired && blob.echo_cancel && self.can_cancel;
        if !self.can_cancel {
            self.cap_held = false;
            self.echo_verdict = EchoVerdict::Unknown;
        }
        let target = if desired {
            self.source_for(blob.echo_cancel)
        } else {
            Source::Bypass
        };
        self.target = target;
        if self.gain <= 0.0 && self.current != target {
            self.current = target;
        }
        let cap = self.echo_cancel_on && self.cap_held;
        let params = capped_params(&blob.params, blob.echo_cancel, cap);
        if self.applied_params != Some(params) || self.applied_capped != cap {
            if let Some(engine) = self.engine.as_mut() {
                engine.apply(&params);
            }
            self.applied_params = Some(params);
            self.applied_capped = cap;
        }
        // The denoiser and the dereverberation add to the chain's latency when they are switched
        // on. Windows was told the latency of the lock and cannot be told another, but the
        // unprocessed sound can stay in step with the processed: it moves while it is not heard.
        if self.current != Source::Bypass {
            self.bypass.set_depth(self.chain_latency());
        }

        // Load the raw input into `raw_buf` (zeros when the input is silent or null).
        if silent || input.is_null() {
            self.raw_buf[..total].fill(0.0);
        } else {
            // SAFETY: caller guarantees `frames * channels` readable f32 samples at `input`.
            unsafe { core::ptr::copy_nonoverlapping(input, self.raw_buf.as_mut_ptr(), total) };
        }
        let voice_ch = self.voice.count();
        let voice_total = frames * voice_ch;
        let raw = &self.raw_buf[..total];
        if self.voice.is_all_of(ch) {
            self.voice_buf[..total].copy_from_slice(raw);
        } else {
            self.voice.take(ch, raw, &mut self.voice_buf[..voice_total]);
        }
        // The bridge runs whatever is heard, so that its frame counts never start anew.
        let voice = &self.voice_buf[..voice_total];
        let (core_frames, core_behind) = match self.bridge.as_mut() {
            Some(bridge) => (
                bridge.enter(voice, frames, &mut self.core_buf),
                bridge.core_behind(),
            ),
            None => {
                self.core_buf[..voice_total].copy_from_slice(voice);
                (frames, 0.0)
            }
        };
        let core_total = core_frames * voice_ch;
        // When this chunk's last frame was recorded: by its stamp, or taken for now.
        self.mic_next = self
            .mic_next
            .map(|first| first + frames as f64 / f64::from(self.sample_rate));
        let mic_end = self.mic_next.unwrap_or(now_secs);

        // Feed the far end for this microphone block before the microphone reaches the canceller.
        if (self.current == Source::Full || target == Source::Full)
            && let Some(fifo) = self.fifo.as_mut()
        {
            self.far_feed.pieces(core_frames, |now_frames, behind| {
                let recorded = mic_end - behind - core_behind;
                let far = fifo.read(now_secs, Some(recorded), now_frames);
                if let Some(presence) = self.presence.as_mut() {
                    presence.far(far);
                }
                if let Some(canceller) = self.canceller.as_mut() {
                    canceller.analyze_render(far);
                }
            });
        }

        // Bypass path: always advance the locked-latency delay line with the raw input.
        self.out_buf[..total].copy_from_slice(&self.raw_buf[..total]);
        self.bypass
            .process_in_place(&mut self.out_buf[..total], frames);

        let producing = self.current;
        if producing == Source::Bypass {
            self.core_buf[..core_total].fill(0.0);
        } else {
            if producing == Source::Full {
                if let Some(presence) = self.presence.as_mut() {
                    presence.capture_in(&self.core_buf[..core_total]);
                }
                if let Some(canceller) = self.canceller.as_mut() {
                    canceller.process_capture(&mut self.core_buf[..core_total]);
                }
                if let Some(presence) = self.presence.as_mut() {
                    presence.capture_out(&self.core_buf[..core_total]);
                }
                if let Some(engine) = self.engine.as_mut() {
                    engine.set_behind_canceller(true);
                    engine.process(&mut self.core_buf[..core_total], voice_ch);
                }
                self.processed_frames = self.processed_frames.saturating_add(frames as u64);
            } else {
                if let Some(engine) = self.engine.as_mut() {
                    engine.set_behind_canceller(false);
                    engine.process(&mut self.core_buf[..core_total], voice_ch);
                }
                self.voice_pad
                    .process_in_place(&mut self.core_buf[..core_total], core_frames);
                self.processed_frames = self.processed_frames.saturating_add(frames as u64);
            }
        }
        match self.bridge.as_mut() {
            Some(bridge) => {
                let core = &self.core_buf[..core_total];
                bridge.leave(core, core_frames, &mut self.voice_buf[..voice_total]);
            }
            None => self.voice_buf[..voice_total].copy_from_slice(&self.core_buf[..voice_total]),
        }
        if producing != Source::Bypass {
            let voice = &self.voice_buf[..voice_total];
            if self.voice.is_all_of(ch) {
                self.out_buf[..total].copy_from_slice(voice);
            } else {
                self.voice.put(ch, voice, &mut self.out_buf[..total]);
            }
            // Mute ramp on processed sources only (bypass stays bit-exact).
            let want_muted = blob.params.mute;
            for f in 0..frames {
                if want_muted {
                    self.mute_gain = (self.mute_gain - self.mute_step).max(0.0);
                } else {
                    self.mute_gain = (self.mute_gain + self.mute_step).min(1.0);
                }
                let pos = f * ch;
                for c in 0..ch {
                    self.out_buf[pos + c] *= self.mute_gain;
                }
            }
        }

        // Dip fade and switch.
        if self.current != target {
            let mut zero_from = frames;
            for f in 0..frames {
                self.gain = (self.gain - self.fade_out_step).max(0.0);
                let pos = f * ch;
                if self.gain <= 0.0 {
                    zero_from = zero_from.min(f);
                }
                for c in 0..ch {
                    self.out_buf[pos + c] *= self.gain;
                }
            }
            if zero_from < frames {
                self.out_buf[zero_from * ch..total].fill(0.0);
            }
            if self.gain <= 0.0 {
                self.current = target;
            }
        } else if self.gain < 1.0 {
            for f in 0..frames {
                self.gain = (self.gain + self.fade_in_step).min(1.0);
                let pos = f * ch;
                for c in 0..ch {
                    self.out_buf[pos + c] *= self.gain;
                }
            }
        }

        let any_nonzero = self.out_buf[..total].iter().any(|&s| s != 0.0);
        if !output.is_null() {
            // SAFETY: caller guarantees `frames * channels` writable f32 samples at `output`.
            unsafe { core::ptr::copy_nonoverlapping(self.out_buf.as_ptr(), output, total) };
        }
        if !silent && self.gain <= 0.0 {
            // intentionally silent during the dip; still valid data (zeros)
        }
        self.frames_total = self.frames_total.saturating_add(frames as u64);

        if self.can_cancel
            && let (Some(canceller), Some(presence)) =
                (self.canceller.as_ref(), self.presence.as_mut())
        {
            let stats = canceller.stats();
            presence.set_lag(stats.delay_ms);
            let verdict = presence.verdict();
            self.cap_held = verdict.cap_held;
            self.echo_verdict = echo_verdict_of(&verdict);
        }
        any_nonzero
    }

    /// Start one `APOProcess` of `frames` microphone frames whose first was recorded at `first`,
    /// as far as Windows says (RT). Comes before the reference packets that wait for it.
    pub(crate) fn begin_block(&mut self, now_secs: f64, first: Option<f64>, frames: usize) {
        let length = frames as f64 / f64::from(self.sample_rate);
        let first = self.mic_stamps.check(now_secs, first, length);
        self.stamps_off |= self.mic_stamps.given_up();
        self.watch_starving();
        self.mic_next = first.filter(|_| !self.stamps_off);
    }

    /// Give the stamps up when they starve the canceller of its reference (RT).
    ///
    /// The FIFO holds so much of the reference and no more. If the reference's stamps lie further
    /// behind the microphone's than that, every read comes before the packet it is for: it gets
    /// zeros, and the packet, late for its place, is dropped for the most part. Nothing ends that
    /// while packets keep coming. Placed by when they came, as in 1.2, the streams do meet.
    ///
    /// Short reads alone are no sign: a FIFO that lacks a few frames at every read and gets them
    /// from the packet after it loses nothing.
    fn watch_starving(&mut self) {
        let Some(stats) = self.fifo.as_ref().map(FarFifo::stats) else {
            return;
        };
        let before = self.far_watched;
        if self.stamps_off || stats.packets == before.packets {
            return;
        }
        // From one packet to the next, however many blocks lie between them.
        self.far_watched = stats;
        if stats.late_frames > before.late_frames && stats.dropped_frames > before.dropped_frames {
            self.starved += 1;
            self.stamps_off = self.starved >= STARVED_PACKETS;
        } else {
            self.starved = 0;
        }
    }

    /// Feed one drained reference packet, its first frame recorded at `first_secs`, into the
    /// `FarFifo` (RT).
    pub(crate) fn arrived_far(
        &mut self,
        now_secs: f64,
        first_secs: Option<f64>,
        frames: usize,
        samples: Option<&[u8]>,
    ) {
        if self.ref_bad {
            return;
        }
        let length = frames as f64 / f64::from(self.far_rate);
        let first = self.far_stamps.check(now_secs, first_secs, length);
        if self.far_stamps.given_up() {
            self.stamps_off = true;
            self.mic_next = None;
        }
        // The FIFO wants the last frame's time.
        let recorded = first
            .filter(|_| self.mic_next.is_some())
            .map(|first| first + length);
        if let Some(fifo) = self.fifo.as_mut() {
            fifo.arrived(now_secs, recorded, frames, samples, false);
        }
    }

    /// How the two streams meet so far in this lock.
    pub(crate) fn far_diagnostics(&self) -> FarDiagnostics {
        FarDiagnostics {
            stamps_used: !self.stamps_off && self.mic_stamps.seen && self.far_stamps.seen,
            mic_age: self.mic_stamps.age,
            far_age: self.far_stamps.age,
            stats: self.fifo.as_ref().map(FarFifo::stats).unwrap_or_default(),
        }
    }

    /// What the voice chain measures, or `None` while it is not heard (RT). `pid`, `lock_serial`
    /// and `written_at` are the writer's.
    pub(crate) fn meters(&self) -> Option<ApoCaptureMeters> {
        let engine = self.engine.as_ref()?;
        if !self.locked_engaged || self.current == Source::Bypass {
            return None;
        }
        let mut meters = engine.meters();
        // The delay of the whole effect, not of the voice chain alone, at the rate they are in.
        let latency = self.locked_latency as f64 * f64::from(CORE_RATE);
        meters.latency_frames = (latency / f64::from(self.sample_rate)).round() as u32;
        let far = self.far_diagnostics();
        let micros = |age: Option<f64>| (age.unwrap_or(0.0) * 1e6) as i32;
        Some(ApoCaptureMeters {
            echo_verdict: self.echo_verdict,
            echo_cancel: self.echo_cancel_on,
            meters,
            alignment: CaptureAlignment {
                stamps_used: far.stamps_used,
                mic_age_us: micros(far.mic_age),
                reference_age_us: micros(far.far_age),
                packets: far.stats.packets,
                gap_frames: far.stats.gap_frames,
                late_frames: far.stats.late_frames,
                dropped_frames: far.stats.dropped_frames,
                jumps: far.stats.jumps,
                delay_ms: self
                    .canceller
                    .as_ref()
                    .filter(|_| self.echo_cancel_on)
                    .and_then(|canceller| canceller.stats().delay_ms),
            },
            ..ApoCaptureMeters::default()
        })
    }

    /// Clear per-lock state at unlock; the canceller and engine stay for the next lock.
    pub(crate) fn note_unlocked(&mut self) {
        self.frames_total = 0;
        self.processed_frames = 0;
        self.locked_engaged = false;
        self.locked_latency = 0;
        self.echo_cancel_on = false;
    }

    pub(crate) const fn frames_total(&self) -> u64 {
        self.frames_total
    }
    pub(crate) const fn processed_frames(&self) -> u64 {
        self.processed_frames
    }
    pub(crate) const fn applied_major(&self) -> u16 {
        self.applied_major
    }
    pub(crate) const fn applied_minor(&self) -> u16 {
        self.applied_minor
    }
    pub(crate) const fn last_generation(&self) -> u32 {
        self.last_generation
    }
    pub(crate) const fn budget_left(&self) -> u64 {
        self.rt.budget_left
    }
    pub(crate) const fn echo_cancel_on(&self) -> bool {
        self.echo_cancel_on
    }
    pub(crate) const fn echo_verdict(&self) -> EchoVerdict {
        self.echo_verdict
    }
    pub(crate) const fn cap_held(&self) -> bool {
        self.cap_held
    }
    pub(crate) const fn latency_frames(&self) -> usize {
        self.locked_latency
    }
    pub(crate) const fn locked_engaged(&self) -> bool {
        self.locked_engaged
    }
    pub(crate) const fn in_scope(&self) -> bool {
        self.in_scope
    }
    pub(crate) const fn processing_mode(&self) -> bool {
        self.processing_mode
    }
    pub(crate) const fn channels(&self) -> usize {
        self.channels
    }
    pub(crate) const fn sample_rate(&self) -> f32 {
        self.sample_rate
    }
    pub(crate) const fn reference_bad(&self) -> bool {
        self.ref_bad
    }
    /// Whether the next locks may count on a reference stream even where none was added yet. The
    /// object of a RAW mode may not: Windows gives RAW streams none, which is no fault, and
    /// without echo cancelling there is no reason to hold the makeup gain back for it.
    pub(crate) const fn expect_reference(&mut self, expected: bool) {
        self.reference_expected = expected;
    }
    /// Whether this lock can cancel echo, if asked: it has a reference stream the canceller can
    /// take, or may still count on one.
    pub(crate) const fn can_cancel(&self) -> bool {
        self.can_cancel
    }
    pub(crate) const fn reference_present(&self) -> bool {
        self.ref_present
    }

    /// The canceller's current stream delay hint (tests/diagnostics).
    #[allow(dead_code)]
    pub(crate) fn delay_hint_ms(&self) -> Option<u32> {
        self.canceller
            .as_ref()
            .and_then(EchoCanceller::delay_hint_ms)
    }

    /// The presence test's current initial/learned lag (tests/diagnostics).
    #[allow(dead_code)]
    pub(crate) fn presence_lag_ms(&self) -> u32 {
        self.presence.as_ref().map_or(0, Presence::lag_ms)
    }
}

fn echo_verdict_of(verdict: &Verdict) -> EchoVerdict {
    match verdict.echo_heard {
        Some(true) => {
            if verdict.echo_removed == Some(true) {
                EchoVerdict::Removed
            } else {
                EchoVerdict::Heard
            }
        }
        Some(false) => EchoVerdict::Absent,
        None => EchoVerdict::Unknown,
    }
}

fn capped_params(
    params: &InputDspParams,
    canceller_active: bool,
    cap_held: bool,
) -> InputDspParams {
    if canceller_active && cap_held {
        InputDspParams {
            makeup_db: ECHO_GAIN_POLICY.capped_makeup_db(params.makeup_db),
            ..*params
        }
    } else {
        *params
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossfx_core::apo::APO_LEASE_MS;

    fn blob(engaged: bool, _rate: u32) -> ApoCaptureBlob {
        ApoCaptureBlob {
            engaged,
            generation: 1,
            renewed_at: 100_000_000,
            lease_ms: APO_LEASE_MS,
            echo_cancel: false,
            params: InputDspParams {
                rnnoise: false,
                ..InputDspParams::default()
            },
            minor: 0,
            meters: false,
            headphones: false,
            budget_frames: 480_000,
        }
    }

    #[test]
    fn disengaged_lock_passes_through_latency_zero() {
        let mut shell = CaptureShell::try_new().expect("shell");
        let info = shell.lock_format(48_000.0, 1, 4, true, false, None, (false, false, 0, 1));
        assert_eq!(info.latency_frames, 0);
        assert!(!info.locked_engaged);
        assert!(!info.unsupported_format);
        assert!(!info.out_of_memory);
    }

    /// The canceller lives through the locks of one format, and is built anew for headphones.
    #[test]
    fn a_lock_takes_the_word_on_headphones() {
        let mut shell = CaptureShell::try_new().expect("shell");
        let speakers = blob(true, 48_000);
        let headphones = ApoCaptureBlob {
            headphones: true,
            ..speakers
        };
        for (blob, worn) in [(speakers, false), (headphones, true), (speakers, false)] {
            let now = blob.published_at(blob.renewed_at, 48_000);
            let info = shell.lock_format(
                48_000.0,
                1,
                4,
                true,
                true,
                Some(&now),
                (true, true, 48_000, 1),
            );
            assert!(info.locked_engaged, "{info:?}");
            let canceller = shell.canceller.as_ref().expect("canceller");
            assert_eq!(canceller.config().headphones, worn);
        }
    }

    #[test]
    fn unsupported_format_is_flagged_in_scope_false() {
        let mut shell = CaptureShell::try_new().expect("shell");
        let info = shell.lock_format(7_999.0, 1, 4, true, false, None, (false, false, 0, 1));
        assert!(info.unsupported_format);
        assert_eq!(info.latency_frames, 0);
        assert!(!shell.in_scope());
    }

    #[test]
    fn engaged_lock_holds_latency_and_processed_output_is_finite() {
        let mut shell = CaptureShell::try_new().expect("shell");
        let b = blob(true, 48_000);
        let eff = b.published_at(b.renewed_at, 48_000);
        let info = shell.lock_format(48_000.0, 1, 4, true, true, Some(&eff), (false, false, 0, 1));
        assert!(!info.out_of_memory, "{info:?}");
        assert!(info.locked_engaged);
        // AEC latency plus engine latency is held for this lock.
        assert!(info.latency_frames > 900);
        let input = vec![0.1_f32; 480];
        let mut output = vec![0.0_f32; 480];
        let mut blob_now = eff;
        blob_now.budget_frames = 480_000;
        let mut any_nonzero = false;
        for block in 0..40 {
            output.fill(0.0);
            let nz = unsafe {
                shell.process_raw(
                    input.as_ptr(),
                    output.as_mut_ptr(),
                    480,
                    false,
                    &blob_now,
                    1.0 + f64::from(block) * 0.01,
                )
            };
            assert!(output.iter().all(|s| s.is_finite()));
            any_nonzero |= nz;
        }
        assert!(
            any_nonzero,
            "processed voice chain output appears after latency"
        );
    }

    #[test]
    fn engaged_lock_sets_the_delay_hint_and_presence_lag_and_updates_on_reference_change() {
        let mut shell = CaptureShell::try_new().expect("shell");
        let b = blob(true, 48_000);
        let eff = b.published_at(b.renewed_at, 48_000);
        let info = shell.lock_format(48_000.0, 1, 4, true, true, Some(&eff), (false, false, 0, 1));
        assert!(info.locked_engaged, "{info:?}");
        let fifo = FarFifo::try_new(1, 48_000, 480, 480, false).expect("fifo");
        let feed = FarFeed::new(48_000, 48_000);
        let hint = delay_hint_ms(
            CAPTURE_RENDER_LATENCY,
            fifo.set_point() / feed.nominal(),
            48_000,
        );
        assert_eq!(shell.delay_hint_ms(), Some(hint));
        assert_eq!(shell.presence_lag_ms(), hint);

        // A reference change (next lock) recomputes and sets the hint again without resetting
        // the canceller; the presence test starts with the same new hint. Sabotage the hint
        // first so the test proves `lock_format` calls `set_stream_delay_ms` on the kept
        // canceller.
        shell
            .canceller
            .as_mut()
            .expect("canceller")
            .set_stream_delay_ms(77);
        assert_eq!(shell.delay_hint_ms(), Some(77));
        let info = shell.lock_format(
            48_000.0,
            1,
            4,
            true,
            true,
            Some(&eff),
            (true, true, 44_100, 1),
        );
        assert!(info.locked_engaged, "{info:?}");
        let fifo = FarFifo::try_new(1, 44_100, 441, 480, false).expect("fifo");
        let feed = FarFeed::new(44_100, 48_000);
        let new_hint = delay_hint_ms(
            CAPTURE_RENDER_LATENCY,
            fifo.set_point() / feed.nominal(),
            48_000,
        );
        assert_eq!(shell.delay_hint_ms(), Some(new_hint));
        assert_eq!(shell.presence_lag_ms(), new_hint);
        // The canceller takes a reference at another rate than its own.
        assert!(!shell.reference_bad());
    }

    #[test]
    fn wrong_reference_format_keeps_echo_cancel_and_cap_false_after_processing() {
        let mut shell = CaptureShell::try_new().expect("shell");
        let mut b = blob(true, 48_000);
        b.echo_cancel = true;
        let eff = b.published_at(b.renewed_at, 48_000);
        let info = shell.lock_format(
            48_000.0,
            1,
            4,
            true,
            true,
            Some(&eff),
            (true, true, 48_000, 2),
        );
        assert!(info.locked_engaged, "{info:?}");
        assert!(shell.reference_bad());
        assert!(!shell.echo_cancel_on());
        assert!(!shell.cap_held());
        let input = vec![0.1_f32; 480];
        let mut output = vec![0.0_f32; 480];
        let mut blob_now = eff;
        blob_now.echo_cancel = true;
        blob_now.budget_frames = 480_000;
        let _ = unsafe {
            shell.process_raw(
                input.as_ptr(),
                output.as_mut_ptr(),
                480,
                false,
                &blob_now,
                1.0,
            )
        };
        assert!(
            !shell.echo_cancel_on() && !shell.cap_held(),
            "a wrong-format reference never claims echo cancellation or the cap"
        );
        assert!(output.iter().all(|s| s.is_finite()));
        // Correct reference format: after the next lock/process the canceller can run again.
        let info = shell.lock_format(
            48_000.0,
            1,
            4,
            true,
            true,
            Some(&eff),
            (true, true, 48_000, 1),
        );
        assert!(info.locked_engaged);
        assert!(!shell.reference_bad());
        let _ = unsafe {
            shell.process_raw(
                input.as_ptr(),
                output.as_mut_ptr(),
                480,
                false,
                &blob_now,
                2.0,
            )
        };
        assert!(shell.echo_cancel_on());
    }

    #[test]
    fn mid_lock_echo_cancel_toggle_switches_sources_and_keeps_the_locked_latency() {
        let mut shell = CaptureShell::try_new().expect("shell");
        let mut b = blob(true, 48_000);
        b.echo_cancel = true;
        let eff = b.published_at(b.renewed_at, 48_000);
        let info = shell.lock_format(
            48_000.0,
            1,
            4,
            true,
            true,
            Some(&eff),
            (true, true, 48_000, 1),
        );
        assert!(!info.out_of_memory && info.locked_engaged, "{info:?}");
        let locked_latency = info.latency_frames;
        assert!(locked_latency > 900);
        let input = vec![0.05_f32; 480];
        let mut output = vec![0.0_f32; 480];
        let mut blob_now = eff;
        blob_now.budget_frames = 480_000;
        let _ = unsafe {
            shell.process_raw(
                input.as_ptr(),
                output.as_mut_ptr(),
                480,
                false,
                &blob_now,
                1.0,
            )
        };
        assert!(shell.echo_cancel_on(), "echo cancellation on at the lock");
        assert!(output.iter().all(|s| s.is_finite()));
        // The owner switches echo cancellation off mid-lock: the canceller is bypassed (voice
        // chain only) but the lock keeps its latency and the output stays finite.
        blob_now.echo_cancel = false;
        let _ = unsafe {
            shell.process_raw(
                input.as_ptr(),
                output.as_mut_ptr(),
                480,
                false,
                &blob_now,
                2.0,
            )
        };
        assert!(!shell.echo_cancel_on());
        assert!(output.iter().all(|s| s.is_finite()));
        assert_eq!(locked_latency, info.latency_frames);
        // Switching it back on within the same lock brings the canceller in again.
        blob_now.echo_cancel = true;
        let _ = unsafe {
            shell.process_raw(
                input.as_ptr(),
                output.as_mut_ptr(),
                480,
                false,
                &blob_now,
                3.0,
            )
        };
        assert!(shell.echo_cancel_on());
        assert!(output.iter().all(|s| s.is_finite()));
        assert!(shell.in_scope());
        assert_eq!(locked_latency, info.latency_frames);
    }

    /// R1-8: the denoiser delays the voice by 20 ms more once it is switched on, and the
    /// unprocessed sound that takes its place on a disengage must be as late, or it jumps.
    #[test]
    fn the_unprocessed_sound_follows_the_chains_latency_within_a_lock() {
        let mut shell = CaptureShell::try_new().expect("shell");
        let mut eff = blob(true, 48_000).published_at(100_000_000, 48_000);
        eff.budget_frames = u64::MAX;
        let info = shell.lock_format(48_000.0, 1, 4, true, true, Some(&eff), (false, false, 0, 1));
        assert!(info.locked_engaged, "{info:?}");
        let mut time = 1.0;
        let mut sent = Vec::new();
        let mut got = Vec::new();
        let mut run = |shell: &mut CaptureShell, blob: &ApoCaptureBlob, blocks: usize| {
            for _ in 0..blocks {
                // Every sample is another number: a delay is seen to the frame.
                let start = sent.len();
                sent.extend((start..start + 480).map(|n| n as f32 * 1e-6));
                let mut output = [0.0_f32; 480];
                let input = &sent[start..];
                time += 0.01;
                let _ = unsafe {
                    shell.process_raw(input.as_ptr(), output.as_mut_ptr(), 480, false, blob, time)
                };
                got.extend_from_slice(&output);
            }
        };
        run(&mut shell, &eff, 10);
        eff.params.rnnoise = true;
        run(&mut shell, &eff, 20);
        eff.engaged = false;
        run(&mut shell, &eff, 20);
        let last = sent.len() - 1;
        assert_eq!(got[last], sent[last - info.latency_frames - 960]);
        assert_eq!(
            shell.latency_frames(),
            info.latency_frames,
            "as told at the lock"
        );
    }

    /// Lock for echo cancelling at 48 kHz with a reference stream at 48 kHz.
    fn locked_with_reference() -> (CaptureShell, ApoCaptureBlob) {
        let mut shell = CaptureShell::try_new().expect("shell");
        let mut eff = blob(true, 48_000).published_at(100_000_000, 48_000);
        eff.echo_cancel = true;
        eff.budget_frames = u64::MAX;
        let reference = (true, true, 48_000, 1);
        let info = shell.lock_format(48_000.0, 1, 4, true, true, Some(&eff), reference);
        assert!(info.locked_engaged, "{info:?}");
        (shell, eff)
    }

    /// One 10 ms block of both streams, whose stamps lie `mic_age` and `far_age` before now.
    fn stamped_block(
        shell: &mut CaptureShell,
        blob: &ApoCaptureBlob,
        now: f64,
        mic_age: Option<f64>,
        far_age: Option<f64>,
    ) {
        shell.begin_block(now, mic_age.map(|age| now - age), 480);
        shell.arrived_far(now, far_age.map(|age| now - age), 480, Some(&[0; 480 * 4]));
        let mut output = [0.0_f32; 480];
        let input = [0.0_f32; 480];
        unsafe {
            shell.process_raw(input.as_ptr(), output.as_mut_ptr(), 480, false, blob, now);
        }
    }

    /// R1-3: a gap in the stamped reference is filled, which only the stamps can tell.
    #[test]
    fn a_gap_in_the_stamped_reference_is_filled() {
        let (mut shell, blob) = locked_with_reference();
        for block in 0..100 {
            let now = 1.0 + f64::from(block) * 0.01;
            // Two packets are lost, their time with them.
            if (50..52).contains(&block) {
                shell.begin_block(now, Some(now - 0.018), 480);
                let mut output = [0.0_f32; 480];
                let input = [0.0_f32; 480];
                let _ = unsafe {
                    shell.process_raw(input.as_ptr(), output.as_mut_ptr(), 480, false, &blob, now)
                };
                continue;
            }
            stamped_block(&mut shell, &blob, now, Some(0.018), Some(0.012));
        }
        let told = shell.far_diagnostics();
        assert!(told.stamps_used, "{told:?}");
        assert!((told.mic_age.expect("microphone") - 0.018).abs() < 1e-6);
        assert!((told.far_age.expect("reference") - 0.012).abs() < 1e-6);
        assert_eq!(told.stats.packets, 98);
        assert_eq!(told.stats.dropped_frames, 0, "{told:?}");
        assert!(
            told.stats.gap_frames + told.stats.late_frames > 0,
            "{told:?}"
        );
    }

    /// Stamps that cannot be true leave everything as it was in 1.2: both streams are placed by
    /// when they came.
    #[test]
    fn implausible_stamps_fall_back_to_the_time_of_arrival() {
        for (mic_age, far_age) in [
            // The end of the packet in the future: the stamp is not the first frame's.
            (Some(0.002), Some(0.012)),
            (Some(0.018), Some(-0.020)),
            // Seconds old, not a time at all, none.
            (Some(0.018), Some(5.0)),
            (Some(f64::NAN), Some(0.012)),
            (None, Some(0.012)),
            (Some(0.018), None),
        ] {
            let (mut shell, blob) = locked_with_reference();
            let (mut plain, _) = locked_with_reference();
            for block in 0..40 {
                let now = 1.0 + f64::from(block) * 0.01;
                stamped_block(&mut shell, &blob, now, mic_age, far_age);
                stamped_block(&mut plain, &blob, now, None, None);
            }
            let told = shell.far_diagnostics();
            assert!(!told.stamps_used, "{mic_age:?} {far_age:?}: {told:?}");
            assert_eq!(told.stats, plain.far_diagnostics().stats);
        }
    }

    /// Run 10 ms blocks whose stamps lie `ages(block)` before now, the microphone's and the
    /// reference's, after five blocks in which the reference has not come yet: the FIFO is full
    /// when its first packet does. Returns the zeros the reads were short of in the last blocks,
    /// from `settled` on.
    fn late_after(
        shell: &mut CaptureShell,
        blob: &ApoCaptureBlob,
        settled: u32,
        ages: impl Fn(u32) -> (Option<f64>, Option<f64>),
    ) -> u64 {
        let mut before = 0;
        for block in 0..150 {
            let now = 1.0 + f64::from(block) * 0.01;
            let (mic_age, far_age) = ages(block);
            if block < 5 {
                shell.begin_block(now, mic_age.map(|age| now - age), 480);
                let mut output = [0.0_f32; 480];
                let input = [0.0_f32; 480];
                unsafe {
                    shell.process_raw(input.as_ptr(), output.as_mut_ptr(), 480, false, blob, now);
                }
            } else {
                stamped_block(shell, blob, now, mic_age, far_age);
            }
            if block == settled {
                before = shell.far_diagnostics().stats.late_frames;
            }
        }
        shell.far_diagnostics().stats.late_frames - before
    }

    /// N3-1: a stream that is some time old goes on where it was after a stamp that is missing
    /// or cannot be true, on either side. Taken for just recorded, that one packet used to leave
    /// the canceller with a seventh of its reference for the rest of the lock.
    #[test]
    fn one_odd_stamp_does_not_starve_the_canceller() {
        for odd in [None, Some(-1.0), Some(5.0)] {
            for of_microphone in [false, true] {
                let (mut shell, blob) = locked_with_reference();
                let late = late_after(&mut shell, &blob, 55, |block| match block {
                    50 if of_microphone => (odd, Some(0.025)),
                    50 => (Some(0.018), odd),
                    _ => (Some(0.018), Some(0.025)),
                });
                let told = shell.far_diagnostics();
                assert!(told.stamps_used, "{odd:?} {of_microphone}: {told:?}");
                assert_eq!(late, 0, "{odd:?} {of_microphone}: {told:?}");
                assert_eq!(
                    told.stats.dropped_frames, 0,
                    "{odd:?} {of_microphone}: {told:?}"
                );
            }
        }
    }

    /// N3-1: a reference whose stamps are further behind the microphone's than the FIFO reaches
    /// is placed by when it came.
    #[test]
    fn a_reference_too_far_behind_gives_the_stamps_up() {
        let (mut shell, blob) = locked_with_reference();
        let late = late_after(&mut shell, &blob, 30, |_| (Some(0.015), Some(0.030)));
        let told = shell.far_diagnostics();
        assert!(!told.stamps_used, "{told:?}");
        assert_eq!(late, 0, "{told:?}");
    }

    /// N3-1: a reference that comes with the first block leaves the FIFO a little short at every
    /// read. Nothing is lost by it, and the stamps are kept.
    #[test]
    fn a_fifo_that_is_only_a_little_short_keeps_the_stamps() {
        let (mut shell, blob) = locked_with_reference();
        for block in 0..150 {
            let now = 1.0 + f64::from(block) * 0.01;
            stamped_block(&mut shell, &blob, now, Some(0.018), Some(0.025));
        }
        let told = shell.far_diagnostics();
        assert!(told.stamps_used, "{told:?}");
        assert!(told.stats.late_frames > 1_000, "{told:?}");
        assert_eq!(told.stats.dropped_frames, 0, "{told:?}");
    }

    /// One odd stamp among good ones does not cost the stamps.
    #[test]
    fn a_single_odd_stamp_does_not_give_the_stamps_up() {
        let (mut shell, blob) = locked_with_reference();
        for block in 0..60 {
            let far_age = if block == 30 { -1.0 } else { 0.012 };
            let now = 1.0 + f64::from(block) * 0.01;
            stamped_block(&mut shell, &blob, now, Some(0.018), Some(far_age));
        }
        let told = shell.far_diagnostics();
        assert!(told.stamps_used, "{told:?}");
        assert_eq!(told.stats.dropped_frames, 0);
    }

    #[test]
    fn the_voice_is_the_front_of_the_channel_mask() {
        let of = VoiceChannels::of;
        let pair = |left, right| VoiceChannels {
            left,
            right: Some(right),
        };
        let one = |left| VoiceChannels { left, right: None };
        // One and two channels are taken as they are, whatever the mask says.
        assert_eq!(of(1, 0), one(0));
        assert_eq!(of(2, FRONT_CENTER), pair(0, 1));
        // 7.1 and quadraphonic masks, and none at all.
        assert_eq!(of(8, 0x63f), pair(0, 1));
        assert_eq!(of(4, 0x33), pair(0, 1));
        assert_eq!(of(6, 0), pair(0, 1));
        // Only a centre, after a channel below it or first.
        assert_eq!(of(3, 0x0004 | 0x0008 | 0x0010), one(0));
        assert_eq!(of(3, FRONT_RIGHT | 0x0010 | 0x0020), one(0));
        // Back channels alone say nothing of a voice.
        assert_eq!(of(4, 0x0630), pair(0, 1));
    }

    /// The voice reaches every channel, the left and the right one their own, and a disengaged
    /// device keeps all of its channels to the bit.
    #[test]
    fn more_than_two_channels_get_the_voice_in_all_of_them() {
        for (channels, rate) in [(3, 48_000.0), (4, 48_000.0), (6, 44_100.0), (8, 96_000.0)] {
            let mut stereo = CaptureShell::try_new().expect("shell");
            let mut shell = CaptureShell::try_new().expect("shell");
            let mut eff = blob(true, 48_000).published_at(100_000_000, 48_000);
            eff.budget_frames = u64::MAX;
            let none = (false, false, 0, 1);
            let two = stereo.lock_format(rate, 2, 3, true, true, Some(&eff), none);
            let all = shell.lock_format(rate, channels, 0, true, true, Some(&eff), none);
            assert!(all.locked_engaged, "{all:?}");
            assert_eq!(two.latency_frames, all.latency_frames);
            let mut noise = 1_u32;
            let mut sent = Vec::new();
            let mut got = Vec::new();
            for block in 0..60_usize {
                // The last blocks are disengaged, long enough for the fades to end.
                eff.engaged = block < 30;
                let time = 1.0 + block as f64 * 0.01;
                let input: Vec<f32> = (0..480 * channels)
                    .map(|_| {
                        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                        (noise >> 8) as f32 / 1e8
                    })
                    .collect();
                let pair: Vec<f32> = input
                    .chunks_exact(channels)
                    .flat_map(|frame| [frame[0], frame[1]])
                    .collect();
                let mut output = vec![0.0_f32; 480 * channels];
                let mut expected = [0.0_f32; 480 * 2];
                unsafe {
                    let to = output.as_mut_ptr();
                    shell.process_raw(input.as_ptr(), to, 480, false, &eff, time);
                    let to = expected.as_mut_ptr();
                    stereo.process_raw(pair.as_ptr(), to, 480, false, &eff, time);
                }
                if block < 30 {
                    let frames = output.chunks_exact(channels);
                    for (frame, pair) in frames.zip(expected.as_chunks::<2>().0) {
                        assert_eq!(&frame[..2], pair, "{channels} channels, block {block}");
                        let middle = (pair[0] + pair[1]) * 0.5;
                        assert!(frame[2..].iter().all(|sample| *sample == middle));
                    }
                }
                sent.extend_from_slice(&input);
                got.extend_from_slice(&output);
            }
            let end = got.len();
            let late = all.latency_frames * channels;
            let last = end - 480 * channels * 4;
            assert_eq!(got[last..], sent[last - late..end - late]);
        }
    }
}
