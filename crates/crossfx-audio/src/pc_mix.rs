//! Mixing the PC's sound into the processed microphone: the pure parts of the Windows feature
//! "Your PC's sound along with the microphone".
//!
//! Nothing here calls Windows: the process-tree isolation that decides which processes may be
//! mixed and which must stay out (a program that records sound may be playing the other side's
//! voice), the lock-free stereo ring the capture side writes and the microphone's stream reads,
//! the frame-aligned process-loopback mixer, the clock-drift resampler, and the post-chain
//! mixer with its smooth gain and fixed headroom. The Windows capture thread
//! (`wasapi::pc_sound`) feeds it; the microphone stream (`wasapi::stream`) calls
//! [`PcMixSession::mix`] on each block after the voice chain.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

/// The rate the PC capture side writes into the ring: process loopback streams are opened for
/// 48 kHz stereo.
pub(crate) const PC_SOURCE_RATE: u32 = 48_000;

/// How much of the PC sound is added: -6 dB, leaving room for the voice and keeping the limiter
/// out of the way most of the time.
pub(crate) const PC_MIX_GAIN: f32 = 0.5;

/// How long a gain change takes: short enough to read as immediate, long enough not to click.
pub(crate) const PC_RAMP_SECONDS: f32 = 0.030;

/// The threshold above which the soft-limiter reference curve bends (tests), and the ceiling.
#[cfg(test)]
const SOFT_KNEE: f32 = 0.90;
const SOFT_CEILING: f32 = 0.995;

/// Frames the stereo ring holds: about 0.68 s at 48 kHz, far more than the target fill.
const RING_CAPACITY_FRAMES: usize = 32_768;

/// The fill the reader keeps and waits for before it starts: 20 ms at 48 kHz. Small enough that
/// the PC's sound stays close behind the voice, large enough to absorb WASAPI's packet jitter.
const TARGET_FILL_FRAMES: f64 = 960.0;

/// Above this fill the reader jumps forward to the target: a backlog older than 200 ms is dropped
/// rather than played late.
const MAX_FILL_FRAMES: f64 = 12_000.0;

/// A backlog this far above the target (40 ms) all through [`BACKLOG_SECONDS`] is skipped at once:
/// what the ring took in while the microphone paused would otherwise keep the PC's sound behind
/// the voice for the most of a minute, at [`MAX_DRIFT`]. It is the least fill in that time that
/// counts, so that a microphone that reads in bursts keeps the room its bursts need.
const BACKLOG_FRAMES: f64 = 1_920.0;
const BACKLOG_SECONDS: f64 = 0.5;

/// How long the reader fades from the old place to the new one when it skips.
const SKIP_FADE_SECONDS: f64 = 0.005;

/// The most the reader's rate may be corrected for clock drift: 2000 ppm.
const MAX_DRIFT: f64 = 0.002;

/// The fill controller: a damped PI on the smoothed fill error. The proportional term damps the
/// fill's own integration of the rate correction (a pure integrator oscillates for ~13 s);
/// the smoothing keeps packet-sized prefill steps out of the rate. Gains are per second of
/// 48 kHz source frames: `d(fill)/dt ~ 48000 * (disturbance - drift)`.
const DRIFT_SMOOTH_SECONDS: f64 = 0.050;
const DRIFT_KP: f64 = 3.0e-5;
const DRIFT_KI: f64 = 7.5e-6;

/// Process-loopback mixing: the longest queue kept per stream (200 ms), the gap filled with
/// silence before a stream resyncs, and how far another stream may run ahead before a silent one
/// is padded with silence (20 ms).
const PROCESS_QUEUE_FRAMES: usize = 9_600;
const PROCESS_MAX_GAP_FRAMES: i64 = 9_600;
const PROCESS_STALL_FRAMES: i64 = 960;

/// How far a packet's time stamp may lie from the end of its stream's queue and the packet still
/// be the queue's next one (3 ms): the performance counter and the clock the packets are cut by
/// are two, and a frame put in or left out at each rounding of theirs would click. The streams
/// stay in step with each other within this, and [`PcRingReader`] follows the drift.
const PROCESS_STAMP_TOLERANCE_FRAMES: i64 = 144;

/// How long a failed process-loopback activation waits before trying that process again, and the
/// cap of its doubling backoff.
pub(crate) const RETRY_INITIAL: std::time::Duration = std::time::Duration::from_millis(250);
pub(crate) const RETRY_MAX: std::time::Duration = std::time::Duration::from_secs(4);

/// Polling schedule of the PC sound thread: decisions every 250 ms while streams are active or a
/// session event wakes it, backing off to 1 s while idle or blocked (a new capture session
/// still wakes it at once through `RegisterSessionNotification`).
pub(crate) const POLL_ACTIVE: std::time::Duration = std::time::Duration::from_millis(250);
pub(crate) const POLL_IDLE_MIN: std::time::Duration = std::time::Duration::from_millis(250);
pub(crate) const POLL_IDLE_MAX: std::time::Duration = std::time::Duration::from_secs(1);

/// Bounded doubling retry schedule (activation failures, `Unavailable` state).
#[derive(Debug, Clone)]
pub(crate) struct RetryBackoff {
    next: std::time::Duration,
    #[cfg(test)]
    initial: std::time::Duration,
    max: std::time::Duration,
}

impl RetryBackoff {
    pub(crate) const fn new(initial: std::time::Duration, max: std::time::Duration) -> Self {
        Self {
            next: initial,
            #[cfg(test)]
            initial,
            max,
        }
    }

    /// The wait before the next attempt; doubles each time up to `max`.
    pub(crate) fn fail(&mut self) -> std::time::Duration {
        let wait = self.next;
        self.next = (self.next * 2).min(self.max);
        wait
    }

    #[cfg(test)]
    pub(crate) fn reset(&mut self) {
        self.next = self.initial;
    }
}

/// Adaptive check interval: fixed 250 ms while mixing (or when sessions change); backs off from
/// 250 ms to 1 s while idle/blocked, reset by a session notification.
#[derive(Debug, Clone)]
pub(crate) struct PollPolicy {
    current: std::time::Duration,
}

impl Default for PollPolicy {
    fn default() -> Self {
        Self {
            current: POLL_IDLE_MIN,
        }
    }
}

impl PollPolicy {
    pub(crate) fn next_interval(&mut self, active: bool) -> std::time::Duration {
        if active {
            self.current = POLL_ACTIVE;
            POLL_ACTIVE
        } else {
            let interval = self.current;
            self.current = (self.current * 2).min(POLL_IDLE_MAX);
            interval
        }
    }

    pub(crate) fn wake(&mut self) -> std::time::Duration {
        self.current = POLL_ACTIVE;
        POLL_ACTIVE
    }
}

/// Which playback endpoint the PC-sound thread taps for render sessions. The empty string
/// means no playback device is known: mixing reports `no_output` and the microphone runs as
/// before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PcMixPlan {
    pub(crate) tap: String,
}

/// What the PC sound thread is doing, published in `StreamShared` and mapped to the `detail`
/// string the GUI and `--status` read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum PcState {
    Starting = 0,
    MixingProcess = 2,
    NoOutput = 3,
    OldWindows = 4,
    CaptureUnknown = 5,
    ProcessUnknown = 6,
    RenderUnknown = 7,
    Unavailable = 8,
    /// No program records sound now: nothing is mixed (whole-device loopback is never used).
    Idle = 9,
}

impl PcState {
    pub(crate) fn from_u8(value: u8) -> Self {
        match value {
            2 => Self::MixingProcess,
            3 => Self::NoOutput,
            4 => Self::OldWindows,
            5 => Self::CaptureUnknown,
            6 => Self::ProcessUnknown,
            7 => Self::RenderUnknown,
            8 => Self::Unavailable,
            9 => Self::Idle,
            _ => Self::Starting,
        }
    }

    pub(crate) const fn running(self) -> bool {
        matches!(self, Self::MixingProcess)
    }

    /// The short key [`crossfx_core::messages::AudioToUi::PcSoundInMic`] and `--status` carry.
    pub(crate) const fn detail(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::MixingProcess => "",
            Self::NoOutput => "no_output",
            Self::OldWindows => "old_windows",
            Self::CaptureUnknown => "capture_unknown",
            Self::ProcessUnknown => "process_unknown",
            Self::RenderUnknown => "render_unknown",
            Self::Unavailable => "unavailable",
            Self::Idle => "idle",
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Which programs may be mixed
// ---------------------------------------------------------------------------------------------

/// One process in the snapshot the chooser works on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProcessInfo {
    pub(crate) pid: u32,
    pub(crate) parent: u32,
    /// Executable file name, as `PROCESSENTRY32W::szExeFile` gives it.
    pub(crate) exe: String,
}

/// One session as Windows reports it: who owns it, whether it is the system sounds' session, and
/// its state. Kept plain so the classification can be tested without Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionEntry {
    /// `None` when the session cannot say (PID 0, `GetProcessId` failed, no control interface).
    pub(crate) pid: Option<u32>,
    pub(crate) system: bool,
    pub(crate) state: SessionState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionState {
    Active,
    Inactive,
    Expired,
}

/// The active capture sessions found on all capture endpoints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CaptureScan {
    Known(Vec<u32>),
    /// Some capture session could not be identified (PID 0, unreadable, enumeration failed): never
    /// guess which program records sound.
    Unknown,
}

/// Classify the sessions of every active capture endpoint. A non-system session counts whether it
/// is Active or Inactive (a push-to-talk app with an open stream); expired sessions are ignored;
/// the system sounds' session is skipped before reading its PID; our own process is skipped; an
/// unreadable endpoint, a session with no PID or PID 0 is `Unknown` (fail closed).
pub(crate) fn classify_capture_sessions(
    endpoints: &[Result<Vec<SessionEntry>, ()>],
    own_pid: u32,
) -> CaptureScan {
    let mut pids = Vec::new();
    for endpoint in endpoints {
        let Ok(sessions) = endpoint else {
            return CaptureScan::Unknown;
        };
        for session in sessions {
            if session.state == SessionState::Expired || session.system {
                continue;
            }
            match session.pid {
                None | Some(0) => return CaptureScan::Unknown,
                Some(pid) if pid == own_pid => {}
                Some(pid) => pids.push(pid),
            }
        }
    }
    pids.sort_unstable();
    pids.dedup();
    CaptureScan::Known(pids)
}

/// Classify the sessions of the tapped playback endpoint. Only Active non-system sessions can play
/// now; expired sessions are ignored; own PID and system sounds are skipped; no PID is Unknown.
pub(crate) fn classify_render_sessions(
    sessions: Option<Vec<SessionEntry>>,
    own_pid: u32,
) -> RenderScan {
    let Some(sessions) = sessions else {
        return RenderScan::Unknown;
    };
    let mut pids = Vec::new();
    for session in sessions {
        if session.state != SessionState::Active || session.system {
            continue;
        }
        match session.pid {
            None | Some(0) => return RenderScan::Unknown,
            Some(pid) if pid == own_pid => {}
            Some(pid) => pids.push(pid),
        }
    }
    pids.sort_unstable();
    pids.dedup();
    RenderScan::Known(pids)
}

/// The active non-system render sessions on the tapped playback endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RenderScan {
    Known(Vec<u32>),
    Unknown,
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PcBlocker {
    OldWindows,
    CaptureUnknown,
    ProcessUnknown,
    RenderUnknown,
    NoOutput,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PcSourceDecision {
    /// No program records sound: nothing is mixed (fail closed; no whole-device loopback).
    Idle,
    /// Per-process loopback: capture the given process trees (empty: nothing non-call plays).
    ProcessInclude(Vec<u32>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PcDecision {
    Allowed(PcSourceDecision),
    Blocked(PcBlocker),
}

/// Every process that belongs to a program recording sound: all processes with the same executable
/// name (multi-process browsers and several instances included) and all their descendants.
fn excluded_processes(capture: &[u32], processes: &[ProcessInfo]) -> Option<BTreeSet<u32>> {
    let mut by_pid: BTreeMap<u32, &ProcessInfo> = BTreeMap::new();
    for process in processes {
        by_pid.insert(process.pid, process);
    }
    let mut exes = BTreeSet::new();
    for &pid in capture {
        let process = by_pid.get(&pid)?;
        if process.exe.trim().is_empty() {
            return None;
        }
        exes.insert(process.exe.to_lowercase());
    }
    let mut excluded: BTreeSet<u32> = processes
        .iter()
        .filter(|process| exes.contains(&process.exe.to_lowercase()))
        .map(|process| process.pid)
        .collect();
    let mut children: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for process in processes {
        children
            .entry(process.parent)
            .or_default()
            .push(process.pid);
    }
    let mut queue: Vec<u32> = excluded.iter().copied().collect();
    while let Some(pid) = queue.pop() {
        if let Some(kids) = children.get(&pid) {
            for &kid in kids {
                if excluded.insert(kid) {
                    queue.push(kid);
                }
            }
        }
    }
    Some(excluded)
}

/// Whether `pid` has an ancestor among `set` (not counting `pid` itself).
fn has_ancestor_in(pid: u32, set: &BTreeSet<u32>, by_pid: &BTreeMap<u32, &ProcessInfo>) -> bool {
    let mut seen = BTreeSet::new();
    let mut at = by_pid.get(&pid).map(|p| p.parent).unwrap_or(0);
    while at != 0 && seen.insert(at) {
        if set.contains(&at) {
            return true;
        }
        match by_pid.get(&at) {
            Some(parent) => at = parent.parent,
            None => break,
        }
    }
    false
}

/// Whether any descendant of `root` is in `excluded`.
fn has_descendant_in(
    root: u32,
    excluded: &BTreeSet<u32>,
    children: &BTreeMap<u32, Vec<u32>>,
) -> bool {
    let mut stack: Vec<u32> = children.get(&root).cloned().unwrap_or_default();
    let mut seen = BTreeSet::new();
    while let Some(pid) = stack.pop() {
        if !seen.insert(pid) {
            continue;
        }
        if excluded.contains(&pid) {
            return true;
        }
        if let Some(kids) = children.get(&pid) {
            stack.extend(kids.iter().copied());
        }
    }
    false
}

/// Decide what may be captured for the PC sound (fail closed):
///
/// * no playback endpoint (`Missing`): `NoOutput`;
/// * unknown capture scan or PID 0: `CaptureUnknown`;
/// * Windows without per-process loopback (before build 20348): `OldWindows`; whole-device
///   loopback is never used (a call application's voice could be in it);
/// * no program records sound: `Idle` -- nothing is mixed, never the whole device (a recorder
///   may start at any moment);
/// * a program records sound: per-process loopback of only the non-excluded processes rendering
///   on the tapped endpoint, as roots of process trees; a tree containing the recording program
///   or its process tree, or any process of the same executable, is left out;
/// * unknown render sessions, unreadable process list or a process not in the snapshot: fail
///   closed (`RenderUnknown` / `ProcessUnknown`).
pub(crate) fn decide(
    capture: &CaptureScan,
    render: &RenderScan,
    processes: Option<&[ProcessInfo]>,
    process_loopback: bool,
    own_pid: u32,
) -> PcDecision {
    if matches!(render, RenderScan::Missing) {
        return PcDecision::Blocked(PcBlocker::NoOutput);
    }
    let CaptureScan::Known(capture) = capture else {
        return PcDecision::Blocked(PcBlocker::CaptureUnknown);
    };
    if capture.contains(&0) {
        return PcDecision::Blocked(PcBlocker::CaptureUnknown);
    }
    let mut capture: Vec<u32> = capture
        .iter()
        .copied()
        .filter(|&pid| pid != own_pid)
        .collect();
    capture.sort_unstable();
    capture.dedup();
    if !process_loopback {
        return PcDecision::Blocked(PcBlocker::OldWindows);
    }
    if capture.is_empty() {
        return PcDecision::Allowed(PcSourceDecision::Idle);
    }
    let Some(processes) = processes.filter(|list| !list.is_empty()) else {
        return PcDecision::Blocked(PcBlocker::ProcessUnknown);
    };
    let by_pid: BTreeMap<u32, &ProcessInfo> = processes.iter().map(|p| (p.pid, p)).collect();
    if capture.iter().any(|pid| !by_pid.contains_key(pid)) {
        return PcDecision::Blocked(PcBlocker::ProcessUnknown);
    }
    let Some(excluded) = excluded_processes(&capture, processes) else {
        return PcDecision::Blocked(PcBlocker::ProcessUnknown);
    };
    let RenderScan::Known(render) = render else {
        return PcDecision::Blocked(PcBlocker::RenderUnknown);
    };
    if render.contains(&0) {
        return PcDecision::Blocked(PcBlocker::RenderUnknown);
    }
    let mut render: Vec<u32> = render
        .iter()
        .copied()
        .filter(|&pid| pid != own_pid)
        .collect();
    render.sort_unstable();
    render.dedup();
    if render.iter().any(|pid| !by_pid.contains_key(pid)) {
        return PcDecision::Blocked(PcBlocker::ProcessUnknown);
    }
    let mut children: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for process in processes {
        children
            .entry(process.parent)
            .or_default()
            .push(process.pid);
    }
    // A root whose tree contains an excluded process would capture that process too. Left out
    // before the roots are told from their descendants: a program of its own under such a root (a
    // game beside the recorder, both started by one launcher) is then a root itself.
    let remaining: BTreeSet<u32> = render
        .into_iter()
        .filter(|pid| !excluded.contains(pid))
        .filter(|&pid| !has_descendant_in(pid, &excluded, &children))
        .collect();
    let mut roots: Vec<u32> = remaining
        .iter()
        .copied()
        .filter(|&pid| !has_ancestor_in(pid, &remaining, &by_pid))
        .collect();
    roots.sort_unstable();
    roots.dedup();
    PcDecision::Allowed(PcSourceDecision::ProcessInclude(roots))
}

// ---------------------------------------------------------------------------------------------
// The stereo ring between the PC capture thread and the microphone stream
// ---------------------------------------------------------------------------------------------

/// Single-producer, single-consumer ring of stereo `f32` frames at [`PC_SOURCE_RATE`]. The
/// producer is the PC sound thread; the consumer is the microphone's stream thread.
pub(crate) struct PcRing {
    /// Two `f32` bits per frame: left, right.
    data: Box<[AtomicU32]>,
    /// Absolute frame counters: frames consumed and frames written.
    head: AtomicUsize,
    tail: AtomicUsize,
}

impl PcRing {
    pub(crate) fn new() -> Self {
        Self {
            data: (0..RING_CAPACITY_FRAMES * 2)
                .map(|_| AtomicU32::new(0))
                .collect(),
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        }
    }

    /// The producer writes interleaved stereo frames; frames beyond the free room are dropped.
    /// Returns how many frames were written.
    pub(crate) fn push_stereo(&self, samples: &[f32]) -> usize {
        let frames = samples.len() / 2;
        if frames == 0 {
            return 0;
        }
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        let filled = tail.saturating_sub(head).min(RING_CAPACITY_FRAMES);
        let free = RING_CAPACITY_FRAMES - filled;
        let write = frames.min(free);
        for index in 0..write {
            let slot = ((tail + index) % RING_CAPACITY_FRAMES) * 2;
            let left = clean(samples[index * 2]);
            let right = clean(samples[index * 2 + 1]);
            self.data[slot].store(left.to_bits(), Ordering::Relaxed);
            self.data[slot + 1].store(right.to_bits(), Ordering::Relaxed);
        }
        self.tail.store(tail + write, Ordering::Release);
        write
    }

    fn head(&self) -> usize {
        self.head.load(Ordering::Acquire)
    }

    fn tail(&self) -> usize {
        self.tail.load(Ordering::Acquire)
    }

    fn advance_to(&self, new_head: usize) {
        let tail = self.tail();
        let wanted = new_head.min(tail);
        let head = self.head();
        if wanted > head {
            self.head.store(wanted, Ordering::Release);
        }
    }

    /// Frames written and not read yet.
    #[cfg(test)]
    pub(crate) fn fill(&self) -> usize {
        self.tail().saturating_sub(self.head())
    }

    fn drop_all(&self) {
        let tail = self.tail();
        self.head.store(tail, Ordering::Release);
    }

    fn read_frame(&self, index: usize) -> (f32, f32) {
        let slot = (index % RING_CAPACITY_FRAMES) * 2;
        let left = f32::from_bits(self.data[slot].load(Ordering::Relaxed));
        let right = f32::from_bits(self.data[slot + 1].load(Ordering::Relaxed));
        (left, right)
    }
}

/// A non-finite sample is silence; never let NaN reach the microphone.
fn clean(sample: f32) -> f32 {
    if sample.is_finite() {
        sample.clamp(-4.0, 4.0)
    } else {
        0.0
    }
}

/// Reads the ring at the microphone's rate, following the two clocks' drift slowly and smoothly.
pub(crate) struct PcRingReader {
    mic_rate: u32,
    next_src: f64,
    primed: bool,
    drift: f64,
    /// Integrator state of the PI controller (anti-windup clamped to `+/-MAX_DRIFT`).
    integral: f64,
    /// Smoothed fill error in frames.
    avg_error: f64,
    smoothed: bool,
    underruns: u64,
    /// The least fill since the last look at the backlog, and the frames read since.
    least_fill: f64,
    watched: u32,
    /// The place skipped from, faded out over [`SKIP_FADE_SECONDS`], and the frames left of that.
    fade_src: f64,
    fade_left: u32,
    skips: u64,
}

impl PcRingReader {
    pub(crate) fn new(mic_rate: u32) -> Self {
        Self {
            mic_rate: mic_rate.max(1),
            next_src: 0.0,
            primed: false,
            drift: 0.0,
            integral: 0.0,
            avg_error: 0.0,
            smoothed: false,
            underruns: 0,
            least_fill: f64::INFINITY,
            watched: 0,
            fade_src: 0.0,
            fade_left: 0,
            skips: 0,
        }
    }

    pub(crate) fn reset(&mut self) {
        self.primed = false;
        self.drift = 0.0;
        self.integral = 0.0;
        self.avg_error = 0.0;
        self.smoothed = false;
        self.next_src = 0.0;
        self.watch_anew();
        self.fade_left = 0;
    }

    fn reset_control(&mut self) {
        self.drift = 0.0;
        self.integral = 0.0;
        self.avg_error = 0.0;
        self.smoothed = false;
    }

    fn watch_anew(&mut self) {
        self.least_fill = f64::INFINITY;
        self.watched = 0;
    }

    #[cfg(test)]
    pub(crate) fn underruns(&self) -> u64 {
        self.underruns
    }

    #[cfg(test)]
    pub(crate) fn skips(&self) -> u64 {
        self.skips
    }

    fn fade_frames(&self) -> u32 {
        ((SKIP_FADE_SECONDS * f64::from(self.mic_rate)) as u32).max(1)
    }

    /// Go on `frames` further, fading over from the place left. What is skipped stays readable
    /// for the fade: the ring is far longer than any backlog.
    fn skip(&mut self, ring: &PcRing, frames: f64) {
        self.fade_src = self.next_src;
        self.fade_left = self.fade_frames();
        self.next_src += frames.max(0.0).floor();
        ring.advance_to(self.next_src.floor() as usize);
        self.reset_control();
        self.watch_anew();
        self.skips = self.skips.saturating_add(1);
    }

    /// Skip whatever is above the fill target now: the microphone has stopped, the pause is heard
    /// already, and what came meanwhile is late.
    pub(crate) fn catch_up(&mut self, ring: &PcRing) {
        let excess = ring.tail().saturating_sub(ring.head()) as f64 - TARGET_FILL_FRAMES;
        if excess < 1.0 {
            return;
        }
        if self.primed {
            self.skip(ring, excess);
        } else {
            ring.advance_to(ring.head() + excess as usize);
        }
    }

    /// The ring at `position`, between two frames where it falls between them.
    fn sample(ring: &PcRing, position: f64, tail: usize) -> (f32, f32) {
        let index = position.floor() as usize;
        let (l0, r0) = ring.read_frame(index);
        let (l1, r1) = if index + 1 < tail {
            ring.read_frame(index + 1)
        } else {
            (l0, r0)
        };
        let frac = (position - index as f64) as f32;
        (l0 + (l1 - l0) * frac, r0 + (r1 - r0) * frac)
    }

    fn step(&mut self, ring: &PcRing, tail: usize) -> f64 {
        let base = f64::from(PC_SOURCE_RATE) / f64::from(self.mic_rate);
        let head = ring.head();
        let fill = tail.saturating_sub(head) as f64;
        if fill <= 0.0 {
            self.reset_control();
            return base;
        }
        let error = fill - TARGET_FILL_FRAMES;
        let dt = 1.0 / f64::from(self.mic_rate);
        let alpha = (dt / DRIFT_SMOOTH_SECONDS).min(1.0);
        self.avg_error += alpha * (error - self.avg_error);
        self.smoothed = true;
        let proportional = DRIFT_KP * self.avg_error;
        let mut integral = self.integral + DRIFT_KI * self.avg_error * dt;
        // Anti-windup: do not integrate further into a saturated output in the error's direction.
        let unsat = proportional + integral;
        if (unsat > MAX_DRIFT && self.avg_error > 0.0)
            || (unsat < -MAX_DRIFT && self.avg_error < 0.0)
        {
            integral = self.integral;
        }
        self.integral = integral.clamp(-MAX_DRIFT, MAX_DRIFT);
        self.drift = (proportional + self.integral).clamp(-MAX_DRIFT, MAX_DRIFT);
        base * (1.0 + self.drift)
    }

    /// One stereo frame for the microphone. `(0, 0)` when the ring has nothing or while it is
    /// still filling to [`TARGET_FILL_FRAMES`].
    pub(crate) fn next(&mut self, ring: &PcRing) -> (f32, f32) {
        let tail = ring.tail();
        let head = ring.head();
        if tail <= head {
            self.primed = false;
            self.reset_control();
            self.next_src = tail as f64;
            ring.advance_to(tail);
            return (0.0, 0.0);
        }
        let base = head as f64;
        let fill = tail as f64 - base;
        if !self.primed {
            if fill < TARGET_FILL_FRAMES {
                return (0.0, 0.0);
            }
            self.next_src = base;
            self.reset_control();
            self.watch_anew();
            self.fade_left = 0;
            self.primed = true;
        }
        if self.next_src < base {
            self.next_src = base;
        }
        // Drop a backlog too old to be useful, or one that stays: skip to the fill target and let
        // the drift controller steady the rest.
        if fill > MAX_FILL_FRAMES {
            self.skip(ring, fill - TARGET_FILL_FRAMES);
        } else {
            self.least_fill = self.least_fill.min(fill);
            self.watched += 1;
            if f64::from(self.watched) >= BACKLOG_SECONDS * f64::from(self.mic_rate) {
                let excess = self.least_fill - TARGET_FILL_FRAMES;
                if excess > BACKLOG_FRAMES {
                    self.skip(ring, excess);
                } else {
                    self.watch_anew();
                }
            }
        }
        let index = self.next_src.floor() as usize;
        if index >= tail {
            self.underruns = self.underruns.saturating_add(1);
            ring.advance_to(tail);
            self.next_src = tail as f64;
            self.primed = false;
            self.reset_control();
            return (0.0, 0.0);
        }
        let (mut left, mut right) = Self::sample(ring, self.next_src, tail);
        let step = self.step(ring, tail);
        if self.fade_left > 0 {
            // Unless the producer has written over it since (a stall of this thread's).
            if tail.saturating_sub(self.fade_src.floor() as usize) < RING_CAPACITY_FRAMES {
                let old = self.fade_left as f32 / self.fade_frames() as f32;
                let (l, r) = Self::sample(ring, self.fade_src, tail);
                left += (l - left) * old;
                right += (r - right) * old;
            }
            self.fade_src += step;
            self.fade_left -= 1;
        }
        self.next_src += step;
        let advance = self.next_src.floor().clamp(base, tail as f64) as usize;
        ring.advance_to(advance);
        (left, right)
    }
}

// ---------------------------------------------------------------------------------------------
// The post-chain mixer
// ---------------------------------------------------------------------------------------------

/// Soft limiter for the sum of voice and PC sound: identity up to [`SOFT_KNEE`], then a smooth
/// curve that approaches [`SOFT_CEILING`]. Handles NaN, infinities and huge finite values without
/// overflowing the curve. Kept as the reference curve for the limiter tests.
#[cfg(test)]
pub(crate) fn soft_limit(value: f32) -> f32 {
    if value.is_nan() {
        return 0.0;
    }
    if value.is_infinite() {
        return SOFT_CEILING.copysign(value);
    }
    let magnitude = value.abs();
    if magnitude <= SOFT_KNEE {
        return value;
    }
    if magnitude >= SOFT_CEILING {
        return SOFT_CEILING.copysign(value);
    }
    let over = (magnitude - SOFT_KNEE) / (SOFT_CEILING - SOFT_KNEE);
    // `over` is in (0, 1): safe for any magnitude below the ceiling.
    let limited = SOFT_KNEE + (SOFT_CEILING - SOFT_KNEE) * (over / (1.0 + over));
    limited.copysign(value)
}

/// Whether `add` (a PC-sound contribution, already scaled by the mix gain) is left exactly as it
/// is for a channel: linear up to 90% of the available room, then approaching `room` smoothly.
fn limit_pc_add(add: f32, room: f32) -> f32 {
    let magnitude = add.abs();
    if !magnitude.is_finite() || room <= 0.0 {
        return 0.0;
    }
    let knee = room * 0.9;
    if magnitude <= knee {
        return add;
    }
    let width = room - knee;
    if width <= 0.0 || magnitude >= room {
        return room.copysign(add);
    }
    let over = (magnitude - knee) / width;
    let limited = knee + width * (1.0 - 1.0 / (1.0 + over));
    limited.copysign(add)
}

/// Add a PC-sound contribution to one voice channel without ever changing the voice sample: the
/// PC part is soft-limited to the headroom left under [`SOFT_CEILING`] (`ceiling - |voice|`; if
/// the voice is already at or above the ceiling, nothing is added). Non-finite voice or add leaves
/// the voice bit-exact.
pub(crate) fn add_pc_to_voice(voice: f32, add: f32) -> f32 {
    if !voice.is_finite() || !add.is_finite() || add == 0.0 {
        return voice;
    }
    let magnitude = voice.abs();
    let room = (SOFT_CEILING - magnitude).max(0.0);
    if room <= 0.0 {
        return voice;
    }
    // A contribution against the voice's sign moves toward zero and may use the opposite side's
    // room too; with the same sign it gets only the headroom above the voice.
    let same_side = voice == 0.0 || add.is_sign_positive() == voice.is_sign_positive();
    let limit = if same_side {
        room
    } else {
        SOFT_CEILING + magnitude
    };
    let limited = limit_pc_add(add, limit);
    if limited == 0.0 {
        return voice;
    }
    let sum = voice + limited;
    if sum.is_finite() && sum.to_bits() != voice.to_bits() {
        sum
    } else {
        voice
    }
}

/// Mixes stereo PC sound into the processed microphone blocks, after the voice chain.
///
/// Off (or blocked): [`Self::mix`] does not touch the samples at all, which keeps the microphone
/// path bit-exact. Turning on ramps the gain from zero over [`PC_RAMP_SECONDS`]; turning off or
/// muting ramps it down; a blocked isolation cuts it at once (fail closed).
pub(crate) struct PcMixSession {
    gain: f32,
    target: f32,
    ramp_step: f32,
    reader: PcRingReader,
}

impl PcMixSession {
    pub(crate) fn new(mic_rate: u32, _channels: usize) -> Self {
        let rate = mic_rate.max(1) as f32;
        Self {
            gain: 0.0,
            target: 0.0,
            ramp_step: PC_MIX_GAIN / (PC_RAMP_SECONDS * rate).max(1.0),
            reader: PcRingReader::new(mic_rate),
        }
    }

    /// Follow the PC sound state and the microphone's mute/fade.
    ///
    /// * `running`: the capture thread is mixing safely;
    /// * `muted`: the microphone stream is fading out or the system is muted: ramp down smoothly;
    /// * not `running`: no safe capture (off, blocked, starting): fail closed at once.
    pub(crate) fn set_state(&mut self, running: bool, muted: bool) {
        if running && !muted {
            self.target = PC_MIX_GAIN;
        } else if running && muted {
            self.target = 0.0;
        } else {
            self.target = 0.0;
            self.gain = 0.0;
            self.reader.reset();
        }
    }

    /// Mix into one processed block. Returns whether any sample was changed.
    pub(crate) fn mix(&mut self, samples: &mut [f32], channels: usize, ring: &PcRing) -> bool {
        let channels = channels.max(1);
        if samples.is_empty() {
            return false;
        }
        if self.gain == 0.0 && self.target == 0.0 {
            ring.drop_all();
            return false;
        }
        let frames = samples.len() / channels;
        let mut changed = false;
        for frame in 0..frames {
            if self.gain < self.target {
                self.gain = (self.gain + self.ramp_step).min(self.target);
            } else if self.gain > self.target {
                self.gain = (self.gain - self.ramp_step).max(self.target);
            }
            let (left, right) = self.reader.next(ring);
            if self.gain <= 0.0 {
                continue;
            }
            let base = frame * channels;
            let (add_l, add_r) = if channels == 1 {
                let mono = (left + right) * 0.5 * self.gain;
                (mono, 0.0)
            } else {
                (left * self.gain, right * self.gain)
            };
            if add_l == 0.0 && add_r == 0.0 {
                continue;
            }
            if channels == 1 {
                let old = samples[base];
                let new = add_pc_to_voice(old, add_l);
                if new.to_bits() != old.to_bits() {
                    samples[base] = new;
                    changed = true;
                }
            } else {
                let old_l = samples[base];
                let old_r = samples[base + 1];
                let new_l = add_pc_to_voice(old_l, add_l);
                let new_r = add_pc_to_voice(old_r, add_r);
                if new_l.to_bits() != old_l.to_bits() {
                    samples[base] = new_l;
                    changed = true;
                }
                if new_r.to_bits() != old_r.to_bits() {
                    samples[base + 1] = new_r;
                    changed = true;
                }
            }
        }
        if self.gain == 0.0 && self.target == 0.0 {
            ring.drop_all();
            self.reader.reset();
        }
        changed
    }

    /// Whether the mixer is fully inactive (off, not fading): the stream thread can then skip its
    /// scratch copy entirely and hand the chain's buffer on unchanged.
    pub(crate) fn is_inactive(&self) -> bool {
        self.gain == 0.0 && self.target == 0.0
    }

    /// Whether the input lane must keep running to carry PC sound: mixing is on (or the gain is
    /// still ramping down), so even a silent microphone packet counts as sound and wakes the lane.
    pub(crate) fn wants_stream(&self) -> bool {
        !self.is_inactive()
    }

    /// The microphone has stopped and silence begins to stand in for it: the PC's sound that came
    /// while that was found out is skipped, so that it does not lag from here on.
    pub(crate) fn catch_up(&mut self, ring: &PcRing) {
        if !self.is_inactive() {
            self.reader.catch_up(ring);
        }
    }

    /// While inactive, keep discarding stale PC audio without touching any sample.
    pub(crate) fn discard_inactive(&mut self, ring: &PcRing) {
        ring.drop_all();
        self.reader.reset();
    }

    #[cfg(test)]
    pub(crate) fn gain(&self) -> f32 {
        self.gain
    }
}

// ---------------------------------------------------------------------------------------------
// Frame-aligned mixing of several process-loopback streams
// ---------------------------------------------------------------------------------------------

/// One process-loopback packet converted to stereo `f32` frames on the common 48 kHz QPC
/// timeline (`start_frame` in 48 kHz frames since the performance counter's epoch).
#[derive(Debug, Clone)]
pub(crate) struct PcPacket {
    pub(crate) start_frame: i64,
    pub(crate) samples: Vec<(f32, f32)>,
    /// Windows says that frames are missing before this packet: its stamp is taken to the frame.
    pub(crate) discontinuity: bool,
}

/// Convert a performance counter stamp (100 ns units, as `GetBuffer` gives it) to a 48 kHz frame
/// index on the common timeline.
pub(crate) fn qpc_to_frames(qpc: u64) -> i64 {
    let frames = i128::from(qpc) * i128::from(PC_SOURCE_RATE) / 10_000_000;
    i64::try_from(frames).unwrap_or(i64::MAX)
}

/// What changed between the streams that should run and those that do: `(to_add, to_remove)`.
pub(crate) fn root_diff(current: &[u32], wanted: &[u32]) -> (Vec<u32>, Vec<u32>) {
    let add = wanted
        .iter()
        .copied()
        .filter(|pid| !current.contains(pid))
        .collect();
    let remove = current
        .iter()
        .copied()
        .filter(|pid| !wanted.contains(pid))
        .collect();
    (add, remove)
}

/// One stream's absolute-timeline queue of stereo frames.
#[derive(Debug, Default)]
pub(crate) struct StreamQueue {
    started: bool,
    start: i64,
    frames: VecDeque<(f32, f32)>,
    pub(crate) resyncs: u32,
    pub(crate) dropped: u64,
}

impl StreamQueue {
    fn end(&self) -> i64 {
        self.start + self.frames.len() as i64
    }

    fn trim(&mut self) {
        if self.frames.len() > PROCESS_QUEUE_FRAMES {
            let drop = self.frames.len() - PROCESS_QUEUE_FRAMES;
            self.frames.drain(..drop);
            self.start += drop as i64;
            self.dropped += drop as u64;
            self.resyncs = self.resyncs.saturating_add(1);
        }
    }

    /// Append a packet at its absolute frame position. One stamped within
    /// [`PROCESS_STAMP_TOLERANCE_FRAMES`] of the queue's end, with no `discontinuity` before it,
    /// goes on from there whole; otherwise overlap with what is queued is skipped, a gap up to [`PROCESS_MAX_GAP_FRAMES`] becomes silence, a bigger jump or an overflow
    /// resyncs this stream alone. The queue is capped at [`PROCESS_QUEUE_FRAMES`], dropping its
    /// oldest frames.
    pub(crate) fn push(&mut self, start_frame: i64, samples: &[(f32, f32)], discontinuity: bool) {
        if samples.is_empty() {
            return;
        }
        if !self.started {
            self.started = true;
            self.start = start_frame;
            self.frames.extend(samples.iter().copied());
            self.trim();
            return;
        }
        let mut offset = 0_usize;
        let end = self.end();
        let start_frame = if !discontinuity
            && start_frame.saturating_sub(end).saturating_abs() <= PROCESS_STAMP_TOLERANCE_FRAMES
        {
            end
        } else {
            start_frame
        };
        if start_frame < end {
            let overlap = end.saturating_sub(start_frame);
            if overlap >= samples.len() as i64 {
                self.resyncs = self.resyncs.saturating_add(1);
                return;
            }
            offset = overlap as usize;
            self.resyncs = self.resyncs.saturating_add(1);
        } else if start_frame > end {
            let gap = start_frame - end;
            if gap > PROCESS_MAX_GAP_FRAMES {
                self.frames.clear();
                self.start = start_frame;
                self.resyncs = self.resyncs.saturating_add(1);
            } else {
                self.frames
                    .extend(std::iter::repeat_n((0.0_f32, 0.0_f32), gap as usize));
                self.resyncs = self.resyncs.saturating_add(1);
            }
        }
        self.frames.extend(samples[offset..].iter().copied());
        self.trim();
    }

    fn pad_to(&mut self, end: i64) {
        if !self.started {
            return;
        }
        let current = self.end();
        if end > current {
            let gap = (end - current) as usize;
            self.frames
                .extend(std::iter::repeat_n((0.0_f32, 0.0_f32), gap));
            self.trim();
        }
    }
}

/// Mixes every process-loopback stream on one absolute 48 kHz timeline: frames are summed by
/// their QPC timestamp, a stream that is late, silent or missing contributes silence, and the
/// output is published only from fully collected packets. Each stream keeps its own queue,
/// resyncs and overflow counts.
#[derive(Debug, Default)]
pub(crate) struct ProcessMixer {
    queues: BTreeMap<u32, StreamQueue>,
    timeline: Option<i64>,
    out: Vec<f32>,
}

impl ProcessMixer {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub(crate) fn stream(&self, pid: u32) -> Option<&StreamQueue> {
        self.queues.get(&pid)
    }

    pub(crate) fn remove_stream(&mut self, pid: u32) {
        self.queues.remove(&pid);
        if self.queues.is_empty() {
            self.timeline = None;
        }
    }

    /// Keep only the streams of `roots`, adding queues for new ones; existing queues are not
    /// touched.
    pub(crate) fn sync_streams(&mut self, roots: &[u32]) {
        let current: Vec<u32> = self.queues.keys().copied().collect();
        let (_, remove) = root_diff(&current, roots);
        for pid in remove {
            self.remove_stream(pid);
        }
        for &pid in roots {
            self.queues.entry(pid).or_default();
        }
    }

    /// Commit the packets collected from one stream. On error nothing from that stream is
    /// committed (no partial buffer); the caller removes the stream.
    pub(crate) fn apply(&mut self, pid: u32, packets: Result<Vec<PcPacket>, ()>) -> bool {
        let Ok(packets) = packets else {
            return false;
        };
        let queue = self.queues.entry(pid).or_default();
        for packet in packets {
            queue.push(packet.start_frame, &packet.samples, packet.discontinuity);
        }
        true
    }

    /// Produce the next interleaved stereo `f32` frames on the common timeline; `now_frame` is
    /// the current performance-counter frame, used to tell a slow stream from a silent one.
    pub(crate) fn mix(&mut self, now_frame: i64) -> &[f32] {
        self.out.clear();
        if !self.queues.values().any(|queue| queue.started) {
            return &self.out;
        }
        let mut timeline = match self.timeline {
            Some(timeline) => timeline,
            None => {
                let start = self
                    .queues
                    .values()
                    .filter(|queue| queue.started)
                    .map(|queue| queue.start)
                    .min()
                    .unwrap_or(0);
                self.timeline = Some(start);
                start
            }
        };
        // If nothing covers `timeline` any more, jump forward to the next data instead of
        // emitting a silent gap (a stream that resynced).
        let covers = |queues: &BTreeMap<u32, StreamQueue>, timeline: i64| {
            queues
                .values()
                .any(|queue| queue.started && queue.start <= timeline && queue.end() > timeline)
        };
        if !covers(&self.queues, timeline) {
            let next = self
                .queues
                .values()
                .filter(|queue| queue.started && queue.end() > timeline)
                .map(|queue| queue.start.max(timeline))
                .min();
            let Some(next) = next else {
                self.timeline = Some(timeline);
                return &self.out;
            };
            if next > timeline {
                timeline = next;
                self.timeline = Some(timeline);
            }
        }
        // A started stream that is silent holds the others back only briefly: once another stream
        // is a whole stall window ahead, pad the silent one with silence to the newest end.
        loop {
            let max_end = self
                .queues
                .values()
                .filter(|queue| queue.started)
                .map(StreamQueue::end)
                .max()
                .unwrap_or(timeline);
            let mut padded = false;
            let ahead = max_end.max(now_frame) - timeline;
            for queue in self.queues.values_mut() {
                if queue.started
                    && queue.end() <= timeline
                    && max_end > timeline
                    && ahead > PROCESS_STALL_FRAMES
                {
                    queue.pad_to(max_end);
                    padded = true;
                }
            }
            if !padded {
                break;
            }
        }
        let Some(horizon) = self
            .queues
            .values()
            .filter(|queue| queue.started)
            .map(StreamQueue::end)
            .min()
        else {
            return &self.out;
        };
        if horizon <= timeline {
            return &self.out;
        }
        let out = &mut self.out;
        let queues = &mut self.queues;
        for index in timeline..horizon {
            let mut left = 0.0_f32;
            let mut right = 0.0_f32;
            for queue in queues.values_mut() {
                if !queue.started {
                    continue;
                }
                while queue.start < index && !queue.frames.is_empty() {
                    queue.frames.pop_front();
                    queue.start += 1;
                }
                if queue.start < index {
                    queue.start = index;
                }
                if queue.start == index
                    && let Some((l, r)) = queue.frames.pop_front()
                {
                    left += l;
                    right += r;
                    queue.start += 1;
                }
            }
            out.push(left);
            out.push(right);
        }
        self.timeline = Some(horizon);
        &self.out
    }
}

// ---------------------------------------------------------------------------------------------
// Capture formats: PCM16 and arbitrary f32 layouts to 48 kHz stereo
// ---------------------------------------------------------------------------------------------

/// Interleaved 16-bit little-endian PCM (what process loopback delivers) to interleaved stereo
/// `f32` at 48 kHz (`frames * 2` samples appended to `out`). An odd trailing byte is ignored.
/// Reference conversion kept for tests; the capture path converts directly into frame pairs.
#[cfg(test)]
pub(crate) fn pcm16_stereo_to_f32(bytes: &[u8], out: &mut Vec<f32>) {
    let samples = bytes.len() / 2;
    out.reserve(samples);
    for pair in bytes.as_chunks::<2>().0 {
        let value = i16::from_le_bytes(*pair);
        out.push(f32::from(value) / 32768.0);
    }
}

/// Downmix one interleaved float frame of `channels` to stereo: mono duplicated, stereo as is,
/// standard surround coefficients (center and surrounds at -3 dB, LFE at -6 dB for 5.1); extra
/// channels beyond the first six are ignored, non-finite samples are silence.
#[cfg(test)]
pub(crate) fn downmix_frame(frame: &[f32]) -> (f32, f32) {
    const HALF_POWER: f32 = std::f32::consts::FRAC_1_SQRT_2;
    const LFE: f32 = 0.5;
    let sample = |value: f32| if value.is_finite() { value } else { 0.0 };
    match frame {
        [] => (0.0, 0.0),
        [mono] => {
            let mono = clean(sample(*mono));
            (mono, mono)
        }
        [left, right] => (clean(sample(*left)), clean(sample(*right))),
        [left, right, center] => (
            clean(sample(*left) + HALF_POWER * sample(*center)),
            clean(sample(*right) + HALF_POWER * sample(*center)),
        ),
        [left, right, back_l, back_r] => (
            clean(sample(*left) + HALF_POWER * sample(*back_l)),
            clean(sample(*right) + HALF_POWER * sample(*back_r)),
        ),
        [left, right, center, back_l, back_r] => (
            clean(sample(*left) + HALF_POWER * (sample(*center) + sample(*back_l))),
            clean(sample(*right) + HALF_POWER * (sample(*center) + sample(*back_r))),
        ),
        [left, right, center, lfe, back_l, back_r, ..] => {
            let lfe = LFE * sample(*lfe);
            (
                clean(sample(*left) + HALF_POWER * (sample(*center) + sample(*back_l)) + lfe),
                clean(sample(*right) + HALF_POWER * (sample(*center) + sample(*back_r)) + lfe),
            )
        }
    }
}

/// Windowed-sinc resampler quality: 128 taps (64 input frames either side), 256 phases, Kaiser
/// window beta = 8 (~80 dB stopband). The filter cutoff stays below 24 kHz before decimation; the
/// 48 kHz stereo path is bit-exact and never enters the filter.
#[cfg(test)]
const RESAMPLE_HALF: usize = 64;
#[cfg(test)]
const RESAMPLE_TAPS: usize = RESAMPLE_HALF * 2;
#[cfg(test)]
const RESAMPLE_PHASES: usize = 256;
#[cfg(test)]
const RESAMPLE_BETA: f64 = 8.0;

#[cfg(test)]
fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0_f64;
    let mut term = 1.0_f64;
    let half = x * 0.5;
    for k in 1..48 {
        term *= (half / f64::from(k)) * (half / f64::from(k));
        sum += term;
        if term < 1e-14 * sum {
            break;
        }
    }
    sum
}

/// Streaming converter from a fallback capture f32 format (any rate, any channel count) to the
/// 48 kHz stereo ring's format: channel downmix and a stateful band-limited windowed-sinc
/// resampler (polyphase table, Kaiser-windowed low-pass below 24 kHz before decimation). 48 kHz
/// input is downmixed exactly, with no filtering.
#[cfg(test)]
pub(crate) struct PcFormatConverter {
    src_rate: u32,
    src_channels: usize,
    /// Source frames per output frame.
    step: f64,
    /// Polyphase kernel rows (`RESAMPLE_PHASES + 1`), each `RESAMPLE_TAPS` long.
    kernels: Vec<f32>,
    /// Position of the next output frame on the absolute source-frame timeline.
    next_pos: f64,
    /// Source frames from `base_index` onward, not yet discarded.
    frames: VecDeque<(f32, f32)>,
    base_index: i64,
}

#[cfg(test)]
impl PcFormatConverter {
    pub(crate) fn new(src_rate: u32, src_channels: usize) -> Self {
        let src_rate = src_rate.max(1);
        let step = f64::from(src_rate) / f64::from(PC_SOURCE_RATE);
        let kernels = if src_rate == PC_SOURCE_RATE {
            Vec::new()
        } else {
            build_resample_kernels(src_rate)
        };
        Self {
            src_rate,
            src_channels: src_channels.max(1),
            step,
            kernels,
            next_pos: 0.0,
            frames: VecDeque::new(),
            base_index: 0,
        }
    }

    /// Convert interleaved `f32` frames to 48 kHz stereo samples appended to `out`.
    pub(crate) fn convert(&mut self, input: &[f32], out: &mut Vec<f32>) {
        let channels = self.src_channels;
        if input.len() < channels {
            return;
        }
        if self.src_rate == PC_SOURCE_RATE {
            // Bit-exact fast path (in particular 48 kHz stereo): downmix only.
            for chunk in input.chunks_exact(channels) {
                let (l, r) = downmix_frame(chunk);
                out.push(l);
                out.push(r);
            }
            return;
        }
        for chunk in input.chunks_exact(channels) {
            self.frames.push_back(downmix_frame(chunk));
        }
        let taps = RESAMPLE_TAPS;
        let half = RESAMPLE_HALF as i64;
        loop {
            let center = self.next_pos.floor() as i64;
            let frac = self.next_pos - center as f64;
            let last_abs = self.base_index + self.frames.len() as i64 - 1;
            if center + half > last_abs {
                break;
            }
            let earliest = center - half + 1;
            while self.base_index < earliest && !self.frames.is_empty() {
                self.frames.pop_front();
                self.base_index += 1;
            }
            let phase_pos = (frac.clamp(0.0, 1.0)) * RESAMPLE_PHASES as f64;
            let mut p0 = phase_pos.floor() as usize;
            let mut blend = (phase_pos - p0 as f64) as f32;
            if p0 >= RESAMPLE_PHASES {
                p0 = RESAMPLE_PHASES - 1;
                blend = 1.0;
            }
            let row0 = &self.kernels[p0 * taps..(p0 + 1) * taps];
            let row1 = &self.kernels[(p0 + 1) * taps..(p0 + 2) * taps];
            let mut left = 0.0_f32;
            let mut right = 0.0_f32;
            for k in 0..taps {
                let offset = k as i64 - (half - 1);
                let n = center + offset;
                if n < 0 || n < self.base_index {
                    continue;
                }
                let idx = (n - self.base_index) as usize;
                let Some(&(l, r)) = self.frames.get(idx) else {
                    break;
                };
                let h = row0[k] + (row1[k] - row0[k]) * blend;
                left += h * l;
                right += h * r;
            }
            out.push(left);
            out.push(right);
            self.next_pos += self.step;
            // Discard frames older than what the next output can need.
            let next_center = self.next_pos.floor() as i64;
            let next_earliest = next_center - half + 1;
            while self.base_index < next_earliest && !self.frames.is_empty() {
                self.frames.pop_front();
                self.base_index += 1;
            }
        }
    }
}

/// Build the polyphase kernel table for converting `src_rate` to 48 kHz: a Kaiser-windowed
/// sinc low-pass with normalized DC gain, cutoff scaled below 24 kHz when decimating.
#[cfg(test)]
fn build_resample_kernels(src_rate: u32) -> Vec<f32> {
    let src = f64::from(src_rate.max(1));
    let ratio = f64::from(PC_SOURCE_RATE) / src;
    // Cycles per source sample; stay below 0.5 (source Nyquist) and below 24 kHz (output
    // Nyquist) when decimating, with a guard for the filter transition.
    let cutoff = if src_rate > PC_SOURCE_RATE {
        0.5 * ratio * 0.96
    } else {
        0.5 * ratio * 0.98
    };
    let cutoff = cutoff.clamp(0.001, 0.499);
    let i0_beta = bessel_i0(RESAMPLE_BETA);
    let half = RESAMPLE_HALF as i64;
    let mut kernels = vec![0.0_f32; (RESAMPLE_PHASES + 1) * RESAMPLE_TAPS];
    for phase in 0..=RESAMPLE_PHASES {
        let frac = phase as f64 / RESAMPLE_PHASES as f64;
        let mut row = vec![0.0_f64; RESAMPLE_TAPS];
        let mut sum = 0.0_f64;
        for (k, slot) in row.iter_mut().enumerate() {
            let offset = k as i64 - (half - 1);
            let x = frac - offset as f64;
            let sinc = if x == 0.0 {
                1.0
            } else {
                let arg = std::f64::consts::PI * 2.0 * cutoff * x;
                arg.sin() / arg
            };
            let ratio_window = x / half as f64;
            let window = if ratio_window.abs() >= 1.0 {
                0.0
            } else {
                let arg = 1.0 - ratio_window * ratio_window;
                bessel_i0(RESAMPLE_BETA * arg.sqrt()) / i0_beta
            };
            let value = 2.0 * cutoff * sinc * window;
            *slot = value;
            sum += value;
        }
        let base = phase * RESAMPLE_TAPS;
        for (k, value) in row.into_iter().enumerate() {
            kernels[base + k] = if sum.abs() > 1e-12 {
                (value / sum) as f32
            } else {
                0.0
            };
        }
    }
    kernels
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proc(pid: u32, parent: u32, exe: &str) -> ProcessInfo {
        ProcessInfo {
            pid,
            parent,
            exe: exe.to_owned(),
        }
    }

    fn known(pids: &[u32]) -> CaptureScan {
        CaptureScan::Known(pids.to_vec())
    }

    fn render(pids: &[u32]) -> RenderScan {
        RenderScan::Known(pids.to_vec())
    }

    #[test]
    fn no_recorder_is_idle_never_device_loopback_and_old_windows_fails_closed() {
        let procs = [proc(100, 1, "game.exe")];
        // No recording program: nothing is mixed (no whole-device loopback, ever).
        assert_eq!(
            decide(&known(&[]), &render(&[100]), Some(&procs), true, 10),
            PcDecision::Allowed(PcSourceDecision::Idle)
        );
        assert_eq!(
            decide(&known(&[]), &RenderScan::Unknown, None, true, 10),
            PcDecision::Allowed(PcSourceDecision::Idle)
        );
        // Older Windows can never isolate a call program: blocked, never device loopback.
        assert_eq!(
            decide(&known(&[]), &render(&[100]), Some(&procs), false, 10),
            PcDecision::Blocked(PcBlocker::OldWindows)
        );
        assert_eq!(
            decide(&known(&[]), &RenderScan::Unknown, None, false, 10),
            PcDecision::Blocked(PcBlocker::OldWindows)
        );
    }

    #[test]
    fn a_recorder_playing_on_the_tap_is_excluded_with_process_loopback() {
        let procs = [
            proc(1, 0, "explorer.exe"),
            proc(100, 1, "AyuGram.exe"),
            proc(200, 1, "game.exe"),
        ];
        // The call app renders on the tap, the game too: only the game is included.
        assert_eq!(
            decide(&known(&[100]), &render(&[100, 200]), Some(&procs), true, 10),
            PcDecision::Allowed(PcSourceDecision::ProcessInclude(vec![200]))
        );
    }

    #[test]
    fn the_recorders_process_tree_and_same_executable_siblings_are_excluded() {
        let procs = [
            proc(100, 1, "chrome.exe"),
            proc(101, 100, "chrome.exe"),
            proc(102, 101, "chrome.exe"),
            proc(103, 102, "chrome.exe"), // audio helper, same exe
            proc(104, 100, "crashpad_handler.exe"), // different exe, descendant
            proc(200, 101, "chrome.exe"), // another browser process, same exe
            proc(300, 1, "firefox.exe"),
            proc(301, 300, "firefox.exe"),
            proc(400, 1, "game.exe"),
            proc(401, 400, "game.exe"),
        ];
        let decision = decide(
            &known(&[103]),
            &render(&[103, 104, 200, 301, 400]),
            Some(&procs),
            true,
            10,
        );
        assert_eq!(
            decision,
            PcDecision::Allowed(PcSourceDecision::ProcessInclude(vec![301, 400])),
            "browser and its helper are out; firefox and game stay"
        );
        // No recorder: idle, not device loopback, even with renderers listed.
        let decision = decide(&known(&[]), &render(&[301, 300]), Some(&procs), true, 10);
        assert_eq!(decision, PcDecision::Allowed(PcSourceDecision::Idle));
    }

    #[test]
    fn several_recording_apps_are_all_excluded() {
        let procs = [
            proc(100, 1, "AyuGram.exe"),
            proc(200, 1, "obs64.exe"),
            proc(300, 1, "game.exe"),
        ];
        assert_eq!(
            decide(
                &known(&[100, 200]),
                &render(&[100, 300]),
                Some(&procs),
                true,
                10
            ),
            PcDecision::Allowed(PcSourceDecision::ProcessInclude(vec![300]))
        );
    }

    #[test]
    fn no_render_sessions_means_nothing_to_include() {
        let procs = [proc(100, 1, "AyuGram.exe")];
        assert_eq!(
            decide(&known(&[100]), &render(&[]), Some(&procs), true, 10),
            PcDecision::Allowed(PcSourceDecision::ProcessInclude(Vec::new()))
        );
    }

    #[test]
    fn on_old_windows_everything_fails_closed_never_device_loopback() {
        let procs = [
            proc(100, 1, "AyuGram.exe"),
            proc(101, 100, "AyuGram.exe"),
            proc(200, 1, "game.exe"),
        ];
        assert_eq!(
            decide(
                &known(&[100]),
                &render(&[100, 200]),
                Some(&procs),
                false,
                10
            ),
            PcDecision::Blocked(PcBlocker::OldWindows)
        );
        // A child process of the call app playing on the tap counts as the call app.
        assert_eq!(
            decide(&known(&[100]), &render(&[101]), Some(&procs), false, 10),
            PcDecision::Blocked(PcBlocker::OldWindows)
        );
        // Even if the call app plays on its headphones only, legacy device loopback cannot
        // guarantee isolation: still blocked.
        assert_eq!(
            decide(&known(&[100]), &render(&[200]), Some(&procs), false, 10),
            PcDecision::Blocked(PcBlocker::OldWindows)
        );
    }

    #[test]
    fn unknown_or_empty_pids_and_unreadable_scans_fail_closed() {
        let procs = [proc(100, 1, "AyuGram.exe")];
        assert_eq!(
            decide(
                &CaptureScan::Unknown,
                &render(&[100]),
                Some(&procs),
                true,
                10
            ),
            PcDecision::Blocked(PcBlocker::CaptureUnknown)
        );
        assert_eq!(
            decide(&known(&[0]), &render(&[]), Some(&procs), true, 10),
            PcDecision::Blocked(PcBlocker::CaptureUnknown)
        );
        assert_eq!(
            decide(&known(&[100]), &RenderScan::Unknown, Some(&procs), true, 10),
            PcDecision::Blocked(PcBlocker::RenderUnknown)
        );
        assert_eq!(
            decide(&known(&[100]), &render(&[0]), Some(&procs), true, 10),
            PcDecision::Blocked(PcBlocker::RenderUnknown)
        );
        assert_eq!(
            decide(&known(&[100]), &render(&[100]), None, true, 10),
            PcDecision::Blocked(PcBlocker::ProcessUnknown)
        );
        assert_eq!(
            decide(&known(&[999]), &render(&[100]), Some(&procs), true, 10),
            PcDecision::Blocked(PcBlocker::ProcessUnknown)
        );
        assert_eq!(
            decide(&known(&[100]), &render(&[999]), Some(&procs), true, 10),
            PcDecision::Blocked(PcBlocker::ProcessUnknown)
        );
        assert_eq!(
            decide(&known(&[100]), &RenderScan::Missing, Some(&procs), true, 10),
            PcDecision::Blocked(PcBlocker::NoOutput)
        );
    }

    #[test]
    fn own_pid_is_never_a_recorder_or_a_renderer() {
        let procs = [proc(10, 1, "crossfx.exe"), proc(100, 1, "game.exe")];
        assert_eq!(
            decide(&known(&[10]), &render(&[100]), Some(&procs), true, 10),
            PcDecision::Allowed(PcSourceDecision::Idle),
            "own capture session is skipped, leaving no other recorder"
        );
    }

    #[test]
    fn a_non_call_root_whose_tree_contains_the_recorder_is_not_included() {
        let procs = [
            proc(1, 0, "explorer.exe"),
            proc(100, 1, "launcher.exe"),
            proc(200, 100, "AyuGram.exe"), // recorder is a child of a renderer
            proc(300, 1, "game.exe"),
        ];
        // launcher has a render session, but including its tree would capture AyuGram.
        assert_eq!(
            decide(&known(&[200]), &render(&[100, 300]), Some(&procs), true, 10),
            PcDecision::Allowed(PcSourceDecision::ProcessInclude(vec![300]))
        );
    }

    #[test]
    fn a_program_beside_the_recorder_under_a_playing_launcher_is_included() {
        let procs = [
            proc(1, 0, "explorer.exe"),
            proc(10, 1, "steam.exe"),
            proc(20, 10, "obs64.exe"),
            proc(30, 10, "game.exe"),
            proc(31, 30, "game-audio.exe"),
        ];
        assert_eq!(
            decide(
                &known(&[20]),
                &render(&[1, 10, 30, 31]),
                Some(&procs),
                true,
                99
            ),
            PcDecision::Allowed(PcSourceDecision::ProcessInclude(vec![30]))
        );
    }

    #[test]
    fn the_chooser_keeps_the_recorder_out_and_others_in_with_random_trees() {
        // Fuzz-style: property checks over generated process trees.
        let mut seed = 0x1234_5678_u32;
        let mut rand = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            seed
        };
        for _ in 0..200 {
            let count = 4 + (rand() as usize % 14);
            let mut procs = Vec::new();
            procs.push(proc(1, 0, "explorer.exe"));
            for index in 0..count {
                let parent = if procs.len() == 1 || rand() % 3 == 0 {
                    1
                } else {
                    procs[1 + (rand() as usize % (procs.len() - 1))].pid
                };
                let exe = match rand() % 4 {
                    0 => "call.exe",
                    1 => "game.exe",
                    2 => "browser.exe",
                    _ => "helper.exe",
                };
                procs.push(proc(100 + index as u32, parent, exe));
            }
            let capture_pid = procs[1 + (rand() as usize % count)].pid;
            let renderer: Vec<u32> = procs[2..].iter().map(|p| p.pid).collect();
            let decision = decide(
                &known(&[capture_pid]),
                &render(&renderer),
                Some(&procs),
                true,
                10,
            );
            let PcDecision::Allowed(PcSourceDecision::ProcessInclude(roots)) = decision else {
                panic!("expected isolation to be possible: {decision:?}");
            };
            let excluded = excluded_processes(&[capture_pid], &procs).unwrap();
            fn tree_of(pid: u32, procs: &[ProcessInfo]) -> BTreeSet<u32> {
                let mut out = BTreeSet::new();
                let mut stack = vec![pid];
                while let Some(pid) = stack.pop() {
                    if out.insert(pid) {
                        for p in procs.iter().filter(|p| p.parent == pid) {
                            stack.push(p.pid);
                        }
                    }
                }
                out
            }
            let mut covered = BTreeSet::new();
            for &root in &roots {
                let tree = tree_of(root, &procs);
                assert!(!tree.is_disjoint(&BTreeSet::from([root])));
                assert!(
                    tree.is_disjoint(&excluded),
                    "an excluded pid is under {root}"
                );
                covered.extend(tree);
            }
            // Every other renderer is covered, unless its own tree contains an excluded process.
            for &pid in &renderer {
                assert!(
                    excluded.contains(&pid)
                        || covered.contains(&pid)
                        || !tree_of(pid, &procs).is_disjoint(&excluded),
                    "renderer {pid} was neither excluded nor included"
                );
            }
        }
    }

    #[test]
    fn pcm16_is_converted_to_stereo_float() {
        let mut out = Vec::new();
        let mut bytes = Vec::new();
        for sample in [0_i16, 16384, -16384, i16::MAX, i16::MIN] {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        bytes.push(0x7f); // odd trailing byte ignored
        pcm16_stereo_to_f32(&bytes, &mut out);
        assert_eq!(out.len(), 5);
        assert!((out[0] - 0.0).abs() < 1e-6);
        assert!((out[1] - 0.5).abs() < 1e-4);
        assert!((out[2] + 0.5).abs() < 1e-4);
        assert!((out[3] - 0.99997).abs() < 1e-3);
        assert!((out[4] + 1.0).abs() < 1e-6);
        for value in &out {
            assert!(value.is_finite());
        }
    }

    #[test]
    fn downmix_handles_mono_stereo_surround_and_non_finite() {
        assert_eq!(downmix_frame(&[]), (0.0, 0.0));
        assert_eq!(downmix_frame(&[0.25]), (0.25, 0.25));
        assert_eq!(downmix_frame(&[0.25, -0.5]), (0.25, -0.5));
        let half = std::f32::consts::FRAC_1_SQRT_2;
        let (l, r) = downmix_frame(&[0.25, -0.5, 0.9, 0.9]);
        assert!((l - (0.25 + half * 0.9)).abs() < 1e-6);
        assert!((r - (-0.5 + half * 0.9)).abs() < 1e-6);
        let (l, r) = downmix_frame(&[0.1, -0.1, 0.2, 0.3, 0.4, 0.5]);
        let want_l = 0.1 + half * (0.2 + 0.4) + 0.5 * 0.3;
        let want_r = -0.1 + half * (0.2 + 0.5) + 0.5 * 0.3;
        assert!((l - want_l).abs() < 1e-6, "{l} vs {want_l}");
        assert!((r - want_r).abs() < 1e-6, "{r} vs {want_r}");
        let (l, r) = downmix_frame(&[f32::NAN, f32::INFINITY]);
        assert_eq!((l, r), (0.0, 0.0));
    }

    #[test]
    fn the_ring_wraps_and_drops_excess_frames() {
        let ring = PcRing::new();
        let mut reader = PcRingReader::new(PC_SOURCE_RATE);
        // Prime the ring to its fill target first.
        let mut prime = Vec::new();
        for i in 0..2200 {
            prime.push(i as f32 / 1000.0);
            prime.push(-(i as f32) / 1000.0);
        }
        assert_eq!(ring.push_stereo(&prime), 2200);
        for i in 0..2000 {
            let (l, r) = reader.next(&ring);
            let want = i as f32 / 1000.0;
            // The drift controller may resample slightly from the initial fill above target.
            assert!((l - want).abs() < 0.01, "prime {i}: {l} vs {want}");
            assert!((r + want).abs() < 0.01);
        }
        let mut next = 2000;
        for round in 0..100 {
            let mut samples = Vec::new();
            for _ in 0..480 {
                samples.push(next as f32 / 1000.0);
                samples.push(-(next as f32) / 1000.0);
                next += 1;
            }
            assert_eq!(ring.push_stereo(&samples), 480);
            for _ in 0..480 {
                let _ = reader.next(&ring);
            }
            let _ = round;
        }
        // Fill the ring beyond capacity: only capacity frames are kept.
        ring.drop_all();
        let huge = vec![1.0_f32; (RING_CAPACITY_FRAMES + 100) * 2];
        assert_eq!(ring.push_stereo(&huge), RING_CAPACITY_FRAMES);
        assert_eq!(ring.push_stereo(&[0.5, 0.5]), 0);
    }

    #[test]
    fn reader_outputs_silence_when_empty_and_does_not_count_every_frame_as_underrun() {
        let ring = PcRing::new();
        let mut reader = PcRingReader::new(PC_SOURCE_RATE);
        assert_eq!(reader.next(&ring), (0.0, 0.0));
        assert_eq!(reader.next(&ring), (0.0, 0.0));
        assert_eq!(reader.underruns(), 0, "empty ring is silence, not a glitch");
        // One frame is not yet the fill target: still silence, nothing consumed.
        ring.push_stereo(&[0.25, -0.25]);
        assert_eq!(reader.next(&ring), (0.0, 0.0));
        // Enough frames prime the reader and come out at once.
        let mut pc = Vec::new();
        for _ in 0..1100 {
            pc.extend_from_slice(&[0.25, -0.25]);
        }
        ring.push_stereo(&pc);
        let (l, r) = reader.next(&ring);
        assert!((l - 0.25).abs() < 1e-4 && (r + 0.25).abs() < 1e-4);
    }

    #[test]
    fn the_reader_follows_clock_drift_within_bounds() {
        // Producer runs 100 ppm fast: 48000.0 frames vs 47995.2 per second. Simulate blocks
        // and check the fill stays bounded near the target and drift clamps.
        let ring = PcRing::new();
        let mut reader = PcRingReader::new(PC_SOURCE_RATE);
        let prime = vec![0.1_f32; 2000 * 2];
        ring.push_stereo(&prime);
        let mut produced = 2000.0_f64;
        let mut pushed_total = 2000_u64;
        // Drain the priming fill once so the reader is primed at the target.
        for _ in 0..1000 {
            let _ = reader.next(&ring);
        }
        for _block in 0..(30 * 100) {
            // 10 ms worth of microphone frames = 480, producer runs 100ppm fast.
            produced += 480.0 * 1.0001;
            let target = produced as u64;
            let to_push = (target - pushed_total) as usize;
            if to_push > 0 {
                let samples = vec![0.1_f32; to_push * 2];
                ring.push_stereo(&samples);
                pushed_total += to_push as u64;
            }
            for _ in 0..480 {
                let _ = reader.next(&ring);
            }
        }
        let fill = ring.tail() - ring.head();
        assert!(fill < 6_000, "fill stayed bounded: {fill}");
        assert!(reader.drift.abs() <= MAX_DRIFT + 1e-12);
        assert!(
            reader.underruns() < 100,
            "few underruns: {}",
            reader.underruns()
        );
    }

    #[test]
    fn a_backlog_that_stays_is_skipped_without_a_click_and_a_burst_is_not() {
        let step = 2.0 * std::f64::consts::PI * 437.0 / 48_000.0;
        let sine = |from: usize, frames: usize| -> Vec<f32> {
            (from..from + frames)
                .flat_map(|frame| [(0.5 * (frame as f64 * step).sin()) as f32; 2])
                .collect()
        };
        // How much the reader takes at a time, and for how long it pauses once.
        for (burst, pause, skips) in [(480, 5_280, 1), (480, 1_440, 0), (4_800, 0, 0)] {
            let ring = PcRing::new();
            let mut reader = PcRingReader::new(PC_SOURCE_RATE);
            let mut written = 0;
            let mut write = |ring: &PcRing, frames: usize| {
                for _ in 0..frames / 480 {
                    ring.push_stereo(&sine(written, 480));
                    written += 480;
                }
            };
            write(&ring, 960);
            let mut out = Vec::new();
            for round in 0..(5 * 48_000 / burst) {
                if round == 2 * 48_000 / burst {
                    write(&ring, pause);
                }
                write(&ring, burst);
                for _ in 0..burst {
                    out.push(reader.next(&ring).0);
                }
                if round == 3 * 48_000 / burst {
                    let most = (TARGET_FILL_FRAMES + BACKLOG_FRAMES) as usize;
                    assert!(ring.fill() <= most, "{burst}/{pause}: {}", ring.fill());
                }
            }
            assert_eq!(reader.skips(), skips, "{burst}/{pause}");
            assert_eq!(reader.underruns(), 0, "{burst}/{pause}");
            // The sine's own steepest step, and what the fade adds to it.
            let most = 0.5 * step as f32 * 1.01 + 1.0 / reader.fade_frames() as f32;
            for pair in out.windows(2) {
                assert!(
                    (pair[1] - pair[0]).abs() <= most,
                    "{burst}/{pause}: a click"
                );
            }
        }
    }

    #[test]
    fn catching_up_skips_to_the_target_whether_reading_or_not_yet() {
        for primed in [true, false] {
            let ring = PcRing::new();
            let mut reader = PcRingReader::new(PC_SOURCE_RATE);
            if primed {
                ring.push_stereo(&vec![0.1; 1_000 * 2]);
                let _ = reader.next(&ring);
            }
            ring.push_stereo(&vec![0.1; 5_000 * 2]);
            reader.catch_up(&ring);
            assert!(ring.fill().abs_diff(TARGET_FILL_FRAMES as usize) <= 1);
            // Nothing to skip at the target.
            let before = ring.fill();
            reader.catch_up(&ring);
            assert_eq!(ring.fill(), before);
        }
    }

    #[test]
    fn pc_mix_session_wants_stream_while_mixing_or_ramping_down_only() {
        let ring = PcRing::new();
        ring.push_stereo(&vec![0.2_f32; 8000 * 2]);
        let mut session = PcMixSession::new(48_000, 2);
        assert!(!session.wants_stream());
        session.set_state(true, false);
        assert!(session.wants_stream());
        let mut block = vec![0.0_f32; 480 * 2];
        for _ in 0..10 {
            session.mix(&mut block, 2, &ring);
        }
        assert!(session.gain() > 0.0);
        // Muted: target zero, still ramping down, so the stream must keep running briefly.
        session.set_state(true, true);
        assert!(session.wants_stream());
        for _ in 0..10 {
            session.mix(&mut block, 2, &ring);
        }
        assert_eq!(session.gain(), 0.0);
        assert!(!session.wants_stream());
        // Blocked/off cuts at once: no stream wanted, mixer inactive (bit-exact path).
        session.set_state(true, false);
        assert!(session.wants_stream());
        session.set_state(false, false);
        assert!(!session.wants_stream());
        assert!(session.is_inactive());
    }

    #[test]
    fn the_mixer_is_bit_exact_when_off() {
        let ring = PcRing::new();
        ring.push_stereo(&[0.4, -0.4, 0.2, -0.2]);
        let mut session = PcMixSession::new(48_000, 2);
        let original = [0.1_f32, -0.1, 0.25, -0.25, 0.3, 0.3];
        let mut samples = original;
        assert!(!session.mix(&mut samples, 2, &ring));
        assert_eq!(
            samples.map(f32::to_bits),
            original.map(f32::to_bits),
            "off must not change a single bit"
        );
        assert_eq!(session.gain(), 0.0);
    }

    #[test]
    fn the_mixer_ramps_smoothly_adds_pc_and_keeps_other_channels() {
        let ring = PcRing::new();
        let mut pc = Vec::new();
        for _ in 0..10_000 {
            pc.extend_from_slice(&[0.5, -0.5]);
        }
        ring.push_stereo(&pc);
        let mut session = PcMixSession::new(48_000, 4);
        session.set_state(true, false);
        // First block: gain should start near zero, not jump to 0.5.
        let mut block = vec![0.0_f32; 480 * 4];
        assert!(session.mix(&mut block, 4, &ring));
        assert!(block[0].abs() < 0.01, "no click: {}", block[0]);
        assert!(
            session.gain() > 0.05 && session.gain() < 0.25,
            "{}",
            session.gain()
        );
        // After the 30 ms ramp (more than 1440 frames), gain reaches 0.5.
        for _ in 0..10 {
            let mut block = vec![0.0_f32; 480 * 4];
            session.mix(&mut block, 4, &ring);
        }
        assert!((session.gain() - PC_MIX_GAIN).abs() < 1e-6);
        let mut block = vec![0.1_f32; 4 * 4];
        session.mix(&mut block, 4, &ring);
        // front L/R: 0.1 + 0.5 * 0.5 = 0.35; other channels untouched.
        assert!((block[0] - 0.35).abs() < 1e-3, "{}", block[0]);
        assert!((block[1] - (0.1 - 0.25)).abs() < 1e-3, "{}", block[1]);
        assert_eq!(block[2], 0.1);
        assert_eq!(block[3], 0.1);
        assert!((block[4] - 0.35).abs() < 1e-3, "{}", block[4]);
        assert_eq!(block[6], 0.1);
        assert_eq!(block[7], 0.1);
    }

    #[test]
    fn blocking_cuts_the_mix_at_once_and_fail_closed() {
        let ring = PcRing::new();
        let pc = vec![0.5_f32; 2000 * 2];
        ring.push_stereo(&pc);
        let mut session = PcMixSession::new(48_000, 2);
        session.set_state(true, false);
        let mut block = vec![0.0_f32; 480 * 2];
        for _ in 0..5 {
            session.mix(&mut block, 2, &ring);
        }
        assert!(session.gain() > 0.0);
        session.set_state(false, false);
        let original = [0.1_f32, 0.2, 0.3, 0.4];
        let mut samples = original;
        assert!(!session.mix(&mut samples, 2, &ring));
        assert_eq!(samples.map(f32::to_bits), original.map(f32::to_bits));
        assert_eq!(session.gain(), 0.0);
    }

    #[test]
    fn muting_ramps_down_smoothly() {
        let ring = PcRing::new();
        let pc = vec![0.2_f32; 5000 * 2];
        ring.push_stereo(&pc);
        let mut session = PcMixSession::new(48_000, 2);
        session.set_state(true, false);
        let mut block = vec![0.0_f32; 480 * 2];
        for _ in 0..15 {
            session.mix(&mut block, 2, &ring);
        }
        assert!((session.gain() - PC_MIX_GAIN).abs() < 1e-4);
        session.set_state(true, true);
        let mut first = vec![0.0_f32; 480 * 2];
        session.mix(&mut first, 2, &ring);
        let mut last = vec![0.0_f32; 480 * 2];
        for _ in 0..10 {
            session.mix(&mut last, 2, &ring);
        }
        assert_eq!(session.gain(), 0.0);
        assert!(last.iter().all(|&s| s == 0.0));
    }

    #[test]
    fn the_soft_limiter_never_clips_and_leaves_small_samples_alone() {
        for value in [
            -2.0_f32,
            -0.95,
            -0.5,
            0.0,
            0.5,
            0.9,
            0.95,
            1.5,
            3.0,
            f32::INFINITY,
        ] {
            let limited = soft_limit(value);
            assert!(limited.is_finite());
            assert!(limited.abs() <= SOFT_CEILING + 1e-5, "{value} -> {limited}");
            if value.abs() <= SOFT_KNEE {
                assert_eq!(limited, value);
            }
        }
        // A loud sum is limited, not clipped.
        let ring = PcRing::new();
        let pc = vec![1.0_f32; 10_000 * 2];
        ring.push_stereo(&pc);
        let mut session = PcMixSession::new(48_000, 2);
        session.set_state(true, false);
        let mut block = vec![0.0_f32; 480 * 2];
        for _ in 0..12 {
            block.fill(0.8);
            session.mix(&mut block, 2, &ring);
        }
        assert!(
            block
                .iter()
                .all(|s| s.is_finite() && s.abs() <= SOFT_CEILING + 1e-4)
        );
    }

    #[test]
    fn a_pc_signal_in_silence_is_never_gated_or_compressed_by_mic_effects() {
        // The mixer runs after the chain: whatever the voice chain left (here: pure digital zero)
        // is untouched except for the added PC sound.
        let ring = PcRing::new();
        let pc = vec![0.4_f32; 10_000 * 2];
        ring.push_stereo(&pc);
        let mut session = PcMixSession::new(48_000, 2);
        session.set_state(true, false);
        let mut block = vec![0.0_f32; 480 * 2];
        for _ in 0..10 {
            block.fill(0.0);
            session.mix(&mut block, 2, &ring);
        }
        assert!(
            block[0] > 0.15 && block[1] > 0.15,
            "{} {}",
            block[0],
            block[1]
        );
    }

    #[test]
    fn the_format_converter_handles_44k_mono_and_48k_stereo() {
        let mut out = Vec::new();
        let mut converter = PcFormatConverter::new(48_000, 2);
        converter.convert(&[0.1, -0.1, 0.2, -0.2], &mut out);
        assert_eq!(out, vec![0.1, -0.1, 0.2, -0.2]);

        let mut out = Vec::new();
        let mut converter = PcFormatConverter::new(44_100, 1);
        let input = vec![0.25_f32; 4410]; // 100 ms of mono 44.1 kHz
        converter.convert(&input, &mut out);
        assert!(
            out.len() >= 2 * 4700,
            "roughly 4800 frames at 48k: {}",
            out.len() / 2
        );
        assert!(out.len() <= 2 * 4900);
        assert!(out.iter().all(|v| (*v - 0.25).abs() < 0.3 && v.is_finite()));
    }

    // ---- session classification and policy (MIC-A1, MIC-A3/A4/A5) ---------------------------

    fn session(pid: Option<u32>, system: bool, state: SessionState) -> SessionEntry {
        SessionEntry { pid, system, state }
    }

    #[test]
    fn capture_classifier_counts_inactive_and_skips_own_and_system_but_fails_closed() {
        let endpoints = vec![
            Ok(vec![
                session(Some(10), false, SessionState::Active), // own PID: skipped
                session(Some(0), false, SessionState::Active),  // PID 0: unknown
                session(None, true, SessionState::Active),      // system sounds: skipped before PID
                session(Some(200), false, SessionState::Inactive), // PTT open stream: counted
                session(Some(300), false, SessionState::Expired), // expired: ignored
                session(Some(10), true, SessionState::Inactive), // system+own: skipped
            ]),
            Ok(vec![session(Some(400), false, SessionState::Active)]),
        ];
        // PID 0 makes the whole scan unknown.
        assert_eq!(
            classify_capture_sessions(&endpoints, 10),
            CaptureScan::Unknown
        );
        // Without PID 0: own and system skipped, inactive counted, expired ignored.
        let endpoints = vec![
            Ok(vec![
                session(Some(10), false, SessionState::Active),
                session(None, true, SessionState::Active),
                session(Some(200), false, SessionState::Inactive),
                session(Some(300), false, SessionState::Expired),
            ]),
            Ok(vec![session(Some(400), false, SessionState::Active)]),
        ];
        assert_eq!(
            classify_capture_sessions(&endpoints, 10),
            CaptureScan::Known(vec![200, 400])
        );
        // Unreadable endpoint or a non-system session with None PID: unknown.
        assert_eq!(
            classify_capture_sessions(&[Err(())], 10),
            CaptureScan::Unknown
        );
        assert_eq!(
            classify_capture_sessions(
                &[Ok(vec![session(None, false, SessionState::Inactive)])],
                10
            ),
            CaptureScan::Unknown
        );
        // Own PID alone: known, empty.
        assert_eq!(
            classify_capture_sessions(
                &[Ok(vec![session(Some(10), false, SessionState::Active)])],
                10
            ),
            CaptureScan::Known(Vec::new())
        );
    }

    #[test]
    fn render_classifier_skips_own_system_and_expired_and_fails_closed() {
        let entries = vec![
            session(Some(10), false, SessionState::Active),
            session(None, true, SessionState::Active),
            session(Some(100), false, SessionState::Inactive), // not playing now
            session(Some(200), false, SessionState::Active),
            session(Some(200), false, SessionState::Active),
        ];
        assert_eq!(
            classify_render_sessions(Some(entries), 10),
            RenderScan::Known(vec![200])
        );
        assert_eq!(classify_render_sessions(None, 10), RenderScan::Unknown);
        assert_eq!(
            classify_render_sessions(
                Some(vec![session(Some(0), false, SessionState::Active)]),
                10
            ),
            RenderScan::Unknown
        );
        assert_eq!(
            classify_render_sessions(Some(vec![session(None, false, SessionState::Active)]), 10),
            RenderScan::Unknown
        );
        // System session with no PID is fine.
        assert_eq!(
            classify_render_sessions(Some(vec![session(None, true, SessionState::Active)]), 10),
            RenderScan::Known(Vec::new())
        );
    }

    #[test]
    fn recorder_with_process_loopback_never_uses_whole_device_and_old_windows_blocks() {
        let procs = [proc(100, 1, "call.exe"), proc(200, 1, "game.exe")];
        assert_eq!(
            decide(&known(&[100]), &render(&[100, 200]), Some(&procs), true, 10),
            PcDecision::Allowed(PcSourceDecision::ProcessInclude(vec![200]))
        );
        assert_eq!(
            decide(
                &known(&[100]),
                &render(&[100, 200]),
                Some(&procs),
                false,
                10
            ),
            PcDecision::Blocked(PcBlocker::OldWindows)
        );
    }

    // ---- frame-aligned process mixing (MIC-A2, MIC-A9) ----------------------------------------

    fn packet(start: i64, value: (f32, f32), frames: usize) -> PcPacket {
        PcPacket {
            start_frame: start,
            samples: vec![value; frames],
            discontinuity: false,
        }
    }

    #[test]
    fn two_overlapping_streams_are_summed_frame_by_frame_not_concatenated() {
        let mut mixer = ProcessMixer::new();
        assert!(mixer.apply(1, Ok(vec![packet(0, (0.2, 0.1), 480)])));
        assert!(mixer.apply(2, Ok(vec![packet(0, (0.3, -0.1), 480)])));
        let out = mixer.mix(480);
        assert_eq!(out.len(), 480 * 2, "one timeline, not two concatenated");
        for frame in 0..480 {
            assert!((out[frame * 2] - 0.5).abs() < 1e-6);
            assert!((out[frame * 2 + 1] - 0.0).abs() < 1e-6);
        }
    }

    #[test]
    fn offset_late_and_partial_streams_align_on_the_absolute_frame_timeline() {
        let mut mixer = ProcessMixer::new();
        // A starts at 0 (480 frames), B starts late at 240 (480 frames): 240 frames of overlap.
        assert!(mixer.apply(1, Ok(vec![packet(0, (0.3, 0.0), 480)])));
        assert!(mixer.apply(2, Ok(vec![packet(240, (0.2, 0.0), 480)])));
        let out = mixer.mix(720);
        // First batch is constrained by A's end (480): 0..240 A only, 240..480 A+B.
        assert_eq!(out.len(), 480 * 2);
        for frame in 0..240 {
            assert!((out[frame * 2] - 0.3).abs() < 1e-6);
        }
        for frame in 240..480 {
            assert!((out[frame * 2] - 0.5).abs() < 1e-6);
        }
        // Feed A's silence? A ended; B continues 480..720. Once time has moved past a stall
        // window, the silent A is padded and B's tail comes out.
        let out = mixer.mix(2000);
        assert_eq!(out.len(), 240 * 2);
        for frame in 0..240 {
            assert!((out[frame * 2] - 0.2).abs() < 1e-6);
        }
    }

    #[test]
    fn stream_error_commits_no_partial_packets_and_other_streams_keep_playing() {
        let mut mixer = ProcessMixer::new();
        assert!(mixer.apply(1, Ok(vec![packet(0, (0.1, 0.1), 480)])));
        assert!(mixer.apply(2, Ok(vec![packet(0, (0.2, 0.2), 480)])));
        let out = mixer.mix(480);
        assert!((out[0] - 0.3).abs() < 1e-6);
        // Stream 2 fails while collecting its next packet: nothing from it is committed.
        assert!(!mixer.apply(2, Err(())));
        mixer.remove_stream(2);
        assert!(mixer.apply(1, Ok(vec![packet(480, (0.1, 0.1), 480)])));
        let out = mixer.mix(960);
        assert_eq!(out.len(), 480 * 2);
        assert!((out[0] - 0.1).abs() < 1e-6, "only stream 1 remains");
    }

    #[test]
    fn stream_queue_resyncs_overflow_and_gap_independently() {
        let mut queue = StreamQueue::default();
        queue.push(0, &[(0.1, 0.1); 480], false);
        assert_eq!(queue.resyncs, 0);
        // Overlap: duplicate/old frames are skipped.
        queue.push(240, &[(0.5, 0.5); 480], false);
        assert!(queue.resyncs >= 1);
        // Gap: silence filled, a short one too where Windows says frames are missing.
        let start = queue.end() + 10;
        queue.push(start, &[(0.2, 0.2); 480], true);
        assert_eq!(queue.end(), start + 480);
        let start = queue.end() + PROCESS_STAMP_TOLERANCE_FRAMES + 1;
        queue.push(start, &[(0.2, 0.2); 480], false);
        assert_eq!(queue.end(), start + 480);
        // Huge gap: resync.
        let before = queue.resyncs;
        let far = start + 100_000;
        queue.push(far, &[(0.3, 0.3); 480], false);
        assert!(queue.resyncs > before);
        assert_eq!(queue.end(), far + 480);
        // Overflow drops oldest frames and counts dropped frames.
        let before_dropped = queue.dropped;
        let next = queue.end();
        let huge = vec![(0.4, 0.4); PROCESS_QUEUE_FRAMES + 100];
        queue.push(next, &huge, false);
        assert!(queue.dropped > before_dropped);
        assert!(queue.frames.len() <= PROCESS_QUEUE_FRAMES);
    }

    #[test]
    fn stamps_a_frame_off_neither_lose_a_sample_nor_put_a_silent_one_in() {
        // A ramp in packets of 480 frames, stamped a frame early or late, and by a clock 50 ppm
        // off the packets' own (under the tolerance in this second).
        let jitter = |index: i64| [0_i64, 1, -1, 1, 0, -1][index as usize % 6];
        let drift = |index: i64| index * 480 * 50 / 1_000_000;
        for (case, off) in [
            ("jitter", &jitter as &dyn Fn(i64) -> i64),
            ("drift", &drift),
            ("late", &|index| -drift(index)),
        ] {
            let mut mixer = ProcessMixer::new();
            let mut out = Vec::new();
            for index in 0..100_i64 {
                let at = index * 480;
                let samples = (at..at + 480)
                    .map(|frame| ((frame + 1) as f32, -((frame + 1) as f32)))
                    .collect();
                assert!(mixer.apply(
                    1,
                    Ok(vec![PcPacket {
                        start_frame: 1_000 + at + off(index),
                        samples,
                        discontinuity: false,
                    }])
                ));
                out.extend_from_slice(mixer.mix(1_000 + at + 480));
            }
            assert_eq!(out.len(), 48_000 * 2, "{case}");
            for (frame, pair) in out.as_chunks::<2>().0.iter().enumerate() {
                let want = (frame + 1) as f32;
                assert_eq!(*pair, [want, -want], "{case}: frame {frame}");
            }
            assert_eq!(mixer.stream(1).map(|queue| queue.resyncs), Some(0));
        }
    }

    #[test]
    fn stamps_that_drift_past_the_tolerance_are_followed() {
        let mut queue = StreamQueue::default();
        let mut corrections = 0;
        for index in 0..2_000_i64 {
            // 1000 ppm: 960 frames over the run.
            let start = index * 480 + index * 480 / 1_000;
            let end = queue.end();
            queue.push(start, &[(0.1, 0.1); 480], false);
            assert!((queue.end() - start - 480).abs() <= PROCESS_STAMP_TOLERANCE_FRAMES);
            corrections += usize::from(queue.end() != end + 480);
        }
        // One each time the tolerance is used up, no more.
        assert_eq!(corrections, 6);
    }

    #[test]
    fn incremental_root_diff_only_adds_missing_and_removes_gone() {
        assert_eq!(
            root_diff(&[1, 2, 3], &[2, 3, 4]),
            (vec![4], vec![1]),
            "existing streams 2, 3 are untouched"
        );
        assert_eq!(root_diff(&[], &[7]), (vec![7], vec![]));
        assert_eq!(root_diff(&[7], &[]), (vec![], vec![7]));
        let mut mixer = ProcessMixer::new();
        mixer.sync_streams(&[1, 2]);
        assert!(mixer.apply(1, Ok(vec![packet(0, (0.1, 0.0), 480)])));
        assert!(mixer.apply(2, Ok(vec![packet(0, (0.2, 0.0), 480)])));
        // Add stream 3: existing queues keep their frames.
        mixer.sync_streams(&[1, 2, 3]);
        assert!(mixer.stream(1).is_some());
        assert!(mixer.stream(2).is_some());
        assert!(mixer.stream(3).is_some());
        let out = mixer.mix(480);
        assert!((out[0] - 0.3).abs() < 1e-6);
        // Remove 2, add nothing: only 1 remains and still plays.
        mixer.sync_streams(&[1, 3]);
        assert!(mixer.stream(2).is_none());
        assert!(mixer.apply(1, Ok(vec![packet(480, (0.1, 0.0), 480)])));
        assert!(mixer.apply(3, Ok(vec![packet(480, (0.05, 0.0), 480)])));
        let out = mixer.mix(960);
        assert!((out[0] - 0.15).abs() < 1e-6);
    }

    // ---- damped drift controller (MIC-A8) ----------------------------------------------------

    /// Simulate `seconds` of 48 kHz output after `warmup_blocks`; returns (average fill,
    /// average drift in ppm, drift swing in ppm, underruns) measured over the output frames.
    fn drift_run(
        packet_frames: usize,
        prefill_frames: usize,
        ppm: f64,
        seconds: u32,
    ) -> (f64, f64, f64, u64) {
        let ring = PcRing::new();
        let mut reader = PcRingReader::new(48_000);
        let initial = vec![0.1_f32; prefill_frames * 2];
        ring.push_stereo(&initial);
        let mut produced = prefill_frames as f64;
        let mut pushed = prefill_frames as u64;
        let mut drift_min = f64::INFINITY;
        let mut drift_max = f64::NEG_INFINITY;
        let mut drift_sum = 0.0_f64;
        let mut fill_sum = 0.0_f64;
        let mut frames = 0_u64;
        let warmup_blocks = 2000; // 20 s at 480 frames per block
        let total_blocks = seconds * 100 + warmup_blocks;
        for block in 0..total_blocks {
            // Producer pushes in packet-sized bursts at its own rate.
            produced += 480.0 * (1.0 + ppm * 1e-6);
            let target = produced as u64;
            while pushed < target {
                let chunk = ((target - pushed) as usize).min(packet_frames);
                let samples = vec![0.1_f32; chunk * 2];
                ring.push_stereo(&samples);
                pushed += chunk as u64;
            }
            for _ in 0..480 {
                let _ = reader.next(&ring);
                if block >= warmup_blocks {
                    let fill = (ring.tail() - ring.head()) as f64;
                    drift_min = drift_min.min(reader.drift);
                    drift_max = drift_max.max(reader.drift);
                    drift_sum += reader.drift;
                    fill_sum += fill;
                    frames += 1;
                }
            }
        }
        let avg_fill = fill_sum / frames.max(1) as f64;
        let avg_drift_ppm = drift_sum / frames.max(1) as f64 * 1e6;
        let swing_ppm = (drift_max - drift_min) * 1e6;
        (avg_fill, avg_drift_ppm, swing_ppm, reader.underruns())
    }

    #[test]
    fn damped_drift_controller_tracks_100ppm_without_oscillating() {
        for packet in [240_usize, 480, 960] {
            let (fill, drift_ppm, swing_ppm, underruns) = drift_run(packet, 2000, 100.0, 20);
            assert!(
                (860.0..1060.0).contains(&fill),
                "packet {packet}: average fill {fill}"
            );
            assert!(
                (50.0..150.0).contains(&drift_ppm),
                "packet {packet}: average drift {drift_ppm} ppm should track +100 ppm"
            );
            assert!(
                swing_ppm < 1000.0,
                "packet {packet}: drift oscillation {swing_ppm} ppm"
            );
            assert!(underruns < 20, "packet {packet}: underruns {underruns}");
        }
    }

    #[test]
    fn damped_drift_controller_converges_from_prefill_steps() {
        for prefill in [960_usize, 1440, 2400] {
            let (fill, drift_ppm, swing_ppm, underruns) = drift_run(480, prefill, 0.0, 15);
            assert!(
                (860.0..1060.0).contains(&fill),
                "prefill {prefill}: average fill {fill}"
            );
            assert!(
                drift_ppm.abs() < 50.0,
                "prefill {prefill}: drift {drift_ppm} ppm"
            );
            assert!(
                swing_ppm < 1000.0,
                "prefill {prefill}: swing {swing_ppm} ppm"
            );
            assert!(underruns < 20, "prefill {prefill}: underruns {underruns}");
        }
    }

    // ---- limiter and mixer safety (MIC-A13) --------------------------------------------------

    #[test]
    fn limiter_never_changes_the_voice_and_adds_only_the_limited_pc_part() {
        // No headroom: voice stays bit-exact.
        for (voice, add) in [
            (1.2_f32, 0.4_f32),
            (0.995, 0.5),
            (-1.1, -0.4),
            (0.5, 0.0),
            (f32::NAN, 0.3),
            (f32::INFINITY, 0.3),
            (f32::NEG_INFINITY, 0.3),
            (0.5, f32::NAN),
            (0.5, f32::INFINITY),
            (0.5, f32::NEG_INFINITY),
        ] {
            let out = add_pc_to_voice(voice, add);
            assert_eq!(
                out.to_bits(),
                voice.to_bits(),
                "voice {voice} + {add} changed to {out}"
            );
        }
        // Small same-sign addition is linear (voice + epsilon unchanged in shape).
        let voice = 0.2_f32;
        let add = 1e-4_f32;
        assert_eq!(
            add_pc_to_voice(voice, add).to_bits(),
            (voice + add).to_bits()
        );
        // Loud PC addition is limited below the ceiling while voice remains untouched inside.
        let out = add_pc_to_voice(0.8, 0.5);
        assert!(out > 0.8 && out <= SOFT_CEILING + 1e-6, "{out}");
        // Opposite-sign addition may cross zero and stays under the ceiling.
        let out = add_pc_to_voice(0.1, -0.8);
        assert!(out.is_finite() && out.abs() <= SOFT_CEILING + 1e-6, "{out}");
    }

    #[test]
    fn soft_limiter_is_safe_for_nan_infinities_and_huge_finite_values() {
        assert!(soft_limit(f32::NAN).is_finite());
        assert_eq!(soft_limit(f32::INFINITY), SOFT_CEILING);
        assert_eq!(soft_limit(f32::NEG_INFINITY), -SOFT_CEILING);
        for huge in [f32::MAX, -f32::MAX, 1.0e38, -1.0e38, 3.0] {
            let out = soft_limit(huge);
            assert!(out.is_finite(), "{huge} -> {out}");
            assert!(out.abs() <= SOFT_CEILING + 1e-6);
        }
        // Zero-channel / empty frame handling.
        assert_eq!(downmix_frame(&[]), (0.0, 0.0));
        let ring = PcRing::new();
        let mut session = PcMixSession::new(48_000, 0);
        let mut empty: [f32; 0] = [];
        assert!(!session.mix(&mut empty, 0, &ring));
    }

    #[test]
    fn a_voice_above_the_ceiling_is_returned_bit_exact_by_the_mixer() {
        let ring = PcRing::new();
        let pc = vec![0.5_f32; 10_000 * 2];
        ring.push_stereo(&pc);
        let mut session = PcMixSession::new(48_000, 2);
        session.set_state(true, false);
        for _ in 0..12 {
            let mut block = vec![0.0_f32; 480 * 2];
            session.mix(&mut block, 2, &ring);
        }
        let mut block = vec![1.25_f32, -1.5, 0.995, -1.2];
        let original = block.clone();
        assert!(!session.mix(&mut block, 2, &ring));
        assert_eq!(
            block, original,
            "voice over the ceiling must stay bit-exact"
        );
    }

    // ---- band-limited fallback converter (MIC-A14) -------------------------------------------

    fn sine_frames(rate: u32, freq: f64, frames: usize, amplitude: f32) -> Vec<f32> {
        (0..frames)
            .map(|i| {
                let t = i as f64 / f64::from(rate);
                amplitude * (2.0 * std::f64::consts::PI * freq * t).sin() as f32
            })
            .collect()
    }

    /// RMS of the left channel of stereo `out` over frames `[skip..len-skip]`.
    fn left_rms(out: &[f32], skip: usize) -> f32 {
        let frames = out.len() / 2;
        let lo = skip.min(frames);
        let hi = frames.saturating_sub(skip).max(lo);
        let slice = &out[lo * 2..hi * 2];
        let sum: f64 = slice
            .iter()
            .step_by(2)
            .map(|&v| f64::from(v) * f64::from(v))
            .sum();
        let n = slice.len().div_ceil(2).max(1);
        (sum / n as f64).sqrt() as f32
    }

    fn convert_sine(rate: u32, freq: f64, seconds: f64, amplitude: f32) -> Vec<f32> {
        let frames = (f64::from(rate) * seconds) as usize;
        let input = sine_frames(rate, freq, frames, amplitude);
        let mut converter = PcFormatConverter::new(rate, 1);
        let mut out = Vec::new();
        // Feed in uneven chunks to exercise the stateful streaming path.
        let mut at = 0;
        let chunk = 333;
        while at < input.len() {
            let end = (at + chunk).min(input.len());
            converter.convert(&input[at..end], &mut out);
            at = end;
        }
        out
    }

    #[test]
    fn band_limited_converter_preserves_passband_sines_at_each_rate() {
        let expected = 0.5 / 2.0_f32.sqrt();
        for (rate, freq) in [
            (44_100_u32, 1_000.0_f64),
            (44_100, 20_000.0),
            (88_200, 1_000.0),
            (96_000, 10_000.0),
            (192_000, 1_000.0),
            (192_000, 20_000.0),
        ] {
            let out = convert_sine(rate, freq, 0.25, 0.5);
            assert!(!out.is_empty(), "{rate} Hz produced no output");
            let rms = left_rms(&out, 1000);
            let ratio = rms / expected;
            assert!(
                (0.80..1.10).contains(&ratio),
                "{rate} Hz sine {freq} Hz RMS ratio {ratio} (rms {rms}, expected {expected})"
            );
        }
    }

    #[test]
    fn band_limited_converter_rejects_aliases_above_24k_before_decimation() {
        let expected = 0.5 / 2.0_f32.sqrt();
        for (rate, freq) in [
            (88_200_u32, 30_000.0_f64),
            (96_000, 30_000.0),
            (96_000, 40_000.0),
            (192_000, 30_000.0),
            (192_000, 50_000.0),
        ] {
            let out = convert_sine(rate, freq, 0.25, 0.5);
            let rms = left_rms(&out, 1000);
            assert!(
                rms < expected * 0.05,
                "{rate} Hz alias of {freq} Hz too strong: {rms} vs passband {expected}"
            );
        }
    }

    #[test]
    fn converter_48k_stereo_path_is_bit_exact_even_when_chunked() {
        let mut converter = PcFormatConverter::new(48_000, 2);
        let mut out = Vec::new();
        converter.convert(&[0.1, -0.1, 0.2, -0.2], &mut out);
        converter.convert(&[0.3, -0.3], &mut out);
        assert_eq!(out, vec![0.1, -0.1, 0.2, -0.2, 0.3, -0.3]);
        // 48 kHz mono is downmixed without filtering.
        let mut converter = PcFormatConverter::new(48_000, 1);
        let mut out = Vec::new();
        converter.convert(&[0.25, -0.5], &mut out);
        assert_eq!(out, vec![0.25, 0.25, -0.5, -0.5]);
    }

    // ---- polling/backoff policy seams (MIC-A7, MIC-A12) --------------------------------------

    #[test]
    fn retry_backoff_doubles_and_caps_then_resets() {
        let mut backoff = RetryBackoff::new(RETRY_INITIAL, RETRY_MAX);
        let mut waits = Vec::new();
        for _ in 0..8 {
            waits.push(backoff.fail());
        }
        assert_eq!(waits[0], RETRY_INITIAL);
        assert_eq!(waits[1], RETRY_INITIAL * 2);
        assert_eq!(*waits.last().unwrap(), RETRY_MAX);
        assert!(waits.windows(2).all(|w| w[0] <= w[1]));
        backoff.reset();
        assert_eq!(backoff.fail(), RETRY_INITIAL);
    }

    #[test]
    fn poll_policy_is_fast_while_active_and_backs_off_while_idle() {
        let mut policy = PollPolicy::default();
        assert_eq!(policy.next_interval(true), POLL_ACTIVE);
        assert_eq!(policy.next_interval(false), POLL_IDLE_MIN);
        let mut last = POLL_IDLE_MIN;
        for _ in 0..5 {
            let next = policy.next_interval(false);
            assert!(next >= last && next <= POLL_IDLE_MAX);
            last = next;
        }
        assert_eq!(last, POLL_IDLE_MAX);
        assert_eq!(policy.wake(), POLL_ACTIVE);
        assert_eq!(policy.next_interval(false), POLL_IDLE_MIN);
    }
}
