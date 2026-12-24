//! The measurement workflow shared by both engines (K5, design §5.1–§5.3): a bounded RAW
//! capture ring filled by a platform worker thread, the pre-roll / arm / record deadlines, and
//! the pure analysis on the collected frames.
//!
//! The engines open a capture ([`Worker`]) for the chosen microphone, wait for its frames, arm the
//! output lane's measurement probe ([`MeasureStep::Arm`]), and when the lane reports the probe's
//! actual `Ended` phase plus the trailing 1.5 s have elapsed hand the worker to an analysis thread
//! and poll its result without blocking the control/supervisor thread. A request that is stopped
//! or cancelled drops the worker (detaching a possibly hung open instead of joining it) and never
//! produces an outcome. A `Muted` report — including one during the post-roll tail, which the lane
//! writes as `Muted` rather than `Ended` — refuses the attempt (`OutputMuted`) or finishes it as
//! `Interrupted` instead of decoding a truncated capture. Nothing here touches a device volume;
//! the ring holds channel-0 samples in memory only.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossfx_core::calibration::{
    MeasureFault, MeasureKind, MeasureOutcome, MeasureRefusal, MeasureRequest, PROBE_START_LIMIT,
    ProbePhase, ProbeReport, ProbeSound, TIMING_GROUP,
};

use crate::measure_capture::CaptureError;

/// How long capture runs before the probe is armed, so the marker search has room before the
/// first burst.
pub(crate) const PRE_ROLL: Duration = Duration::from_millis(300);
/// The probe's own lead: music fade-out (20 ms) and silence (40 ms).
pub(crate) const PROBE_LEAD_SECONDS: f64 = 0.060;
/// The longest the probe may wait for packets to flow before it starts (`PROBE_FLOWING`).
pub(crate) const START_WAIT: Duration = Duration::from_millis(300);
/// How long capture goes on after the probe's planned end.
pub(crate) const POST_ROLL: Duration = Duration::from_millis(1500);
/// How long the capture source may take to open before the attempt is refused with `NoCapture`
/// and the worker is detached rather than joined.
pub(crate) const OPENING_LIMIT: Duration = Duration::from_secs(3);
/// How long the capture may take to produce its initial pre-roll frames.
pub(crate) const PRE_ROLL_LIMIT: Duration = Duration::from_millis(1500);
/// How much captured audio the ring holds: 16 s at the capture's rate, with the 48 kHz floor so
/// a worst-case three-position timing measurement — 0.3 s pre-roll, the full 3 s wait for the
/// probe to start plus supervisor slack, 60 ms lead, 9.58 s of signal and the 1.5 s post-roll
/// (about 14.9 s) — never overflows it with 200 ms supervisor ticks.
pub(crate) const CAPTURE_SECONDS: f64 = 16.0;
/// The highest capture rate the ring is sized for.
pub(crate) const MAX_CAPTURE_RATE: f64 = 384_000.0;
/// The maximum number of sample slots a ring can keep (16 s at the highest supported rate).
const MAX_RING_SLOTS: usize = (CAPTURE_SECONDS * MAX_CAPTURE_RATE) as usize;

/// The most frames the ring keeps at `rate`: 16 s, never under the 48 kHz floor.
#[must_use]
pub(crate) fn ring_capacity(rate: f64) -> usize {
    let rate = if rate.is_finite() { rate.max(1.0) } else { 1.0 };
    (((CAPTURE_SECONDS * rate).ceil()) as usize)
        .max((CAPTURE_SECONDS * 48_000.0) as usize)
        .min(MAX_RING_SLOTS)
}

/// The bounded channel-0 capture ring: frames oldest first, oldest dropped on overflow.
///
/// Lock-free by construction so the PipeWire real-time process callback (or the Windows capture
/// drain loop) never waits on a mutex: one writer pushes `f32` bits into atomic slots and
/// advances a total-write counter; the control side only reads counters for [`Self::seconds`],
/// and takes everything after the writer has stopped. The slot storage is sized once for the
/// highest supported capture rate; [`Self::configure`] sets the effective 16-second capacity for
/// the actual rate before frames flow.
#[derive(Debug)]
pub(crate) struct CaptureRing {
    rate_bits: AtomicU64,
    capacity: AtomicUsize,
    written: AtomicU64,
    dropped: AtomicU64,
    slots: Box<[AtomicU32]>,
}

impl Default for CaptureRing {
    fn default() -> Self {
        Self::new()
    }
}

impl CaptureRing {
    /// An unconfigured ring; the worker configures it with its source's rate before pushing.
    #[must_use]
    pub(crate) fn new() -> Self {
        let slots = (0..MAX_RING_SLOTS)
            .map(|_| AtomicU32::new(0))
            .collect::<Vec<_>>()
            .into_boxed_slice();
        Self {
            rate_bits: AtomicU64::new(48_000.0_f64.to_bits()),
            capacity: AtomicUsize::new((CAPTURE_SECONDS * 48_000.0) as usize),
            written: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
            slots,
        }
    }

    /// The capture's rate in Hz: sets the ring's 16 s capacity and clears it. Called before
    /// frames flow; safe on a shared ring (`&self`).
    pub(crate) fn configure(&self, rate: f64) {
        let rate = if rate.is_finite() && rate > 0.0 {
            rate
        } else {
            48_000.0
        };
        self.rate_bits.store(rate.to_bits(), Ordering::Relaxed);
        self.capacity.store(ring_capacity(rate), Ordering::Relaxed);
        self.written.store(0, Ordering::Relaxed);
        self.dropped.store(0, Ordering::Relaxed);
    }

    /// Add one channel-0 frame (oldest dropped when full). Lock-free.
    pub(crate) fn push(&self, sample: f32) {
        let capacity = self.capacity.load(Ordering::Relaxed).min(self.slots.len());
        if capacity == 0 {
            return;
        }
        let total = self.written.fetch_add(1, Ordering::Relaxed);
        let index = (total as usize) % capacity;
        self.slots[index].store(sample.to_bits(), Ordering::Release);
        if total >= capacity as u64 {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Add a block of channel-0 frames.
    #[cfg(test)]
    pub(crate) fn extend(&self, samples: &[f32]) {
        for &sample in samples {
            self.push(sample);
        }
    }

    /// Frames held now (at most the configured capacity).
    #[must_use]
    pub(crate) fn frames(&self) -> usize {
        let capacity = self.capacity.load(Ordering::Relaxed) as u64;
        self.written.load(Ordering::Relaxed).min(capacity) as usize
    }

    /// Seconds of capture held now.
    #[must_use]
    pub(crate) fn seconds(&self) -> f64 {
        self.frames() as f64 / self.rate()
    }

    /// The capture rate, Hz.
    #[must_use]
    pub(crate) fn rate(&self) -> f64 {
        f64::from_bits(self.rate_bits.load(Ordering::Relaxed))
    }

    /// The effective capacity in frames for the configured rate.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn capacity(&self) -> usize {
        self.capacity.load(Ordering::Relaxed)
    }

    /// Frames dropped on overflow.
    #[must_use]
    pub(crate) fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Take every frame still held, oldest first, leaving the ring empty and clearing the
    /// counters. Called only after the writer has stopped.
    pub(crate) fn take_all(&self) -> Vec<f32> {
        let capacity = self.capacity.load(Ordering::Acquire).min(self.slots.len());
        let total = self.written.load(Ordering::Acquire);
        if capacity == 0 {
            return Vec::new();
        }
        let count = total.min(capacity as u64) as usize;
        let start = total - count as u64;
        let mut out = Vec::with_capacity(count);
        for i in start..total {
            let index = (i as usize) % capacity;
            out.push(f32::from_bits(self.slots[index].load(Ordering::Acquire)));
        }
        self.written.store(0, Ordering::Relaxed);
        self.dropped.store(0, Ordering::Relaxed);
        out
    }
}

/// What one finished capture delivered to the analyser.
#[derive(Debug)]
pub(crate) struct Collected {
    pub frames: Vec<f32>,
    pub rate: f64,
    pub dropped: u64,
}

/// Where a platform worker reports that its source is open and running.
pub(crate) type ReadySender = Sender<Result<(), CaptureError>>;

/// A running platform capture worker: a thread owning the source and pushing channel-0 frames
/// into a shared [`CaptureRing`] until its stop flag is set. Cancelling or dropping it asks the
/// thread to stop and detaches it instead of joining, so a COM/PipeWire open that hangs can never
/// block the control/supervisor thread; [`Worker::collect`] is called only on the analysis thread
/// after a successful measurement, when the source is known to have opened.
pub(crate) struct Worker {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
    ready: Receiver<Result<(), CaptureError>>,
    ring: Arc<CaptureRing>,
}

impl Worker {
    /// Spawn `run` on a thread named `crossfx-measure`. `run` must open the RAW source, configure
    /// the ring with its rate, send `Ok(())` on `ready` once frames can flow (or `Err`), and then
    /// read frames into the ring until `stop` is set, closing the source before it returns.
    pub(crate) fn spawn(
        run: impl FnOnce(Arc<AtomicBool>, Arc<CaptureRing>, ReadySender) + Send + 'static,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let ring = Arc::new(CaptureRing::new());
        let (ready_tx, ready) = mpsc::channel();
        let stop_thread = Arc::clone(&stop);
        let ring_thread = Arc::clone(&ring);
        let join = std::thread::Builder::new()
            .name("crossfx-measure".to_owned())
            .spawn(move || run(stop_thread, ring_thread, ready_tx))
            .ok();
        Self {
            stop,
            join,
            ready,
            ring,
        }
    }

    /// Poll the opening result: `None` while the thread is still opening, `Some(Ok(()))` open and
    /// running, `Some(Err(error))` failed. A thread that died before reporting counts as
    /// [`CaptureError::Unsupported`].
    pub(crate) fn ready(&self) -> Option<Result<(), CaptureError>> {
        match self.ready.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(CaptureError::Unsupported)),
        }
    }

    /// Seconds of frames in the ring now.
    #[must_use]
    pub(crate) fn seconds(&self) -> f64 {
        self.ring.seconds()
    }

    /// Stop the worker, join it and take its frames, rate and dropped count. Runs on the analysis
    /// thread, never on the supervisor thread.
    pub(crate) fn collect(mut self) -> Collected {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        let dropped = self.ring.dropped();
        let rate = self.ring.rate();
        let frames = self.ring.take_all();
        Collected {
            frames,
            rate,
            dropped,
        }
    }

    /// Ask the worker to stop and detach its thread: never waits for a hung open or drain.
    pub(crate) fn cancel(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Dropping a JoinHandle detaches the thread; it sees `stop` and closes its source on its
        // own poll interval. A thread blocked inside a hung open is left to finish/fail alone.
        self.join.take();
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// What the engine should do next for an armed measurement.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum MeasureStep {
    /// Nothing yet.
    None,
    /// Send the output lane the measurement probe for this kind (`measure: true`).
    Arm { sound: ProbeSound },
    /// The capture is collected and analysed: tell the UI.
    Finished {
        generation: u32,
        outcome: Result<MeasureOutcome, MeasureFault>,
    },
    /// The capture could not open or produced no frames: tell the UI why.
    Refused {
        generation: u32,
        reason: MeasureRefusal,
    },
}

/// Map a platform capture error to the wizard's closed refusal.
#[must_use]
pub(crate) const fn capture_refusal(error: CaptureError) -> MeasureRefusal {
    match error {
        CaptureError::RawUnsupported | CaptureError::ProcessedFallback => MeasureRefusal::MicNotRaw,
        CaptureError::NoDevice | CaptureError::Busy | CaptureError::Unsupported => {
            MeasureRefusal::NoCapture
        }
    }
}

/// How long capture must run from arming the probe until it may be collected: the longest wait
/// for packets, the probe's lead, its sound (two timing bursts or one bass sweep), the trailing
/// 1.5 s and a tick of slack.
#[must_use]
pub(crate) fn planned_capture(kind: MeasureKind) -> Duration {
    let sound = match kind {
        MeasureKind::Timing { channels } => {
            let count = channels.iter().flatten().count().clamp(1, TIMING_GROUP);
            2.0 * crossfx_dsp::measure::timing_burst_seconds(count)
        }
        MeasureKind::Bass => crossfx_dsp::measure::BASS_LENGTH_SECONDS,
        MeasureKind::Sub => crossfx_dsp::subwoofer::LENGTH_SECONDS,
        MeasureKind::Full { .. } => crossfx_dsp::full_range::LENGTH_SECONDS,
    };
    Duration::from_secs_f64(
        START_WAIT.as_secs_f64() + PROBE_LEAD_SECONDS + sound + POST_ROLL.as_secs_f64() + 0.05,
    )
}

/// Run the pure analysis on a collected capture for `kind`.
///
/// # Errors
/// [`MeasureFault`] from `measure`: clipping, noise, drift, missing markers, two arrivals, moved
/// gain, disagreement or an interrupted capture; and [`MeasureFault::Interrupted`] if the ring
/// had to drop frames before analysis or the capture has no rate.
pub(crate) fn analyse(
    capture: &[f32],
    rate: f64,
    kind: MeasureKind,
) -> Result<MeasureOutcome, MeasureFault> {
    match kind {
        MeasureKind::Timing { .. } => {
            crossfx_dsp::measure::decode_timing(capture, rate, kind, 2).map(MeasureOutcome::Timing)
        }
        MeasureKind::Bass => {
            crossfx_dsp::measure::decode_bass(capture, rate).map(MeasureOutcome::Bass)
        }
        MeasureKind::Sub => crossfx_dsp::subwoofer::decode(capture, rate).map(MeasureOutcome::Sub),
        MeasureKind::Full { .. } => {
            crossfx_dsp::full_range::decode(capture, rate).map(MeasureOutcome::Full)
        }
    }
}

fn analyse_collected(
    collected: Collected,
    kind: MeasureKind,
) -> Result<MeasureOutcome, MeasureFault> {
    if collected.dropped > 0 {
        // The ring overflowed: early frames (markers or lead-in) were lost, so the capture is
        // incomplete even if decoding might still find something. Refuse honestly.
        return Err(MeasureFault::Interrupted);
    }
    analyse(&collected.frames, collected.rate, kind)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Opening {
        since: Instant,
    },
    PreRoll {
        since: Instant,
    },
    /// The probe arm was handed to the lane; wait for its generation-matched report to reach
    /// `Playing` (the lane may wait up to [`PROBE_START_LIMIT`] for packets to flow) or to fail.
    Arming {
        since: Instant,
    },
    /// The lane reports `Playing` for our generation: the probe is actually sounding.
    Playing {
        since: Instant,
    },
    /// The lane reports `Ended` for our generation; collect after [`POST_ROLL`].
    Ended {
        since: Instant,
    },
    /// A separate analysis thread owns the capture worker, stops/joins it, checks for dropped
    /// frames and runs the FFT analysis; the supervisor only polls `Measurement::results`.
    Analysing,
}

/// One measurement in flight: its request, its capture worker and its phase.
pub(crate) struct Measurement {
    request: MeasureRequest,
    worker: Option<Worker>,
    phase: Phase,
    cancelled: Arc<AtomicBool>,
    /// The analysis thread's result channel while `phase` is `Analysing`.
    results: Option<Receiver<Result<MeasureOutcome, MeasureFault>>>,
}

impl Measurement {
    /// Start opening `worker` for `request` at `now`.
    #[must_use]
    pub(crate) fn start(request: MeasureRequest, worker: Worker, now: Instant) -> Self {
        Self {
            request,
            worker: Some(worker),
            phase: Phase::Opening { since: now },
            cancelled: Arc::new(AtomicBool::new(false)),
            results: None,
        }
    }

    /// The request this measurement is for.
    #[must_use]
    pub(crate) fn request(&self) -> &MeasureRequest {
        &self.request
    }

    /// Advance the workflow at `now`, following the lane's generation-matched `report`. Wait for
    /// the capture to open (with [`OPENING_LIMIT`] deadline), wait for 0.3 s of frames, ask the
    /// engine to arm the probe, wait for the lane actually to report `Playing` for this request
    /// (a late start is allowed up to the lane's own wait limit), then for `Ended`, and only
    /// after [`POST_ROLL`] hand the worker to the analysis thread and poll its result. A `Muted`
    /// report refuses early (`OutputMuted`); `Dropped`, an unexpected phase change or a timeout
    /// aborts early with `Interrupted`. Successful finishes and refusals consume the measurement;
    /// `Arm` and `None` leave it in place.
    pub(crate) fn poll(&mut self, now: Instant, report: ProbeReport) -> MeasureStep {
        let generation = self.request.generation;
        match self.phase {
            Phase::Opening { since } => {
                if now.saturating_duration_since(since) > OPENING_LIMIT {
                    if let Some(worker) = self.worker.as_mut() {
                        worker.cancel();
                    }
                    return MeasureStep::Refused {
                        generation,
                        reason: MeasureRefusal::NoCapture,
                    };
                }
                let Some(worker) = self.worker.as_ref() else {
                    return MeasureStep::Refused {
                        generation,
                        reason: MeasureRefusal::NoCapture,
                    };
                };
                match worker.ready() {
                    None => MeasureStep::None,
                    Some(Err(error)) => MeasureStep::Refused {
                        generation,
                        reason: capture_refusal(error),
                    },
                    Some(Ok(())) => {
                        self.phase = Phase::PreRoll { since: now };
                        MeasureStep::None
                    }
                }
            }
            Phase::PreRoll { since } => {
                let seconds = self.worker.as_ref().map_or(0.0, Worker::seconds);
                if seconds >= PRE_ROLL.as_secs_f64() {
                    self.phase = Phase::Arming { since: now };
                    MeasureStep::Arm {
                        sound: ProbeSound::Measure(self.request.kind),
                    }
                } else if now.saturating_duration_since(since) > PRE_ROLL_LIMIT {
                    MeasureStep::Refused {
                        generation,
                        reason: MeasureRefusal::NoCapture,
                    }
                } else {
                    MeasureStep::None
                }
            }
            Phase::Arming { since } => {
                if now.saturating_duration_since(since)
                    > PROBE_START_LIMIT + Duration::from_millis(500)
                {
                    return MeasureStep::Finished {
                        generation,
                        outcome: Err(MeasureFault::Interrupted),
                    };
                }
                if report.generation != generation {
                    return MeasureStep::None;
                }
                match report.phase {
                    ProbePhase::Idle | ProbePhase::Waiting => MeasureStep::None,
                    ProbePhase::Playing => {
                        self.phase = Phase::Playing { since: now };
                        MeasureStep::None
                    }
                    ProbePhase::Muted => MeasureStep::Refused {
                        generation,
                        reason: MeasureRefusal::OutputMuted,
                    },
                    ProbePhase::Dropped | ProbePhase::Ended => MeasureStep::Finished {
                        generation,
                        outcome: Err(MeasureFault::Interrupted),
                    },
                }
            }
            Phase::Playing { since } => {
                if report.generation != generation {
                    return MeasureStep::Finished {
                        generation,
                        outcome: Err(MeasureFault::Interrupted),
                    };
                }
                match report.phase {
                    ProbePhase::Playing => {
                        let budget = planned_capture(self.request.kind).saturating_sub(START_WAIT)
                            + Duration::from_millis(500);
                        if now.saturating_duration_since(since) > budget {
                            MeasureStep::Finished {
                                generation,
                                outcome: Err(MeasureFault::Interrupted),
                            }
                        } else {
                            MeasureStep::None
                        }
                    }
                    ProbePhase::Ended => {
                        self.phase = Phase::Ended { since: now };
                        MeasureStep::None
                    }
                    ProbePhase::Muted => MeasureStep::Refused {
                        generation,
                        reason: MeasureRefusal::OutputMuted,
                    },
                    ProbePhase::Dropped | ProbePhase::Idle | ProbePhase::Waiting => {
                        MeasureStep::Finished {
                            generation,
                            outcome: Err(MeasureFault::Interrupted),
                        }
                    }
                }
            }
            Phase::Ended { since } => {
                // Any replacement or silence drop while the post-roll runs makes the capture no
                // longer comparable with the probe's actual timeline: abort early.
                if report.generation != generation || report.phase != ProbePhase::Ended {
                    return MeasureStep::Finished {
                        generation,
                        outcome: Err(MeasureFault::Interrupted),
                    };
                }
                if now.saturating_duration_since(since) < POST_ROLL {
                    return MeasureStep::None;
                }
                let Some(worker) = self.worker.take() else {
                    return MeasureStep::Finished {
                        generation,
                        outcome: Err(MeasureFault::Interrupted),
                    };
                };
                let kind = self.request.kind;
                let cancelled = Arc::clone(&self.cancelled);
                let (sender, results) = mpsc::channel();
                let spawned = std::thread::Builder::new()
                    .name("crossfx-measure-analysis".to_owned())
                    .spawn(move || {
                        let collected = worker.collect();
                        if cancelled.load(Ordering::Acquire) {
                            return;
                        }
                        let outcome = analyse_collected(collected, kind);
                        if cancelled.load(Ordering::Acquire) {
                            return;
                        }
                        let _ = sender.send(outcome);
                    });
                match spawned {
                    Ok(_) => {
                        self.results = Some(results);
                        self.phase = Phase::Analysing;
                        MeasureStep::None
                    }
                    Err(_) => MeasureStep::Finished {
                        generation,
                        outcome: Err(MeasureFault::Interrupted),
                    },
                }
            }
            Phase::Analysing => match self.results.as_ref().map(Receiver::try_recv) {
                Some(Ok(outcome)) => MeasureStep::Finished {
                    generation,
                    outcome,
                },
                Some(Err(TryRecvError::Empty)) => MeasureStep::None,
                Some(Err(TryRecvError::Disconnected)) | None => MeasureStep::Finished {
                    generation,
                    outcome: Err(MeasureFault::Interrupted),
                },
            },
        }
    }

    /// Cancel: stop the worker and detach it (closing the capture on its own poll interval,
    /// without ever blocking this thread), mark the generation cancelled so an analysis thread
    /// that finishes later drops its result, and drop its frames; no outcome.
    pub(crate) fn cancel(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(worker) = self.worker.as_mut() {
            worker.cancel();
        }
    }
}

impl Drop for Measurement {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(worker) = self.worker.as_mut() {
            worker.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossfx_core::calibration::Position;
    use std::sync::Mutex;

    fn request(generation: u32, kind: MeasureKind) -> MeasureRequest {
        MeasureRequest {
            generation,
            device: "card".to_owned(),
            port: "speakers".to_owned(),
            mic: "mic".to_owned(),
            kind,
            listening: crossfx_core::calibration::Listening::Speakers,
            step: 0,
        }
    }

    fn timing_kind() -> MeasureKind {
        MeasureKind::Timing {
            channels: [Some(Position::FrontLeft), Some(Position::FrontRight), None],
        }
    }

    fn report(generation: u32, phase: ProbePhase) -> ProbeReport {
        ProbeReport {
            generation,
            phase,
            slider_limits: false,
        }
    }

    /// Poll until `closed` is set (detached workers close on their own poll interval).
    fn wait_closed(closed: &AtomicBool) {
        let since = Instant::now();
        while !closed.load(Ordering::SeqCst) {
            assert!(since.elapsed() < THREAD_LIMIT, "worker did not close");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// How long a test waits for another thread at most: far longer than one takes on a loaded
    /// computer, and never waited out where the thread does its part.
    const THREAD_LIMIT: Duration = Duration::from_secs(60);

    /// Poll at `now`, the test's own time standing still, until the worker thread has opened and
    /// the pre-roll has begun.
    fn wait_opened(measurement: &mut Measurement, now: Instant) {
        let since = Instant::now();
        while !matches!(measurement.phase, Phase::PreRoll { .. }) {
            assert!(since.elapsed() < THREAD_LIMIT, "worker did not open");
            assert_eq!(
                measurement.poll(now, ProbeReport::default()),
                MeasureStep::None
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Whether the measurement waits for a thread of its own: the test's time, which runs faster
    /// than the clock, must stand still then.
    fn waits_for_a_thread(measurement: &Measurement) -> bool {
        matches!(measurement.phase, Phase::Opening { .. } | Phase::Analysing)
    }

    /// A worker writing `samples` at `rate` into the ring once opened; sets `opened` and
    /// `closed` flags for the test.
    fn fake_worker(
        rate: f64,
        samples: Vec<f32>,
        opened: Arc<AtomicBool>,
        closed: Arc<AtomicBool>,
        ready: Result<(), CaptureError>,
    ) -> Worker {
        Worker::spawn(move |stop, ring, ready_tx| {
            opened.store(true, Ordering::SeqCst);
            if ready.is_err() {
                let _ = ready_tx.send(ready);
                closed.store(true, Ordering::SeqCst);
                return;
            }
            // The frames first: a test that has seen the worker open finds them there.
            ring.configure(rate);
            ring.extend(&samples);
            let _ = ready_tx.send(ready);
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(2));
            }
            closed.store(true, Ordering::SeqCst);
        })
    }

    #[test]
    fn the_ring_is_bounded_to_sixteen_seconds_and_drops_the_oldest() {
        assert_eq!(CAPTURE_SECONDS, 16.0);
        let ring = CaptureRing::new();
        ring.configure(1000.0);
        assert_eq!(ring.rate(), 1000.0);
        assert_eq!(ring.capacity(), 48_000 * 16, "at least the 48 kHz floor");
        ring.configure(48_000.0);
        assert_eq!(ring.capacity(), 48_000 * 16);
        let capacity = ring.capacity();
        for _ in 0..(capacity + 10) {
            ring.push(0.5);
        }
        assert_eq!(ring.frames(), capacity);
        assert_eq!(ring.dropped(), 10);
        assert!((ring.seconds() - 16.0).abs() < 1e-9);
        let taken = ring.take_all();
        assert_eq!(taken.len(), capacity);
        assert_eq!(ring.frames(), 0);
        // High rates scale the capacity with the rate (still bounded by the slot allocation).
        ring.configure(192_000.0);
        assert_eq!(ring.capacity(), 192_000 * 16);
    }

    #[test]
    fn capture_errors_map_to_the_right_refusals_and_the_ring_fits_a_three_position_run() {
        assert_eq!(
            capture_refusal(CaptureError::RawUnsupported),
            MeasureRefusal::MicNotRaw
        );
        assert_eq!(
            capture_refusal(CaptureError::ProcessedFallback),
            MeasureRefusal::MicNotRaw
        );
        for error in [
            CaptureError::NoDevice,
            CaptureError::Busy,
            CaptureError::Unsupported,
        ] {
            assert_eq!(capture_refusal(error), MeasureRefusal::NoCapture);
        }
        let planned = planned_capture(timing_kind());
        assert!(
            planned.as_secs_f64() >= 0.3 + 0.06 + 2.0 * 3.51 + 1.5,
            "{planned:?}"
        );
        // Three positions: the longest, with pre-roll and the worst allowed wait for the probe to
        // start (PROBE_START_LIMIT plus the lane poll slack) and 200 ms supervisor ticks, still
        // inside the 16 s ring from open to collect.
        let three = planned_capture(MeasureKind::Timing {
            channels: [
                Some(Position::FrontLeft),
                Some(Position::FrontRight),
                Some(Position::FrontCentre),
            ],
        });
        assert!(
            three.as_secs_f64() >= 0.3 + 0.06 + 2.0 * 4.79 + 1.5,
            "{three:?}"
        );
        let worst_started = PRE_ROLL.as_secs_f64()
            + PROBE_START_LIMIT.as_secs_f64()
            + 0.5
            + PROBE_LEAD_SECONDS
            + 2.0 * crossfx_dsp::measure::timing_burst_seconds(3)
            + POST_ROLL.as_secs_f64()
            + 2.0 * 0.2;
        assert!(
            worst_started <= CAPTURE_SECONDS,
            "{worst_started} > {CAPTURE_SECONDS}"
        );
        assert!(
            worst_started > 13.0,
            "the old 13 s ring could not hold the worst case: {worst_started}"
        );
        let bass = planned_capture(MeasureKind::Bass);
        assert!(bass.as_secs_f64() >= 0.3 + 0.06 + 4.9 + 1.5, "{bass:?}");
        let sub = planned_capture(MeasureKind::Sub);
        assert!(sub.as_secs_f64() >= 0.3 + 0.06 + 7.8 + 1.5 && sub < three);
        // A recording without the signal gives no reading, whatever was asked for.
        let full = MeasureKind::Full {
            channels: [Some(Position::FrontLeft), Some(Position::FrontRight)],
        };
        assert!(planned_capture(full).as_secs_f64() >= 0.3 + 0.06 + 8.0 + 1.5);
        assert!(planned_capture(full) < three);
        for kind in [timing_kind(), MeasureKind::Bass, MeasureKind::Sub, full] {
            assert!(analyse(&[0.0; 48_000], 48_000.0, kind).is_err(), "{kind:?}");
            assert!(analyse(&[], f64::NAN, kind).is_err(), "{kind:?}");
        }
    }

    #[test]
    fn a_hung_open_is_refused_at_the_deadline_and_dropping_the_worker_does_not_block() {
        // A worker stuck inside its open (ignores stop until released) must not block `Drop`.
        let release = Arc::new((Mutex::new(false), std::sync::Condvar::new()));
        let release_thread = Arc::clone(&release);
        let worker = Worker::spawn(move |_stop, _ring, _ready| {
            let (lock, condvar) = &*release_thread;
            let mut released = lock.lock().unwrap();
            while !*released {
                released = condvar.wait(released).unwrap();
            }
        });
        let mut measurement = Measurement::start(request(5, timing_kind()), worker, Instant::now());
        let start = Instant::now();
        // Before the deadline: still just opening.
        assert_eq!(
            measurement.poll(start + Duration::from_millis(100), ProbeReport::default()),
            MeasureStep::None
        );
        // Past the opening deadline: refused with NoCapture, never armed.
        assert_eq!(
            measurement.poll(
                start + OPENING_LIMIT + Duration::from_millis(1),
                ProbeReport::default()
            ),
            MeasureStep::Refused {
                generation: 5,
                reason: MeasureRefusal::NoCapture
            }
        );
        let before = Instant::now();
        drop(measurement);
        assert!(
            before.elapsed() < Duration::from_millis(200),
            "drop must detach a hung worker, not join it: {:?}",
            before.elapsed()
        );
        // Release the thread so the test leaves nothing blocked.
        *release.0.lock().unwrap() = true;
        release.1.notify_all();
    }

    #[test]
    fn a_refused_open_passes_the_reason_and_stops_the_worker() {
        let (opened, closed) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let worker = fake_worker(
            48_000.0,
            Vec::new(),
            Arc::clone(&opened),
            Arc::clone(&closed),
            Err(CaptureError::RawUnsupported),
        );
        let mut measurement = Measurement::start(request(7, timing_kind()), worker, Instant::now());
        // Open happens on the worker thread: poll until it has reported.
        let mut step = MeasureStep::None;
        for _ in 0..1000 {
            step = measurement.poll(Instant::now(), ProbeReport::default());
            if !matches!(step, MeasureStep::None) {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(
            step,
            MeasureStep::Refused {
                generation: 7,
                reason: MeasureRefusal::MicNotRaw
            }
        );
        assert!(opened.load(Ordering::SeqCst));
        drop(measurement);
        wait_closed(&closed);
    }

    #[test]
    fn cancelling_closes_the_worker_and_gives_no_outcome() {
        let (opened, closed) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let worker = fake_worker(
            48_000.0,
            vec![0.1; 48_000],
            Arc::clone(&opened),
            Arc::clone(&closed),
            Ok(()),
        );
        let now = Instant::now();
        let mut measurement = Measurement::start(request(12, timing_kind()), worker, now);
        wait_opened(&mut measurement, now);
        assert_eq!(
            measurement.poll(
                now + Duration::from_millis(500),
                report(12, ProbePhase::Playing)
            ),
            MeasureStep::Arm {
                sound: ProbeSound::Measure(timing_kind())
            }
        );
        measurement.cancel();
        drop(measurement);
        assert!(opened.load(Ordering::SeqCst));
        wait_closed(&closed);
    }

    #[test]
    fn a_capture_with_no_frames_is_refused_after_the_pre_roll() {
        let (opened, closed) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let worker = fake_worker(48_000.0, Vec::new(), opened, closed, Ok(()));
        let now = Instant::now();
        let mut measurement = Measurement::start(request(8, timing_kind()), worker, now);
        wait_opened(&mut measurement, now);
        // Still no frames 1.6 s later: refused, never armed.
        assert_eq!(
            measurement.poll(now + Duration::from_millis(1600), ProbeReport::default()),
            MeasureStep::Refused {
                generation: 8,
                reason: MeasureRefusal::NoCapture
            }
        );
    }

    #[test]
    fn a_synthetic_timing_capture_runs_through_arm_and_decodes_on_the_worker_thread() {
        let rate = 24_000.0;
        let channels = [Some(Position::FrontLeft), Some(Position::FrontRight), None];
        let count = 2;
        let burst = crossfx_dsp::measure::timing_burst_frames(count, rate) as usize;
        let total = 2 * burst;
        let offset = (0.5 * rate) as usize;
        let lead = (PROBE_LEAD_SECONDS * rate) as usize;
        let mut samples = vec![0.0_f32; offset + lead + total + (0.5 * rate) as usize];
        for run in 0..2 {
            for frame in 0..burst {
                for (slot, _position) in [
                    (0usize, Position::FrontLeft),
                    (1usize, Position::FrontRight),
                ] {
                    let value = crossfx_dsp::measure::timing_slot_sample(
                        slot,
                        &channels,
                        frame as u64,
                        rate,
                    );
                    let at = offset + lead + run * burst + frame;
                    if at < samples.len() {
                        samples[at] += value * if slot == 0 { 0.04 } else { 0.03 };
                    }
                }
            }
        }
        let (opened, closed) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let worker = fake_worker(
            rate,
            samples,
            Arc::clone(&opened),
            Arc::clone(&closed),
            Ok(()),
        );
        let start = Instant::now();
        let mut measurement = Measurement::start(request(9, timing_kind()), worker, start);
        let mut at = start;
        let mut step = MeasureStep::None;
        let mut phase = ProbePhase::Idle;
        let mut armed = false;
        while start.elapsed() < THREAD_LIMIT {
            step = measurement.poll(at, report(9, phase));
            if step == MeasureStep::None && waits_for_a_thread(&measurement) {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            match &step {
                MeasureStep::None => {}
                MeasureStep::Arm { sound } => {
                    assert_eq!(*sound, ProbeSound::Measure(timing_kind()));
                    armed = true;
                    phase = ProbePhase::Waiting;
                    at += Duration::from_millis(2_000);
                    continue;
                }
                _ => break,
            }
            if matches!(
                step,
                MeasureStep::Finished { .. } | MeasureStep::Refused { .. }
            ) {
                break;
            }
            if armed {
                match phase {
                    ProbePhase::Waiting if matches!(measurement.phase, Phase::Arming { .. }) => {
                        if at.saturating_duration_since(start) < Duration::from_millis(2_500) {
                            at += Duration::from_millis(500);
                            continue;
                        }
                        phase = ProbePhase::Playing;
                    }
                    ProbePhase::Playing => {
                        phase = ProbePhase::Ended;
                    }
                    ProbePhase::Ended => {
                        at += POST_ROLL + Duration::from_millis(10);
                    }
                    _ => {}
                }
            }
            at += Duration::from_millis(20);
        }
        match step {
            MeasureStep::Finished {
                generation,
                outcome,
            } => {
                assert_eq!(generation, 9);
                let outcome = outcome.expect("synthetic capture decodes");
                match outcome {
                    MeasureOutcome::Timing(result) => {
                        assert_eq!(result.readings.len(), 2);
                        assert!(result.readings[0].delay_ms.abs() < 0.1);
                        assert!(result.marker_db.is_finite());
                    }
                    other => panic!("expected timing, got {other:?}"),
                }
            }
            other => panic!("expected Finished, got {other:?}"),
        }
        assert!(opened.load(Ordering::SeqCst));
        drop(measurement);
        wait_closed(&closed);
    }

    #[test]
    fn dropped_frames_refuse_the_capture_instead_of_analysing_a_truncated_ring() {
        // Directly cover the dropped check: a capture with `dropped > 0` must not be analysed.
        let rate = 24_000.0;
        let collected = Collected {
            frames: vec![0.0; 100],
            rate,
            dropped: 1,
        };
        assert_eq!(
            analyse_collected(collected, timing_kind()),
            Err(MeasureFault::Interrupted)
        );
    }

    #[test]
    fn a_200ms_tick_supervisor_finishes_worst_case_three_position_timing_inside_the_ring() {
        // 48 kHz so the ring's 16 s capacity is tested in real frames: the capture of the worst
        // allowed run (pre-roll, full PROBE_START_LIMIT wait plus slack, lead, two three-position
        // bursts and post-roll) is over 13 s — the old ring would have dropped its start.
        let rate = 48_000.0;
        let channels = [
            Some(Position::FrontLeft),
            Some(Position::FrontRight),
            Some(Position::FrontCentre),
        ];
        let count = 3;
        let burst = crossfx_dsp::measure::timing_burst_frames(count, rate) as usize;
        let burst_seconds = crossfx_dsp::measure::timing_burst_seconds(count);
        let start_wait = PROBE_START_LIMIT.as_secs_f64() + 0.5;
        let offset_seconds = PRE_ROLL.as_secs_f64() + start_wait + PROBE_LEAD_SECONDS;
        let offset = (offset_seconds * rate) as usize;
        let capture_seconds = offset_seconds + 2.0 * burst_seconds + POST_ROLL.as_secs_f64() + 0.6;
        let capture_frames = (capture_seconds * rate).ceil() as usize;
        assert!(capture_seconds > 13.0, "{capture_seconds}");
        assert!(
            capture_frames < ring_capacity(rate),
            "{capture_frames} must fit the 16 s ring"
        );
        let mut samples = vec![0.0_f32; capture_frames];
        for run in 0..2 {
            for frame in 0..burst {
                for slot in 0..count {
                    let value = crossfx_dsp::measure::timing_slot_sample(
                        slot,
                        &channels,
                        frame as u64,
                        rate,
                    );
                    let at = offset + run * burst + frame;
                    if at < samples.len() {
                        samples[at] += value * 0.03;
                    }
                }
            }
        }
        let (opened, closed) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        let worker = fake_worker(
            rate,
            samples,
            Arc::clone(&opened),
            Arc::clone(&closed),
            Ok(()),
        );
        let kind = MeasureKind::Timing { channels };
        let start = Instant::now();
        let mut measurement = Measurement::start(request(21, kind), worker, start);
        let mut at = start;
        let mut phase = ProbePhase::Idle;
        let mut armed_at: Option<Instant> = None;
        let mut playing_at: Option<Instant> = None;
        let mut finished = None;
        // Every tick is 200 ms, the engines' supervisor period; none passes while a thread of the
        // measurement's own is waited for. The probe starts as late as the lane allows
        // (PROBE_START_LIMIT after arming), the worst case.
        while start.elapsed() < THREAD_LIMIT {
            let step = measurement.poll(at, report(21, phase));
            if step == MeasureStep::None && waits_for_a_thread(&measurement) {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            match step {
                MeasureStep::Arm { .. } => {
                    armed_at = Some(at);
                    phase = ProbePhase::Waiting;
                }
                MeasureStep::Finished { outcome, .. } => {
                    finished = Some(outcome);
                    break;
                }
                MeasureStep::Refused { reason, .. } => panic!("refused: {reason:?}"),
                MeasureStep::None => {}
            }
            if let Some(armed) = armed_at {
                match phase {
                    ProbePhase::Waiting
                        if at.saturating_duration_since(armed) >= PROBE_START_LIMIT =>
                    {
                        phase = ProbePhase::Playing;
                        playing_at = Some(at);
                    }
                    ProbePhase::Playing
                        if playing_at.is_some_and(|playing| {
                            at.saturating_duration_since(playing)
                                >= Duration::from_secs_f64(PROBE_LEAD_SECONDS + 2.0 * burst_seconds)
                        }) =>
                    {
                        phase = ProbePhase::Ended;
                    }
                    _ => {}
                }
            }
            at += Duration::from_millis(200);
        }
        let outcome = finished
            .expect("finished")
            .expect("three positions decode inside the 16 s ring without dropping frames");
        match outcome {
            MeasureOutcome::Timing(result) => assert_eq!(result.readings.len(), 3),
            other => panic!("expected timing, got {other:?}"),
        }
        assert!(opened.load(Ordering::SeqCst));
        drop(measurement);
        wait_closed(&closed);
    }
}
