//! Windows capture side of "Your PC's sound along with the microphone".
//!
//! A thread of its own (never the microphone's stream thread: opening capture streams and
//! enumerating sessions may block) decides when recording programs are present what may be
//! captured (fail closed):
//!
//! * the whole playback endpoint is never looped back: a recorder may start at any moment and a
//!   call application's voice could be in its loopback. With no recording program identified
//!   nothing is mixed (`Idle`);
//! * while one or more programs record sound, only per-process loopback
//!   (`ActivateAudioInterfaceAsync` + `AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK`) is used: one
//!   include stream per non-excluded process tree rendering on the tapped endpoint, mixed
//!   frame-by-frame on a common 48 kHz QPC timeline. The recording program, its process tree and
//!   every process with the same executable are excluded;
//! * a capture session counts whether it is Active or Inactive (an open push-to-talk stream), on
//!   every active capture endpoint. The system sounds' session and CrossFX's own sessions are
//!   skipped; a session that cannot say whose it is (PID 0, unreadable) is fail-closed. Capture
//!   session notifications wake the thread at once, with polling as the fallback;
//! * per-process loopback needs Windows 11 or Windows 10 build 20348+; otherwise, and whenever
//!   activation fails or the process tree cannot be read, nothing is mixed and the state says
//!   why (`old_windows`, `process_unknown`, `render_unknown`, `capture_unknown`, `unavailable`);
//! * system sounds are not part of any process tree (process loopback), so they are not added.
//!   A program that only captures playback (loopback) cannot be told apart by the Windows
//!   session API; that remains a known boundary, documented in the privacy hint.
//!
//! The thread is cooperatively cancellable: the stop flag lives in [`StreamShared::pc`], so the
//! microphone lane's owner can stop it even when its stream thread is left behind in WASAPI.
//! Streams are added and removed incrementally (an opening failure never drops the streams that
//! already play), stale packets are discarded, and no state or audio is published after stop.
//! Captured audio is converted to 48 kHz stereo `f32` and written into the lock-free [`PcRing`]
//! the microphone stream reads after its voice chain. Nothing here touches another program's
//! volume, mute or sessions.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_SHAREMODE_SHARED,
    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
    AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, ActivateAudioInterfaceAsync,
    IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
    IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
    WAVEFORMATEX,
};
use windows::Win32::System::Com::BLOB;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Variant::VT_BLOB;
use windows_core::{HRESULT, Interface};

use super::com::{self, Apartment, Enumerator, PcSessionWatch, WaitAny, WaitEvent};
use super::stream::StreamShared;
use crate::pc_mix::{
    self, PcBlocker, PcDecision, PcMixPlan, PcPacket, PcRing, PcSourceDecision, PcState,
    PollPolicy, RETRY_INITIAL, RETRY_MAX, RetryBackoff,
};

/// How long the asynchronous process-loopback activation may take.
const ACTIVATION_TIMEOUT: Duration = Duration::from_secs(2);
/// Longest slice of a wait loop: stop is checked at least this often even without an event.
const WAIT_SLICE: Duration = Duration::from_millis(50);
/// How long `halt` waits for the thread before keeping its handle for a later retry.
const STOP_WAIT: Duration = Duration::from_millis(300);
/// `WAVE_FORMAT_PCM`.
const WAVE_FORMAT_PCM: u16 = 1;
/// The first Windows build with process loopback (`ActivateAudioInterfaceAsync` parameters).
const PROCESS_LOOPBACK_BUILD: u32 = 20_348;

/// One capture thread owns the capture streams at a time: a new stream is not started while an
/// old PC-sound thread (left behind by a stuck stream thread) still holds captures.
static CAPTURE_BUSY: AtomicBool = AtomicBool::new(false);

/// Handles of PC-sound threads whose stop timed out; joined later once finished.
static PENDING: Mutex<Vec<std::thread::JoinHandle<()>>> = Mutex::new(Vec::new());

/// Reserve the single PC-sound capture slot.
fn reserve_capture(busy: &AtomicBool) -> bool {
    busy.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}

struct CaptureLease;

impl CaptureLease {
    fn try_acquire() -> Option<Self> {
        reserve_capture(&CAPTURE_BUSY).then_some(Self)
    }
}

impl Drop for CaptureLease {
    fn drop(&mut self) {
        CAPTURE_BUSY.store(false, Ordering::Release);
    }
}

fn reap_pending() {
    let Ok(mut pending) = PENDING.lock() else {
        return;
    };
    let mut still = Vec::new();
    for handle in pending.drain(..) {
        if handle.is_finished() {
            let _ = handle.join();
        } else {
            still.push(handle);
        }
    }
    *pending = still;
}

/// The PC sound thread's handle: cooperative stop flag in `StreamShared`, the thread, and a done
/// channel for a bounded join.
pub(crate) struct PcSoundThread {
    shared: Arc<StreamShared>,
    join: Option<std::thread::JoinHandle<()>>,
    done: crossbeam_channel::Receiver<()>,
}

impl PcSoundThread {
    pub(crate) fn stop(mut self) {
        self.halt();
    }

    fn halt(&mut self) {
        self.shared.pc.request_stop();
        let Some(join) = self.join.take() else {
            return;
        };
        match self.done.recv_timeout(STOP_WAIT) {
            Ok(()) | Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                let _ = join.join();
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                // A COM call is still blocking it: keep the handle for a later retry, never hang
                // the engine here. The capture slot stays busy until the thread really exits.
                log::warn!("PC sound: the thread did not stop within {STOP_WAIT:?}; reaping later");
                if let Ok(mut pending) = PENDING.lock() {
                    pending.push(join);
                }
            }
        }
        reap_pending();
    }
}

impl Drop for PcSoundThread {
    fn drop(&mut self) {
        self.halt();
    }
}

/// Start the PC sound thread for `plan`; `None` when no thread could be started or a previous
/// capture thread still holds the captures.
pub(crate) fn spawn(
    plan: PcMixPlan,
    shared: Arc<StreamShared>,
    ring: Arc<PcRing>,
) -> Option<PcSoundThread> {
    reap_pending();
    let lease = CaptureLease::try_acquire()?;
    let (done_tx, done) = crossbeam_channel::bounded::<()>(0);
    let thread_shared = Arc::clone(&shared);
    let join = std::thread::Builder::new()
        .name("crossfx-pc-sound".to_owned())
        .spawn(move || {
            let _lease = lease;
            let _done = done_tx;
            run(&plan, &thread_shared, &ring);
        })
        .map_err(|error| log::warn!("PC sound: no thread to capture on: {error}"))
        .ok()?;
    Some(PcSoundThread {
        shared,
        join: Some(join),
        done,
    })
}

/// What the running capture is: one incremental map of process-loopback streams and the
/// frame-aligned mixer over them.
struct Active {
    /// The process trees the current decision wants; kept to decide the fail-closed state.
    roots: Vec<u32>,
    streams: BTreeMap<u32, ProcessCapture>,
    mixer: pc_mix::ProcessMixer,
    /// Per-PID activation retry schedule (only missing/failed streams wait here).
    retries: BTreeMap<u32, RetryState>,
}

struct RetryState {
    at: Instant,
    backoff: RetryBackoff,
}

impl Active {
    fn new() -> Self {
        Self {
            roots: Vec::new(),
            streams: BTreeMap::new(),
            mixer: pc_mix::ProcessMixer::new(),
            retries: BTreeMap::new(),
        }
    }

    /// Bring the map in line with `roots` without disturbing streams that stay: remove gone
    /// ones, open only the missing ones (respecting per-PID backoff). Returns whether any wanted
    /// stream is still missing (for the fail-closed state).
    fn sync_streams(
        &mut self,
        roots: &[u32],
        shared: &StreamShared,
        ring: &PcRing,
        now: Instant,
    ) -> bool {
        if self.roots != roots {
            self.roots = roots.to_vec();
        }
        let current: Vec<u32> = self.streams.keys().copied().collect();
        let (add, remove) = pc_mix::root_diff(&current, roots);
        for pid in remove {
            self.streams.remove(&pid);
            self.mixer.remove_stream(pid);
            self.retries.remove(&pid);
        }
        let wanted: BTreeSet<u32> = roots.iter().copied().collect();
        self.retries.retain(|pid, _| wanted.contains(pid));
        self.mixer.sync_streams(roots);
        for pid in add {
            if self.streams.contains_key(&pid) {
                continue;
            }
            if let Some(retry) = self.retries.get(&pid)
                && now < retry.at
            {
                continue;
            }
            if shared.pc.stop_requested() {
                break;
            }
            // Keep the streams already playing moving into the ring while the new one opens
            // (activation may block for several milliseconds; the ring holds the audio).
            if !self.streams.is_empty() {
                let _ = self.collect(ring, shared);
            }
            match ProcessCapture::open(pid, shared) {
                Ok(capture) => {
                    log::info!("PC sound: process loopback for PID {pid} opened");
                    self.streams.insert(pid, capture);
                    self.retries.remove(&pid);
                }
                Err(OpenError::Cancelled) => break,
                Err(OpenError::Windows(error)) => {
                    log::warn!("PC sound: process loopback for PID {pid} failed: {error}");
                    match self.retries.get_mut(&pid) {
                        Some(state) => {
                            let wait = state.backoff.fail();
                            state.at = now + wait;
                        }
                        None => {
                            let mut backoff = RetryBackoff::new(RETRY_INITIAL, RETRY_MAX);
                            let wait = backoff.fail();
                            self.retries.insert(
                                pid,
                                RetryState {
                                    at: now + wait,
                                    backoff,
                                },
                            );
                        }
                    }
                }
            }
        }
        roots.iter().any(|pid| !self.streams.contains_key(pid))
    }

    /// Earliest time a retry is due, if any.
    fn next_retry(&self) -> Option<Instant> {
        self.retries.values().map(|retry| retry.at).min()
    }

    /// Drain every stream into the frame-aligned mixer and push the mixed block. A failing stream
    /// is removed alone, its partial staging discarded (no partial buffer); others keep playing.
    /// Returns true when every wanted stream is gone (the state is failed closed before the
    /// streams are dropped).
    fn collect(&mut self, ring: &PcRing, shared: &StreamShared) -> bool {
        let now_frame = qpc_now_frames();
        let mut failed = Vec::new();
        for (&pid, capture) in self.streams.iter_mut() {
            let mut packets = Vec::new();
            let result = capture.collect(now_frame, shared, &mut packets);
            if result.is_err() || shared.pc.stop_requested() {
                failed.push(pid);
                continue;
            }
            if !self.mixer.apply(pid, Ok(packets)) {
                failed.push(pid);
            }
        }
        let all_failed = !failed.is_empty() && failed.len() == self.streams.len();
        let mut retry_now = Vec::new();
        for pid in failed {
            if shared.pc.stop_requested() {
                break;
            }
            retry_now.push(pid);
        }
        if all_failed && !self.roots.is_empty() && !retry_now.is_empty() {
            // Fail closed before dropping the capture streams.
            shared.pc.set_state(PcState::Unavailable);
        }
        for pid in retry_now {
            log::warn!("PC sound: process loopback for PID {pid} failed; dropping it to retry");
            self.streams.remove(&pid);
            self.mixer.remove_stream(pid);
            let mut backoff = RetryBackoff::new(RETRY_INITIAL, RETRY_MAX);
            let wait = backoff.fail();
            self.retries.insert(
                pid,
                RetryState {
                    at: Instant::now() + wait,
                    backoff,
                },
            );
        }
        if shared.pc.stop_requested() {
            return true;
        }
        let out = self.mixer.mix(now_frame);
        if !shared.pc.stop_requested() && !out.is_empty() {
            let _ = ring.push_stereo(out);
        }
        all_failed
    }
}

fn run(plan: &PcMixPlan, shared: &Arc<StreamShared>, ring: &Arc<PcRing>) {
    let _apartment = match Apartment::join() {
        Ok(apartment) => apartment,
        Err(error) => {
            log::warn!("PC sound: no audio thread apartment: {}", error.message());
            shared.pc.set_state(PcState::Unavailable);
            return;
        }
    };
    let own = com::own_pid();
    let process_loopback = process_loopback_supported();
    let mut enumerator: Option<Enumerator> = None;
    let mut active: Option<Active> = None;
    let mut state = PcState::Starting;
    state = publish_state(shared, state);
    let mut next_check = Instant::now();
    let mut poll = PollPolicy::default();
    let mut logged = PcState::Starting;
    let mut watchers: Vec<(String, PcSessionWatch)> = Vec::new();
    let wake = shared.pc.wake_event();
    while !shared.pc.stop_requested() {
        let now = Instant::now();
        if now >= next_check {
            if enumerator.is_none() {
                enumerator = Enumerator::new().ok();
            }
            let decision = decide_now(
                enumerator.as_ref(),
                plan,
                process_loopback,
                own,
                &mut watchers,
                wake.as_ref(),
            );
            match decision {
                PcDecision::Blocked(blocker) => {
                    // Fail closed before letting go of the capture streams.
                    state = publish_state(shared, state_of(blocker));
                    active = None;
                }
                PcDecision::Allowed(PcSourceDecision::Idle) => {
                    state = publish_state(shared, PcState::Idle);
                    active = None;
                }
                PcDecision::Allowed(PcSourceDecision::ProcessInclude(roots)) => {
                    if active.is_none() {
                        active = Some(Active::new());
                    }
                    let Some(current) = active.as_mut() else {
                        unreachable!();
                    };
                    let missing = current.sync_streams(&roots, shared, ring, Instant::now());
                    if shared.pc.stop_requested() {
                        break;
                    }
                    let next_state = if missing && current.streams.is_empty() {
                        PcState::Unavailable
                    } else {
                        PcState::MixingProcess
                    };
                    state = publish_state(shared, next_state);
                }
            }
            if !shared.pc.stop_requested() && state != logged {
                logged = state;
                log::info!("PC sound: {}", describe(state, &plan.tap));
            }
            let mut interval = poll.next_interval(state.running());
            if let Some(retry_at) = active.as_ref().and_then(Active::next_retry) {
                interval = interval.min(retry_at.saturating_duration_since(Instant::now()));
            }
            next_check = Instant::now() + interval;
        }
        if shared.pc.stop_requested() {
            break;
        }
        if let Some(current) = active.as_mut() {
            let all_failed = current.collect(ring, shared);
            // All wanted streams failed: the state was already set to Unavailable before the
            // streams were dropped inside collect.
            if all_failed
                && !shared.pc.stop_requested()
                && !current.roots.is_empty()
                && current.streams.is_empty()
            {
                state = publish_state(shared, PcState::Unavailable);
                if let Some(retry_at) = current.next_retry() {
                    next_check = next_check.min(retry_at);
                }
                if state != logged {
                    logged = state;
                    log::info!("PC sound: {}", describe(state, &plan.tap));
                }
            }
        }
        if shared.pc.stop_requested() {
            break;
        }
        // Wait for: session/stop wake, or any active capture stream's packet event. While active
        // this is event-driven; the timeout is the next decision (250 ms active, backing off
        // while idle/blocked). Without a wake event, sleep in short stop-checking slices.
        let now = Instant::now();
        let until_check = next_check.saturating_duration_since(now);
        if until_check.is_zero() {
            continue;
        }
        let mut handles: Vec<&WaitEvent> = Vec::new();
        if let Some(event) = wake.as_deref() {
            handles.push(event);
        }
        if let Some(current) = active.as_ref() {
            for capture in current.streams.values() {
                handles.push(capture.event());
            }
        }
        if handles.is_empty() {
            std::thread::sleep(until_check.min(WAIT_SLICE));
            continue;
        }
        // With a wake event (stop and session notifications), the wait can last to the next
        // check; without one, slice it so stop is still noticed promptly.
        let timeout = if wake.is_some() {
            until_check
        } else {
            until_check.min(WAIT_SLICE)
        };
        match com::wait_any_of(&handles, timeout) {
            WaitAny::Event(index) => {
                if index == 0 && wake.is_some() {
                    if shared.pc.stop_requested() {
                        break;
                    }
                    // Session notification: re-check who records before anything else.
                    poll.wake();
                    next_check = Instant::now();
                }
            }
            WaitAny::TimedOut | WaitAny::Failed => {}
        }
    }
    // Publish nothing after stop; drop streams before the COM apartment and watchers.
    drop(active);
    drop(watchers);
    log::info!("PC sound: stopped ({})", describe(state, &plan.tap));
}

/// Publish `next` unless the shared state already says it (or stop was requested); returns
/// `next` for the thread's local record. Comparing against the actually published state closes
/// the desync after `collect` inside `sync_streams` failed everything and a new root opened.
fn publish_state(shared: &StreamShared, next: PcState) -> PcState {
    if !shared.pc.stop_requested() && shared.pc.state() != next {
        shared.pc.set_state(next);
    }
    next
}

fn state_of(blocker: PcBlocker) -> PcState {
    match blocker {
        PcBlocker::OldWindows => PcState::OldWindows,
        PcBlocker::CaptureUnknown => PcState::CaptureUnknown,
        PcBlocker::ProcessUnknown => PcState::ProcessUnknown,
        PcBlocker::RenderUnknown => PcState::RenderUnknown,
        PcBlocker::NoOutput => PcState::NoOutput,
        PcBlocker::Unavailable => PcState::Unavailable,
    }
}

fn describe(state: PcState, tap: &str) -> String {
    let what = match state {
        PcState::Starting => "checking which programs may be mixed",
        PcState::MixingProcess => "mixing the programs that do not record sound",
        PcState::Idle => "not mixing: no program is recording sound",
        PcState::NoOutput => "not mixing: no playback device",
        PcState::OldWindows => "not mixing: this Windows version cannot exclude recording programs",
        PcState::CaptureUnknown => "not mixing: could not identify the programs that record sound",
        PcState::ProcessUnknown => "not mixing: could not read the program tree",
        PcState::RenderUnknown => {
            "not mixing: could not identify the programs that play on this device"
        }
        PcState::Unavailable => "not mixing: Windows refused or stopped the capture",
    };
    if !tap.is_empty() && state.running() {
        format!("{what} ({tap})")
    } else {
        what.to_owned()
    }
}

fn decide_now(
    enumerator: Option<&Enumerator>,
    plan: &PcMixPlan,
    process_loopback: bool,
    own: u32,
    watchers: &mut Vec<(String, PcSessionWatch)>,
    wake: Option<&Arc<WaitEvent>>,
) -> PcDecision {
    let Some(enumerator) = enumerator else {
        return PcDecision::Blocked(PcBlocker::Unavailable);
    };
    if plan.tap.is_empty() {
        return PcDecision::Blocked(PcBlocker::NoOutput);
    }
    let capture = scan_capture(enumerator, own, watchers, wake);
    let render = scan_render(enumerator, &plan.tap, own);
    let processes = if matches!(&capture, pc_mix::CaptureScan::Known(pids) if !pids.is_empty()) {
        com::process_snapshot()
    } else {
        None
    };
    pc_mix::decide(
        &capture,
        &render,
        processes.as_deref(),
        process_loopback,
        own,
    )
}

/// Every active capture endpoint's sessions classified for the PC-sound isolation, refreshing
/// session-created watches on those endpoints (polling is the fallback).
fn scan_capture(
    enumerator: &Enumerator,
    own: u32,
    watchers: &mut Vec<(String, PcSessionWatch)>,
    wake: Option<&Arc<WaitEvent>>,
) -> pc_mix::CaptureScan {
    let Ok(ids) = enumerator.active_ids(crossfx_core::DeviceDirection::Input) else {
        return pc_mix::CaptureScan::Unknown;
    };
    watchers.retain(|(id, _)| ids.contains(id));
    let mut endpoints = Vec::with_capacity(ids.len());
    for id in &ids {
        let Ok(device) = enumerator.device(id) else {
            return pc_mix::CaptureScan::Unknown;
        };
        if let Some(wake) = wake
            && !watchers.iter().any(|(watched, _)| watched == id)
            && let Ok(watch) = device.watch_pc_sessions(Arc::clone(wake))
        {
            watchers.push((id.clone(), watch));
        }
        match device.pc_sessions() {
            Ok(sessions) => endpoints.push(Ok(sessions)),
            Err(_) => endpoints.push(Err(())),
        }
    }
    pc_mix::classify_capture_sessions(&endpoints, own)
}

/// The tapped playback endpoint's sessions classified for the PC-sound isolation.
fn scan_render(enumerator: &Enumerator, tap: &str, own: u32) -> pc_mix::RenderScan {
    let device = match enumerator.device(tap) {
        Ok(device) => device,
        Err(error) if com::is_device_gone(&error) => return pc_mix::RenderScan::Missing,
        Err(_) => return pc_mix::RenderScan::Unknown,
    };
    pc_mix::classify_render_sessions(device.pc_sessions().ok(), own)
}

// ---------------------------------------------------------------------------------------------
// Process loopback (`ActivateAudioInterfaceAsync`)
// ---------------------------------------------------------------------------------------------

/// Empty a PROPVARIANT whose `VT_BLOB` points at a box the caller owns, so its `Drop`
/// (`PropVariantClear`) does not try to free that blob.
#[allow(unsafe_code)]
fn empty_prop(prop: &mut PROPVARIANT) {
    // SAFETY: `prop` is alive; the tag is set to `VT_EMPTY`.
    unsafe {
        let raw = (&raw mut *prop)
            .cast::<windows::Win32::System::Com::StructuredStorage::PROPVARIANT_0_0>();
        (*raw).vt = windows::Win32::System::Variant::VT_EMPTY;
    }
}

/// The two heap boxes Windows reads during a process-loopback activation: the `PROPVARIANT`
/// `VT_BLOB` and the `AUDIOCLIENT_ACTIVATION_PARAMS` it points at. Owned by the completion handler
/// until COM releases it, so a 2-second timeout does not leak or free them while Windows still
/// reads them; `Drop` empties the variant before its box is dropped.
struct ActivationBoxes {
    prop: Box<PROPVARIANT>,
    /// Held for Windows to read through `prop`'s `VT_BLOB` pointer; never read by Rust.
    _params: Box<AUDIOCLIENT_ACTIVATION_PARAMS>,
}

// SAFETY: the boxes are plain heap allocations whose contents are read by Windows during the
// asynchronous activation; the completion handler may be called on any COM thread, and the
// boxes are only dropped (through `Mutex`) after that, with no thread-affine state.
#[allow(unsafe_code)]
unsafe impl Send for ActivationBoxes {}

impl Drop for ActivationBoxes {
    fn drop(&mut self) {
        empty_prop(&mut self.prop);
    }
}

/// The completion callback: wakes the thread waiting for activation and owns the activation
/// parameter boxes for as long as Windows (or this thread) keeps the handler alive.
#[allow(unsafe_code)]
#[windows_core::implement(IActivateAudioInterfaceCompletionHandler)]
struct ActivationDone {
    event: Arc<WaitEvent>,
    _boxes: Mutex<Option<ActivationBoxes>>,
}

impl IActivateAudioInterfaceCompletionHandler_Impl for ActivationDone_Impl {
    fn ActivateCompleted(
        &self,
        _operation: windows_core::Ref<IActivateAudioInterfaceAsyncOperation>,
    ) -> windows_core::Result<()> {
        self.event.set();
        Ok(())
    }
}

enum OpenError {
    Cancelled,
    Windows(windows_core::Error),
}

/// The outcome of waiting for an asynchronous activation in short, cancellable slices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActivationWait {
    Activated,
    TimedOut,
    Cancelled,
}

/// Wait for `event` up to `timeout` in slices of at most [`WAIT_SLICE`], checking the shared stop
/// flag before and after every slice. Stop wins over a simultaneous completion.
///
/// The event stop wakes it by is the session notifications' too, and a wait takes its signal: one
/// that came meanwhile is given back at the end, so that the thread checks who records sound right
/// after the activation instead of at its next poll.
fn wait_activation(event: &WaitEvent, shared: &StreamShared, timeout: Duration) -> ActivationWait {
    let deadline = Instant::now() + timeout;
    let stop_wake = shared.pc.wake_event();
    let mut notified = false;
    let outcome = loop {
        if shared.pc.stop_requested() {
            break ActivationWait::Cancelled;
        }
        let now = Instant::now();
        if now >= deadline {
            break ActivationWait::TimedOut;
        }
        let slice = WAIT_SLICE.min(deadline - now);
        let mut events = vec![event];
        if let Some(stop) = stop_wake.as_deref() {
            events.push(stop);
        }
        match com::wait_any_of(&events, slice) {
            WaitAny::Event(0) => {
                if shared.pc.stop_requested() {
                    break ActivationWait::Cancelled;
                }
                break ActivationWait::Activated;
            }
            WaitAny::Event(_) => {
                notified = true;
                if shared.pc.stop_requested() {
                    break ActivationWait::Cancelled;
                }
            }
            WaitAny::TimedOut | WaitAny::Failed => {}
        }
    };
    if notified && let Some(wake) = stop_wake.as_deref() {
        wake.set();
    }
    outcome
}

impl From<windows_core::Error> for OpenError {
    fn from(error: windows_core::Error) -> Self {
        Self::Windows(error)
    }
}

fn timeout_error() -> windows_core::Error {
    windows_core::Error::from(HRESULT(0x8000_4005_u32 as i32))
}

/// One process tree's loopback capture, at 48 kHz stereo 16-bit PCM.
struct ProcessCapture {
    capture: IAudioCaptureClient,
    client: IAudioClient,
    event: Arc<WaitEvent>,
    /// Fallback position after the previous packet, for packets whose QPC stamp is bad.
    fallback_next: i64,
    /// A QPC stamp has already placed this stream on the common timeline.
    seen_stamp: bool,
}

impl ProcessCapture {
    fn event(&self) -> &WaitEvent {
        &self.event
    }

    #[allow(unsafe_code)]
    fn open(pid: u32, shared: &StreamShared) -> Result<Self, OpenError> {
        if shared.pc.stop_requested() {
            return Err(OpenError::Cancelled);
        }
        let event = Arc::new(WaitEvent::new()?);
        let mut params = Box::new(AUDIOCLIENT_ACTIVATION_PARAMS::default());
        params.ActivationType = AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK;
        params.Anonymous.ProcessLoopbackParams = AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
            TargetProcessId: pid,
            ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
        };
        let mut prop = Box::new(PROPVARIANT::default());
        {
            let raw = (&raw mut *prop)
                .cast::<windows::Win32::System::Com::StructuredStorage::PROPVARIANT_0_0>();
            // SAFETY: `raw` points to the boxed PROPVARIANT; its VT_BLOB points at boxed
            // `params`, which lives heap-stable inside `ActivationBoxes`.
            unsafe {
                (*raw).vt = VT_BLOB;
                (*raw).Anonymous.blob = BLOB {
                    cbSize: u32::try_from(size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>())
                        .unwrap_or(u32::MAX),
                    pBlobData: (&raw mut *params).cast::<u8>(),
                };
            }
        }
        // Heap-stable pointers survive moving the boxes into the handler.
        let prop_ptr = (&raw const *prop).cast::<PROPVARIANT>();
        let boxes = ActivationBoxes {
            prop,
            _params: params,
        };
        let done = ActivationDone {
            event: Arc::clone(&event),
            _boxes: Mutex::new(Some(boxes)),
        };
        let handler: IActivateAudioInterfaceCompletionHandler = done.into();
        if shared.pc.stop_requested() {
            return Err(OpenError::Cancelled);
        }
        // SAFETY: the activation parameters are a VT_BLOB pointing at the boxed params owned by
        // the handler; `handler` is a live agile completion handler; the virtual device path is
        // static. The pointer stays valid until the handler is released.
        let operation = unsafe {
            ActivateAudioInterfaceAsync(
                VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
                &IAudioClient::IID,
                Some(prop_ptr),
                &handler,
            )
        }?;
        // Wait in short slices so stop is honoured during activation.
        match wait_activation(&event, shared, ACTIVATION_TIMEOUT) {
            ActivationWait::Cancelled => return Err(OpenError::Cancelled),
            ActivationWait::TimedOut => {
                // Handler drop empties and frees the boxes when COM releases the handler; Windows
                // may still hold a reference until it finishes, so no use-after-free and no raw
                // leak.
                return Err(OpenError::Windows(timeout_error()));
            }
            ActivationWait::Activated => {}
        }
        let mut result = HRESULT(0);
        let mut unknown: Option<windows_core::IUnknown> = None;
        // SAFETY: the operation completed (the callback fired); the out-pointers are locals.
        unsafe { operation.GetActivateResult(&raw mut result, &mut unknown)? };
        result.ok()?;
        if shared.pc.stop_requested() {
            return Err(OpenError::Cancelled);
        }
        let client: IAudioClient = unknown.ok_or_else(timeout_error)?.cast()?;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM,
            nChannels: 2,
            nSamplesPerSec: crate::pc_mix::PC_SOURCE_RATE,
            nAvgBytesPerSec: crate::pc_mix::PC_SOURCE_RATE * 4,
            nBlockAlign: 4,
            wBitsPerSample: 16,
            cbSize: 0,
        };
        // SAFETY: the fresh client is not initialised; the PCM16 stereo 48 kHz format is one the
        // process-loopback sample documents, converted by the engine (`AUTOCONVERTPCM`).
        unsafe {
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK
                    | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                0,
                0,
                &format,
                None,
            )?;
            if shared.pc.stop_requested() {
                return Err(OpenError::Cancelled);
            }
            client.SetEventHandle(event.raw())?;
        }
        // SAFETY: the client is initialised.
        let capture = unsafe { client.GetService::<IAudioCaptureClient>()? };
        if shared.pc.stop_requested() {
            return Err(OpenError::Cancelled);
        }
        // SAFETY: as above.
        unsafe { client.Start()? };
        Ok(Self {
            capture,
            client,
            event,
            fallback_next: 0,
            seen_stamp: false,
        })
    }

    /// Read every waiting packet into `packets` as stereo 48 kHz frames on the common QPC
    /// timeline. All-or-nothing: on error the caller discards `packets` for this stream.
    #[allow(unsafe_code)]
    fn collect(
        &mut self,
        now_frame: i64,
        shared: &StreamShared,
        packets: &mut Vec<PcPacket>,
    ) -> windows_core::Result<()> {
        loop {
            if shared.pc.stop_requested() {
                return Ok(());
            }
            // SAFETY: the capture client is alive.
            if unsafe { self.capture.GetNextPacketSize()? } == 0 {
                return Ok(());
            }
            let mut data: *mut u8 = std::ptr::null_mut();
            let mut frames = 0_u32;
            let mut flags = 0_u32;
            let mut qpc = 0_u64;
            // SAFETY: the out-pointers are locals; the buffer lives until ReleaseBuffer.
            unsafe {
                self.capture.GetBuffer(
                    &raw mut data,
                    &raw mut frames,
                    &raw mut flags,
                    None,
                    Some(&raw mut qpc),
                )?;
            }
            if frames == 0 {
                // SAFETY: GetBuffer returned no frames; ReleaseBuffer(0) releases that empty
                // packet before the loop returns.
                unsafe { self.capture.ReleaseBuffer(0)? };
                return Ok(());
            }
            let frame_count = frames as usize;
            let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
            let mut samples = Vec::with_capacity(frame_count);
            if silent {
                samples.resize(frame_count, (0.0_f32, 0.0_f32));
            } else {
                // SAFETY: WASAPI hands `frames` stereo 16-bit frames at `data`, valid until the
                // release below.
                let bytes =
                    unsafe { std::slice::from_raw_parts(data, frame_count * size_of::<i16>() * 2) };
                for chunk in bytes.as_chunks::<4>().0 {
                    let left = f32::from(i16::from_le_bytes([chunk[0], chunk[1]])) / 32768.0;
                    let right = f32::from(i16::from_le_bytes([chunk[2], chunk[3]])) / 32768.0;
                    samples.push((left, right));
                }
            }
            // SAFETY: releases exactly the packet taken above.
            unsafe { self.capture.ReleaseBuffer(frames)? };
            let stamp_bad = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0 || qpc == 0;
            let start_frame = if !stamp_bad {
                self.seen_stamp = true;
                pc_mix::qpc_to_frames(qpc)
            } else if self.seen_stamp {
                self.fallback_next
            } else {
                now_frame.saturating_sub(frame_count as i64)
            };
            self.fallback_next = start_frame.saturating_add(samples.len() as i64);
            packets.push(PcPacket {
                start_frame,
                samples,
                discontinuity: flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0,
            });
        }
    }
}

impl Drop for ProcessCapture {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        // SAFETY: the client is initialised and alive; a stopped client answers `S_FALSE`.
        let _ = unsafe { self.client.Stop() };
    }
}

// ---------------------------------------------------------------------------------------------
// Process loopback support and small helpers
// ---------------------------------------------------------------------------------------------

#[repr(C)]
struct OsVersionInfoW {
    size: u32,
    major: u32,
    minor: u32,
    build: u32,
    platform: u32,
    service_pack: [u16; 128],
}

#[allow(unsafe_code)]
#[link(name = "ntdll")]
unsafe extern "system" {
    fn RtlGetVersion(info: *mut OsVersionInfoW) -> i32;
}

fn build_supports_process_loopback(build: u32) -> bool {
    build >= PROCESS_LOOPBACK_BUILD
}

/// Whether Windows supports per-process loopback capture: Windows 10 build 20348 / Windows 11.
#[allow(unsafe_code)]
fn process_loopback_supported() -> bool {
    let mut info = OsVersionInfoW {
        size: size_of::<OsVersionInfoW>() as u32,
        major: 0,
        minor: 0,
        build: 0,
        platform: 0,
        service_pack: [0; 128],
    };
    // SAFETY: `info` is a local with its size set, as RtlGetVersion requires.
    let status = unsafe { RtlGetVersion(&raw mut info) };
    status == 0 && build_supports_process_loopback(info.build)
}

/// The current performance counter time on the 48 kHz common frame timeline (0 when unavailable).
#[allow(unsafe_code)]
fn qpc_now_frames() -> i64 {
    let mut count = 0_i64;
    let mut frequency = 0_i64;
    // SAFETY: both out-pointers are locals.
    let ok = unsafe {
        QueryPerformanceCounter(&raw mut count).is_ok()
            && QueryPerformanceFrequency(&raw mut frequency).is_ok()
    };
    if !ok || frequency <= 0 {
        return 0;
    }
    let qpc = (i128::from(count) * 10_000_000 / i128::from(frequency)).max(0) as u64;
    pc_mix::qpc_to_frames(qpc)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serializes tests that use the process-wide capture lease and pending reaper.
    static CAPTURE_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn process_loopback_build_is_checked() {
        assert_eq!(PROCESS_LOOPBACK_BUILD, 20_348);
        assert!(!build_supports_process_loopback(20_347));
        assert!(build_supports_process_loopback(20_348));
        assert!(build_supports_process_loopback(22_631));
        // This machine may be Windows 11 or Windows 10; either answer is valid, no panic.
        let _ = process_loopback_supported();
    }

    #[test]
    fn capture_slot_allows_one_thread_at_a_time_and_reaps_finished_handles() {
        let _guard = CAPTURE_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Local seam: the atomic reservation primitive.
        let busy = AtomicBool::new(false);
        assert!(reserve_capture(&busy));
        assert!(!reserve_capture(&busy), "second capture refused while held");
        busy.store(false, Ordering::Release);
        assert!(reserve_capture(&busy), "released slot can be taken again");
        busy.store(false, Ordering::Release);

        // Global lease: one PC-sound capture thread at a time, released on drop.
        reap_pending();
        let first = CaptureLease::try_acquire().expect("global capture slot free");
        assert!(
            CaptureLease::try_acquire().is_none(),
            "second global capture refused while held"
        );
        drop(first);
        let second = CaptureLease::try_acquire().expect("global slot free after drop");
        drop(second);

        // Reaper joins and removes finished handles pushed after a stop timeout.
        let (done_tx, done_rx) = crossbeam_channel::bounded::<()>(0);
        let handle = std::thread::spawn(move || {
            let _ = done_tx.send(());
        });
        let _ = done_rx.recv();
        while !handle.is_finished() {
            std::thread::yield_now();
        }
        PENDING.lock().expect("pending lock").push(handle);
        reap_pending();
        assert!(
            PENDING.lock().expect("pending lock").is_empty(),
            "finished handle joined and removed"
        );
    }

    #[test]
    fn busy_capture_lease_refuses_spawn_until_released() {
        let _guard = CAPTURE_TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let lease = CaptureLease::try_acquire().expect("free capture lease for the test");
        let shared = Arc::new(StreamShared::new(false, 1.0));
        let ring = Arc::new(PcRing::new());
        let plan = PcMixPlan {
            tap: "tap".to_owned(),
        };
        // The old capture thread still holds the slot: no new capture thread is started.
        assert!(
            spawn(plan.clone(), Arc::clone(&shared), Arc::clone(&ring)).is_none(),
            "busy lease refuses a second capture"
        );
        drop(lease);
        // Once the lease is free, the same reservation can be taken (the stream Pump retries
        // spawn on its own schedule; starting a real thread here would touch audio devices).
        let again = CaptureLease::try_acquire().expect("lease free again");
        drop(again);
    }

    #[test]
    fn collect_failure_then_new_root_republishes_mixing_state() {
        let shared = Arc::new(StreamShared::new(false, 1.0));
        let mut local = publish_state(&shared, PcState::MixingProcess);
        assert_eq!(local, PcState::MixingProcess);
        assert_eq!(shared.pc.state(), PcState::MixingProcess);
        // An old stream fails inside collect: shared becomes Unavailable before streams drop.
        shared.pc.set_state(PcState::Unavailable);
        local = publish_state(&shared, PcState::Unavailable);
        assert_eq!(local, PcState::Unavailable);
        // A new root opens successfully while the local record was stale: comparing against
        // the actual published state must republish MixingProcess.
        let next_state = PcState::MixingProcess;
        assert_eq!(shared.pc.state(), PcState::Unavailable);
        local = publish_state(&shared, next_state);
        assert_eq!(local, PcState::MixingProcess);
        assert_eq!(
            shared.pc.state(),
            PcState::MixingProcess,
            "state is republished after collect failed then a new root opened"
        );
        // Stop still suppresses publication.
        shared.pc.request_stop();
        let after_stop = publish_state(&shared, PcState::Idle);
        assert_eq!(after_stop, PcState::Idle);
        assert_eq!(shared.pc.state(), PcState::MixingProcess);
    }

    #[test]
    fn state_detail_keys_are_stable() {
        assert_eq!(PcState::MixingProcess.detail(), "");
        assert_eq!(PcState::Idle.detail(), "idle");
        assert_eq!(PcState::OldWindows.detail(), "old_windows");
        assert_eq!(PcState::CaptureUnknown.detail(), "capture_unknown");
        assert_eq!(PcState::ProcessUnknown.detail(), "process_unknown");
        assert_eq!(PcState::RenderUnknown.detail(), "render_unknown");
        assert_eq!(PcState::NoOutput.detail(), "no_output");
        assert_eq!(PcState::Unavailable.detail(), "unavailable");
        assert_eq!(PcState::Starting.detail(), "starting");
    }

    #[test]
    fn describe_covers_idle_and_old_windows() {
        assert!(describe(PcState::Idle, "tap").contains("no program is recording"));
        assert!(describe(PcState::OldWindows, "tap").contains("cannot exclude"));
    }

    #[test]
    #[allow(unsafe_code)]
    fn activation_boxes_drop_empties_the_variant_before_freeing_the_blob() {
        // A VT_BLOB pointing at a Rust Box would crash PropVariantClear if Drop did not empty
        // the variant first; this exercises that path without COM.
        let mut params = Box::new(AUDIOCLIENT_ACTIVATION_PARAMS::default());
        let mut prop = Box::new(PROPVARIANT::default());
        {
            let raw = (&raw mut *prop)
                .cast::<windows::Win32::System::Com::StructuredStorage::PROPVARIANT_0_0>();
            unsafe {
                (*raw).vt = VT_BLOB;
                (*raw).Anonymous.blob = BLOB {
                    cbSize: u32::try_from(size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>())
                        .unwrap_or(u32::MAX),
                    pBlobData: (&raw mut *params).cast::<u8>(),
                };
            }
        }
        let boxes = ActivationBoxes {
            prop,
            _params: params,
        };
        drop(boxes);

        // `empty_prop` alone works on any variant.
        let mut prop = PROPVARIANT::default();
        {
            let raw = (&raw mut prop)
                .cast::<windows::Win32::System::Com::StructuredStorage::PROPVARIANT_0_0>();
            unsafe {
                (*raw).vt = VT_BLOB;
            }
        }
        empty_prop(&mut prop);
        drop(prop);
    }

    #[test]
    fn activation_wait_cancels_on_stop_and_wins_over_completion() {
        let shared = Arc::new(StreamShared::new(false, 1.0));
        let event = WaitEvent::new().expect("event");
        // Not signalled, zero timeout: times out (no busy spin in test).
        assert_eq!(
            wait_activation(&event, &shared, Duration::ZERO),
            ActivationWait::TimedOut
        );
        // Stop requested before activation completes: cancelled, even if the event is set.
        shared.pc.request_stop();
        event.set();
        assert_eq!(
            wait_activation(&event, &shared, Duration::from_secs(1)),
            ActivationWait::Cancelled
        );
        // A fresh shared scope: event already signalled -> activated.
        let shared = Arc::new(StreamShared::new(false, 1.0));
        event.set();
        assert_eq!(
            wait_activation(&event, &shared, Duration::from_millis(20)),
            ActivationWait::Activated
        );
    }

    #[test]
    fn a_session_notification_during_an_activation_is_not_lost() {
        let shared = Arc::new(StreamShared::new(false, 1.0));
        let wake = shared.pc.wake_event().expect("wake event");
        let event = WaitEvent::new().expect("event");
        wake.set();
        assert_eq!(
            wait_activation(&event, &shared, Duration::from_millis(20)),
            ActivationWait::TimedOut
        );
        assert_eq!(
            com::wait_any_of(&[wake.as_ref()], Duration::ZERO),
            WaitAny::Event(0),
            "the notification still wakes the thread"
        );
        // Given back once, and none made up.
        assert_eq!(
            wait_activation(&event, &shared, Duration::from_millis(20)),
            ActivationWait::TimedOut
        );
        assert_eq!(
            com::wait_any_of(&[wake.as_ref()], Duration::ZERO),
            WaitAny::TimedOut
        );
    }

    #[test]
    fn shared_stop_is_cooperative_and_blocks_later_state_publication() {
        let shared = Arc::new(StreamShared::new(false, 1.0));
        let wake = shared.pc.wake_event().expect("wake event");
        assert!(!shared.pc.stop_requested());
        shared.pc.set_state(PcState::MixingProcess);
        assert_eq!(shared.pc.state(), PcState::MixingProcess);
        shared.pc.request_stop();
        assert!(shared.pc.stop_requested());
        assert_eq!(
            com::wait_any_of(&[wake.as_ref()], Duration::ZERO),
            WaitAny::Event(0)
        );
        shared.pc.set_state(PcState::Unavailable);
        assert_eq!(shared.pc.state(), PcState::MixingProcess);
    }
}
