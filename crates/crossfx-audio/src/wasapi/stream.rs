//! A lane's stream thread: the capture stream, the lane's chain, the ring and the render stream,
//! on one thread registered with MMCSS.
//!
//! ```text
//!  output lane:  virtual device ──loopback──► chain ──► ring ──► real device
//!  input lane:   microphone ─────capture────► chain ──► ring ──► cable's playback side
//! ```
//!
//! # One thread, two streams
//!
//! The original ran its capture and its render in one loop on one thread, polling both with
//! `Sleep(1)` (`docs/spec/12-audio-io.md` §10). Here the loop waits for the render stream's event
//! — WASAPI signals it every time the device has taken a period — and for the capture stream's,
//! when it has one, and on every wake takes every packet the capture side has, runs it through the
//! chain into the ring, and tops the render buffer up from the ring ([`super::ring`]). Both ends of
//! the ring are on this thread, so it is a plain buffer, and the chain runs on the capture side, as
//! NODE 1's `process()` runs it on Linux: an underrun plays silence rather than processing stale
//! samples twice.
//!
//! # Idle
//!
//! The original stopped its render stream whenever its ring ran dry, "to allow PC to sleep if no
//! audio is playing" (`sndDevicesDoCapture.cpp:137`). So does this, a second after the last packet
//! that held a sound ([`IDLE_AFTER`]): the chain has rung out by then, and a render stream that
//! keeps running keeps the speakers — a Bluetooth headset's radio, a USB DAC — awake for nothing.
//! The capture stream keeps running, and the first packet with a sound in it starts the lane again:
//! the ring primes afresh, the chain fades in from silence, as a new pair's does on Linux, and the
//! render stream is started once it has something to play. A device that takes nothing for a while
//! after that, as one that has slept does, still plays the sound from its beginning, and the lane
//! does not go idle on a sound nobody has heard (`super::pump`, "A device that starts late").
//!
//! Idle, the thread itself rests too. With the render stream stopped, nothing playing into the
//! virtual device and the capture side event-driven, no event comes, and a 10 ms poll would wake
//! it 64 to 100 times a second for nothing. It waits instead for a packet, for a request of the
//! control thread's — which wakes it through an event of its own ([`StreamShared`]) — or for
//! [`IDLE_WAIT`], whichever comes first: the timeout is how an idle lane still notices that its
//! streams died under it.
//!
//! A sound does not always end in silent packets. A loopback stream delivers no packets at all
//! while nothing plays into the virtual device — the live check reads none in 200 ms of an idle
//! "FxSound Speakers" (`super::live`) — so an application that stops its stream leaves the output
//! lane's capture side with nothing to read, where a PipeWire sink would be handed silence. Once
//! it has been quiet for two packets ([`super::ring::quiet_after`]) the source is taken to have
//! stopped, and the ring is kept at its fill with silence run through the chain
//! ([`super::ring::silence_lacking`]): the chain's tail rings out instead of being cut off, the
//! meters fall, the fade of a stop asked for meanwhile is played, and nothing is counted as an
//! underrun. The second without a sound runs from the last packet that held one, whether silent
//! packets or none followed it. Without this the lane never went idle once an application had
//! stopped its stream, and counted every pause as an underrun. The input lane's microphone does not
//! stop that way — it delivers a packet every period, silent or not — so its gaps are late data
//! and are never made up ([`super::ring::pads_silence`]): a ring a late microphone lets run dry is
//! an underrun, counted.
//!
//! # Time stamps
//!
//! The capture stream says of every packet how long ago it was recorded — or, on a virtual
//! device's loopback, how far ahead the device will play it. Only the output lane is given such a
//! stamp ahead of now ([`recorded_at`]; `super::ring`, "Stamps ahead of their packets").
//!
//! # Stopping without a click
//!
//! A lane that stops while it plays fades out first: the control thread asks for it
//! ([`StreamShared::fade_out`]), the chain falls silent through the lane DSP's own mute fade
//! (`crate::lane_dsp`, `MUTE_FADE_SECONDS`), and the thread ends once that silence has reached the
//! device. A lane handing its default back keeps playing for a moment first (`tail`), while the
//! applications move to the device the default went to — what they played into the virtual device
//! meanwhile is still heard. A stream that starts fades in: the lane DSP's `begin_pair`. A stream
//! that fails — its device unplugged — stops where it is: there is nothing left to fade on.
//!
//! # Real-time rules
//!
//! Inside the loop nothing allocates or locks: the ring, the chain's scratch and the block of
//! silence are allocated before it, the control thread is heard through atomics, and the only
//! calls out are WASAPI's own. Everything that may block — opening the streams, telling the control
//! thread the stream ended — happens before the loop or after it. The one thing that may block for
//! longer than a stream may wait, the echo canceller's far end, is opened on a thread of its own
//! (`super::deadline`); a far end that comes after the loop has begun is installed by it once a
//! stream — two moves, the canceller's empty slot filled, one log line — and is otherwise only
//! looked for with a `try_recv` (fix round 2, R1).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use crossfx_core::DeviceDirection;

use super::Event;
use super::com::{
    self, Apartment, CaptureStream, Packet, ProAudio, RenderStream, Source, WaitEvent, Woken,
};
use super::deadline::{self, Deadlined, Waited};
use super::far_end::{FarFeed, FarFifo, delay_hint_ms};
use super::format::StreamFormat;
use super::pc_sound::{self, PcSoundThread};
use super::presence::Presence;
use super::pump::LaneRing;
use super::ring::{HISTORY_FRAMES, PacketClock, Targets, quantum_frames};
use crate::lane_dsp::{Echo, InputDsp, LaneDsp, MUTE_FADE_SECONDS};
use crate::pc_mix::{PcMixPlan, PcMixSession, PcRing, PcState};
use crate::{AudioError, LANE_CHANNELS, RING_CAPACITY_FRAMES};
use crossfx_aec::{AecConfig, EchoCanceller};

/// How long a stream may take to open before the control thread gives up on it: an endpoint that
/// takes longer is not going to work.
const OPEN_TIMEOUT: Duration = Duration::from_secs(3);

/// How long the stream thread waits, before its loop, for the echo canceller's far end to open
/// on its own thread (fix round 2, R1): well inside the capture buffer's 200 ms, so that the
/// microphone loses nothing meanwhile. The usual far end is open by then and starts with the
/// loop; a slower one is installed by the loop when it comes.
const FAR_OPEN_GRACE: Duration = Duration::from_millis(100);

/// How long the echo canceller's far end may take to open at all before the stream gives up on
/// it and runs the microphone without the canceller (`EchoState::FarUnavailable`, retried on the
/// engine's backoff): as long as the lanes' own streams get.
const FAR_OPEN_TIMEOUT: Duration = OPEN_TIMEOUT;

/// How long a stream may take to fade out and stop. A thread that has not ended by then is stuck
/// in a call to WASAPI; it is left to end on its own, and its DSP with it.
const STOP_TIMEOUT: Duration = Duration::from_secs(2);

/// The longest a fade out may run, its tail included.
const FADE_LIMIT: Duration = Duration::from_millis(400);

/// How long after the last packet with a sound in it the lane goes idle (module docs, "Idle"):
/// the Linux engine's `SLEEP_AFTER`.
pub(crate) const IDLE_AFTER: Duration = Duration::from_secs(1);

/// The longest the thread waits for an event before it looks again: a stream that is not
/// event-driven is read this often, and so is one with a fade or a quiet source to keep up.
const POLL: Duration = Duration::from_millis(10);

/// How often a PC-sound capture start refused because the previous capture thread still held
/// the single slot is tried again.
const PC_SPAWN_RETRY: Duration = Duration::from_millis(100);

/// The longest an idle lane waits (module docs, "Idle"): with the render stream stopped and an
/// event-driven capture side, nothing is signalled until a packet arrives or the control thread
/// asks for something — which sets [`StreamShared`]'s wake — so the wait could be endless. It is
/// not: the timeout is also how an idle lane learns that its streams died, from the capture
/// side's next read (`AUDCLNT_E_DEVICE_INVALIDATED`, the audio service gone), which the engine's
/// recovery waits for. The supervisor's own beat (`super::SUPERVISOR_PERIOD`): five wakes a second
/// instead of the hundred, or the 64 of the system timer, a 10 ms poll costs.
const IDLE_WAIT: Duration = Duration::from_millis(200);

/// How long the stream thread waits for its events: [`IDLE_WAIT`] while the lane is idle with its
/// render stream stopped and everything that can wake it event-driven — the capture side's
/// packets, the control thread's requests (`woken`) — and [`POLL`] otherwise.
const fn wait_for(idle: bool, playing: bool, evented: bool, woken: bool) -> Duration {
    if idle && !playing && evented && woken {
        IDLE_WAIT
    } else {
        POLL
    }
}

/// Which device a lane's stream runs on, and for which lane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StreamPlan {
    pub(crate) direction: DeviceDirection,
    /// The endpoint captured: the virtual device (looped back) for the output lane, the
    /// microphone for the input lane.
    pub(crate) capture: String,
    /// The endpoint rendered to: the real device for the output lane, the cable's playback side
    /// for the input lane.
    pub(crate) render: String,
    /// Which of the lane's streams this is: the control thread's count, so that the end of a
    /// stream it has already replaced is told from the end of the one it runs.
    pub(crate) generation: u64,
    /// The input lane's echo canceller and where its far end comes from: `None` while echo
    /// cancellation is off, or no device the user hears is known, and always on the output lane.
    pub(crate) echo: Option<EchoPlan>,
    /// The PC sound mixed into the processed microphone (`None` while the setting is off, always
    /// none on the output lane).
    pub(crate) pc_mix: Option<PcMixPlan>,
    /// Capture-only calibration measurement stream: opens only the microphone (no render/cable
    /// stream and no device write), runs the input DSP and its meters, discards the output, and
    /// closes when the lane stops it. Always `false` for the lanes.
    pub(crate) capture_only: bool,
    /// For a capture-only measurement stream: force RAW (`Some(true)`) or force Windows-processed
    /// non-RAW (`Some(false)`), never auto-fallback; `None` keeps the lane's normal RAW policy.
    pub(crate) raw_override: Option<bool>,
}

/// The echo canceller a microphone stream runs (`super::far_end`). Switching it on or off, or
/// taking the far end from another device, is a new plan: the control thread restarts the
/// stream with it, and the stream thread opens the loopback and builds the canceller before its
/// loop — never inside it, where a few blocked milliseconds would glitch the cable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EchoPlan {
    /// The far end: the ID of the real playback endpoint the user hears, looped back.
    pub(crate) far: String,
    /// The user hears it in headphones (`crossfx_core::EchoListening`).
    pub(crate) headphones: bool,
}

impl StreamPlan {
    const fn source(&self) -> Source {
        match self.direction {
            DeviceDirection::Output => Source::Loopback,
            DeviceDirection::Input if self.capture_only => match self.raw_override {
                Some(true) => Source::MicrophoneRaw,
                _ => Source::MicrophoneProcessed,
            },
            DeviceDirection::Input => Source::Microphone,
        }
    }
}

/// What a stream opened at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Opened {
    pub(crate) format: StreamFormat,
    /// The capture stream's packet, in frames.
    pub(crate) packet: usize,
    /// The render stream's period, in frames.
    pub(crate) period: usize,
    pub(crate) targets: Targets,
    /// For a microphone, whether it is captured RAW, without Windows' own processing
    /// (`super::raw`); `None` for the output lane's loopback.
    pub(crate) raw: Option<bool>,
}

/// How a stream ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Asked to, and did.
    Stopped,
    /// A device of the stream went away under it (`AUDCLNT_E_DEVICE_INVALIDATED`): the endpoints
    /// are read again and the lane's rules run, as on Linux when a target's node goes.
    DeviceGone,
    /// The audio service went away.
    ServiceGone(String),
    /// Anything else.
    Failed(AudioError),
}

/// A stream's thread as it ended: the lane's DSP, handed back, why it ended, and what it counted.
pub(crate) struct Ended {
    /// `None` for a thread that never received it, and for one [`Self::left_behind`].
    pub(crate) dsp: Option<LaneDsp>,
    pub(crate) outcome: Outcome,
    pub(crate) totals: Totals,
    /// The thread, when it did not end in time ([`STOP_TIMEOUT`]): stuck in a call to WASAPI —
    /// an endpoint that takes seconds to open, a Bluetooth headset between profiles — with the
    /// lane's DSP still on it. The control thread does not wait for it; it takes the DSP back once
    /// the thread has ended ([`LeftBehind::collect`]), and the lane runs again.
    pub(crate) left_behind: Option<LeftBehind>,
}

impl Ended {
    /// A thread that ended, or never started, holding `dsp`.
    pub(crate) fn with(dsp: Option<LaneDsp>, outcome: Outcome) -> Self {
        Self {
            dsp,
            outcome,
            totals: Totals::default(),
            left_behind: None,
        }
    }
}

/// Why a stream could not be started, with what became of the lane's DSP ([`Stream::start`]):
/// boxed, because the DSP it may carry back is large and the success path should not pay for it.
pub(crate) type StartFailure = (Box<Ended>, AudioError);

/// A stream's thread that was asked to end and did not in time ([`Ended::left_behind`]). It has
/// been told to end at once, and does as soon as WASAPI gives it back.
pub(crate) struct LeftBehind {
    join: JoinHandle<Ended>,
    shared: Arc<StreamShared>,
}

impl LeftBehind {
    /// Whether the thread has ended, and [`Self::collect`] will not wait.
    pub(crate) fn has_ended(&self) -> bool {
        self.join.is_finished()
    }

    /// What the thread handed back as it ended: the lane's DSP above all.
    pub(crate) fn collect(self) -> Ended {
        let mut ended = joined(self.join);
        ended.totals = Totals::of(&self.shared);
        ended
    }

    /// A thread left behind, for the engine's tests: one that ends when the test lets it.
    #[cfg(test)]
    pub(crate) fn for_tests(join: JoinHandle<Ended>) -> Self {
        Self {
            join,
            shared: Arc::new(StreamShared::new(false, 1.0)),
        }
    }
}

/// What a stream counted: the Linux ring's counters and the render device's starvations and the
/// ring's jumps, which the lane sums over all its streams.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Totals {
    pub(crate) frames: u64,
    pub(crate) dropped: u64,
    pub(crate) underruns: u64,
    pub(crate) resyncs: u64,
    pub(crate) starved: u64,
    pub(crate) jumps: u64,
}

impl Totals {
    pub(crate) fn of(shared: &StreamShared) -> Self {
        Self {
            frames: shared.frames.load(Ordering::Relaxed),
            dropped: shared.dropped.load(Ordering::Relaxed),
            underruns: shared.underruns.load(Ordering::Relaxed),
            resyncs: shared.resyncs.load(Ordering::Relaxed),
            starved: shared.starved.load(Ordering::Relaxed),
            jumps: shared.jumps.load(Ordering::Relaxed),
        }
    }

    pub(crate) const fn plus(self, other: Self) -> Self {
        Self {
            frames: self.frames + other.frames,
            dropped: self.dropped + other.dropped,
            underruns: self.underruns + other.underruns,
            resyncs: self.resyncs + other.resyncs,
            starved: self.starved + other.starved,
            jumps: self.jumps + other.jumps,
        }
    }
}

/// Where a running stream's ring stands now — not summed: a lane with no stream has none.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct RingNow {
    /// The drift control's rate offset, in ppm.
    pub(crate) ppm: f32,
    /// The fill the drift control sees, low-passed, in frames.
    pub(crate) fill: u32,
    /// What it holds that fill at ([`Targets::goal`]), in frames.
    pub(crate) target: u32,
}

impl RingNow {
    pub(crate) fn of(shared: &StreamShared) -> Self {
        Self {
            ppm: f32::from_bits(shared.ppm.load(Ordering::Relaxed)),
            fill: shared.fill.load(Ordering::Relaxed),
            target: shared.target.load(Ordering::Relaxed),
        }
    }
}

/// What became of a stream's echo canceller ([`StreamPlan::echo`]), as the stream thread found
/// it and [`StreamShared::echo_state`] reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum EchoState {
    /// None was asked for: echo cancellation is off, no far device is known, or the lane is the
    /// output lane.
    Off = 0,
    /// The stream is being opened.
    Starting = 1,
    /// The canceller runs in front of the voice chain, fed by the far device's loopback.
    Running = 2,
    /// The far device is held by another application in exclusive mode
    /// (`AUDCLNT_E_DEVICE_IN_USE`): the microphone runs without the canceller.
    FarInUse = 3,
    /// The far device's loopback could not be opened otherwise (gone, refused): the microphone
    /// runs without the canceller.
    FarUnavailable = 4,
    /// The far device went away while the stream ran (`AUDCLNT_E_DEVICE_INVALIDATED`): only the
    /// far end stopped; the canceller is fed silence and passes the microphone through.
    FarGone = 5,
    /// The far device's loopback failed otherwise while the stream ran, as above.
    FarFailed = 6,
    /// The canceller could not be built for the two streams' formats: the microphone runs
    /// without it.
    Refused = 7,
}

impl EchoState {
    const fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::Starting,
            2 => Self::Running,
            3 => Self::FarInUse,
            4 => Self::FarUnavailable,
            5 => Self::FarGone,
            6 => Self::FarFailed,
            7 => Self::Refused,
            _ => Self::Off,
        }
    }
}

/// The far end's side of [`StreamShared`]: what the stream thread publishes of its FIFO
/// (`super::far_end::FarStats`) and of the canceller's start, once a second at most.
#[derive(Debug, Default)]
pub(crate) struct FarShared {
    state: AtomicU8,
    /// The delay hint the canceller started with, in milliseconds.
    pub(crate) hint_ms: AtomicU32,
    /// The FIFO's drift control (`f32` bits): its rate offset in ppm, the fill it sees with the
    /// frames in flight, and the fill it holds, both in milliseconds. These and the counters
    /// below go to the status with the findings ([`Self::findings`]).
    pub(crate) ppm: AtomicU32,
    pub(crate) fill_ms: AtomicU32,
    pub(crate) set_point_ms: AtomicU32,
    pub(crate) packets: AtomicU64,
    pub(crate) gap_frames: AtomicU64,
    pub(crate) late_frames: AtomicU64,
    pub(crate) dropped_frames: AtomicU64,
    pub(crate) jumps: AtomicU64,
    pub(crate) discontinuities: AtomicU64,
    pub(crate) quiet_spells: AtomicU64,
    /// What the canceller and the lane's presence test found (`super::presence`), once a second:
    /// how many times published (0: not yet), and each finding — `f32` bits with NaN for none,
    /// `u32::MAX` for no delay, 0/1/2 for none/false/true.
    pub(crate) reports: AtomicU64,
    erle_db: AtomicU32,
    delay_ms: AtomicU32,
    converged: AtomicBool,
    echo_found: AtomicBool,
    non_finite: AtomicU64,
    floor_db: AtomicU32,
    removed_db: AtomicU32,
    echo_heard: AtomicU8,
    echo_removed: AtomicU8,
    echo_left: AtomicBool,
    gain_capped: AtomicBool,
}

/// An `Option<f32>` as atomic bits: NaN for `None`.
fn option_bits(value: Option<f32>) -> u32 {
    value
        .filter(|value| value.is_finite())
        .unwrap_or(f32::NAN)
        .to_bits()
}

fn bits_option(bits: u32) -> Option<f32> {
    Some(f32::from_bits(bits)).filter(|value| value.is_finite())
}

const fn option_byte(value: Option<bool>) -> u8 {
    match value {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    }
}

const fn byte_option(byte: u8) -> Option<bool> {
    match byte {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}

impl FarShared {
    /// Publish what the canceller and the presence test found. Real-time safe: atomic stores.
    pub(crate) fn publish_findings(
        &self,
        stats: &crossfx_aec::AecStats,
        verdict: &super::presence::Verdict,
        gain_capped: bool,
    ) {
        self.erle_db
            .store(option_bits(stats.erle_db), Ordering::Relaxed);
        self.delay_ms
            .store(stats.delay_ms.unwrap_or(u32::MAX), Ordering::Relaxed);
        self.converged.store(stats.converged, Ordering::Relaxed);
        self.echo_found.store(stats.echo_found, Ordering::Relaxed);
        self.non_finite
            .store(stats.non_finite_samples, Ordering::Relaxed);
        self.floor_db
            .store(option_bits(verdict.floor_db), Ordering::Relaxed);
        self.removed_db
            .store(option_bits(verdict.removed_db), Ordering::Relaxed);
        self.echo_heard
            .store(option_byte(verdict.echo_heard), Ordering::Relaxed);
        self.echo_removed
            .store(option_byte(verdict.echo_removed), Ordering::Relaxed);
        self.echo_left.store(verdict.echo_left, Ordering::Relaxed);
        self.gain_capped.store(gain_capped, Ordering::Relaxed);
        self.reports.fetch_add(1, Ordering::Release);
    }

    /// What the stream thread last published of the canceller's findings, for the status — the
    /// far device's name and why it was chosen left for the control thread to fill in — or `None`
    /// before it has published any.
    pub(crate) fn findings(&self) -> Option<crossfx_core::messages::EchoCancelStats> {
        if self.reports.load(Ordering::Acquire) == 0 {
            return None;
        }
        let delay = self.delay_ms.load(Ordering::Relaxed);
        Some(crossfx_core::messages::EchoCancelStats {
            far_end: String::new(),
            far_end_from: String::new(),
            floor_db: bits_option(self.floor_db.load(Ordering::Relaxed)),
            echo_heard: byte_option(self.echo_heard.load(Ordering::Relaxed)),
            removed_db: bits_option(self.removed_db.load(Ordering::Relaxed)),
            echo_removed: byte_option(self.echo_removed.load(Ordering::Relaxed)),
            echo_left: self.echo_left.load(Ordering::Relaxed),
            gain_capped: self.gain_capped.load(Ordering::Relaxed),
            erle_db: bits_option(self.erle_db.load(Ordering::Relaxed)),
            delay_ms: (delay != u32::MAX).then_some(delay),
            converged: self.converged.load(Ordering::Relaxed),
            echo_found: self.echo_found.load(Ordering::Relaxed),
            non_finite_samples: self.non_finite.load(Ordering::Relaxed),
            delay_hint_ms: Some(self.hint_ms.load(Ordering::Relaxed)),
            far_fifo: crossfx_core::messages::EchoFarFifo {
                packets: self.packets.load(Ordering::Relaxed),
                gap_frames: self.gap_frames.load(Ordering::Relaxed),
                late_frames: self.late_frames.load(Ordering::Relaxed),
                dropped_frames: self.dropped_frames.load(Ordering::Relaxed),
                jumps: self.jumps.load(Ordering::Relaxed),
                discontinuities: self.discontinuities.load(Ordering::Relaxed),
                quiet_spells: self.quiet_spells.load(Ordering::Relaxed),
                ppm: bits_option(self.ppm.load(Ordering::Relaxed)).unwrap_or(0.0),
                fill_ms: bits_option(self.fill_ms.load(Ordering::Relaxed)).unwrap_or(0.0),
                set_point_ms: bits_option(self.set_point_ms.load(Ordering::Relaxed)).unwrap_or(0.0),
            },
        })
    }

    pub(crate) fn set_state(&self, state: EchoState) {
        self.state.store(state as u8, Ordering::Relaxed);
    }

    pub(crate) fn state(&self) -> EchoState {
        EchoState::from_u8(self.state.load(Ordering::Relaxed))
    }

    /// Publish the FIFO's counters and its drift control, its fill and set point in
    /// milliseconds. Real-time safe: atomic stores.
    pub(crate) fn publish(
        &self,
        stats: &super::far_end::FarStats,
        ppm: f64,
        fill_ms: f64,
        set_point_ms: f64,
    ) {
        self.packets.store(stats.packets, Ordering::Relaxed);
        self.gap_frames.store(stats.gap_frames, Ordering::Relaxed);
        self.late_frames.store(stats.late_frames, Ordering::Relaxed);
        self.dropped_frames
            .store(stats.dropped_frames, Ordering::Relaxed);
        self.jumps.store(stats.jumps, Ordering::Relaxed);
        self.discontinuities
            .store(stats.discontinuities, Ordering::Relaxed);
        self.quiet_spells
            .store(stats.quiet_spells, Ordering::Relaxed);
        self.ppm.store((ppm as f32).to_bits(), Ordering::Relaxed);
        self.fill_ms
            .store(option_bits(Some(fill_ms as f32)), Ordering::Relaxed);
        self.set_point_ms
            .store(option_bits(Some(set_point_ms as f32)), Ordering::Relaxed);
    }
}

/// What the control thread asks of a running stream.
const RUN: u8 = 0;
const FADE: u8 = 1;
const NOW: u8 = 2;

/// What the PC sound thread last published, read by the microphone stream and the control thread
/// (`super::pc_sound`).
#[derive(Debug, Default)]
pub(crate) struct PcShared {
    state: AtomicU8,
    /// Cooperative stop: set by the stream's owner when it ends or is left behind, so the PC
    /// sound thread stops even if the stream thread is stuck in WASAPI.
    stop: AtomicBool,
    /// Wakes the PC sound thread for stop or a capture session notification.
    wake: std::sync::OnceLock<Arc<WaitEvent>>,
}

impl PcShared {
    pub(crate) fn set_state(&self, state: PcState) {
        if !self.stop.load(Ordering::Acquire) {
            self.state.store(state as u8, Ordering::Release);
        }
    }

    pub(crate) fn state(&self) -> PcState {
        PcState::from_u8(self.state.load(Ordering::Acquire))
    }

    /// The event the PC sound thread waits on for stop/session changes; created once.
    pub(crate) fn wake_event(&self) -> Option<Arc<WaitEvent>> {
        if let Some(event) = self.wake.get() {
            return Some(Arc::clone(event));
        }
        match WaitEvent::new() {
            Ok(event) => {
                let event = Arc::new(event);
                let _ = self.wake.set(Arc::clone(&event));
                Some(event)
            }
            Err(error) => {
                log::debug!("no wake event for the PC sound thread: {error}");
                None
            }
        }
    }

    /// Ask the PC sound thread to stop and wake it.
    pub(crate) fn request_stop(&self) {
        self.stop.store(true, Ordering::Release);
        if let Some(event) = self.wake.get() {
            event.set();
        }
    }

    pub(crate) fn stop_requested(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
}

/// Everything the control thread and a stream's thread share: atomics, written by one side and
/// read by the other once a block, and the event that wakes the stream thread for a request.
#[derive(Debug)]
pub(crate) struct StreamShared {
    request: AtomicU8,
    /// Set with every request ([`Self::fade_out`], [`Self::end_now`]), so that a thread waiting
    /// out an idle lane's long wait ([`IDLE_WAIT`]) hears it at once. `None` when the system had
    /// no event to give, and the thread then never waits longer than [`POLL`].
    wake: Option<WaitEvent>,
    /// For a fade: how long the stream plays on before it falls silent, in milliseconds.
    tail_ms: AtomicU32,
    /// The engine holds the lane silent while the system sleeps (`crate::lane_dsp`, "Mute").
    system_mute: AtomicBool,
    /// The virtual device's own volume as an amplitude (`f32` bits): the output lane plays at it,
    /// after the chain, as the Linux lanes play at their node's volume.
    gain: AtomicU32,
    /// The loudest sample handed to the render side since the control thread last asked
    /// ([`Self::take_peak`]), as the bits of an `f32` that is never negative, whose order is the
    /// numbers' own.
    peak: AtomicU32,
    /// Blocks with something in them run through the chain: what the control thread reads as
    /// `AudioStatus::processing`.
    pub(crate) cycles: AtomicU64,
    /// Frames run through the chain.
    pub(crate) frames: AtomicU64,
    /// Frames the ring dropped, the oldest, to jump back to its fill (`super::ring`, "Jumps").
    pub(crate) dropped: AtomicU64,
    /// Frames of silence played because the ring ran dry.
    pub(crate) underruns: AtomicU64,
    /// Times the ring was primed again after running dry: each one an audible gap.
    pub(crate) resyncs: AtomicU64,
    /// Times the render device was found with nothing left to play when the lane came to write:
    /// the thread came late (`super::ring::device_starved`).
    pub(crate) starved: AtomicU64,
    /// Times the ring jumped back to its fill, on an overflow or a backlog.
    pub(crate) jumps: AtomicU64,
    /// The rate offset the ring is read at, in ppm (`f32` bits); 0 while the lane is idle.
    pub(crate) ppm: AtomicU32,
    /// The fill the drift control sees, in frames (`super::pump::LaneRing::render`); 0 while the
    /// lane is idle.
    pub(crate) fill: AtomicU32,
    /// What it holds that fill at, in frames: its set point.
    pub(crate) target: AtomicU32,
    /// The input lane's echo canceller and its far end ([`StreamPlan::echo`]).
    pub(crate) far: FarShared,
    /// The PC sound thread's state ([`StreamPlan::pc_mix`]).
    pub(crate) pc: PcShared,
}

impl StreamShared {
    pub(crate) fn new(system_mute: bool, gain: f32) -> Self {
        Self {
            request: AtomicU8::new(RUN),
            wake: WaitEvent::new()
                .map_err(|error| log::debug!("no wake event for the stream thread: {error}"))
                .ok(),
            tail_ms: AtomicU32::new(0),
            system_mute: AtomicBool::new(system_mute),
            gain: AtomicU32::new(gain.to_bits()),
            peak: AtomicU32::new(0),
            cycles: AtomicU64::new(0),
            frames: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            resyncs: AtomicU64::new(0),
            starved: AtomicU64::new(0),
            jumps: AtomicU64::new(0),
            ppm: AtomicU32::new(0.0_f32.to_bits()),
            fill: AtomicU32::new(0),
            target: AtomicU32::new(0),
            far: FarShared::default(),
            pc: PcShared::default(),
        }
    }

    /// What became of the stream's echo canceller.
    pub(crate) fn echo_state(&self) -> EchoState {
        self.far.state()
    }

    /// Where the PC sound mixing stands.
    pub(crate) fn pc_state(&self) -> PcState {
        self.pc.state()
    }

    /// Publish where the ring stands: the rate offset it is read at, in ppm, its fill and what the
    /// drift control holds that fill at, in frames (`super::pump::LaneRing::render`).
    pub(crate) fn publish_ring(&self, ppm: f64, fill: f64, target: f64) {
        let frames = |value: f64| {
            if value.is_finite() {
                value.round().clamp(0.0, f64::from(u32::MAX)) as u32
            } else {
                0
            }
        };
        self.ppm.store((ppm as f32).to_bits(), Ordering::Relaxed);
        self.fill.store(frames(fill), Ordering::Relaxed);
        self.target.store(frames(target), Ordering::Relaxed);
    }

    /// Ask the stream to fade out and end, after playing on for `tail`.
    fn fade_out(&self, tail: Duration) {
        self.tail_ms.store(
            u32::try_from(tail.as_millis()).unwrap_or(u32::MAX),
            Ordering::Relaxed,
        );
        let _ = self
            .request
            .compare_exchange(RUN, FADE, Ordering::Release, Ordering::Relaxed);
        self.wake();
    }

    /// Ask the stream to end at once, and the PC-sound thread too: even a stream thread left
    /// behind in WASAPI must not leave the PC capture running.
    fn end_now(&self) {
        self.request.store(NOW, Ordering::Release);
        self.wake();
        self.pc.request_stop();
    }

    /// Wake the stream thread out of its wait, after a request has been stored.
    pub(crate) fn wake(&self) {
        if let Some(wake) = self.wake.as_ref() {
            wake.set();
        }
    }

    pub(crate) fn set_system_mute(&self, muted: bool) {
        self.system_mute.store(muted, Ordering::Relaxed);
    }

    /// `samples` go to the render side: the stream thread's, with no lock and no allocation, and
    /// only read.
    pub(crate) fn heard(&self, samples: &[f32]) {
        // `f32::max` leaves out what is not a number.
        let peak = samples
            .iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        self.peak.fetch_max(peak.to_bits(), Ordering::Relaxed);
    }

    /// The loudest sample since the last call.
    pub(crate) fn take_peak(&self) -> f32 {
        f32::from_bits(self.peak.swap(0, Ordering::Relaxed))
    }

    pub(crate) fn set_gain(&self, gain: f32) {
        let gain = if gain.is_finite() {
            gain.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.gain.store(gain.to_bits(), Ordering::Relaxed);
    }

    pub(crate) fn gain(&self) -> f32 {
        f32::from_bits(self.gain.load(Ordering::Relaxed))
    }

    #[cfg(test)]
    pub(crate) fn system_muted(&self) -> bool {
        self.system_mute.load(Ordering::Relaxed)
    }
}

/// A lane's running stream, as the control thread holds it.
pub(crate) struct Stream {
    pub(crate) plan: StreamPlan,
    pub(crate) shared: Arc<StreamShared>,
    pub(crate) opened: Opened,
    join: JoinHandle<Ended>,
    /// Disconnected once the thread has ended: its sender is the thread's, dropped as it returns.
    done: Receiver<()>,
}

impl Stream {
    /// Start a stream on `plan`'s devices with the lane's `dsp`, silent from its first block when
    /// `system_mute`, at `gain`. Returns once both streams are open and the capture side runs, or
    /// with the reason they could not be opened and what became of the DSP: back in hand, or still
    /// on a thread that did not end in time ([`Ended::left_behind`]).
    ///
    /// The DSP goes over a channel rather than into the thread's closure, so that it is still in
    /// hand when the thread cannot be spawned.
    pub(crate) fn start(
        plan: StreamPlan,
        dsp: LaneDsp,
        events: Sender<Event>,
        system_mute: bool,
        gain: f32,
    ) -> Result<Self, StartFailure> {
        let shared = Arc::new(StreamShared::new(system_mute, gain));
        let (dsp_tx, dsp_rx) = crossbeam_channel::bounded::<LaneDsp>(1);
        let (ready_tx, ready_rx) = crossbeam_channel::bounded(1);
        let (done_tx, done) = crossbeam_channel::bounded::<()>(0);
        let thread_plan = plan.clone();
        let thread_shared = Arc::clone(&shared);
        let spawned = std::thread::Builder::new()
            .name(format!("crossfx-{}", plan.direction.key()))
            .spawn(move || {
                let _done = done_tx;
                run(&thread_plan, &dsp_rx, &thread_shared, &ready_tx, &events)
            });
        let join = match spawned {
            Ok(join) => join,
            Err(error) => {
                let error = AudioError::WindowsAudioUnavailable(format!(
                    "could not start the audio thread: {error}"
                ));
                return Err((
                    Box::new(Ended::with(Some(dsp), Outcome::Failed(error.clone()))),
                    error,
                ));
            }
        };
        if let Err(crossbeam_channel::SendError(dsp)) = dsp_tx.send(dsp) {
            let _ = join.join();
            let error = AudioError::WindowsAudioUnavailable(
                "the audio thread ended before it started".to_owned(),
            );
            return Err((
                Box::new(Ended::with(Some(dsp), Outcome::Failed(error.clone()))),
                error,
            ));
        }
        match ready_rx.recv_timeout(OPEN_TIMEOUT) {
            Ok(Ok(opened)) => Ok(Self {
                plan,
                shared,
                opened,
                join,
                done,
            }),
            Ok(Err(error)) => Err((Box::new(finish(join, &done, &shared, STOP_TIMEOUT)), error)),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                log::warn!(
                    "{} lane: the streams took longer than {OPEN_TIMEOUT:?} to open",
                    plan.direction.key()
                );
                shared.end_now();
                Err((
                    Box::new(finish(join, &done, &shared, STOP_TIMEOUT)),
                    AudioError::DeviceUnavailable,
                ))
            }
        }
    }

    /// Whether the thread has ended — on its own, when the control thread did not ask.
    pub(crate) fn has_ended(&self) -> bool {
        self.join.is_finished()
    }

    /// Fade the stream out, after `tail` of playing on, and wait for it to end.
    pub(crate) fn stop(self, tail: Duration) -> Ended {
        self.shared.fade_out(tail);
        self.finish()
    }

    /// Collect a stream that ended on its own.
    pub(crate) fn collect(self) -> Ended {
        self.shared.end_now();
        self.finish()
    }

    fn finish(self) -> Ended {
        let Self {
            shared, join, done, ..
        } = self;
        let mut ended = finish(join, &done, &shared, STOP_TIMEOUT);
        if ended.left_behind.is_none() {
            ended.totals = Totals::of(&shared);
        }
        ended
    }
}

/// Wait for a stream's thread to end, and take what it hands back. One that does not end within
/// `patience` ([`STOP_TIMEOUT`]) is asked to end at once and given as long again; one stuck past
/// that is left behind ([`Ended::left_behind`]) — a hang in WASAPI must not hang the engine, nor
/// take the lane's DSP with it for good.
fn finish(
    join: JoinHandle<Ended>,
    done: &Receiver<()>,
    shared: &Arc<StreamShared>,
    patience: Duration,
) -> Ended {
    let ended = matches!(
        done.recv_timeout(patience),
        Err(RecvTimeoutError::Disconnected)
    ) || {
        shared.end_now();
        matches!(
            done.recv_timeout(patience),
            Err(RecvTimeoutError::Disconnected)
        )
    };
    if !ended {
        log::error!(
            "a CrossFX audio thread is stuck in WASAPI; leaving it to end on its own, the lane's \
             DSP with it until it does"
        );
        let mut ended = Ended::with(None, Outcome::Failed(AudioError::DeviceUnavailable));
        ended.left_behind = Some(LeftBehind {
            join,
            shared: Arc::clone(shared),
        });
        return ended;
    }
    joined(join)
}

/// What a thread that has ended handed back.
fn joined(join: JoinHandle<Ended>) -> Ended {
    join.join().unwrap_or_else(|_| {
        log::error!("a CrossFX audio thread panicked");
        Ended::with(None, Outcome::Failed(AudioError::DeviceUnavailable))
    })
}

/// The thread's body: take the DSP, run the stream, say it ended, hand the DSP back.
fn run(
    plan: &StreamPlan,
    dsp: &Receiver<LaneDsp>,
    shared: &Arc<StreamShared>,
    ready: &Sender<Result<Opened, AudioError>>,
    events: &Sender<Event>,
) -> Ended {
    let Ok(mut dsp) = dsp.recv() else {
        return Ended::with(None, Outcome::Stopped);
    };
    let outcome = stream(plan, &mut dsp, shared, ready, events);
    match &outcome {
        Outcome::Stopped => {}
        other => log::info!("{} lane's stream ended: {other:?}", plan.direction.key()),
    }
    let _ = events.send(Event::StreamEnded {
        direction: plan.direction,
        generation: plan.generation,
    });
    Ended::with(Some(dsp), outcome)
}

/// Open the two streams, tell the control thread how that went, and run them.
fn stream(
    plan: &StreamPlan,
    dsp: &mut LaneDsp,
    shared: &Arc<StreamShared>,
    ready: &Sender<Result<Opened, AudioError>>,
    events: &Sender<Event>,
) -> Outcome {
    // Declared first, so dropped last: every COM object below is released before the thread
    // leaves the apartment.
    let _apartment = match Apartment::join() {
        Ok(apartment) => apartment,
        Err(error) => {
            let error = AudioError::WindowsAudioUnavailable(error.message());
            let _ = ready.send(Err(error.clone()));
            return Outcome::Failed(error);
        }
    };
    if plan.capture_only {
        return stream_capture_only(plan, dsp, shared, ready, events);
    }
    let (capture, render) = match open(plan) {
        Ok(streams) => streams,
        Err(error) => {
            let _ = ready.send(Err(error.clone()));
            return Outcome::Failed(error);
        }
    };
    // The lane's own sessions, watched for an exclusive-mode client taking either endpoint over
    // while the stream runs (the driver design §4.6, item 5): dropped with the streams, on this
    // thread. Declared after them, so unregistered first.
    let _sessions = [
        capture.watch_session(events, plan.direction, plan.generation, &plan.capture),
        render.watch_session(events, plan.direction, plan.generation, &plan.render),
    ];
    let format = capture.format();
    let channels = usize::from(format.channels);
    let targets = Targets::new(
        quantum_frames(format.rate),
        capture.period(),
        render.period(),
    );
    dsp.set_format(format.rate as f32, channels);
    // The subwoofer, the front pair and the side of every channel, from the channel mask: the
    // music chain's business, ignored by the voice chain's lane.
    dsp.set_layout(&format.layout());
    // What the microphone really carries, recorded at 48 kHz whatever it is: the de-esser's
    // business, ignored by the music chain's lane.
    dsp.set_source_rate(
        capture
            .native_rate()
            .filter(|&rate| rate != format.rate)
            .map(|rate| rate as f32),
    );
    // The stream starts at the virtual device's volume, faded in from silence: the first block is
    // already at it rather than ramped there from unity.
    dsp.set_volume(&[shared.gain(); LANE_CHANNELS]);
    dsp.begin_pair();
    let opened = Opened {
        format,
        packet: capture.period(),
        period: render.period(),
        targets,
        raw: capture.raw(),
    };
    if let Err(error) = capture.start() {
        let error = open_error(&error);
        let _ = ready.send(Err(error.clone()));
        return Outcome::Failed(error);
    }
    // The microphone and its cable are open and the capture runs: the control thread hears so
    // now, before the echo canceller's far end is opened (design §2.2, "the mic is never held up
    // for the far end"; review a7).
    let _ = ready.send(Ok(opened));
    // The input lane's echo canceller: its far end's loopback opened and the canceller built for
    // the two streams' formats on a thread of its own (`super::deadline`) — both block and
    // allocate (`super::far_end`, "Real time") — while the microphone runs (fix round 2, R1). The
    // usual far end is open within [`FAR_OPEN_GRACE`], well inside the capture buffer's 200 ms,
    // and starts with the loop as before; a slower one is installed by the loop when it comes, and
    // one not open after [`FAR_OPEN_TIMEOUT`] is given up: the microphone runs without the
    // canceller (`EchoState::FarUnavailable`, retried on the engine's backoff). A stall costs the
    // canceller, never the microphone, however long it lasts. A canceller this plan has none for
    // goes.
    let max_block = dsp.block_bytes() / size_of::<f32>();
    let mut pc = None;
    let mut pc_thread: Option<PcSoundThread> = None;
    let mut pending_pc: Option<PendingPc> = None;
    if let Some(pc_plan) = plan.pc_mix.clone() {
        let ring = Arc::new(PcRing::new());
        pc = Some(PcSide {
            ring: Arc::clone(&ring),
            session: PcMixSession::new(format.rate, channels),
            scratch: Vec::with_capacity(max_block),
        });
        match pc_sound::spawn(pc_plan.clone(), Arc::clone(shared), Arc::clone(&ring)) {
            Some(thread) => {
                shared.pc.set_state(PcState::Starting);
                pc_thread = Some(thread);
            }
            None => {
                shared.pc.set_state(PcState::Unavailable);
                pending_pc = Some(PendingPc {
                    plan: pc_plan,
                    next_try: Instant::now() + PC_SPAWN_RETRY,
                });
            }
        }
    }
    let mut opening = dsp
        .as_input_mut()
        .and_then(|input| open_far_side(plan, input, &capture, shared));
    let mut far = None;
    if let Some(settled) = opening.as_ref().and_then(|pending| {
        settle_far(
            pending.wait(Instant::now() + FAR_OPEN_GRACE),
            dsp,
            shared,
            &capture,
        )
    }) {
        far = settled;
        opening = None;
    }
    log::info!(
        "{} lane: {} → {}, {} ch @ {} Hz, packets of {} frames, periods of {}, ring at {} \
         (held at {} with the frames in flight, a backlog {} above that), the chain {} frames late",
        plan.direction.key(),
        plan.capture,
        plan.render,
        format.channels,
        format.rate,
        opened.packet,
        opened.period,
        targets.ring,
        targets.goal(),
        targets.far,
        dsp.latency_frames()
    );
    let pro_audio = ProAudio::join();
    let started = Instant::now();
    shared.target.store(
        u32::try_from(targets.goal()).unwrap_or(u32::MAX),
        Ordering::Relaxed,
    );
    let mut lane = Pump {
        // The Linux ring's size, or room for twice the priming fill of a device whose periods are
        // long enough to need more: a ring the fill it is primed at does not fit in never plays.
        // The interpolator's history comes out of it, so that the slots stay a power of two.
        lane: LaneRing::new(
            plan.direction,
            targets,
            channels,
            format.rate,
            RING_CAPACITY_FRAMES
                .max(targets.prime().saturating_mul(2))
                .next_power_of_two()
                - HISTORY_FRAMES,
        ),
        chain: Chain {
            silence: vec![0; dsp.block_bytes()],
            channels,
            block_align: format.block_align(),
            gains: [1.0; LANE_CHANNELS],
        },
        started,
        muting: false,
        far,
        opening,
        pc,
        pc_thread,
        pending_pc,
        silent_mic: SilentMic::default(),
        packet_frames: opened.packet.max(1),
    };
    let outcome = lane.run(dsp, shared, &capture, &render);
    if let Some(thread) = lane.pc_thread.take() {
        thread.stop();
    }
    render.stop();
    capture.stop();
    if let Some(side) = lane.far.as_ref() {
        side.capture.stop();
        let stats = side.fifo.stats();
        log::info!(
            "{} lane: the echo canceller's far end stopped ({:?}); {:+.1} ppm off the microphone, \
             {stats:?}",
            plan.direction.key(),
            shared.echo_state(),
            side.fifo.ppm()
        );
    }
    drop(pro_audio);
    log::info!(
        "{} lane: stream stopped; the clocks {:+.1} ppm apart, {} jumps dropping {} frames, {} of \
         silence played short, the device found empty {} times",
        plan.direction.key(),
        lane.lane.drift.ppm(),
        shared.jumps.load(Ordering::Relaxed),
        shared.dropped.load(Ordering::Relaxed),
        shared.underruns.load(Ordering::Relaxed),
        shared.starved.load(Ordering::Relaxed)
    );
    outcome
}

/// The calibration wizard's temporary capture-only stream: opens only the microphone (forced RAW
/// or forced non-RAW per `raw_override`), runs packets through the input DSP chain and its meters
/// and discards the output — no render/cable stream is opened and no device is written. The
/// control thread starts and stops it with the wizard's hold; `GetLatency`/echo/ring of the lanes
/// do not apply.
fn stream_capture_only(
    plan: &StreamPlan,
    dsp: &mut LaneDsp,
    shared: &StreamShared,
    ready: &Sender<Result<Opened, AudioError>>,
    events: &Sender<Event>,
) -> Outcome {
    let enumerator = match com::Enumerator::new() {
        Ok(enumerator) => enumerator,
        Err(error) => {
            let error = AudioError::WindowsAudioUnavailable(error.message());
            let _ = ready.send(Err(error.clone()));
            return Outcome::Failed(error);
        }
    };
    let device = match enumerator.device(&plan.capture) {
        Ok(device) => device,
        Err(error) => {
            let error = open_error(&error);
            let _ = ready.send(Err(error.clone()));
            return Outcome::Failed(error);
        }
    };
    let capture = match CaptureStream::open(&device, plan.source()) {
        Ok(capture) => capture,
        Err(error) => {
            let error = if com::is_device_in_use(&error) {
                AudioError::DeviceInExclusiveUse
            } else {
                open_error(&error)
            };
            let _ = ready.send(Err(error.clone()));
            return Outcome::Failed(error);
        }
    };
    let _session = capture.watch_session(events, plan.direction, plan.generation, &plan.capture);
    let format = capture.format();
    let channels = usize::from(format.channels);
    let period = capture.period();
    let targets = Targets::new(quantum_frames(format.rate), period, period);
    dsp.set_format(format.rate as f32, channels);
    dsp.set_layout(&format.layout());
    dsp.set_source_rate(
        capture
            .native_rate()
            .filter(|&rate| rate != format.rate)
            .map(|rate| rate as f32),
    );
    dsp.set_volume(&[1.0; LANE_CHANNELS]);
    dsp.begin_pair();
    let opened = Opened {
        format,
        packet: period,
        period,
        targets,
        raw: capture.raw(),
    };
    if let Err(error) = capture.start() {
        let error = open_error(&error);
        let _ = ready.send(Err(error.clone()));
        return Outcome::Failed(error);
    }
    let _ = ready.send(Ok(opened));
    let started = Instant::now();
    let chain = Chain {
        silence: vec![0; dsp.block_bytes()],
        channels,
        block_align: format.block_align(),
        gains: [1.0; LANE_CHANNELS],
    };
    let outcome = (|| loop {
        match shared.request.load(Ordering::Acquire) {
            NOW | FADE => return Outcome::Stopped,
            _ => {}
        }
        let wake = shared.wake.as_ref();
        let capture_event = capture.event();
        let woken = match (capture_event, wake) {
            (Some(event), Some(wake)) => com::wait_any(&[event, wake], POLL),
            (Some(event), None) => com::wait_any(&[event], POLL),
            (None, Some(wake)) => com::wait_any(&[wake], POLL),
            (None, None) => {
                std::thread::sleep(POLL.min(Duration::from_millis(1).max(POLL / 2)));
                Woken::TimedOut
            }
        };
        if woken == Woken::Failed {
            return Outcome::Failed(AudioError::DeviceUnavailable);
        }
        let _at = started.elapsed().as_secs_f64();
        let taken = capture.drain(|packet, _age| {
            let frames = match &packet {
                Packet::Samples(bytes) => bytes.len() / chain.block_align.max(1),
                Packet::Silence(frames) => *frames,
            };
            chain.run(dsp, packet, false, None, |samples| {
                shared.heard(samples);
            });
            shared.cycles.fetch_add(1, Ordering::Relaxed);
            shared.frames.fetch_add(frames as u64, Ordering::Relaxed);
        });
        if let Err(error) = taken {
            return failure(&error);
        }
        if capture_event.is_none() && wake.is_none() && started.elapsed() > Duration::from_secs(1) {
            // Polled endpoint without an event: drain again after a short rest.
            std::thread::yield_now();
        }
    })();
    capture.stop();
    outcome
}

/// Open the capture stream and the render stream of `plan`, the render stream at the capture
/// stream's format.
fn open(plan: &StreamPlan) -> Result<(CaptureStream, RenderStream), AudioError> {
    let enumerator = com::Enumerator::new()
        .map_err(|error| AudioError::WindowsAudioUnavailable(error.message()))?;
    let capture_device = enumerator
        .device(&plan.capture)
        .map_err(|error| open_error(&error))?;
    let render_device = enumerator
        .device(&plan.render)
        .map_err(|error| open_error(&error))?;
    let refused = |id: &str, side: Side, error: &windows_core::Error| {
        let what = match side {
            Side::Capture => "capture",
            Side::Render => "render",
        };
        if com::is_device_in_use(error) {
            log::warn!("{id}: no {what} stream: another application holds it in exclusive mode");
            exclusive_error(plan.direction, side)
        } else {
            log::warn!("{id}: no {what} stream: {error}");
            open_error(error)
        }
    };
    let capture = CaptureStream::open(&capture_device, plan.source())
        .map_err(|error| refused(&plan.capture, Side::Capture, &error))?;
    let render = RenderStream::open(&render_device, &capture.format())
        .map_err(|error| refused(&plan.render, Side::Render, &error))?;
    Ok((capture, render))
}

/// Which of a lane's two streams.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    /// The stream captured: the virtual device looped back (output lane), the microphone (input).
    Capture,
    /// The stream rendered to: the real device (output lane), the cable (input).
    Render,
}

/// The error a lane's stream held in exclusive mode by another application is reported as (the
/// driver design §4.6, item 1): the virtual endpoint's hold or the real device's. The output lane
/// captures its virtual device and renders to the real one; the input lane captures the real
/// microphone and renders into its cable.
pub(crate) const fn exclusive_error(direction: DeviceDirection, side: Side) -> AudioError {
    match (direction, side) {
        (DeviceDirection::Output, Side::Capture) | (DeviceDirection::Input, Side::Render) => {
            AudioError::VirtualDeviceInExclusiveUse
        }
        (DeviceDirection::Output, Side::Render) | (DeviceDirection::Input, Side::Capture) => {
            AudioError::DeviceInExclusiveUse
        }
    }
}

/// The endpoint of `plan` an exclusive-use `error` names ([`exclusive_error`]): the lane's virtual
/// endpoint or its real device; `None` for any other error.
pub(crate) fn exclusive_endpoint<'a>(plan: &'a StreamPlan, error: &AudioError) -> Option<&'a str> {
    let virtual_side = match plan.direction {
        DeviceDirection::Output => plan.capture.as_str(),
        DeviceDirection::Input => plan.render.as_str(),
    };
    let real_side = match plan.direction {
        DeviceDirection::Output => plan.render.as_str(),
        DeviceDirection::Input => plan.capture.as_str(),
    };
    match error {
        AudioError::VirtualDeviceInExclusiveUse => Some(virtual_side),
        AudioError::DeviceInExclusiveUse => Some(real_side),
        _ => None,
    }
}

/// How much later than the loopback has a far frame the render device plays it, when its period
/// cannot be read: two default periods of a shared-mode stream.
const RENDER_LATENCY_GUESS: Duration = Duration::from_millis(20);

/// The far end of the input lane's echo canceller as the stream thread keeps it: the far device's
/// loopback and the FIFO that brings it onto the microphone's clock (`super::far_end`).
struct FarSide {
    /// The far device's endpoint ID, for the log.
    id: String,
    capture: CaptureStream,
    fifo: FarFifo,
    /// How many far frames each microphone packet takes, and in what pieces.
    feed: FarFeed,
    /// The loopback still delivers: `false` once it failed, after which the FIFO, given nothing,
    /// hands the canceller silence (`EchoState::FarGone`).
    live: bool,
    /// When the FIFO's counters were last published ([`FarShared::publish`]).
    published: f64,
    /// When the canceller's and the presence test's findings were last published
    /// ([`FarShared::publish_findings`]).
    found: f64,
}

impl FarSide {
    /// Take every loopback packet waiting into the FIFO, at `at` on the lane's time line. A
    /// loopback that fails stops only the far end: the microphone goes on.
    fn drain(&mut self, at: f64, shared: &StreamShared) {
        if self.live {
            let format = self.capture.format();
            let (align, rate) = (format.block_align(), f64::from(format.rate.max(1)));
            let fifo = &mut self.fifo;
            let taken = self.capture.drain_flagged(|packet, age, gap| {
                let (frames, samples) = match packet {
                    Packet::Samples(bytes) => (bytes.len() / align.max(1), Some(bytes)),
                    Packet::Silence(frames) => (frames, None),
                };
                // As the microphone's packets are read.
                let recorded = recorded_at(at, age, frames, rate, false);
                fifo.arrived(at, recorded, frames, samples, gap);
            });
            if let Err(error) = taken {
                self.live = false;
                shared.far.set_state(if com::is_device_gone(&error) {
                    EchoState::FarGone
                } else {
                    EchoState::FarFailed
                });
            }
        }
        if at - self.published >= 1.0 {
            self.published = at;
            let ms = 1000.0 / f64::from(self.capture.format().rate.max(1));
            shared.far.publish(
                &self.fifo.stats(),
                self.fifo.ppm(),
                self.fifo.fill() * ms,
                self.fifo.set_point() * ms,
            );
        }
    }

    /// The far end for a microphone packet of `frames` frames whose last frame was recorded at
    /// `recorded` (or came at `at`), to `input`'s canceller — or, with none to give it to, only
    /// taken, so that the FIFO keeps its time.
    fn feed(
        &mut self,
        at: f64,
        recorded: Option<f64>,
        frames: usize,
        mut input: Option<&mut InputDsp>,
    ) {
        let fifo = &mut self.fifo;
        self.feed.pieces(frames, |now, behind| {
            // The end of this piece, on the microphone's time line.
            let far = fifo.read(at, recorded.map(|end| end - behind), now);
            if let Some(input) = input.as_deref_mut() {
                input.analyze_far_end(far);
            }
        });
    }
}

/// What the echo canceller's far end is opened from, off the stream thread: the two endpoints,
/// the microphone stream's format, and what the canceller it replaces learnt.
struct FarRequest {
    /// The microphone's endpoint ID and the far device's.
    microphone: String,
    far: String,
    headphones: bool,
    mic: StreamFormat,
    /// The microphone stream's packet, in frames.
    mic_packet: usize,
    /// The microphone is mono, opened as a pair of equal channels (review a6).
    mic_mono: bool,
    /// The formats the canceller it replaces was built for and the delay it learnt, when it was
    /// built for the same two endpoints: the new one starts from that delay if the formats are
    /// the same too.
    learnt: Option<([(u32, u16); 2], u32)>,
}

impl FarRequest {
    fn new(plan: &StreamPlan, echo: &EchoPlan, input: &InputDsp, capture: &CaptureStream) -> Self {
        Self {
            microphone: plan.capture.clone(),
            far: echo.far.clone(),
            headphones: echo.headphones,
            mic: capture.format(),
            mic_packet: capture.period(),
            mic_mono: capture.native_mono(),
            learnt: input
                .echo()
                .filter(|old| old.microphone == plan.capture && old.far == echo.far)
                .and_then(|old| Some((old.formats, old.canceller.delay_hint_ms()?))),
        }
    }
}

/// The far end opened and started, and the canceller built for it: to be installed by the stream
/// thread ([`settle_far`]).
struct FarBuilt {
    echo: Box<Echo>,
    side: FarSide,
    /// The delay hint the canceller was given, in milliseconds.
    hint: u32,
}

// SAFETY: the loopback's COM objects (`IAudioClient`, `IAudioCaptureClient`) are made by the far
// end's thread inside the multithreaded apartment ([`build_far`] joins it first) and then used
// and released only by threads in that same apartment: the stream thread, which joined it before
// anything else, or the far end's thread again when nobody took them. Within one apartment an
// interface pointer needs no marshalling, so moving it between its threads is sound; the event
// handle is `Send` already ([`WaitEvent`]). Everything else in it is plain Rust.
#[allow(unsafe_code)]
unsafe impl Send for FarBuilt {}

/// What opening the far end came to: the far end and its canceller, or the state to show
/// instead.
type FarOpened = Result<FarBuilt, EchoState>;

/// Start opening `plan`'s echo canceller's far end for the microphone stream `capture`, on a
/// thread of its own ([`Deadlined`], due within [`FAR_OPEN_TIMEOUT`]); `None` when the plan has no
/// canceller, or no thread could be started (the reason in [`StreamShared::far`]). The canceller
/// `input` had goes here, before the loop, once what it learnt is read: the new one is installed
/// when its far end is open (design §2.2: the microphone is never held up for the far end).
fn open_far_side(
    plan: &StreamPlan,
    input: &mut InputDsp,
    capture: &CaptureStream,
    shared: &StreamShared,
) -> Option<Deadlined<FarOpened>> {
    let request = plan
        .echo
        .as_ref()
        .map(|echo| FarRequest::new(plan, echo, input, capture));
    drop(input.install_echo(None));
    let request = request?;
    shared.far.set_state(EchoState::Starting);
    let far = request.far.clone();
    match deadline::spawn("crossfx-far-end", FAR_OPEN_TIMEOUT, move |sender| {
        build_far(&request, sender);
    }) {
        Ok(pending) => Some(pending),
        Err(error) => {
            log::warn!("{far}: no thread to open the echo canceller's far end on: {error}");
            shared.far.set_state(EchoState::FarUnavailable);
            None
        }
    }
}

/// The far end's thread: open the far device's loopback, build the canceller for the two
/// streams' formats, start the loopback, and send it all to the stream thread — or, when nobody
/// waits for it any more, release it here, inside the apartment it was made in.
fn build_far(request: &FarRequest, sender: &Sender<FarOpened>) {
    // Declared first, so dropped last.
    let _apartment = match Apartment::join() {
        Ok(apartment) => apartment,
        Err(error) => {
            log::warn!(
                "{}: no far end for the echo canceller: {}",
                request.far,
                error.message()
            );
            let _ = sender.send(Err(EchoState::FarUnavailable));
            return;
        }
    };
    if let Err(late) = sender.send(far_built(request))
        && let Ok(built) = late.into_inner()
    {
        log::info!(
            "{}: the echo canceller's far end opened after the microphone's stream gave up on it \
             or ended; released",
            request.far
        );
        built.side.capture.stop();
    }
}

/// Open and start the far end of `request` and build its canceller (on the far end's thread):
/// the state to show instead when the far device's loopback cannot be opened or started, or the
/// canceller cannot be built — the microphone then runs without (design §2.2).
///
/// A canceller for the same microphone and far device, at the same formats, as the one it
/// replaces starts at the delay that one learnt ([`crossfx_aec::EchoCanceller::delay_hint_ms`]);
/// any other at the hint the two streams' latencies and the FIFO's fill give ([`delay_hint_ms`]).
fn far_built(request: &FarRequest) -> FarOpened {
    let (loopback, render_latency) = open_far(&request.far).map_err(|error| {
        if com::is_device_in_use(&error) {
            log::warn!(
                "{}: no far end for the echo canceller: another application holds it in \
                 exclusive mode",
                request.far
            );
            EchoState::FarInUse
        } else {
            log::warn!(
                "{}: no far end for the echo canceller: {error}",
                request.far
            );
            EchoState::FarUnavailable
        }
    })?;
    let (mic, far) = (request.mic, loopback.format());
    let config = AecConfig {
        sample_rate: mic.rate,
        capture_channels: usize::from(mic.channels),
        render_sample_rate: far.rate,
        render_channels: usize::from(far.channels),
        headphones: request.headphones,
    };
    // A mono microphone is opened as a pair of equal channels: cancelled once and copied, at half
    // the cost of one AEC3 per channel (review a6).
    let built = if request.mic_mono {
        EchoCanceller::with_identical_capture_channels(config)
    } else {
        EchoCanceller::new(config)
    };
    let mut canceller = built.map_err(|error| {
        log::warn!("{}: no echo canceller: {error}", request.microphone);
        EchoState::Refused
    })?;
    let fifo = FarFifo::new(
        usize::from(far.channels),
        far.rate,
        loopback.period(),
        request.mic_packet,
        loopback.event().is_none(),
    );
    let feed = FarFeed::new(far.rate, mic.rate);
    let formats = [(mic.rate, mic.channels), (far.rate, far.channels)];
    // Learnt on the same two endpoints at the same two formats, or not at all: a format that
    // changed on the same device — a Bluetooth headset's call profile — changed its latency too
    // (our check of Qwen's Q3 report, F3). The control thread takes the old canceller out first
    // when the old loopback went under it.
    let learnt = request
        .learnt
        .filter(|(old, _)| *old == formats)
        .map(|(_, hint)| hint);
    let hint = learnt.unwrap_or_else(|| {
        delay_hint_ms(render_latency, fifo.set_point() / feed.nominal(), mic.rate)
    });
    canceller.set_stream_delay_ms(hint);
    let presence = Presence::new(
        mic.rate,
        usize::from(mic.channels),
        far.rate,
        usize::from(far.channels),
        canceller.latency_frames(),
        hint,
    );
    if let Err(error) = loopback.start() {
        log::warn!(
            "{}: the echo canceller's far end did not start: {error}",
            request.far
        );
        return Err(EchoState::FarUnavailable);
    }
    Ok(FarBuilt {
        echo: Box::new(Echo {
            canceller,
            microphone: request.microphone.clone(),
            far: request.far.clone(),
            formats,
            presence,
        }),
        side: FarSide {
            id: request.far.clone(),
            capture: loopback,
            fifo,
            feed,
            live: true,
            published: f64::NEG_INFINITY,
            found: 0.0,
        },
        hint,
    })
}

/// What the far end's opening came to, for the stream thread: `None` while it is under way;
/// `Some` once it is settled — the far end installed with its canceller in front of `dsp`'s voice
/// chain, or none, the reason in [`StreamShared::far`].
///
/// Called before the loop and at each of its wakes until it settles. Once a stream it moves a
/// box and a far side into place (the canceller's slot is empty since [`open_far_side`]: nothing
/// is dropped) and writes a log line; nothing else allocates, frees or blocks.
fn settle_far(
    waited: Waited<FarOpened>,
    dsp: &mut LaneDsp,
    shared: &StreamShared,
    capture: &CaptureStream,
) -> Option<Option<FarSide>> {
    let built = match waited {
        Waited::Pending => return None,
        Waited::Done(Ok(built)) => built,
        Waited::Done(Err(state)) => {
            shared.far.set_state(state);
            return Some(None);
        }
        Waited::Overdue => {
            log::warn!(
                "input lane: the echo canceller's far end took longer than {FAR_OPEN_TIMEOUT:?} \
                 to open; the microphone runs without it"
            );
            shared.far.set_state(EchoState::FarUnavailable);
            return Some(None);
        }
        Waited::Lost => {
            log::warn!("input lane: the echo canceller's far end could not be opened");
            shared.far.set_state(EchoState::FarUnavailable);
            return Some(None);
        }
    };
    let Some(input) = dsp.as_input_mut() else {
        return Some(None);
    };
    let FarBuilt { echo, side, hint } = built;
    let cancelled = echo.canceller.cancelled_channels();
    shared.far.hint_ms.store(hint, Ordering::Relaxed);
    drop(input.install_echo(Some(echo)));
    shared.far.set_state(EchoState::Running);
    let (far, mic) = (side.capture.format(), capture.format());
    log::info!(
        "input lane: echo cancelled against {}, {} ch @ {} Hz, packets of {} frames, the far end \
         held {:.1} ms behind the microphone, a delay hint of {hint} ms (the microphone's stream \
         latency of {:.1} ms left out of it), the microphone cancelled by {cancelled} AEC3",
        side.id,
        far.channels,
        far.rate,
        side.capture.period(),
        side.fifo.set_point() * 1000.0 / f64::from(far.rate.max(1)),
        capture.latency() as f64 * 1000.0 / f64::from(mic.rate.max(1)),
    );
    Some(Some(side))
}

/// The loopback of the playback endpoint `id` for the echo canceller's far end, and how long the
/// endpoint takes to play what the loopback has: twice its default period
/// (`com::Device::default_period`), or [`RENDER_LATENCY_GUESS`].
fn open_far(id: &str) -> windows_core::Result<(CaptureStream, Duration)> {
    let enumerator = com::Enumerator::new()?;
    let device = enumerator.device(id)?;
    let loopback = CaptureStream::open(&device, Source::FarEnd)?;
    let latency = device
        .default_period()
        .ok()
        .filter(|period| !period.is_zero())
        .map_or(RENDER_LATENCY_GUESS, |period| period * 2);
    Ok((loopback, latency))
}

/// The [`AudioError`] a stream that could not be opened is reported as: the original's
/// `AUDCLNT_E_DEVICE_IN_USE` / `AUDCLNT_E_UNSUPPORTED_FORMAT` latch (`sndDevicesSetupDevices.cpp:500`)
/// split into the two errors the GUI already names.
fn open_error(error: &windows_core::Error) -> AudioError {
    if com::is_device_gone(error) {
        AudioError::DeviceNotPresent
    } else if com::is_format_refused(error) {
        AudioError::FormatNegotiation
    } else if com::is_service_gone(error) {
        AudioError::WindowsAudioUnavailable(error.message())
    } else {
        AudioError::DeviceUnavailable
    }
}

/// How a stream that failed while it ran ended.
fn failure(error: &windows_core::Error) -> Outcome {
    if com::is_device_gone(error) {
        Outcome::DeviceGone
    } else if com::is_service_gone(error) {
        Outcome::ServiceGone(error.message())
    } else {
        Outcome::Failed(AudioError::DeviceUnavailable)
    }
}

/// Whether a block of little-endian `f32` holds anything but silence.
fn holds_sound(bytes: &[u8]) -> bool {
    bytes
        .as_chunks::<{ size_of::<f32>() }>()
        .0
        .iter()
        .any(|word| f32::from_le_bytes(*word) != 0.0)
}

/// When the last frame of a packet of `frames` frames at `rate` was recorded, on the lane's time line,
/// from how long before `at` its first one was (`CaptureStream::drain`). A stamp ahead of now is the
/// output lane's loopback's alone (`ahead`; `super::ring`, "Stamps ahead of their packets"): the
/// microphone's lane and the echo canceller's far end pair two devices' frames by when they were
/// recorded, and a frame that is here already was not recorded later.
fn recorded_at(at: f64, age: Option<f64>, frames: usize, rate: f64, ahead: bool) -> Option<f64> {
    age.filter(|&age| ahead || age >= 0.0)
        .map(|age| at - age + frames as f64 / rate)
}

/// The loop's state: everything the stream thread keeps between two wakes.
struct Pump {
    /// The ring and the render step (`super::pump`).
    lane: LaneRing,
    /// The chain's side of the ring.
    chain: Chain,
    /// When the stream began: the lane's time line starts there.
    started: Instant,
    /// A fade out has begun: the chain is silent from here on.
    muting: bool,
    /// The input lane's echo canceller's far end, while it has one.
    far: Option<FarSide>,
    /// Its far end still being opened, off the stream thread (fix round 2, R1): installed by the
    /// loop when it comes, given up after [`FAR_OPEN_TIMEOUT`].
    opening: Option<Deadlined<FarOpened>>,
    /// The PC sound mixed after the input lane's voice chain, when the setting is on.
    pc: Option<PcSide>,
    /// The running PC sound thread, if its capture slot was free at start-up or later.
    pc_thread: Option<PcSoundThread>,
    /// A PC-sound plan waiting for the single capture slot to become free.
    pending_pc: Option<PendingPc>,
    /// When silent packets stand in for a microphone that stopped, under an active PC mix.
    silent_mic: SilentMic,
    /// Frames in one microphone capture packet.
    packet_frames: usize,
}

/// A PC-sound capture plan waiting to start once a previous capture thread has gone.
struct PendingPc {
    plan: PcMixPlan,
    next_try: Instant,
}

/// One retry of a pending PC-sound start. Returns the started thread when the slot is free and
/// due; a busy slot leaves the plan pending for its next try.
fn retry_pending_pc<T>(
    pending: &mut Option<PendingPc>,
    now: Instant,
    mut try_start: impl FnMut(&PcMixPlan) -> Option<T>,
) -> Option<T> {
    let entry = pending.as_ref()?;
    if now < entry.next_try {
        return None;
    }
    match try_start(&entry.plan) {
        Some(started) => {
            *pending = None;
            Some(started)
        }
        None => {
            if let Some(entry) = pending.as_mut() {
                entry.next_try = now + PC_SPAWN_RETRY;
            }
            None
        }
    }
}

/// Whether one microphone packet counts as sound for the lane: real samples, a test sound
/// wanting to run, or an active PC mix that must keep the input path processing even when the
/// microphone itself is silent.
const fn input_packet_is_sound(
    packet_has_sound: bool,
    wants_to_run: bool,
    pc_active: bool,
) -> bool {
    packet_has_sound || wants_to_run || pc_active
}

/// When silent packets stand in for the microphone's under an active PC mix, on the lane's time
/// line. Only a microphone that has stopped is stood in for: one that delivers is never lost, only
/// late (`super::ring`, "A source that stops"), its packets may come in bursts of up to
/// [`PacketClock::BURST_SECONDS`], and silence put between two of them would be a hole in the
/// voice, and frames too many in the ring.
#[derive(Debug, Default)]
struct SilentMic {
    /// When the microphone last delivered; the stream's start until it has.
    last_real: f64,
    /// When the next silent packet is due, once the microphone has stopped.
    due: Option<f64>,
}

impl SilentMic {
    /// How many silent packets of `length` seconds to run now, at `at`: none while the microphone
    /// delivers (`heard`) or may still be between two bursts, and one a packet's length after
    /// that, however late the wakes come.
    fn packets_due(&mut self, at: f64, length: f64, heard: bool, pc_active: bool) -> usize {
        if heard {
            self.last_real = at;
        }
        let patience = PacketClock::BURST_SECONDS + length;
        if heard || !pc_active || at - self.last_real <= patience {
            self.due = None;
            return 0;
        }
        // The thread was away for longer than the ring bridges: nothing to catch up with.
        let mut due = self.due.filter(|due| at - due <= patience).unwrap_or(at);
        let mut packets = 0;
        while due <= at {
            due += length;
            packets += 1;
        }
        self.due = Some(due);
        packets
    }

    /// Whether silence stands in for the microphone now.
    const fn stands_in(&self) -> bool {
        self.due.is_some()
    }
}

/// The stream thread's side of the PC sound: reads the ring and mixes after the chain.
struct PcSide {
    ring: Arc<PcRing>,
    session: PcMixSession,
    scratch: Vec<f32>,
}

impl PcSide {
    fn mix(&mut self, samples: &[f32], channels: usize, push: &mut impl FnMut(&[f32])) {
        // Fully inactive: no scratch copy at all, just keep discarding stale PC audio.
        if self.session.is_inactive() {
            self.session.discard_inactive(&self.ring);
            push(samples);
            return;
        }
        self.scratch.resize(samples.len(), 0.0);
        self.scratch.copy_from_slice(samples);
        if self.session.mix(&mut self.scratch, channels, &self.ring) {
            push(&self.scratch);
        } else {
            push(samples);
        }
    }
}

/// What runs a packet through the lane's chain into the ring.
struct Chain {
    /// A block of silence, for packets the capture stream marks silent.
    silence: Vec<u8>,
    channels: usize,
    block_align: usize,
    gains: [f32; LANE_CHANNELS],
}

impl Pump {
    fn run(
        &mut self,
        dsp: &mut LaneDsp,
        shared: &Arc<StreamShared>,
        capture: &CaptureStream,
        render: &RenderStream,
    ) -> Outcome {
        let mut fade: Option<Fade> = None;
        loop {
            let now = Instant::now();
            // A capture slot held briefly by the previous PC-sound thread is tried again until
            // it is free.
            if self.pending_pc.is_some()
                && let Some(ring) = self.pc.as_ref().map(|side| Arc::clone(&side.ring))
            {
                let started = retry_pending_pc(&mut self.pending_pc, now, |plan| {
                    pc_sound::spawn(plan.clone(), Arc::clone(shared), Arc::clone(&ring))
                });
                if let Some(thread) = started {
                    shared.pc.set_state(PcState::Starting);
                    self.pc_thread = Some(thread);
                }
            }
            match shared.request.load(Ordering::Acquire) {
                NOW => return Outcome::Stopped,
                FADE => {
                    let fade = fade.get_or_insert_with(|| Fade {
                        mute_at: now
                            + Duration::from_millis(u64::from(
                                shared.tail_ms.load(Ordering::Relaxed),
                            )),
                        done_at: None,
                        limit: now + FADE_LIMIT,
                    });
                    if self.lane.is_idle() || now >= fade.limit {
                        return Outcome::Stopped;
                    }
                    if !self.muting && now >= fade.mute_at {
                        self.muting = true;
                        // What is queued now is the last of the unmuted sound; the fade follows
                        // it, and a period after that the device has played it all.
                        let queued = self.lane.ring.len() + render.padding().unwrap_or(0);
                        let queued =
                            Duration::from_secs_f64(queued as f64 / f64::from(self.lane.rate()));
                        fade.done_at = Some(
                            now + queued + Duration::from_secs_f32(MUTE_FADE_SECONDS) + POLL * 2,
                        );
                    }
                    if fade.done_at.is_some_and(|done| now >= done) {
                        return Outcome::Stopped;
                    }
                }
                _ => {}
            }

            // The render stream's event, the capture stream's when it has one, and the control
            // thread's wake: an idle lane waits on them for long (`IDLE_WAIT`), any other for a
            // poll's length at most.
            // The echo canceller's far end too, when the input lane has one that still delivers.
            let far_events = self
                .far
                .as_ref()
                .filter(|far| far.live)
                .map(|far| far.capture.event());
            let timeout = wait_for(
                self.lane.is_idle(),
                self.lane.is_playing(),
                capture.event().is_some() && far_events.is_none_or(|event| event.is_some()),
                shared.wake.is_some(),
            );
            // A far end being opened is looked for at the poll's pace: nothing signals its coming.
            let timeout = if self.opening.is_some() {
                timeout.min(POLL)
            } else {
                timeout
            };
            let timeout = if self.pending_pc.is_some() {
                timeout.min(PC_SPAWN_RETRY)
            } else {
                timeout
            };
            let mut events = [render.event(); 4];
            let mut count = 1;
            for event in [capture.event(), far_events.flatten(), shared.wake.as_ref()]
                .into_iter()
                .flatten()
            {
                if let Some(slot) = events.get_mut(count) {
                    *slot = event;
                    count += 1;
                }
            }
            let woken = com::wait_any(events.get(..count).unwrap_or_default(), timeout);
            if woken == Woken::Failed {
                return Outcome::Failed(AudioError::DeviceUnavailable);
            }

            let now = Instant::now();
            let at = now.saturating_duration_since(self.started).as_secs_f64();
            let muted = shared.system_mute.load(Ordering::Relaxed) || self.muting;
            if let Some(pc) = self.pc.as_mut() {
                pc.session.set_state(shared.pc.state().running(), muted);
            }
            self.chain.gains.fill(shared.gain());
            // A far end opened since the last wake is installed now, or given up once overdue: once
            // a stream, with its one log line, and the channel it came by released (fix round 2,
            // R1).
            if let Some(settled) = self
                .opening
                .as_ref()
                .and_then(|pending| settle_far(pending.poll(now), dsp, shared, capture))
            {
                self.far = settled;
                self.opening = None;
            }
            // The far end first: what the microphone's packets take of it should be in.
            if let Some(far) = self.far.as_mut() {
                far.drain(at, shared);
            }
            let mut heard_packets = 0_usize;
            let taken = capture.drain(|packet, age| {
                heard_packets += 1;
                self.take(dsp, shared, packet, age, at, muted);
            });
            if let Err(error) = taken {
                return failure(&error);
            }
            let pc_active = self
                .pc
                .as_ref()
                .is_some_and(|side| side.session.wants_stream());
            self.feed_pc_silence(dsp, shared, pc_active, heard_packets, at, muted);
            // Once a second: what the canceller and the presence test found, for the status, and
            // AEC3's delay handed on to the presence test as the echo's lag.
            if let Some(far) = self.far.as_mut()
                && at - far.found >= 1.0
            {
                far.found = at;
                if let Some((stats, verdict, capped)) =
                    dsp.as_input_mut().and_then(InputDsp::echo_findings)
                {
                    shared.far.publish_findings(&stats, &verdict, capped);
                }
            }
            if self.lane.settle_idle(at) {
                // The newest snapshot and every event all the same, so that neither waits for
                // the next sound: the GUI's events would pile up against their queue's length.
                dsp.refresh();
            }
            let chain = &self.chain;
            let pc = &mut self.pc;
            let rendered = self.lane.render(render, shared, at, |ring, frames| {
                // Not counted as a block of the source's: what the chain makes of the silence
                // after it, not a packet it delivered.
                let mut dropped = 0;
                chain.run(
                    dsp,
                    Packet::Silence(frames),
                    muted,
                    pc.as_mut(),
                    |samples| {
                        dropped += ring.push(samples);
                    },
                );
                dropped
            });
            if let Err(error) = rendered {
                return failure(&error);
            }
        }
    }

    /// One packet from the capture stream: through the chain and into the ring, unless the lane is
    /// idle and the packet holds nothing (`LaneRing::arrived`).
    fn take(
        &mut self,
        dsp: &mut LaneDsp,
        shared: &StreamShared,
        packet: Packet<'_>,
        age: Option<f64>,
        at: f64,
        muted: bool,
    ) {
        let (frames, sound) = match packet {
            Packet::Samples(bytes) => (bytes.len() / self.chain.block_align, holds_sound(bytes)),
            Packet::Silence(frames) => (frames, false),
        };
        // A test sound of the calibration window, asked for or playing, counts as sound: the
        // stream of silence the engine plays for it starts an idle lane, and the lane does not go
        // idle under it (`super::test_sound`). An active PC mix counts as sound too: silent
        // microphone packets must still run the input chain so the PC sound after it is mixed
        // and the lane wakes from idle.
        let pc_active = self
            .pc
            .as_ref()
            .is_some_and(|side| side.session.wants_stream());
        let sound = input_packet_is_sound(sound, dsp.wants_to_run(), pc_active);
        let rate = f64::from(self.lane.rate().max(1));
        let recorded = recorded_at(at, age, frames, rate, self.lane.is_loopback());
        let Some(fade_in) = self.lane.arrived(at, recorded, frames, sound) else {
            // Not run through the chain: its far end is taken all the same, so that the FIFO keeps
            // time, but not given to the canceller, whose two sides' counts stay equal.
            if let Some(far) = self.far.as_mut() {
                far.feed(at, recorded, frames, None);
            }
            return;
        };
        if let Some(far) = self.far.as_mut() {
            // The far end of this packet reaches the canceller before the packet does.
            far.feed(at, recorded, frames, dsp.as_input_mut());
        }
        if fade_in {
            dsp.fade_in();
        }
        let lane = &mut self.lane;
        let pc = &mut self.pc;
        let lost = lane.take_lost();
        if lost > 0 {
            // Silence where the loopback's lost packets belonged, right before the packet after
            // them (`LaneRing::arrived`, "Lost packets"): not a block of the source's.
            self.chain
                .run(dsp, Packet::Silence(lost), muted, pc.as_mut(), |samples| {
                    lane.push(samples)
                });
        }
        self.chain.run(dsp, packet, muted, pc.as_mut(), |samples| {
            shared.heard(samples);
            lane.push(samples);
        });
        shared.cycles.fetch_add(1, Ordering::Relaxed);
        shared.frames.fetch_add(frames as u64, Ordering::Relaxed);
    }

    /// While the PC mix is active, keep the input chain running even if the microphone has stopped
    /// delivering: silent packets at the capture side's cadence, so that the post-chain mixer
    /// still runs and the lane does not go idle ([`SilentMic`]). A microphone that delivers, if
    /// only silence, drives the lane by itself.
    fn feed_pc_silence(
        &mut self,
        dsp: &mut LaneDsp,
        shared: &StreamShared,
        pc_active: bool,
        heard_packets: usize,
        at: f64,
        muted: bool,
    ) {
        let frames = self.packet_frames.max(1);
        let length = frames as f64 / f64::from(self.lane.rate().max(1));
        let stood_in = self.silent_mic.stands_in();
        let packets = self
            .silent_mic
            .packets_due(at, length, heard_packets > 0, pc_active);
        if !stood_in
            && self.silent_mic.stands_in()
            && let Some(pc) = self.pc.as_mut()
        {
            pc.session.catch_up(&pc.ring);
        }
        for _ in 0..packets {
            self.take(dsp, shared, Packet::Silence(frames), None, at, muted);
        }
    }
}

impl Chain {
    /// Run `packet` through the chain, handing each block it makes to `push`, and publish the
    /// chain's meters.
    fn run(
        &self,
        dsp: &mut LaneDsp,
        packet: Packet<'_>,
        muted: bool,
        mut pc: Option<&mut PcSide>,
        mut push: impl FnMut(&[f32]),
    ) {
        // Parameters are state: the newest snapshot. Events are not: all of them. The volume and
        // the mute are read once a block too.
        dsp.refresh();
        dsp.set_volume(&self.gains);
        dsp.set_system_mute(muted);

        let block = (dsp.block_bytes() / self.block_align).max(1) * self.block_align;
        match packet {
            Packet::Samples(bytes) => {
                for chunk in bytes.chunks(block) {
                    let Some(processed) = dsp.process_bytes(chunk, self.channels) else {
                        break;
                    };
                    if let Some(side) = pc.as_deref_mut() {
                        side.mix(processed, self.channels, &mut push);
                    } else {
                        push(processed);
                    }
                }
            }
            Packet::Silence(frames) => {
                let mut left = frames * self.block_align;
                while left > 0 {
                    let length = left.min(block).min(self.silence.len());
                    let Some(chunk) = self.silence.get(..length).filter(|chunk| !chunk.is_empty())
                    else {
                        break;
                    };
                    let Some(processed) = dsp.process_bytes(chunk, self.channels) else {
                        break;
                    };
                    if let Some(side) = pc.as_deref_mut() {
                        side.mix(processed, self.channels, &mut push);
                    } else {
                        push(processed);
                    }
                    left -= length;
                }
            }
        }
        dsp.publish_meters();
    }
}

/// A fade out under way.
struct Fade {
    /// When the chain falls silent: at the request, or after the tail asked for.
    mute_at: Instant,
    /// When the silence has reached the device, once the chain has fallen silent.
    done_at: Option<Instant>,
    /// When the stream ends whatever has been played.
    limit: Instant,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stamp_ahead_of_now_reaches_the_output_lane_alone() {
        let near = |got: Option<f64>, want: f64| got.is_some_and(|got| (got - want).abs() < 1e-9);
        for ahead in [true, false] {
            // Recorded 10 ms ago, its last frame just now; and one half a packet ahead of that.
            assert!(near(
                recorded_at(5.0, Some(0.01), 480, 48_000.0, ahead),
                5.0
            ));
            assert!(near(
                recorded_at(5.0, Some(0.0), 480, 48_000.0, ahead),
                5.01
            ));
            assert_eq!(recorded_at(5.0, None, 480, 48_000.0, ahead), None);
        }
        assert!(near(
            recorded_at(5.0, Some(-0.02), 480, 48_000.0, true),
            5.03
        ));
        assert_eq!(recorded_at(5.0, Some(-0.02), 480, 48_000.0, false), None);
    }

    #[test]
    fn silence_is_told_from_sound_by_its_samples() {
        let silent: Vec<u8> = [0.0_f32; 8].iter().flat_map(|s| s.to_le_bytes()).collect();
        assert!(!holds_sound(&silent));
        let mut sound = silent.clone();
        sound[20..24].copy_from_slice(&1e-6_f32.to_le_bytes());
        assert!(holds_sound(&sound));
        // Negative zero is silence too.
        let negative: Vec<u8> = [-0.0_f32; 4].iter().flat_map(|s| s.to_le_bytes()).collect();
        assert!(!holds_sound(&negative));
    }

    #[test]
    fn silent_microphone_packets_wake_an_idle_input_lane_only_with_active_pc_mix() {
        let make_lane = || {
            let targets = Targets::new(quantum_frames(48_000), 480, 480);
            LaneRing::new(
                DeviceDirection::Input,
                targets,
                2,
                48_000,
                RING_CAPACITY_FRAMES
                    .max(targets.prime().saturating_mul(2))
                    .next_power_of_two()
                    - HISTORY_FRAMES,
            )
        };
        // Feature off (or blocked): silent input leaves the lane idle, as before.
        let mut idle = make_lane();
        assert!(idle.is_idle());
        assert_eq!(
            idle.arrived(0.1, None, 480, input_packet_is_sound(false, false, false)),
            None
        );
        assert!(idle.is_idle());

        // Active PC mix: the same silent packet counts as sound, wakes the idle lane and keeps
        // it from going idle again while packets carry the mix.
        let mut woke = make_lane();
        assert!(woke.is_idle());
        assert_eq!(
            woke.arrived(0.2, None, 480, input_packet_is_sound(false, false, true)),
            Some(true)
        );
        assert!(!woke.is_idle());
        assert!(!woke.settle_idle(0.3));
    }

    #[test]
    fn a_microphone_that_delivers_is_never_padded_under_a_pc_mix() {
        // Wakes every millisecond, as the render side's and the far end's may come at any phase.
        // How many packets come at once, and how many milliseconds late every third time is.
        for (burst, late) in [(1, 0), (1, 3), (1, 9), (2, 0), (2, 5), (4, 3), (10, 5)] {
            let mut mic = SilentMic::default();
            let mut synthetic = 0;
            let mut next = 0;
            let mut round = 0;
            for ms in 0..5_000 {
                let heard = ms == next + if round % 3 == 2 { late } else { 0 };
                if heard {
                    round += 1;
                    next += burst * 10;
                }
                synthetic += mic.packets_due(f64::from(ms) / 1000.0, 0.01, heard, true);
            }
            assert_eq!(synthetic, 0, "bursts of {burst}, {late} ms late");
        }
    }

    #[test]
    fn a_microphone_that_stopped_is_stood_in_for_at_its_own_pace() {
        // Whatever the wakes' phase and pace, longer than a packet too, and whether it ever
        // delivered or not.
        for (length, wake) in [(0.01, 0.010_7), (0.01, 0.004), (0.003, 0.01), (0.01, 0.015)] {
            for delivered in [true, false] {
                let mut mic = SilentMic::default();
                let start = if delivered { 1.0 } else { 0.0 };
                if delivered {
                    assert_eq!(mic.packets_due(start, length, true, true), 0);
                }
                let mut packets = 0;
                let mut at = start;
                while at < start + 2.0 {
                    at += wake;
                    let due = mic.packets_due(at, length, false, true);
                    assert!(due == 0 || at - start > PacketClock::BURST_SECONDS + length);
                    packets += due;
                }
                let wanted = (2.0 - PacketClock::BURST_SECONDS - length) / length;
                assert!(
                    (packets as f64 - wanted).abs() <= 2.0 + 2.0 * wake / length,
                    "{packets} packets of {length} s at wakes of {wake} s, {wanted} wanted"
                );
                // It is back: at once no more silence, and none until it stops again.
                assert_eq!(mic.packets_due(at + 0.1, length, true, true), 0);
                assert_eq!(mic.packets_due(at + 0.15, length, false, true), 0);
            }
        }
    }

    #[test]
    fn a_stopped_microphone_is_not_caught_up_after_a_stall_or_without_a_pc_mix() {
        let mut mic = SilentMic::default();
        assert_eq!(mic.packets_due(5.0, 0.01, false, false), 0);
        // The mix begins long after the microphone stopped: one packet, not five seconds of them.
        assert_eq!(mic.packets_due(5.001, 0.01, false, true), 1);
        // Nor what the thread slept through.
        assert_eq!(mic.packets_due(9.0, 0.01, false, true), 1);
    }

    #[test]
    fn the_pc_sound_does_not_lag_after_the_microphone_paused() {
        // Packets of 10 ms both ways and a wake every millisecond, as `Pump::feed_pc_silence`
        // runs them. How long each pause is, in milliseconds, and how often one comes.
        for (pause, every) in [(1_000, 100_000), (80, 100_000), (80, 2_000), (105, 1_500)] {
            let ring = PcRing::new();
            let mut session = PcMixSession::new(48_000, 2);
            session.set_state(true, false);
            let mut mic = SilentMic::default();
            let mut since_pause = 0;
            for ms in 0..20_000 {
                if ms % 10 == 0 {
                    ring.push_stereo(&[0.2; 480 * 2]);
                }
                let paused = ms >= 1_000 && (ms - 1_000) % every < pause;
                since_pause = if paused { 0 } else { since_pause + 1 };
                let heard = !paused && ms % 10 == 5;
                let stood_in = mic.stands_in();
                let packets = mic.packets_due(f64::from(ms) / 1000.0, 0.01, heard, true);
                if !stood_in && mic.stands_in() {
                    session.catch_up(&ring);
                    assert!(ring.fill() <= 961, "{pause}/{every}: {}", ring.fill());
                }
                for _ in 0..packets + usize::from(heard) {
                    session.mix(&mut [0.0; 480 * 2], 2, &ring);
                }
                // The target and 40 ms, and the packet that came last.
                assert!(
                    since_pause < 1_000 || ring.fill() <= 960 + 1_920 + 480,
                    "{pause}/{every} at {ms} ms: {}",
                    ring.fill()
                );
            }
        }
    }

    #[test]
    fn active_pc_mix_adds_pc_sound_to_silent_mic_samples_and_inactive_is_bit_exact() {
        let ring = Arc::new(PcRing::new());
        let pc: Vec<f32> = (0..12_000).flat_map(|_| [0.5_f32, -0.5]).collect();
        assert_eq!(ring.push_stereo(&pc), 12_000);
        let mut side = PcSide {
            ring,
            session: PcMixSession::new(48_000, 2),
            scratch: Vec::new(),
        };
        side.session.set_state(true, false);
        assert!(side.session.wants_stream());
        let silent_mic = vec![0.0_f32; 480 * 2];
        let mut peak = 0.0_f32;
        for _ in 0..6 {
            let mut mixed = Vec::new();
            side.mix(&silent_mic, 2, &mut |samples| {
                mixed.extend_from_slice(samples)
            });
            assert_eq!(mixed.len(), silent_mic.len());
            peak = mixed.iter().fold(peak, |peak, &s| peak.max(s.abs()));
        }
        assert!(
            peak > 0.05,
            "silent mic samples must still carry the PC sound: peak {peak}"
        );

        // Blocked/off: the same samples are passed through bit-exact (including -0.0).
        side.session.set_state(false, false);
        assert!(!side.session.wants_stream());
        let mut samples = vec![0.0_f32; 64 * 2];
        samples[0] = -0.0;
        samples[3] = 0.25;
        let before: Vec<u32> = samples.iter().map(|s| s.to_bits()).collect();
        let mut passed = Vec::new();
        side.mix(&samples, 2, &mut |out| passed.extend_from_slice(out));
        assert_eq!(
            passed.iter().map(|s| s.to_bits()).collect::<Vec<_>>(),
            before
        );
    }

    #[test]
    fn pending_pc_start_retries_after_a_busy_capture_slot() {
        let plan = PcMixPlan {
            tap: "tap".to_owned(),
        };
        let now = Instant::now();
        let mut pending = Some(PendingPc {
            plan,
            next_try: now,
        });
        let mut attempts = 0_usize;
        // Previous capture thread still holds the slot: nothing starts, plan stays pending.
        let busy = retry_pending_pc(&mut pending, now, |_| {
            attempts += 1;
            None::<u8>
        });
        assert!(busy.is_none());
        assert!(pending.is_some());
        assert_eq!(attempts, 1);
        let due = pending.as_ref().expect("still pending").next_try;
        assert_eq!(due, now + PC_SPAWN_RETRY);
        // Not due yet: no attempt.
        let early = retry_pending_pc(&mut pending, now, |_| {
            attempts += 1;
            Some(7_u8)
        });
        assert!(early.is_none());
        assert_eq!(attempts, 1);
        // Slot released: the retry starts capture and clears the pending plan.
        let started = retry_pending_pc(&mut pending, due, |_| {
            attempts += 1;
            Some(7_u8)
        });
        assert_eq!(started, Some(7));
        assert!(pending.is_none());
        assert_eq!(attempts, 2);
    }

    #[test]
    fn ending_a_stream_stops_the_pc_sound_thread_cooperatively_and_publishes_nothing_after() {
        let shared = StreamShared::new(false, 1.0);
        let wake = shared.pc.wake_event().expect("wake event");
        assert!(!shared.pc.stop_requested());
        // What the control thread does when a stream thread is left behind: end_now wakes the
        // stream thread and signals the PC-sound thread's own stop/wake event.
        shared.end_now();
        assert!(shared.pc.stop_requested());
        assert_eq!(
            com::wait_any_of(&[wake.as_ref()], Duration::ZERO),
            com::WaitAny::Event(0)
        );
        shared.pc.set_state(PcState::Unavailable);
        assert_eq!(
            shared.pc_state(),
            PcState::Starting,
            "stopped thread publishes no state"
        );
    }

    #[test]
    fn an_idle_lane_waits_long_and_every_request_wakes_it() {
        // Idle, the render stream stopped, the capture side and the requests event-driven.
        assert_eq!(wait_for(true, false, true, true), IDLE_WAIT);
        // Anything else keeps to the poll: a sound playing, a render stream still draining, a
        // capture side read by polling, or no event for the requests.
        assert_eq!(wait_for(false, false, true, true), POLL);
        assert_eq!(wait_for(true, true, true, true), POLL);
        assert_eq!(wait_for(true, false, false, true), POLL);
        assert_eq!(wait_for(true, false, true, false), POLL);
        assert!(IDLE_WAIT <= super::super::SUPERVISOR_PERIOD);

        let shared = StreamShared::new(false, 1.0);
        let wake = shared.wake.as_ref().expect("an event to wake the thread");
        assert_eq!(com::wait_any(&[wake], Duration::ZERO), Woken::TimedOut);
        shared.fade_out(Duration::from_millis(60));
        assert_eq!(
            com::wait_any(&[wake], Duration::ZERO),
            Woken::Signalled,
            "a fade wakes the thread"
        );
        assert_eq!(
            com::wait_any(&[wake], Duration::ZERO),
            Woken::TimedOut,
            "once: the event resets itself"
        );
        shared.end_now();
        assert_eq!(
            com::wait_any(&[wake], Duration::ZERO),
            Woken::Signalled,
            "so does an end"
        );
        // A request made while the thread is not waiting is there for its next wait.
        shared.end_now();
        let started = Instant::now();
        assert_eq!(com::wait_any(&[wake], IDLE_WAIT), Woken::Signalled);
        assert!(started.elapsed() < IDLE_WAIT);
    }

    #[test]
    fn a_fade_is_asked_for_once_and_an_end_overrides_it() {
        let shared = StreamShared::new(false, 1.0);
        shared.fade_out(Duration::from_millis(60));
        assert_eq!(shared.request.load(Ordering::Relaxed), FADE);
        assert_eq!(shared.tail_ms.load(Ordering::Relaxed), 60);
        shared.end_now();
        shared.fade_out(Duration::ZERO);
        assert_eq!(
            shared.request.load(Ordering::Relaxed),
            NOW,
            "a fade does not undo an end"
        );
    }

    #[test]
    fn a_thread_stuck_past_its_time_is_left_behind_and_hands_the_dsp_back_once_it_ends() {
        let (lanes, _handover) = crate::lane_dsp::tests::lanes_for_tests();
        let dsp = lanes.output;
        let (release_tx, release) = crossbeam_channel::bounded::<()>(0);
        let (done_tx, done) = crossbeam_channel::bounded::<()>(0);
        let shared = Arc::new(StreamShared::new(false, 1.0));
        let join = std::thread::spawn(move || {
            let _done = done_tx;
            // Stuck in a call to WASAPI, as far as anyone can tell, until the test lets it go.
            let _ = release.recv();
            Ended::with(Some(dsp), Outcome::Stopped)
        });
        let ended = finish(join, &done, &shared, Duration::from_millis(20));
        assert!(ended.dsp.is_none(), "not waited for");
        assert_eq!(
            shared.request.load(Ordering::Relaxed),
            NOW,
            "told to end at once"
        );
        let thread = ended.left_behind.expect("left behind, not lost");
        drop(release_tx);
        assert!(done.recv().is_err(), "the thread ends once let go");
        let back = thread.collect();
        assert!(back.dsp.is_some(), "and the DSP comes back with it");
        assert!(back.left_behind.is_none());
    }

    #[test]
    fn the_gain_a_stream_plays_at_is_kept_to_unity_and_a_number() {
        let shared = StreamShared::new(false, 1.0);
        assert_eq!(shared.gain(), 1.0);
        shared.set_gain(0.25);
        assert_eq!(shared.gain(), 0.25);
        shared.set_gain(3.0);
        assert_eq!(shared.gain(), 1.0);
        shared.set_gain(f32::NAN);
        assert_eq!(shared.gain(), 0.0);
    }

    #[test]
    fn the_peak_is_the_loudest_sample_since_it_was_last_taken() {
        let shared = StreamShared::new(false, 1.0);
        assert_eq!(shared.take_peak(), 0.0);
        shared.heard(&[0.1, -0.5, f32::NAN, 0.2]);
        shared.heard(&[-0.0, 0.3]);
        shared.heard(&[]);
        assert_eq!(shared.take_peak(), 0.5);
        assert_eq!(shared.take_peak(), 0.0, "taken once");
    }
}
