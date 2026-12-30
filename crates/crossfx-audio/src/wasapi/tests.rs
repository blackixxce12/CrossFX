//! The engine's rules against a system the tests describe: endpoints written out by hand, defaults
//! kept in memory, streams that hold the lane's DSP and play nothing. Nothing here touches the
//! machine's audio — no default is written, no stream opened.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crossbeam_channel::Receiver;

use super::endpoints::tests::{
    IN, OUT, bluetooth_headphones, cable, cable_16ch, cable_a, endpoint, fxsound, microphone,
    speakers,
};
use super::format::StreamFormat;
use super::ring::Targets;
use super::*;
use crate::lane_dsp::tests::lanes_with_everything_for_tests;
use crossfx_core::audio_mode::{Entry, Reason, Resolution, Unavailable};

/// Everything the engine asked of the fake system, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Did {
    SetDefault(DeviceDirection, String, Role),
    Started(DeviceDirection, String, String),
    Stopped(DeviceDirection, Duration),
    /// A stream refused: another application holds one of its endpoints in exclusive mode.
    Refused(DeviceDirection, String, String),
    /// The record of the defaults CrossFX holds, as kept: the output lane's, the input lane's.
    Recorded(Option<String>, Option<String>),
}

/// A running stream's switch for ending it as though by itself, and the outcome it then reports.
type EndSwitch = (Arc<AtomicBool>, Arc<std::sync::Mutex<Outcome>>);

/// The account the engine runs as in these tests, and another account of the same PC.
const OWNER_SID: &str = "S-1-5-21-1111111111-2222222222-3333333333-500";
const OTHER_SID: &str = "S-1-5-21-1111111111-2222222222-3333333333-1001";

// The FxSound driver's first defaults and the coexistence rules (the driver design §4.5, §4.7).
mod browsers;
mod cable_names;
mod coexistence;

// The low real device, and "Level".
mod levelling;

// 18.3's level rule: the FxSound endpoint after the original (the driver design §4.13).
mod fxsound_level;

// The crash guard's one repair of the defaults a killed run left (the driver design §4.8).
mod crash_guard;

// T-U14 and T-U15 in every lane mode: the original FxSound running.
mod original_runs;

// A device that vanishes, at sleep or with its monitor, and comes back; the first start's guess.
mod returns;

// The Windows 11 APO mode (rev 4): engagement, lease renewal, heartbeat, watchdog, handover and
// the real target endpoint.
mod apo_beside_lane;
mod apo_mode;

// The Windows 11 capture APO ("CrossFX microphone"): path selection, blob writer, heartbeat,
// calibration hold, watchdog/path U and status.
mod capture_mode;

/// A real device that is muted or at 0 %, and the devices' effects.
mod silent;

/// Presets by application on Windows (item 3.6, design S): chooser engine side.
mod app_presets;

/// The system the tests describe.
struct Fake {
    endpoints: Vec<Endpoint>,
    /// The endpoints cannot be read: the audio service is gone.
    service_gone: bool,
    defaults: PerDirection<Defaults>,
    original: Option<String>,
    refuse_streams: bool,
    /// The endpoint no stream plays to: refused as with `refuse_streams`.
    refuses: Option<String>,
    /// How long ago the user touched the keyboard or the mouse.
    idle: Option<Duration>,
    /// What a stream refused for that is refused with.
    refused_with: AudioError,
    gain: Option<f32>,
    /// CrossFX's record of the defaults it holds (`record`), as the last run left it.
    record: PerDirection<Option<String>>,
    /// The record's word on the defaults the user put on a cable themselves.
    users_cables: PerDirection<Defaults>,
    log: Arc<std::sync::Mutex<Vec<Did>>>,
    /// The running streams' "ended by themselves" switches, by lane.
    ended: PerDirection<Option<EndSwitch>>,
    /// Set, the next stream asked to stop sticks in WASAPI: its thread keeps the lane's DSP until
    /// the sender of this is dropped.
    stuck: Arc<std::sync::Mutex<Option<Receiver<()>>>>,
    /// How often the original FxSound was looked for.
    scans: usize,
    /// No endpoint's sessions can be watched.
    sessions_refused: bool,
    /// The endpoints whose sessions are watched.
    watched: Vec<String>,
    /// The recording endpoints another process records from.
    recorders: Vec<String>,
    /// Who records cannot be told.
    recorders_unknown: bool,
    /// The recording endpoint whose recorders are watched: none when `sessions_refused`.
    recorders_watched: Option<String>,
    /// How often a watch of recorders was made.
    recorder_watches: usize,
    /// How often who records was asked.
    recorders_asked: usize,
    /// The processes that record, as the recorders are asked ([`Recording::pids`]).
    recorder_pids: Vec<u32>,
    /// Per playback endpoint, the processes that play to it ([`System::playing`]).
    playing: HashMap<String, Vec<u32>>,
    /// How often who plays was asked.
    playing_asked: usize,
    /// The peak of a process's session, 0.5 where none is given ([`System::session_peaks`]).
    peaks: HashMap<u32, f32>,
    /// How often they were asked.
    peaks_asked: usize,
    /// What a probe of a far device answers ([`System::probe_far_end`]): `None` for success.
    far_refused: Option<FarRefused>,
    /// The far devices probed, in order.
    probed: Vec<String>,
    /// What a stream started with an echo canceller finds of it.
    far_state: stream::EchoState,
    /// How a microphone stream opened says it captures (`Opened::raw`).
    mic_raw: Option<bool>,
    /// The endpoints another application holds in exclusive mode: a stream on one is refused
    /// as `stream::open` refuses it.
    exclusive: Vec<String>,
    /// What a scan of the driver's devnodes and the install finds ([`System::driver_scan`]).
    scan: driver::Scan,
    /// This session is the console session ([`System::console_session`]).
    console: bool,
    /// Session changes are not heard ([`System::console_watched`] false).
    console_unwatched: bool,
    /// What taking a hand-over mutex finds ([`System::lane_lock`]).
    lock: FakeLock,
    /// The hand-over mutexes taken and let go of, in order.
    locks: Arc<std::sync::Mutex<Vec<LockDid>>>,
    /// The account the engine runs as.
    user_sid: Option<String>,
    /// The `RecordId` the done-mark names.
    done: Option<String>,
    /// The processes' executable names ([`System::process_name`]): the processes that run
    /// ([`System::running`]).
    names: HashMap<u32, String>,
    /// The session each process of `names` runs in ([`System::running`]): one not named here runs
    /// in this session's (`Some(1)`); `None` is a session that cannot be read.
    sessions: HashMap<u32, Option<u32>>,
    /// The process list cannot be read ([`System::running`] `None`).
    processes_unknown: bool,
    /// What input endpoints advertise for RAW capture ([`System::endpoint_raw_support`]);
    /// missing means unknown (`None`).
    raw_support: HashMap<String, Option<bool>>,
    /// The endpoints' master volume scalars ([`System::endpoint_scalar`]): none read by default.
    scalars: HashMap<String, f32>,
    /// The volume writes the engine made, in order.
    scalar_writes: Vec<(String, f32)>,
    /// The levels file ([`System::fxsound_levels`]), and how often it was kept.
    levels: level::Levels,
    levels_kept: usize,
    /// When Windows last used an endpoint as a default ([`System::last_default`]).
    last_defaults: HashMap<String, u64>,
    /// The outputs' mutes and sliders as Windows shows them, for the watched volumes; a device
    /// without an entry has no volume control.
    shown: Arc<std::sync::Mutex<HashMap<String, Levels>>>,
    /// The volumes in full, for the tests of "Level": a device in it has them from here.
    mixer: Arc<std::sync::Mutex<levelling::Mixer>>,
    /// The real devices whose volume is watched now ([`System::watch_real_volume`]).
    real_watched: Arc<std::sync::Mutex<Vec<String>>>,
    /// The microphones whose level is ([`System::watch_microphone_volume`]).
    microphone_watched: Arc<std::sync::Mutex<Vec<String>>>,
    /// The reads of the devices' effects started, in order.
    effects_wanted: Vec<Vec<enhancers::Wanted>>,
    /// What the next look at the read that is out finds.
    effects_answer: Waited<EffectFacts>,
    /// The endpoints the engine played silence into, for the calibration's test sound.
    silences: Vec<String>,
    /// When each of them ends by itself, on `filetime`'s clock.
    silence_ends: Vec<u64>,
    /// The canned APO facts probe.
    apo_probe: apo::ApoProbe,
    /// Blob writes the engine made, in order: the endpoint and the decoded blob.
    apo_writes: Vec<(String, crossfx_core::apo::ApoControlBlob)>,
    /// Heartbeats the CAPX `Volatile` store answers per endpoint.
    apo_heartbeats: HashMap<String, crossfx_core::apo::ApoHeartbeat>,
    /// Meters the CAPX `Volatile` store answers per endpoint.
    apo_meters: HashMap<String, crossfx_core::apo::ApoMeters>,
    /// The effect's word on a test sound, per endpoint.
    apo_probes: HashMap<String, crossfx_core::apo::ApoProbeStatus>,
    /// The shared format of an endpoint, where a test says one.
    shared_formats: HashMap<String, (u32, u32, u32)>,
    /// Path U removals asked of the fake.
    apo_removed_clsid: Vec<String>,
    /// Whether path U removals succeed; false simulates a failed removal (the listing stays).
    apo_remove_succeeds: bool,
    /// When set, every APO blob write fails with this message.
    apo_write_error: Option<String>,
    /// How often an APO blob write was attempted (successful or failed).
    apo_write_attempts: usize,
    /// The canned capture APO facts probe.
    capture_probe: capture_apo::CaptureProbe,
    /// The shared-mode Initialize-only capture probe answers (§4.4).
    capture_shared_probe: capture_apo::SharedCaptureProbe,
    /// How often the shared capture probe was asked.
    capture_shared_probes_asked: u32,
    /// The shared-mode Initialize-only probe answers for playback endpoints, and how often it was
    /// asked.
    render_shared_probe: capture_apo::SharedCaptureProbe,
    render_shared_probes_asked: u32,
    /// The audio service's process.
    service_pid: Option<u32>,
    /// Capture blob writes the engine made, in order: the endpoint and the decoded blob.
    capture_writes: Vec<(String, crossfx_core::apo::ApoCaptureBlob)>,
    /// Capture heartbeats the capture CAPX `Volatile` store answers per endpoint.
    capture_heartbeats: HashMap<String, crossfx_core::apo::ApoCaptureHeartbeat>,
    capture_raw_heartbeats: HashMap<String, crossfx_core::apo::ApoCaptureHeartbeat>,
    /// The live meters of the ordinary capture object, and of the RAW one.
    capture_meters: Option<crossfx_core::apo::ApoCaptureMeters>,
    capture_raw_meters: Option<crossfx_core::apo::ApoCaptureMeters>,
    /// How often either was read.
    capture_meters_reads: u32,
    /// The microphones opened for the live meters, in order, and where each stands.
    capture_listened: Vec<String>,
    capture_listening: Arc<std::sync::Mutex<super::capture_meters::Listening>>,
    /// How many of them are open now.
    capture_listeners: Arc<AtomicU64>,
    /// Capture path U removals asked of the fake.
    capture_removed_clsid: Vec<String>,
    /// Whether capture path U removals succeed.
    capture_remove_succeeds: bool,
    /// When set, every capture blob write fails with this message.
    capture_write_error: Option<String>,
    /// How often a capture blob write was attempted (successful or failed).
    capture_write_attempts: usize,
    /// The output calibration's capture workers asked for: the microphone, and whether the last
    /// capture blob written before was an engaged one.
    measure_workers: Vec<(String, Option<bool>)>,
    /// How often the session list was read.
    sessions_asked: usize,
    /// The fake wall clock as a UTC FILETIME.
    filetime: u64,
    /// Process image paths ([`System::process_path`]) when different from `names`.
    paths: HashMap<u32, String>,
    /// The sessions of the virtual playback endpoint, by endpoint ID ([`System::playback_sessions`]).
    app_sessions: HashMap<String, Vec<super::SessionSound>>,
    /// The session listing fails ([`System::playback_sessions`] `None`).
    playback_fails: bool,
    /// How often the session list was read, and how often with meters.
    playback_asked: usize,
    playback_meters_asked: usize,
    /// The playback endpoint whose sessions are watched for who plays ([`System::watch_app_sessions`]).
    watched_apps: Option<String>,
    /// The window in front ([`System::front`]).
    front_pid: Option<u32>,
    /// Paths asked of the fake names worker, and the answers it will give when polled.
    name_requests: Arc<std::sync::Mutex<Vec<String>>>,
    name_answers: Arc<std::sync::Mutex<HashMap<String, Option<String>>>>,
    /// What was asked of the cable's names, and the names it is given for it.
    cable_asked: Vec<(
        crossfx_core::cable_names::Lanes,
        crossfx_core::cable_names::Wish,
    )>,
    cable_named: crossfx_core::cable_names::CableNames,
}

/// The fake names worker: records requests; answers are put in by the test.
struct FakeNameReader {
    requests: Arc<std::sync::Mutex<Vec<String>>>,
    answers: Arc<std::sync::Mutex<HashMap<String, Option<String>>>>,
    pending: std::collections::HashSet<String>,
}

impl super::app_names::NameReader for FakeNameReader {
    fn request(&mut self, path: &str) {
        if let Ok(mut requests) = self.requests.lock() {
            requests.push(path.to_owned());
        }
        self.pending.insert(path.to_owned());
    }

    fn poll(&mut self) -> Vec<(String, Option<String>)> {
        let mut out = Vec::new();
        let paths: Vec<String> = self.pending.iter().cloned().collect();
        if let Ok(mut answers) = self.answers.lock() {
            for path in paths {
                if let Some((_, answer)) = answers.remove_entry(&path) {
                    self.pending.remove(&path);
                    out.push((path, answer));
                }
            }
        }
        out
    }
}

/// What a fake hand-over mutex does when taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FakeLock {
    Free,
    /// Another session's lane, or a squatter, holds it.
    Busy,
    /// Its DACL denies this user.
    Denied,
}

/// A hand-over mutex taken, or let go of, for an endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LockDid {
    Taken(String),
    Released(String),
}

/// A microphone held open for the live meters.
struct FakeListener {
    at: Arc<std::sync::Mutex<super::capture_meters::Listening>>,
    open: Arc<AtomicU64>,
}

impl super::capture_meters::CaptureListener for FakeListener {
    fn listening(&self) -> super::capture_meters::Listening {
        *self.at.lock().unwrap()
    }
}

impl Drop for FakeListener {
    fn drop(&mut self) {
        self.open.fetch_sub(1, Ordering::Relaxed);
    }
}

/// A fake hand-over mutex: says when it is let go of.
struct FakeMutex {
    endpoint: String,
    log: Arc<std::sync::Mutex<Vec<LockDid>>>,
}

impl coexist::LaneLock for FakeMutex {}

impl Drop for FakeMutex {
    fn drop(&mut self) {
        if let Ok(mut log) = self.log.lock() {
            log.push(LockDid::Released(self.endpoint.clone()));
        }
    }
}

impl Fake {
    /// A watch of `id`'s mute and slider, entered in `watched`, where the fake shows any.
    fn live_volume(
        &self,
        id: &str,
        watched: &Arc<std::sync::Mutex<Vec<String>>>,
    ) -> Option<Box<dyn VolumeWatch>> {
        if !self.mixer.lock().ok()?.devices.contains_key(id) {
            self.shown.lock().ok()?.get(id)?;
        }
        watched.lock().ok()?.push(id.to_owned());
        Some(Box::new(LiveVolume {
            id: id.to_owned(),
            shown: Arc::clone(&self.shown),
            mixer: Arc::clone(&self.mixer),
            watched: Arc::clone(watched),
        }))
    }

    fn did(&self, what: Did) {
        if let Ok(mut log) = self.log.lock() {
            log.push(what);
        }
    }
}

struct FakeStream {
    plan: StreamPlan,
    dsp: Option<LaneDsp>,
    shared: Arc<StreamShared>,
    opened: Opened,
    ended: Arc<AtomicBool>,
    outcome: Arc<std::sync::Mutex<Outcome>>,
    log: Arc<std::sync::Mutex<Vec<Did>>>,
    stuck: Arc<std::sync::Mutex<Option<Receiver<()>>>>,
}

impl LaneStream for FakeStream {
    fn plan(&self) -> &StreamPlan {
        &self.plan
    }

    fn opened(&self) -> Opened {
        self.opened
    }

    fn shared(&self) -> &StreamShared {
        &self.shared
    }

    fn has_ended(&self) -> bool {
        self.ended.load(Ordering::Relaxed)
    }

    fn stop(mut self: Box<Self>, tail: Duration) -> Ended {
        if let Ok(mut log) = self.log.lock() {
            log.push(Did::Stopped(self.plan.direction, tail));
        }
        let stuck = self.stuck.lock().ok().and_then(|mut stuck| stuck.take());
        if let Some(release) = stuck {
            let dsp = self.dsp.take();
            let thread = std::thread::spawn(move || {
                let _ = release.recv();
                Ended::with(dsp, Outcome::Stopped)
            });
            let mut ended = Ended::with(None, Outcome::Failed(AudioError::DeviceUnavailable));
            ended.left_behind = Some(stream::LeftBehind::for_tests(thread));
            return ended;
        }
        // What the stream counted goes with it, as a real one's does (`stream::Stream::finish`).
        let mut ended = Ended::with(self.dsp.take(), Outcome::Stopped);
        ended.totals = stream::Totals::of(&self.shared);
        ended
    }

    fn collect(mut self: Box<Self>) -> Ended {
        let outcome = self
            .outcome
            .lock()
            .map(|outcome| outcome.clone())
            .unwrap_or(Outcome::Stopped);
        let mut ended = Ended::with(self.dsp.take(), outcome);
        ended.totals = stream::Totals::of(&self.shared);
        ended
    }
}

struct Volume(f32);

impl VolumeWatch for Volume {
    fn gain(&self) -> Option<f32> {
        Some(self.0)
    }

    fn levels(&self) -> Option<Levels> {
        None
    }

    fn room(&self) -> Option<f32> {
        None
    }

    fn own(&self) -> bool {
        false
    }
}

/// A watched volume whose mute and slider are the fake's, as they stand when asked.
struct LiveVolume {
    id: String,
    shown: Arc<std::sync::Mutex<HashMap<String, Levels>>>,
    mixer: Arc<std::sync::Mutex<levelling::Mixer>>,
    watched: Arc<std::sync::Mutex<Vec<String>>>,
}

impl VolumeWatch for LiveVolume {
    fn gain(&self) -> Option<f32> {
        let mixer = self.mixer.lock().ok()?;
        (!mixer.unreadable).then(|| mixer.devices.get(&self.id).map_or(1.0, levelling::gain))
    }

    fn levels(&self) -> Option<Levels> {
        if let Some(level) = self.mixer.lock().ok()?.devices.get(&self.id) {
            return Levels::new(level.muted, level.scalar);
        }
        self.shown.lock().ok()?.get(&self.id).copied()
    }

    /// 20 dB for a device the mixer does not have.
    fn room(&self) -> Option<f32> {
        let mixer = self.mixer.lock().ok()?;
        Some(mixer.devices.get(&self.id).map_or(20.0, |level| {
            super::levelling::full(level.highest) - level.master
        }))
    }

    fn own(&self) -> bool {
        self.mixer
            .lock()
            .is_ok_and(|mixer| mixer.devices.get(&self.id).is_some_and(|level| level.own))
    }
}

impl Drop for LiveVolume {
    fn drop(&mut self) {
        if let Ok(mut watched) = self.watched.lock() {
            watched.retain(|id| *id != self.id);
        }
    }
}

impl System for Fake {
    fn name_cable(
        &mut self,
        lanes: &crossfx_core::cable_names::Lanes,
        wish: crossfx_core::cable_names::Wish,
    ) -> crossfx_core::cable_names::CableNames {
        self.cable_asked.push((lanes.clone(), wish));
        for side in &self.cable_named.sides {
            for endpoint in &mut self.endpoints {
                if endpoint.id == side.id {
                    endpoint.description.clone_from(&side.name);
                    endpoint.friendly_name.clone_from(&side.now);
                }
            }
        }
        self.cable_named.clone()
    }

    fn endpoint_raw_support(&mut self, id: &str) -> Option<bool> {
        self.raw_support.get(id).copied().flatten()
    }

    fn start_measure_worker(&mut self, id: &str) -> crate::measure_session::Worker {
        let engaged = self.capture_writes.last().map(|(_, blob)| blob.engaged);
        self.measure_workers.push((id.to_owned(), engaged));
        let (open, opened) = std::sync::mpsc::channel();
        let worker = crate::measure_session::Worker::spawn(move |stop, ring, ready| {
            // A second of silence, heard at once.
            ring.configure(48_000.0);
            for _ in 0..48_000 {
                ring.push(0.0);
            }
            let _ = ready.send(Ok(()));
            let _ = open.send(());
            while !stop.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        let _ = opened.recv();
        worker
    }

    fn endpoints(&mut self) -> Result<Vec<Endpoint>, AudioError> {
        if self.service_gone {
            return Err(AudioError::WindowsAudioUnavailable(
                "the RPC server is unavailable".to_owned(),
            ));
        }
        Ok(self.endpoints.clone())
    }

    fn defaults(&mut self, direction: DeviceDirection) -> Defaults {
        self.defaults.get(direction).clone()
    }

    fn driver_scan(&mut self, _: &[Endpoint]) -> driver::Scan {
        self.scan.clone()
    }

    fn set_default(
        &mut self,
        direction: DeviceDirection,
        id: &str,
        role: Role,
    ) -> Result<(), AudioError> {
        self.defaults
            .get_mut(direction)
            .set(role, Some(id.to_owned()));
        if direction == OUT && role == Role::Multimedia {
            self.mixer.lock().expect("the mixer").default_is(id);
        }
        self.did(Did::SetDefault(direction, id.to_owned(), role));
        Ok(())
    }

    fn original_fxsound(&mut self) -> Option<String> {
        self.scans += 1;
        self.original.clone()
    }

    fn claimed(&mut self) -> PerDirection<Option<String>> {
        self.record.clone()
    }

    fn keep_claimed(&mut self, claimed: &PerDirection<Option<String>>) {
        self.record = claimed.clone();
        self.did(Did::Recorded(claimed.output.clone(), claimed.input.clone()));
    }

    fn users_cables(&mut self) -> PerDirection<Defaults> {
        self.users_cables.clone()
    }

    fn keep_users_cables(&mut self, cables: &PerDirection<Defaults>) {
        self.users_cables = cables.clone();
    }

    fn start_stream(
        &mut self,
        plan: StreamPlan,
        dsp: LaneDsp,
        system_mute: bool,
        gain: f32,
    ) -> Result<Box<dyn LaneStream>, StartFailure> {
        if self.refuse_streams || self.refuses.as_ref() == Some(&plan.render) {
            let error = self.refused_with.clone();
            return Err((
                Box::new(Ended::with(Some(dsp), Outcome::Failed(error.clone()))),
                error,
            ));
        }
        let held = [
            (stream::Side::Capture, &plan.capture),
            (stream::Side::Render, &plan.render),
        ]
        .into_iter()
        .find(|(_, id)| self.exclusive.contains(id));
        if let Some((side, _)) = held {
            self.did(Did::Refused(
                plan.direction,
                plan.capture.clone(),
                plan.render.clone(),
            ));
            let error = stream::exclusive_error(plan.direction, side);
            return Err((
                Box::new(Ended::with(Some(dsp), Outcome::Failed(error.clone()))),
                error,
            ));
        }
        self.did(Did::Started(
            plan.direction,
            plan.capture.clone(),
            plan.render.clone(),
        ));
        let ended = Arc::new(AtomicBool::new(false));
        let outcome = Arc::new(std::sync::Mutex::new(Outcome::Stopped));
        *self.ended.get_mut(plan.direction) = Some((Arc::clone(&ended), Arc::clone(&outcome)));
        let shared = Arc::new(StreamShared::new(system_mute, gain));
        if plan.direction == OUT {
            let lane = (plan.render.clone(), Arc::downgrade(&shared));
            self.mixer.lock().expect("the mixer").lane = Some(lane);
        }
        if plan.echo.is_some() {
            shared.far.set_state(self.far_state);
        }
        let format = StreamFormat {
            rate: 48_000,
            channels: 2,
            mask: 0x3,
        };
        let raw = if plan.capture_only {
            match plan.raw_override {
                Some(true) => Some(self.mic_raw == Some(true)),
                Some(false) => Some(false),
                None => self.mic_raw,
            }
        } else {
            match plan.direction {
                DeviceDirection::Input => self.mic_raw,
                DeviceDirection::Output => None,
            }
        };
        Ok(Box::new(FakeStream {
            plan,
            dsp: Some(dsp),
            shared,
            opened: Opened {
                format,
                packet: 480,
                period: 480,
                targets: Targets::new(512, 480, 480),
                raw,
            },
            ended,
            outcome,
            log: Arc::clone(&self.log),
            stuck: Arc::clone(&self.stuck),
        }))
    }

    fn watch_volume(&mut self, id: &str, _: DeviceDirection) -> Option<Box<dyn VolumeWatch>> {
        match self.gain {
            Some(gain) => Some(Box::new(Volume(gain))),
            None => self.live_volume(id, &Arc::default()),
        }
    }

    fn watch_real_volume(&mut self, id: &str) -> Option<Box<dyn VolumeWatch>> {
        let watched = Arc::clone(&self.real_watched);
        self.live_volume(id, &watched)
    }

    fn watch_microphone_volume(&mut self, id: &str) -> Option<Box<dyn VolumeWatch>> {
        let watched = Arc::clone(&self.microphone_watched);
        self.live_volume(id, &watched)
    }

    fn start_effects_read(&mut self, wanted: Vec<enhancers::Wanted>) -> bool {
        self.effects_wanted.push(wanted);
        true
    }

    fn effects_read(&mut self, _: Instant) -> Waited<EffectFacts> {
        std::mem::replace(&mut self.effects_answer, Waited::Pending)
    }

    fn play_silence(&mut self, id: &str, longest: Duration) -> Option<Box<dyn std::any::Any>> {
        self.silences.push(id.to_owned());
        let ticks = u64::try_from(longest.as_nanos() / 100).unwrap_or(u64::MAX);
        self.silence_ends.push(self.filetime.saturating_add(ticks));
        Some(Box::new(()))
    }

    fn watch_sessions(&mut self, ids: &[String]) -> Vec<String> {
        self.watched = if self.sessions_refused {
            Vec::new()
        } else {
            ids.to_vec()
        };
        self.watched.clone()
    }

    fn watch_recorders(&mut self, id: Option<&str>) {
        self.recorder_watches += 1;
        self.recorders_watched = id.filter(|_| !self.sessions_refused).map(str::to_owned);
    }

    fn recorders(&mut self, id: &str) -> Recording {
        self.recorders_asked += 1;
        if self.recorders_unknown {
            return Recording::UNKNOWN;
        }
        Recording {
            active: Some(self.recorders.iter().any(|recorded| recorded == id)),
            heard: self.recorders_watched.as_deref() == Some(id),
            pids: if self.recorders.iter().any(|recorded| recorded == id) {
                self.recorder_pids.clone()
            } else {
                Vec::new()
            },
        }
    }

    fn is_played_to(&mut self, id: &str) -> Option<bool> {
        let mixer = self.mixer.lock().expect("the mixer");
        let (untold, slow) = (mixer.untold, mixer.slow);
        drop(mixer);
        if slow > Duration::ZERO {
            std::thread::sleep(slow);
        }
        (!untold).then(|| self.playing.get(id).is_some_and(|pids| !pids.is_empty()))
    }

    fn playing(&mut self, id: &str) -> Vec<u32> {
        self.playing_asked += 1;
        self.playing.get(id).cloned().unwrap_or_default()
    }

    fn idle(&mut self) -> Option<Duration> {
        self.idle
    }

    fn sessions(&mut self, id: &str) -> Vec<(u32, bool)> {
        self.sessions_asked += 1;
        let playing = self.playing.get(id).cloned().unwrap_or_default();
        playing.into_iter().map(|pid| (pid, true)).collect()
    }

    fn session_peaks(&mut self, id: &str) -> Vec<(u32, f32)> {
        self.peaks_asked += 1;
        let playing = self.playing.get(id).cloned().unwrap_or_default();
        playing
            .into_iter()
            .map(|pid| (pid, self.peaks.get(&pid).copied().unwrap_or(0.5)))
            .collect()
    }

    fn last_default(&mut self, endpoint: &Endpoint) -> Option<u64> {
        self.last_defaults.get(&endpoint.id).copied()
    }

    fn probe_far_end(&mut self, id: &str) -> Result<(), FarRefused> {
        self.probed.push(id.to_owned());
        self.far_refused.map_or(Ok(()), Err)
    }

    fn console_session(&mut self) -> bool {
        self.console
    }

    fn console_watched(&self) -> bool {
        !self.console_unwatched
    }

    fn lane_lock(&mut self, endpoint: &str) -> coexist::LockAttempt {
        match self.lock {
            FakeLock::Free => {
                if let Ok(mut log) = self.locks.lock() {
                    log.push(LockDid::Taken(endpoint.to_owned()));
                }
                coexist::LockAttempt::Taken(Box::new(FakeMutex {
                    endpoint: endpoint.to_owned(),
                    log: Arc::clone(&self.locks),
                }))
            }
            FakeLock::Busy => coexist::LockAttempt::Busy,
            FakeLock::Denied => coexist::LockAttempt::Denied,
        }
    }

    fn user_sid(&mut self) -> Option<String> {
        self.user_sid.clone()
    }

    fn defaults_done(&mut self) -> Option<String> {
        self.done.clone()
    }

    fn mark_defaults_done(&mut self, record_id: &str) {
        self.done = Some(record_id.to_owned());
    }

    fn process_path(&mut self, pid: u32) -> Option<String> {
        self.paths
            .get(&pid)
            .or_else(|| self.names.get(&pid))
            .cloned()
    }

    fn process_name(&mut self, pid: u32) -> Option<String> {
        self.names.get(&pid).cloned().or_else(|| {
            self.paths.get(&pid).map(|path| {
                path.rsplit(['\\', '/'])
                    .next()
                    .unwrap_or_default()
                    .to_owned()
            })
        })
    }

    fn watch_app_sessions(&mut self, id: Option<&str>) {
        self.watched_apps = id.map(str::to_owned);
    }

    fn playback_sessions(&mut self, id: &str, meters: bool) -> Option<Vec<super::SessionSound>> {
        self.playback_asked += 1;
        if meters {
            self.playback_meters_asked += 1;
        }
        if self.playback_fails {
            return None;
        }
        Some(self.app_sessions.get(id).cloned().unwrap_or_default())
    }

    fn front(&mut self) -> Option<u32> {
        self.front_pid
    }

    fn name_reader(&mut self) -> Option<Box<dyn super::app_names::NameReader>> {
        Some(Box::new(FakeNameReader {
            requests: Arc::clone(&self.name_requests),
            answers: Arc::clone(&self.name_answers),
            pending: std::collections::HashSet::new(),
        }))
    }

    fn running(&mut self, names: &[String]) -> Option<Vec<String>> {
        (!self.processes_unknown).then(|| {
            super::running_among(
                names,
                self.names.iter().map(|(pid, exe)| {
                    (
                        exe.as_str(),
                        self.sessions.get(pid).copied().unwrap_or(Some(1)),
                    )
                }),
                Some(1),
            )
        })
    }

    fn endpoint_scalar(&mut self, id: &str) -> Option<f32> {
        self.scalars.get(id).copied()
    }

    fn set_endpoint_scalar(&mut self, id: &str, scalar: f32) -> Result<(), AudioError> {
        self.scalar_writes.push((id.to_owned(), scalar));
        self.scalars.insert(id.to_owned(), scalar);
        Ok(())
    }

    fn endpoint_level(&mut self, id: &str) -> Option<super::levelling::EndpointLevel> {
        self.mixer.lock().ok()?.devices.get(id).cloned()
    }

    fn set_endpoint_level(
        &mut self,
        id: &str,
        write: &super::levelling::LevelWrite,
    ) -> Result<(), AudioError> {
        let mut mixer = self.mixer.lock().expect("the mixer");
        mixer.moment(&self.levels);
        let written = mixer.write(id, write);
        mixer.moment(&self.levels);
        written
    }

    fn fxsound_levels(&mut self) -> level::Levels {
        self.levels.clone()
    }

    fn keep_fxsound_levels(&mut self, levels: &level::Levels) -> bool {
        let mut mixer = self.mixer.lock().expect("the mixer");
        if mixer.full_disk {
            return false;
        }
        self.levels = levels.clone();
        self.levels_kept += 1;
        mixer.moment(levels);
        true
    }

    fn apo_facts(&mut self, _: &[Endpoint], _: &driver::Scan, console: bool) -> apo::ApoProbe {
        let mut probe = self.apo_probe.clone();
        probe.facts.outside_console = !console;
        probe
    }

    fn write_apo_blob(&mut self, endpoint_id: &str, bytes: &[u8]) -> Result<(), String> {
        self.apo_write_attempts += 1;
        if let Some(error) = &self.apo_write_error {
            return Err(error.clone());
        }
        let blob = crossfx_core::apo::decode_apo_blob(bytes)
            .ok_or_else(|| "not a control blob".to_owned())?;
        self.apo_writes.push((endpoint_id.to_owned(), blob));
        Ok(())
    }

    fn read_apo_heartbeat(&mut self, endpoint_id: &str) -> Option<crossfx_core::apo::ApoHeartbeat> {
        self.apo_heartbeats.get(endpoint_id).copied()
    }

    fn read_apo_meters(&mut self, endpoint_id: &str) -> Option<crossfx_core::apo::ApoMeters> {
        self.apo_meters.get(endpoint_id).copied()
    }

    fn read_apo_probe(&mut self, endpoint_id: &str) -> Option<crossfx_core::apo::ApoProbeStatus> {
        self.apo_probes.get(endpoint_id).copied()
    }

    fn shared_format(&mut self, endpoint_id: &str) -> Option<(u32, u32, u32)> {
        self.shared_formats.get(endpoint_id).copied()
    }

    fn probe_capture_apo(
        &mut self,
        _: &[Endpoint],
        _: Option<&str>,
        _: bool,
        _: &driver::InstallFacts,
    ) -> capture_apo::CaptureProbe {
        self.capture_probe.clone()
    }

    fn probe_capture_shared(&mut self, _: &str) -> capture_apo::SharedCaptureProbe {
        self.capture_shared_probes_asked += 1;
        self.capture_shared_probe
    }

    fn probe_render_shared(&mut self, _: &str) -> capture_apo::SharedCaptureProbe {
        self.render_shared_probes_asked += 1;
        self.render_shared_probe
    }

    fn audio_service_pid(&mut self) -> Option<u32> {
        self.service_pid
    }

    fn write_capture_blob(&mut self, endpoint_id: &str, bytes: &[u8]) -> Result<(), String> {
        self.capture_write_attempts += 1;
        if let Some(error) = &self.capture_write_error {
            return Err(error.clone());
        }
        let blob = crossfx_core::apo::decode_capture_blob(bytes)
            .ok_or_else(|| "not a capture blob".to_owned())?;
        self.capture_writes.push((endpoint_id.to_owned(), blob));
        Ok(())
    }

    fn read_capture_heartbeats(
        &mut self,
        endpoint_id: &str,
    ) -> crossfx_core::apo::CaptureHeartbeats {
        crossfx_core::apo::CaptureHeartbeats {
            default: self.capture_heartbeats.get(endpoint_id).copied(),
            raw: self.capture_raw_heartbeats.get(endpoint_id).copied(),
        }
    }

    fn read_capture_meters(
        &mut self,
        _: &str,
        raw: bool,
    ) -> Option<crossfx_core::apo::ApoCaptureMeters> {
        self.capture_meters_reads += 1;
        if raw {
            self.capture_raw_meters
        } else {
            self.capture_meters
        }
    }

    fn listen_to_capture(
        &mut self,
        endpoint_id: &str,
    ) -> Option<Box<dyn super::capture_meters::CaptureListener>> {
        self.capture_listened.push(endpoint_id.to_owned());
        self.capture_listeners.fetch_add(1, Ordering::Relaxed);
        Some(Box::new(FakeListener {
            at: Arc::clone(&self.capture_listening),
            open: Arc::clone(&self.capture_listeners),
        }))
    }

    fn remove_capture_clsid_from_endpoint(&mut self, endpoint_id: &str) -> bool {
        self.capture_removed_clsid.push(endpoint_id.to_owned());
        if !self.capture_remove_succeeds {
            return false;
        }
        self.capture_probe.listed.retain(|id| id != endpoint_id);
        self.capture_probe.registered.retain(|id| id != endpoint_id);
        self.capture_probe
            .missing_context
            .retain(|id| id != endpoint_id);
        if self.capture_probe.selected_id.as_deref() == Some(endpoint_id)
            && matches!(
                self.capture_probe.selected,
                Some(crossfx_core::audio_mode::SelectedMicrophone::Eligible { .. })
            )
        {
            self.capture_probe.selected =
                Some(crossfx_core::audio_mode::SelectedMicrophone::Eligible { registered: false });
        }
        true
    }

    fn remove_our_clsid_from_endpoint(&mut self, endpoint_id: &str) -> bool {
        self.apo_removed_clsid.push(endpoint_id.to_owned());
        if !self.apo_remove_succeeds {
            return false;
        }
        let probe = &mut self.apo_probe;
        let is = |id: &String| id == endpoint_id;
        if probe.listed.iter().any(is) && !probe.missing_context.iter().any(is) {
            // Its context key stays, as the probe then finds.
            probe.dropped.push(endpoint_id.to_owned());
        }
        self.apo_probe.listed.retain(|id| id != endpoint_id);
        self.apo_probe.registered.retain(|id| id != endpoint_id);
        self.apo_probe
            .missing_context
            .retain(|id| id != endpoint_id);
        self.apo_probe.facts.registered =
            self.apo_probe.com_ok && !self.apo_probe.registered.is_empty();
        true
    }

    fn now_filetime(&mut self) -> u64 {
        self.filetime
    }
}

/// An engine on a [`Fake`], the GUI's end of its notifications, and a clock the test moves.
struct Harness {
    engine: Engine<Fake>,
    ui: Receiver<AudioToUi>,
    now: Instant,
    log: Arc<std::sync::Mutex<Vec<Did>>>,
    events: PerDirection<Receiver<DspEvent>>,
    /// The writing end of the output lane's parameters, for a test that changes them.
    params: triple_buffer::Input<DspParams>,
    /// The sending ends of the lanes' DSP event queues, for a test that delivers events.
    dsp_events: PerDirection<Sender<DspEvent>>,
    /// The reading ends of the lanes' meters buffers.
    meters: PerDirection<triple_buffer::Output<Meters>>,
}

fn all_roles(id: &str) -> Defaults {
    let mut defaults = Defaults::default();
    for role in Role::ALL {
        defaults.set(role, Some(id.to_owned()));
    }
    defaults
}

fn harness_with(
    endpoints: Vec<Endpoint>,
    output_defaults: Defaults,
    input_defaults: Defaults,
    options: &StartOptions,
) -> Harness {
    harness_recorded(
        endpoints,
        output_defaults,
        input_defaults,
        options,
        PerDirection::default(),
    )
}

/// [`harness_with`], on a machine whose record of CrossFX's defaults (`record`) is `record`: what a
/// run before this one left.
fn harness_recorded(
    endpoints: Vec<Endpoint>,
    output_defaults: Defaults,
    input_defaults: Defaults,
    options: &StartOptions,
    record: PerDirection<Option<String>>,
) -> Harness {
    harness_kept(
        endpoints,
        output_defaults,
        input_defaults,
        options,
        record,
        PerDirection::default(),
    )
}

/// The next start after `previous`'s run: the same machine, with the defaults and CrossFX's record
/// as that run left them.
fn harness_after(previous: &mut Harness, options: &StartOptions) -> Harness {
    let fake = previous.fake();
    harness_kept(
        fake.endpoints.clone(),
        fake.defaults.output.clone(),
        fake.defaults.input.clone(),
        options,
        fake.record.clone(),
        fake.users_cables.clone(),
    )
}

/// [`harness_recorded`], with the record's word on the user's own cable defaults besides.
fn harness_kept(
    endpoints: Vec<Endpoint>,
    output_defaults: Defaults,
    input_defaults: Defaults,
    options: &StartOptions,
    record: PerDirection<Option<String>>,
    users_cables: PerDirection<Defaults>,
) -> Harness {
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let fake = Fake {
        endpoints,
        service_gone: false,
        defaults: PerDirection {
            output: output_defaults,
            input: input_defaults,
        },
        original: None,
        refuse_streams: false,
        refuses: None,
        idle: Some(Duration::ZERO),
        refused_with: AudioError::DeviceUnavailable,
        gain: None,
        record,
        users_cables,
        log: Arc::clone(&log),
        ended: PerDirection::default(),
        stuck: Arc::default(),
        scans: 0,
        sessions_refused: false,
        watched: Vec::new(),
        recorders: Vec::new(),
        recorders_unknown: false,
        recorders_watched: None,
        recorder_watches: 0,
        recorders_asked: 0,
        recorder_pids: Vec::new(),
        playing: HashMap::new(),
        playing_asked: 0,
        peaks: HashMap::new(),
        peaks_asked: 0,
        far_refused: None,
        probed: Vec::new(),
        far_state: stream::EchoState::Running,
        mic_raw: Some(true),
        exclusive: Vec::new(),
        scan: driver::Scan::default(),
        console: true,
        console_unwatched: false,
        lock: FakeLock::Free,
        locks: Arc::default(),
        user_sid: Some(OWNER_SID.to_owned()),
        done: None,
        names: HashMap::new(),
        sessions: HashMap::new(),
        processes_unknown: false,
        raw_support: HashMap::new(),
        scalars: HashMap::new(),
        scalar_writes: Vec::new(),
        levels: level::Levels::default(),
        levels_kept: 0,
        last_defaults: HashMap::new(),
        shown: Arc::default(),
        mixer: Arc::default(),
        real_watched: Arc::default(),
        microphone_watched: Arc::default(),
        effects_wanted: Vec::new(),
        effects_answer: Waited::Pending,
        silences: Vec::new(),
        silence_ends: Vec::new(),
        apo_probe: apo::ApoProbe::default(),
        apo_writes: Vec::new(),
        apo_heartbeats: HashMap::new(),
        apo_meters: HashMap::new(),
        apo_probes: HashMap::new(),
        shared_formats: HashMap::new(),
        apo_removed_clsid: Vec::new(),
        apo_remove_succeeds: true,
        apo_write_error: None,
        apo_write_attempts: 0,
        capture_probe: capture_apo::CaptureProbe {
            windows_11: true,
            installed: true,
            com_ok: true,
            console: true,
            ..capture_apo::CaptureProbe::default()
        },
        capture_shared_probe: capture_apo::SharedCaptureProbe::Shared,
        render_shared_probe: capture_apo::SharedCaptureProbe::Shared,
        render_shared_probes_asked: 0,
        service_pid: Some(900),
        capture_shared_probes_asked: 0,
        capture_writes: Vec::new(),
        capture_heartbeats: HashMap::new(),
        capture_raw_heartbeats: HashMap::new(),
        capture_meters: None,
        capture_raw_meters: None,
        capture_meters_reads: 0,
        capture_listened: Vec::new(),
        capture_listening: Arc::new(std::sync::Mutex::new(
            super::capture_meters::Listening::Open,
        )),
        capture_listeners: Arc::new(AtomicU64::new(0)),
        capture_removed_clsid: Vec::new(),
        capture_remove_succeeds: true,
        capture_write_error: None,
        capture_write_attempts: 0,
        measure_workers: Vec::new(),
        sessions_asked: 0,
        filetime: 134_000_000_000_000_000,
        paths: HashMap::new(),
        app_sessions: HashMap::new(),
        playback_fails: false,
        playback_asked: 0,
        playback_meters_asked: 0,
        watched_apps: None,
        front_pid: None,
        name_requests: Arc::default(),
        name_answers: Arc::default(),
        cable_asked: Vec::new(),
        cable_named: crossfx_core::cable_names::CableNames::default(),
    };
    let (ui_tx, ui) = crossbeam_channel::unbounded();
    let (dsp, handover, params, dsp_events, meters) = lanes_with_everything_for_tests();
    let (lane_events, events) =
        PerDirection::from_fn(|_| crossbeam_channel::bounded(EVENT_QUEUE_LEN)).unzip();
    Harness {
        engine: Engine::new(fake, ui_tx, dsp, handover, lane_events, options),
        ui,
        now: Instant::now(),
        log,
        events,
        params,
        dsp_events,
        meters,
    }
}

/// The machine CrossFX is written on: the Realtek speakers and microphone array, and CrossFX's
/// driver — the original installed, not running — with every default on the speakers.
fn harness() -> Harness {
    harness_with(
        vec![speakers(), fxsound(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    )
}

fn headphones() -> Endpoint {
    Endpoint {
        form_factor: Some(3),
        ..endpoint(
            "{0.0.0.00000000}.{a8265ea8}",
            OUT,
            "Наушники (Realtek(R) Audio)",
            "Наушники",
            "Realtek(R) Audio",
        )
    }
}

impl Harness {
    fn start(&mut self) {
        self.engine.start(self.now);
    }

    fn send(&mut self, message: UiToAudio) {
        self.engine.control(message, self.now);
        self.engine.settle(self.now);
    }

    fn event(&mut self, event: Event) {
        self.engine.event(event, self.now);
        self.engine.settle(self.now);
    }

    /// An application starts recording from the recording endpoint `id` — a session of its own
    /// there, opened or started — which the engine hears of.
    fn record_from(&mut self, id: &str) {
        self.fake().recorders.push(id.to_owned());
        self.event(Event::Session(id.to_owned()));
    }

    /// Every application recording from `id` stops, which the engine hears of.
    fn stop_recording_from(&mut self, id: &str) {
        self.fake().recorders.retain(|recorded| recorded != id);
        self.event(Event::Session(id.to_owned()));
    }

    /// Several notifications taken in one drain of the channel, as the control thread takes a burst
    /// of them, and only then the settle.
    fn burst(&mut self, events: impl IntoIterator<Item = Event>) {
        for event in events {
            self.engine.event(event, self.now);
        }
        self.engine.settle(self.now);
    }

    fn tick(&mut self, by: Duration) {
        self.now += by;
        let ticks = u64::try_from(by.as_nanos() / 100).unwrap_or(u64::MAX);
        self.fake().filetime = self.fake().filetime.saturating_add(ticks);
        self.engine.tick(self.now);
    }

    fn messages(&self) -> Vec<AudioToUi> {
        self.ui.try_iter().collect()
    }

    /// What the engine asked of the system, the record's keeping left out.
    fn did(&self) -> Vec<Did> {
        self.did_all()
            .into_iter()
            .filter(|did| !matches!(did, Did::Recorded(..)))
            .collect()
    }

    /// What the engine asked of the system, the record's keeping included.
    fn did_all(&self) -> Vec<Did> {
        self.log.lock().map(|log| log.clone()).unwrap_or_default()
    }

    fn forget(&self) {
        if let Ok(mut log) = self.log.lock() {
            log.clear();
        }
        let _ = self.messages();
    }

    fn fake(&mut self) -> &mut Fake {
        &mut self.engine.system
    }

    fn defaults(&mut self, direction: DeviceDirection) -> Defaults {
        self.fake().defaults.get(direction).clone()
    }
}

/// What a claim of the lane of `direction` writes, and what giving it back writes: the roles the
/// lane takes (`Role::claimed_by`), each made `id`.
fn claimed(direction: DeviceDirection, id: &str) -> Vec<Did> {
    written(direction, id, Role::claimed_by(direction))
}

/// Every role made `id`: what giving back a default a run left in every role writes.
fn every_role(direction: DeviceDirection, id: &str) -> Vec<Did> {
    written(direction, id, &Role::ALL)
}

fn written(direction: DeviceDirection, id: &str, roles: &[Role]) -> Vec<Did> {
    roles
        .iter()
        .copied()
        .map(|role| Did::SetDefault(direction, id.to_owned(), role))
        .collect()
}

/// The output lane's virtual endpoint in the two playback roles, and calls on `calls`.
fn playback_on(id: &str, calls: &str) -> Defaults {
    let mut defaults = all_roles(id);
    defaults.set(Role::Communications, Some(calls.to_owned()));
    defaults
}

#[test]
fn the_output_lane_plays_the_virtual_device_to_the_speakers_and_takes_the_playback_roles_for_it() {
    let mut h = harness();
    h.start();
    let did = h.did();
    assert_eq!(
        did.first(),
        Some(&Did::Started(OUT, fxsound().id, speakers().id)),
        "the stream first, so that nothing played into the virtual device is lost"
    );
    assert_eq!(did[1..], claimed(OUT, &fxsound().id));
    assert_eq!(
        h.defaults(OUT),
        playback_on(&fxsound().id, &speakers().id),
        "calls stay where they were"
    );
    let messages = h.messages();
    assert!(messages.contains(&AudioToUi::RememberedDefault {
        direction: OUT,
        node_name: speakers().id,
    }));
    assert!(messages.contains(&AudioToUi::Attached {
        direction: OUT,
        node_name: Some(speakers().id),
    }));
    let devices = messages
        .iter()
        .find_map(|message| match message {
            AudioToUi::Devices(devices) => Some(devices.clone()),
            _ => None,
        })
        .expect("a device list");
    let names: Vec<&str> = devices.iter().map(|device| device.name.as_str()).collect();
    assert_eq!(
        names,
        [speakers().id.as_str(), microphone().id.as_str()],
        "the virtual device is never offered"
    );
}

/// The output calibration (AGENTS.md 3.13, design §3.7): the real device's entry is the lane's
/// from the stream's start, another device's is not, and a new table reaches the running stream.
#[test]
fn the_output_stream_plays_its_real_devices_calibration_from_its_start() {
    let mut entry = crossfx_core::calibration::OutputCalibration::new(&speakers().id, "");
    entry.speakers_on = true;
    entry.swap_front = true;
    let mut other = crossfx_core::calibration::OutputCalibration::new(&headphones().id, "");
    other.speakers_on = true;
    other.levels_db.insert("FL".to_owned(), -3.0);
    let options = StartOptions {
        output_calibrations: vec![other.clone(), entry],
        ..StartOptions::default()
    };
    let mut h = harness_with(
        vec![speakers(), fxsound(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &options,
    );
    h.start();
    let speakers_part = h.engine.calibration.spec().speakers;
    assert!(
        speakers_part.is_some_and(|part| part.swap_front),
        "{speakers_part:?}"
    );
    h.send(UiToAudio::SetOutputCalibrations(vec![other]));
    assert_eq!(h.engine.calibration.spec().speakers, None);
}

/// The hearing check's thresholds hold at one volume only: before every tone the GUI is told the
/// volumes of the virtual and of the real device, and again when one moves while the tone lives.
/// A channel check's sound tells nothing.
#[test]
fn a_tone_of_the_hearing_check_tells_the_volumes_it_is_heard_through() {
    use crossfx_core::calibration::{
        Ear, Listening, ProbeRequest, ProbeSound, ProbeVolume, TONE_SILENT,
    };
    let mut h = harness();
    h.start();
    let _ = h.messages();
    let request = |generation: u32, sound: ProbeSound| ProbeRequest {
        generation,
        device: speakers().id,
        port: String::new(),
        sound,
        listening: Listening::Headphones,
        step: 0,
    };
    let told = |h: &mut Harness| -> Vec<ProbeVolume> {
        (h.messages().into_iter())
            .filter_map(|message| match message {
                AudioToUi::ToneVolume(volume) => Some(volume),
                _ => None,
            })
            .collect()
    };
    let set = |h: &mut Harness, id: &str, db: f32| {
        let fake = h.fake();
        let mut mixer = fake.mixer.lock().expect("the mixer");
        let level = super::levelling::EndpointLevel {
            muted: false,
            scalar: 0.5,
            master: db,
            channels: vec![db; 2],
            lowest: -65.0,
            highest: 0.0,
            own: false,
        };
        mixer.devices.insert(id.to_owned(), level);
    };
    h.send(UiToAudio::PlayProbe(request(1, ProbeSound::Channel(0))));
    h.tick(Duration::from_millis(300));
    assert!(
        told(&mut h).is_empty(),
        "the channel check asks for no volume"
    );

    set(&mut h, &speakers().id, -12.0);
    set(&mut h, &fxsound().id, -4.0);
    let tone = ProbeSound::Tone {
        ear: Ear::Left,
        hz: 1,
        down: TONE_SILENT,
    };
    h.send(UiToAudio::PlayProbe(request(2, tone)));
    let first = told(&mut h);
    assert_eq!(first.len(), 1, "a silent tone is asked for like any other");
    assert_eq!(first[0].levels_db, [-4.0, -4.0, -12.0, -12.0]);
    h.tick(Duration::from_millis(300));
    assert!(told(&mut h).is_empty(), "nothing moved");
    set(&mut h, &speakers().id, -9.0);
    h.tick(Duration::from_millis(300));
    let moved = told(&mut h);
    assert_eq!(moved.len(), 1);
    assert!(!moved[0].is_same(&first[0]), "{moved:?}");
    // The next tone tells it whatever was told before: the window counts on hearing it.
    h.send(UiToAudio::PlayProbe(request(3, tone)));
    assert_eq!(told(&mut h), moved);
    // A device that does not answer once has not changed its volume (N14-3): nothing is told, and
    // the next tone tells what it said last. What it then says is heard again.
    let fail = |h: &mut Harness, id: &str| {
        let mut mixer = h.fake().mixer.lock().expect("the mixer");
        assert!(mixer.devices.remove(id).is_some());
    };
    for id in [speakers().id, fxsound().id] {
        fail(&mut h, &id);
        h.tick(Duration::from_millis(300));
        assert!(told(&mut h).is_empty(), "{id} did not answer");
    }
    h.send(UiToAudio::PlayProbe(request(4, tone)));
    assert_eq!(told(&mut h), moved);
    set(&mut h, &speakers().id, -9.0);
    set(&mut h, &fxsound().id, -4.0);
    h.tick(Duration::from_millis(300));
    assert!(told(&mut h).is_empty(), "back, and the same");
    fail(&mut h, &speakers().id);
    h.tick(Duration::from_millis(300));
    set(&mut h, &speakers().id, -20.0);
    h.tick(Duration::from_millis(300));
    let changed = told(&mut h);
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].levels_db, [-4.0, -4.0, -20.0, -20.0]);
    // With the silence gone nobody listens, and nothing is read any more.
    h.tick(test_sound::SILENCE_LONGEST + Duration::from_millis(100));
    set(&mut h, &speakers().id, -3.0);
    h.tick(Duration::from_millis(300));
    assert!(told(&mut h).is_empty());
    // A lane that leaves its device remembers nothing of it.
    h.engine.stop_lane(OUT, Stop::Keep);
    assert_eq!(
        h.engine.tone_volumes,
        crossfx_core::calibration::LastVolumes::default()
    );
}

/// The calibration window's test sound (AGENTS.md 3.13, design §4.3, §4.4): handed to the output
/// lane for the device it plays to, with a stream of silence into the lane's own virtual device to
/// run it; refused for any other device; the silence goes a second after a stop, and never lasts
/// longer than a request can.
#[test]
fn a_test_sound_goes_to_the_output_lane_with_silence_into_its_virtual_device() {
    use crossfx_core::calibration::{Listening, ProbeRefusal, ProbeRequest, ProbeSound};
    let mut h = harness();
    h.start();
    let _ = h.messages();
    let request = |generation: u32, device: &str| ProbeRequest {
        generation,
        device: device.to_owned(),
        port: String::new(),
        sound: ProbeSound::Channel(0),
        listening: Listening::Headphones,
        step: 0,
    };
    // Another device than the lane's: refused, nothing played.
    h.send(UiToAudio::PlayProbe(request(1, &headphones().id)));
    assert!(h.messages().contains(&AudioToUi::ProbeRefused {
        generation: 1,
        reason: ProbeRefusal::Elsewhere,
    }));
    assert!(h.events.output.try_recv().is_err());
    assert!(h.fake().silences.is_empty());

    // The lane's own device: to the lane, with silence into the virtual device, not the speakers.
    h.send(UiToAudio::PlayProbe(request(2, &speakers().id)));
    match h.events.output.try_recv() {
        Ok(DspEvent::Probe(arm)) => {
            assert_eq!((arm.generation, arm.sound), (2, ProbeSound::Channel(0)));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(h.fake().silences, [fxsound().id]);
    assert!(h.engine.probe_silence.is_some());
    // A second request keeps the one stream of silence.
    h.send(UiToAudio::PlayProbe(request(3, &speakers().id)));
    assert_eq!(h.fake().silences.len(), 1);

    // Stopped: the lane is told, and the silence goes a second later.
    h.send(UiToAudio::StopProbe);
    assert!(
        h.events
            .output
            .try_iter()
            .any(|event| event == DspEvent::StopProbe)
    );
    h.tick(Duration::from_millis(500));
    assert!(h.engine.probe_silence.is_some());
    h.tick(Duration::from_millis(600));
    assert!(h.engine.probe_silence.is_none());

    // Never stopped: gone after the longest a request lasts.
    h.send(UiToAudio::PlayProbe(request(4, &speakers().id)));
    assert!(h.engine.probe_silence.is_some());
    h.tick(test_sound::SILENCE_LONGEST - Duration::from_millis(100));
    assert!(h.engine.probe_silence.is_some());
    h.tick(Duration::from_millis(200));
    assert!(h.engine.probe_silence.is_none());

    // The output lane stops: the silence goes with it.
    h.send(UiToAudio::PlayProbe(request(5, &speakers().id)));
    assert!(h.engine.probe_silence.is_some());
    h.engine.stop_lane(OUT, Stop::Keep);
    assert!(h.engine.probe_silence.is_none());
}

/// The sweep of the tuning by ear lasts longer than any other test sound, and so does its silence;
/// a sound asked for after it has the usual one.
#[test]
fn the_silence_under_a_sweep_lasts_as_long_as_the_sweep() {
    use crossfx_core::calibration::{Listening, ProbeRequest, ProbeSound, SweepSound};
    let mut h = harness();
    h.start();
    let request = |generation: u32, sound| ProbeRequest {
        generation,
        device: speakers().id,
        port: String::new(),
        sound,
        listening: Listening::Headphones,
        step: 0,
    };
    let sweep = ProbeSound::Sweep(SweepSound {
        low: SweepSound::step(1_000.0),
        high: SweepSound::step(16_000.0),
        falls: true,
        noise: true,
        round: true,
    });
    let longest = test_sound::silence_longest(sweep);
    assert!(
        longest > Duration::from_secs(60),
        "it goes round for a minute"
    );
    h.send(UiToAudio::PlayProbe(request(1, sweep)));
    h.tick(longest - Duration::from_millis(100));
    assert!(h.engine.probe_silence.is_some());
    h.tick(Duration::from_millis(200));
    assert!(h.engine.probe_silence.is_none());

    h.send(UiToAudio::PlayProbe(request(2, ProbeSound::Channel(0))));
    h.tick(test_sound::SILENCE_LONGEST + Duration::from_millis(100));
    assert!(h.engine.probe_silence.is_none());
}

/// The hearing check asks for a tone every few seconds for minutes, with nothing else playing: at no
/// moment of it may the lane be left without a stream of silence that still runs, or its tone never
/// starts or never ends (N14-1). And it goes as after a single sound: on a stop, with the lane, when
/// the system sleeps, and by itself when nobody asks any more.
#[test]
fn a_chain_of_tones_never_outlives_its_silence() {
    use crossfx_core::calibration::{
        Ear, Listening, PROBE_SILENCE_AFTER, ProbeRequest, ProbeSound,
    };
    let mut h = harness();
    h.start();
    let ask = |h: &mut Harness, generation: u32| {
        h.send(UiToAudio::PlayProbe(ProbeRequest {
            generation,
            device: speakers().id,
            port: String::new(),
            sound: ProbeSound::Tone {
                ear: Ear::Left,
                hz: 1,
                down: 20,
            },
            listening: Listening::Headphones,
            step: 0,
        }));
        let asked = (h.events.output.try_iter())
            .any(|event| matches!(event, DspEvent::Probe(arm) if arm.generation == generation));
        assert!(asked, "tone {generation} reaches the lane");
    };
    let runs = |h: &mut Harness| {
        h.engine.probe_silence.is_some()
            && (h.fake().silence_ends.last().copied()).is_some_and(|ends| ends > h.fake().filetime)
    };
    for generation in 1..=45 {
        ask(&mut h, generation);
        for beat in 0..18 {
            assert!(runs(&mut h), "tone {generation}, beat {beat}");
            h.tick(Duration::from_millis(200));
        }
    }
    let virtual_device = fxsound().id;
    assert_eq!(
        h.fake().silences,
        [virtual_device.clone(), virtual_device],
        "162 s of tones: one stream, and the next before it ended"
    );

    h.send(UiToAudio::StopProbe);
    h.tick(PROBE_SILENCE_AFTER + Duration::from_millis(100));
    assert!(h.engine.probe_silence.is_none(), "stopped");
    ask(&mut h, 46);
    assert!(runs(&mut h), "a new stream after a stop");
    assert_eq!(h.fake().silences.len(), 3);
    h.tick(test_sound::SILENCE_LONGEST + Duration::from_millis(100));
    assert!(h.engine.probe_silence.is_none(), "nobody asked again");
    ask(&mut h, 47);
    h.engine.stop_lane(OUT, Stop::Keep);
    assert!(h.engine.probe_silence.is_none(), "the lane left its device");
}

/// Sleep takes the silence of a chain of tones with it, and so does the end of the engine: no
/// stream is left to run out its own two minutes.
#[test]
fn sleep_and_the_end_take_the_silence_of_the_tones_with_them() {
    use crossfx_core::calibration::{Listening, ProbeRequest, ProbeSound};
    let request = ProbeRequest {
        generation: 1,
        device: speakers().id,
        port: String::new(),
        sound: ProbeSound::Channel(0),
        listening: Listening::Headphones,
        step: 0,
    };
    let mut h = harness();
    h.start();
    h.send(UiToAudio::PlayProbe(request.clone()));
    assert!(h.engine.probe_silence.is_some());
    h.send(UiToAudio::SystemSleeping(true));
    assert!(h.engine.probe_silence.is_none(), "asleep");

    let mut h = harness();
    h.start();
    h.send(UiToAudio::PlayProbe(request));
    assert!(h.engine.probe_silence.is_some());
    h.engine.shutdown();
    assert!(h.engine.probe_silence.is_none(), "over");
}

/// K5 measurement requests on Windows: refused with the closed reason for another device
/// (`OutputBusy`) or an empty microphone (`NoCapture`), nothing handed to the lane and no
/// capture stream opened; `StopMeasure` is harmless when nothing measures.
#[test]
fn a_measurement_request_off_the_lane_or_without_a_microphone_is_refused_before_capture() {
    use crossfx_core::calibration::{
        Listening, MeasureKind, MeasureRefusal, MeasureRequest, Position,
    };
    let mut h = harness();
    h.start();
    let _ = h.messages();
    let request = |generation: u32, device: &str, mic: &str| MeasureRequest {
        generation,
        device: device.to_owned(),
        port: String::new(),
        mic: mic.to_owned(),
        kind: MeasureKind::Timing {
            channels: [Some(Position::FrontLeft), Some(Position::FrontRight), None],
        },
        listening: Listening::Speakers,
        step: 0,
    };
    h.send(UiToAudio::Measure(request(1, &headphones().id, "mic")));
    assert!(h.messages().contains(&AudioToUi::MeasureRefused {
        generation: 1,
        reason: MeasureRefusal::OutputBusy,
    }));
    h.send(UiToAudio::Measure(request(2, &speakers().id, "  ")));
    assert!(h.messages().contains(&AudioToUi::MeasureRefused {
        generation: 2,
        reason: MeasureRefusal::NoCapture,
    }));
    assert!(h.engine.measure.is_none());
    assert!(!h.engine.measurement_hold);
    assert!(h.events.output.try_recv().is_err());
    h.send(UiToAudio::StopMeasure { generation: 2 });
    assert!(h.events.output.try_recv().is_err());
    // Facts the engine itself enforces: a non-speakers listener answer, a Bluetooth microphone,
    // and an endpoint that does not advertise RAW (Windows 10 / no property) each refuse with
    // their closed reason before any capture stream is opened.
    let mut request = request(3, &speakers().id, &microphone().id);
    request.listening = Listening::Headphones;
    h.send(UiToAudio::Measure(request));
    assert!(h.messages().contains(&AudioToUi::MeasureRefused {
        generation: 3,
        reason: MeasureRefusal::NotSeparateSpeakers,
    }));
    let bt = Endpoint {
        id: "{0.0.1.00000000}.{bluetooth-mic}".to_owned(),
        enumerator: "BTHENUM".to_owned(),
        ..microphone()
    };
    let bt_id = bt.id.clone();
    h.engine.endpoints.push(bt);
    h.send(UiToAudio::Measure(request_b(4, &speakers().id, &bt_id)));
    assert!(
        h.messages().contains(&AudioToUi::MeasureRefused {
            generation: 4,
            reason: MeasureRefusal::BluetoothMic,
        }),
        "Bluetooth microphone refused from endpoint facts"
    );
    // A stereo device has no subwoofer of its own to align.
    let mut sub = request_b(6, &speakers().id, &microphone().id);
    sub.kind = crossfx_core::calibration::MeasureKind::Sub;
    h.send(UiToAudio::Measure(sub));
    assert!(h.messages().contains(&AudioToUi::MeasureRefused {
        generation: 6,
        reason: MeasureRefusal::NoSubwooferChannel,
    }));
    h.engine
        .system
        .raw_support
        .insert(microphone().id.clone(), Some(false));
    h.send(UiToAudio::Measure(request_b(
        5,
        &speakers().id,
        &microphone().id,
    )));
    assert!(h.messages().contains(&AudioToUi::MeasureRefused {
        generation: 5,
        reason: MeasureRefusal::MicNotRaw,
    }));
    assert!(h.engine.measure.is_none());
    assert!(!h.engine.measurement_hold);
}

fn request_b(
    generation: u32,
    device: &str,
    mic: &str,
) -> crossfx_core::calibration::MeasureRequest {
    use crossfx_core::calibration::{Listening, MeasureKind, MeasureRequest, Position};
    MeasureRequest {
        generation,
        device: device.to_owned(),
        port: String::new(),
        mic: mic.to_owned(),
        kind: MeasureKind::Timing {
            channels: [Some(Position::FrontLeft), Some(Position::FrontRight), None],
        },
        listening: Listening::Speakers,
        step: 0,
    }
}

#[test]
fn shutting_down_gives_the_default_back_before_the_stream_stops() {
    let mut h = harness();
    h.start();
    h.forget();
    h.engine.shutdown();
    let did = h.did();
    let mut expected = claimed(OUT, &speakers().id);
    expected.push(Did::Stopped(OUT, HAND_BACK_TAIL));
    assert_eq!(did, expected);
    assert_eq!(h.defaults(OUT), all_roles(&speakers().id));
}

#[test]
fn calls_stay_on_the_device_the_user_set_for_them_while_the_output_lane_plays() {
    // Music on the speakers, calls on the headphones — this machine's fifine headset, say.
    let defaults = playback_on(&speakers().id, &headphones().id);
    let mut h = harness_with(
        vec![speakers(), headphones(), fxsound(), microphone()],
        defaults.clone(),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    assert_eq!(
        h.defaults(OUT),
        playback_on(&fxsound().id, &headphones().id),
        "calls are not played through the lane's one device"
    );
    assert!(
        !h.did()
            .iter()
            .any(|did| matches!(did, Did::SetDefault(_, _, Role::Communications))),
        "{:?}",
        h.did()
    );
    // Every start, and every power off and on, leaves them there.
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: false,
    });
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: true,
    });
    assert_eq!(
        h.defaults(OUT),
        playback_on(&fxsound().id, &headphones().id)
    );
    h.engine.shutdown();
    assert_eq!(
        h.defaults(OUT),
        defaults,
        "music back to the speakers, calls never moved"
    );
    assert!(
        !h.did()
            .iter()
            .any(|did| matches!(did, Did::SetDefault(_, _, Role::Communications)))
    );
}

#[test]
fn the_power_off_gives_the_default_back_and_stops_and_the_power_on_takes_it_again() {
    let mut h = harness();
    h.start();
    h.forget();
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: false,
    });
    let mut expected = claimed(OUT, &speakers().id);
    expected.push(Did::Stopped(OUT, HAND_BACK_TAIL));
    assert_eq!(h.did(), expected);
    h.tick(SUPERVISOR_PERIOD);
    let messages = h.messages();
    assert!(
        !messages
            .iter()
            .any(|message| matches!(message, AudioToUi::Attached { .. })),
        "still on the speakers, as far as the window is concerned: {messages:?}"
    );
    assert!(h.engine.lanes.output.stream.is_none());

    h.forget();
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: true,
    });
    let did = h.did();
    assert_eq!(did[0], Did::Started(OUT, fxsound().id, speakers().id));
    assert_eq!(did[1..], claimed(OUT, &fxsound().id));
}

#[test]
fn setting_the_default_answers_with_whether_the_default_was_handed_back() {
    // The usual power off: the default goes back to the speakers; the answer says it was released.
    let mut h = harness();
    h.start();
    h.forget();
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: false,
    });
    let messages = h.messages();
    assert!(
        messages.contains(&AudioToUi::DefaultHandedBack {
            direction: OUT,
            released: true,
        }),
        "{messages:?}"
    );
    assert_eq!(h.defaults(OUT), all_roles(&speakers().id));
    // The microphone direction answers with its own direction too.
    h.forget();
    h.send(UiToAudio::SetAsDefault {
        direction: IN,
        want: false,
    });
    let messages = h.messages();
    assert!(
        messages.contains(&AudioToUi::DefaultHandedBack {
            direction: IN,
            released: true,
        }),
        "{messages:?}"
    );

    // No real device left to give the playback default back to: it stays on the virtual device
    // and the answer says it was not released (the app keeps the driver then).
    let mut h = harness();
    h.start();
    h.forget();
    h.engine
        .endpoints
        .retain(|endpoint| endpoint.direction != OUT || endpoint.id == fxsound().id);
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: false,
    });
    let messages = h.messages();
    assert!(
        messages.contains(&AudioToUi::DefaultHandedBack {
            direction: OUT,
            released: false,
        }),
        "{messages:?}"
    );
}

#[test]
fn starting_with_the_power_off_takes_nothing_and_plays_nothing() {
    let mut h = harness_with(
        vec![speakers(), fxsound(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            want_default: false,
            ..StartOptions::default()
        },
    );
    h.start();
    assert_eq!(h.did(), []);
    assert!(h.messages().contains(&AudioToUi::Attached {
        direction: OUT,
        node_name: Some(speakers().id),
    }));
}

#[test]
fn with_no_virtual_device_the_output_lane_says_so_and_plays_nothing() {
    let mut h = harness_with(
        vec![speakers(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    assert_eq!(h.did(), []);
    let messages = h.messages();
    assert!(messages.contains(&AudioToUi::Error {
        direction: Some(OUT),
        message: AudioError::NoVirtualDevice.to_string(),
    }));
    assert!(!messages.iter().any(|message| matches!(
        message,
        AudioToUi::Attached {
            node_name: Some(_),
            ..
        }
    )));
    // Once, however often the rules run.
    h.send(UiToAudio::RescanDevices);
    h.tick(SUPERVISOR_PERIOD);
    assert!(
        !h.messages()
            .iter()
            .any(|message| matches!(message, AudioToUi::Error { .. }))
    );
}

#[test]
fn a_microphone_needs_a_cable_of_its_own_and_is_told_so_for_its_lane() {
    let mut h = harness();
    h.start();
    h.forget();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    assert_eq!(h.did(), [], "the speakers' lane is left as it was");
    assert!(h.messages().contains(&AudioToUi::Error {
        direction: Some(IN),
        message: AudioError::NoVirtualInputDevice.to_string(),
    }));
    assert!(h.engine.lanes.output.stream.is_some());
}

#[test]
fn the_microphone_plays_into_a_cable_whose_recording_side_becomes_the_default() {
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            cable_in.clone(),
            cable_out.clone(),
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    h.forget();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    // The recording default on the cable at once, the microphone opened for nobody.
    assert_eq!(h.did(), claimed(IN, &cable_out.id));
    let messages = h.messages();
    assert!(messages.contains(&AudioToUi::RememberedDefault {
        direction: IN,
        node_name: microphone().id,
    }));
    assert!(messages.contains(&AudioToUi::Attached {
        direction: IN,
        node_name: Some(microphone().id),
    }));
    // Neither side of the cable is a device to pick.
    let devices = h.engine.devices();
    assert!(
        devices
            .iter()
            .all(|device| device.name != cable_in.id && device.name != cable_out.id)
    );
    // A call application starts recording from the default: the microphone plays into the cable.
    h.forget();
    h.record_from(&cable_out.id);
    assert_eq!(
        h.did(),
        [Did::Started(IN, microphone().id, cable_in.id.clone())]
    );

    // Detached, it gives the recording default back to the microphone and says so.
    h.forget();
    h.send(UiToAudio::DetachLane(IN));
    let mut expected = claimed(IN, &microphone().id);
    expected.push(Did::Stopped(IN, HAND_BACK_TAIL));
    assert_eq!(h.did(), expected);
    assert!(h.messages().contains(&AudioToUi::Attached {
        direction: IN,
        node_name: None,
    }));
}

/// The machine the input lane's tests run on: FxSound's driver for the speakers, VB-Cable for the
/// microphone, which is picked — and no application recording from the cable yet.
fn microphone_on_its_cable() -> Harness {
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![speakers(), fxsound(), microphone(), cable_in, cable_out],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    h
}

/// Whether the input lane has its microphone open.
fn microphone_open(h: &Harness) -> bool {
    h.engine.lanes.input.stream.is_some()
}

#[test]
fn the_microphone_is_open_only_while_something_records_from_the_cable() {
    let [cable_in, cable_out] = cable();
    let mut h = microphone_on_its_cable();
    assert!(
        !microphone_open(&h),
        "nobody records: the microphone stays closed"
    );
    assert_eq!(
        h.engine.lanes.input.attachment(),
        Some(microphone().id.as_str()),
        "attached all the same"
    );
    assert_eq!(
        h.defaults(IN),
        all_roles(&cable_out.id),
        "and the default is on the cable, where a recorder will look"
    );
    assert_eq!(h.fake().recorders_watched, Some(cable_out.id.clone()));
    h.tick(SUPERVISOR_PERIOD);
    assert!(!microphone_open(&h));
    // A call application starts recording — a session opened, or one it had started again — and
    // is heard at once.
    h.forget();
    h.record_from(&cable_out.id);
    assert_eq!(
        h.did(),
        [Did::Started(IN, microphone().id, cable_in.id.clone())]
    );
    // It stops. The microphone stays open a moment, for a recorder that starts again, and then
    // closes; the default stays on the cable and the lane attached.
    h.forget();
    h.stop_recording_from(&cable_out.id);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(h.did(), []);
    for _ in 0..(RECORDER_LINGER.as_millis() / SUPERVISOR_PERIOD.as_millis()) {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert_eq!(h.did(), [Did::Stopped(IN, Duration::ZERO)]);
    assert!(!microphone_open(&h));
    assert_eq!(h.defaults(IN), all_roles(&cable_out.id));
    assert_eq!(
        h.engine.lanes.input.attachment(),
        Some(microphone().id.as_str())
    );
    // A recorder that starts within the moment finds the microphone still open.
    h.record_from(&cable_out.id);
    h.stop_recording_from(&cable_out.id);
    h.forget();
    h.tick(SUPERVISOR_PERIOD);
    h.record_from(&cable_out.id);
    for _ in 0..(RECORDER_LINGER.as_millis() / SUPERVISOR_PERIOD.as_millis()) {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert_eq!(h.did(), [], "never closed in between");
    assert!(microphone_open(&h));
}

#[test]
fn who_records_is_heard_not_asked_on_every_tick() {
    let [_, cable_out] = cable();
    let mut h = microphone_on_its_cable();
    // A minute in the tray with nobody recording: the cable is asked on the slow check alone.
    h.fake().recorders_asked = 0;
    for _ in 0..300 {
        h.tick(SUPERVISOR_PERIOD);
    }
    let asked = h.fake().recorders_asked;
    let checks = (Duration::from_secs(60).as_millis() / RECORDERS_CHECK.as_millis()) as usize;
    assert!(
        (checks - 1..=checks + 1).contains(&asked),
        "{asked} asks in a minute"
    );
    assert!(!microphone_open(&h));
    // A recorder whose start went unheard is found by the slow check all the same.
    h.fake().recorders.push(cable_out.id.clone());
    for _ in 0..(RECORDERS_CHECK.as_millis() / SUPERVISOR_PERIOD.as_millis()) {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert!(microphone_open(&h));
}

#[test]
fn a_recorder_already_recording_from_the_cable_has_the_microphone_open_at_once() {
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            cable_in.clone(),
            cable_out.clone(),
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    // A program set to record from "CABLE Output" itself records already: no session of its is
    // opened or started once the lane is there, and none needs to be.
    h.fake().recorders.push(cable_out.id.clone());
    h.forget();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    assert_eq!(
        h.did().first(),
        Some(&Did::Started(IN, microphone().id, cable_in.id.clone())),
        "{:?}",
        h.did()
    );
}

#[test]
fn where_who_records_is_not_heard_it_is_asked_on_every_tick() {
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            cable_in.clone(),
            cable_out.clone(),
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.fake().sessions_refused = true;
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    assert!(!microphone_open(&h));
    // A recorder starts, and nothing tells of it: the next tick finds it.
    h.forget();
    h.fake().recorders.push(cable_out.id.clone());
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(
        h.did(),
        [Did::Started(IN, microphone().id, cable_in.id.clone())]
    );
}

#[test]
fn the_app_holds_the_microphone_open_with_nobody_recording_and_the_unknown_counts_as_someone() {
    let mut h = microphone_on_its_cable();
    // The calibration starts.
    h.send(UiToAudio::KeepInputAwake(true));
    assert!(microphone_open(&h));
    // It ends: closed once the moment it is kept open for is up.
    h.send(UiToAudio::KeepInputAwake(false));
    assert!(microphone_open(&h));
    for _ in 0..=(RECORDER_LINGER.as_millis() / SUPERVISOR_PERIOD.as_millis()) {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert!(!microphone_open(&h));
    // The sessions can no longer be asked — the audio service gone, while no stream runs to
    // notice: the microphone is open for nothing rather than missing from a call, and the
    // endpoints are read again, the watch made anew with them.
    h.fake().recorders_unknown = true;
    let watches = h.fake().recorder_watches;
    for _ in 0..=(RECORDERS_CHECK.as_millis() / SUPERVISOR_PERIOD.as_millis()) {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert!(microphone_open(&h));
    assert!(h.fake().recorder_watches > watches);
    // Back: nobody records, and the microphone closes once its moment is up.
    h.fake().recorders_unknown = false;
    for _ in 0..=((RECORDERS_CHECK + RECORDER_LINGER).as_millis() / SUPERVISOR_PERIOD.as_millis()) {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert!(!microphone_open(&h));
}

#[test]
fn a_microphone_waiting_for_a_recorder_hands_its_default_back_before_the_speakers_take_its_cable() {
    // VB-Cable alone, the speakers' lane off, the microphone on the cable with nobody recording.
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            microphone(),
            cable_in.clone(),
            cable_out.clone(),
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            output_enabled: false,
            ..StartOptions::default()
        },
    );
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    assert!(!microphone_open(&h));
    assert_eq!(h.defaults(IN), all_roles(&cable_out.id));
    h.forget();
    h.send(UiToAudio::SelectDevice {
        node_name: speakers().id,
        direction: OUT,
    });
    let did = h.did();
    let handed_back = did
        .iter()
        .position(|did| *did == Did::SetDefault(IN, microphone().id, Role::Console))
        .expect("the recording default goes back to the microphone");
    let started = did
        .iter()
        .position(|did| matches!(did, Did::Started(OUT, capture, _) if *capture == cable_in.id))
        .expect("the speakers' lane starts on the cable");
    assert!(handed_back < started, "{did:?}");
    assert_eq!(h.fake().recorders_watched, None, "nothing left to watch");
}

#[test]
fn switching_the_speakers_lane_off_and_on_leaves_the_microphone_on_its_cable() {
    // No FxSound driver here: the speakers stand on VB-Cable, and the microphone on Cable A.
    let [c_in, c_out] = cable();
    let [a_in, a_out] = cable_a();
    let mut h = harness_with(
        vec![
            speakers(),
            microphone(),
            c_in.clone(),
            c_out,
            a_in.clone(),
            a_out.clone(),
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    assert_eq!(
        h.engine
            .lanes
            .output
            .stream
            .as_ref()
            .map(|stream| stream.plan().capture.clone()),
        Some(c_in.id.clone())
    );
    // A call application records from the microphone's cable meanwhile.
    h.fake().recorders.push(a_out.id.clone());
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    assert_eq!(
        h.engine
            .lanes
            .input
            .stream
            .as_ref()
            .map(|stream| stream.plan().render.clone()),
        Some(a_in.id.clone())
    );
    let microphone_moved = |did: &[Did]| {
        did.iter().any(|did| {
            matches!(
                did,
                Did::Stopped(IN, _) | Did::Started(IN, ..) | Did::SetDefault(IN, ..)
            )
        })
    };
    // VB-Cable is free once the speakers' lane is off, and sorts first: no reason to move every
    // recording application off Cable A.
    h.forget();
    h.send(UiToAudio::DetachLane(OUT));
    h.tick(SUPERVISOR_PERIOD);
    assert!(!microphone_moved(&h.did()), "{:?}", h.did());
    // Nor is it moved when the speakers come back and take VB-Cable again.
    h.forget();
    h.send(UiToAudio::SelectDevice {
        node_name: speakers().id,
        direction: OUT,
    });
    h.tick(SUPERVISOR_PERIOD);
    assert!(!microphone_moved(&h.did()), "{:?}", h.did());
    assert_eq!(h.defaults(IN), all_roles(&a_out.id));
}

/// Where in `did` the input lane stopped, and where the output lane started capturing `cable`.
fn microphone_stopped_and_speakers_started(did: &[Did], cable: &str) -> (usize, usize) {
    let stopped = did
        .iter()
        .position(|did| matches!(did, Did::Stopped(IN, _)))
        .unwrap_or_else(|| panic!("the microphone's stream stops: {did:?}"));
    let started = did
        .iter()
        .position(|did| matches!(did, Did::Started(OUT, capture, _) if capture == cable))
        .unwrap_or_else(|| panic!("the speakers' lane starts on the cable: {did:?}"));
    (stopped, started)
}

#[test]
fn the_speakers_lane_switched_on_onto_the_microphone_s_cable_takes_it_once_the_microphone_is_off() {
    // VB-Cable alone, and the speakers' lane off: the microphone plays into the cable.
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            microphone(),
            cable_in.clone(),
            cable_out.clone(),
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            output_enabled: false,
            ..StartOptions::default()
        },
    );
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    // A call is being recorded from it.
    h.record_from(&cable_out.id);
    assert_eq!(h.defaults(IN), all_roles(&cable_out.id));
    h.forget();
    // The user switches the speakers' lane on by picking the speakers.
    h.send(UiToAudio::SelectDevice {
        node_name: speakers().id,
        direction: OUT,
    });
    let did = h.did();
    let (stopped, started) = microphone_stopped_and_speakers_started(&did, &cable_in.id);
    assert!(
        stopped < started,
        "nothing captured from the cable while the microphone still plays into it: {did:?}"
    );
    let handed_back = did
        .iter()
        .position(|did| *did == Did::SetDefault(IN, microphone().id, Role::Console))
        .expect("the recording default goes back to the microphone");
    assert!(handed_back < started, "{did:?}");
    assert_eq!(
        did[stopped],
        Did::Stopped(IN, HAND_BACK_TAIL),
        "its tail plays into the cable while the recorders move, before anything captures it"
    );
    assert!(h.messages().contains(&AudioToUi::Error {
        direction: Some(IN),
        message: AudioError::NoVirtualInputDevice.to_string(),
    }));
}

#[test]
fn a_device_change_that_moves_the_speakers_onto_the_microphone_s_cable_stops_the_microphone_first()
{
    // FxSound's driver for the speakers, VB-Cable for the microphone — until the driver goes.
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            cable_in.clone(),
            cable_out.clone(),
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    h.record_from(&cable_out.id);
    h.forget();
    h.fake()
        .endpoints
        .retain(|endpoint| endpoint.id != fxsound().id);
    h.event(Event::Devices);
    let did = h.did();
    let (stopped, started) = microphone_stopped_and_speakers_started(&did, &cable_in.id);
    assert!(stopped < started, "{did:?}");
}

#[test]
fn while_the_original_fxsound_runs_the_output_lane_stands_aside_and_says_why() {
    let mut h = harness();
    h.fake().original = Some(r"C:\Program Files\FxSound LLC\FxSound\FxSound.exe".to_owned());
    h.start();
    assert_eq!(h.did(), [], "neither a default nor a stream");
    let messages = h.messages();
    assert!(messages.contains(&AudioToUi::Warning {
        direction: Some(OUT),
        message: crossfx_core::i18n::tr(ORIGINAL_FXSOUND_RUNNING),
    }));
    assert!(messages.contains(&AudioToUi::Attached {
        direction: OUT,
        node_name: Some(speakers().id),
    }));

    // It quits: the lane takes over.
    h.fake().original = None;
    h.tick(ORIGINAL_EVERY);
    let did = h.did();
    assert_eq!(
        did.first(),
        Some(&Did::Started(OUT, fxsound().id, speakers().id))
    );
    assert_eq!(did[1..], claimed(OUT, &fxsound().id));
}

#[test]
fn the_original_starting_while_crossfx_holds_the_default_is_left_the_default_without_a_fight() {
    // Its start shows at once, as its capture of its driver: a session on "FxSound Speakers". And
    // with no watch on the driver's sessions, on the next short beat of the process list.
    for watched in [true, false] {
        let mut h = harness();
        h.fake().sessions_refused = !watched;
        h.start();
        h.forget();
        h.fake().original = Some("FxSound.exe (process 12364)".to_owned());
        if watched {
            h.event(Event::Session(fxsound().id));
        } else {
            h.tick(ORIGINAL_EVERY);
        }
        assert_eq!(
            h.did(),
            [Did::Stopped(OUT, Duration::ZERO)],
            "stopped, and no default written: it is the original's now"
        );
        assert!(h.messages().contains(&AudioToUi::Warning {
            direction: Some(OUT),
            message: crossfx_core::i18n::tr(ORIGINAL_FXSOUND_RUNNING),
        }));
        // And nothing is handed back at the exit either.
        h.forget();
        h.engine.shutdown();
        assert_eq!(h.did(), []);
    }
}

#[test]
fn the_original_fxsound_is_never_looked_for_on_a_machine_without_its_driver() {
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![speakers(), microphone(), cable_in, cable_out],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    for _ in 0..300 {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert_eq!(h.fake().scans, 0, "it cannot run without its driver");
}

#[test]
fn the_process_list_is_read_rarely_while_the_original_s_start_would_show_by_itself() {
    let mut h = harness();
    h.start();
    assert_eq!(h.fake().scans, 1, "looked for once its driver is listed");
    assert_eq!(
        h.fake().watched,
        [fxsound().id],
        "and its driver's sessions watched"
    );
    // A minute in the tray, the lane playing: the fallback's two reads, no more.
    for _ in 0..300 {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert_eq!(
        h.fake().scans,
        3,
        "the start's look and two of the fallback's"
    );
    // An application starts playing into the driver: a session, and a look.
    h.event(Event::Session(fxsound().id));
    assert_eq!(h.fake().scans, 4);
    // A session on another endpoint is no news of the original's.
    h.event(Event::Session(speakers().id));
    assert_eq!(h.fake().scans, 4);

    // While it runs, it is looked at on the short beat — its process watched, at no cost — and
    // its quitting is seen there.
    h.tick(ORIGINAL_EVERY);
    h.fake().original = Some("FxSound.exe (process 12364)".to_owned());
    h.event(Event::Session(fxsound().id));
    assert!(h.engine.original.is_some());
    let before = h.fake().scans;
    h.tick(ORIGINAL_EVERY);
    assert_eq!(h.fake().scans, before + 1);
    h.fake().original = None;
    h.tick(ORIGINAL_EVERY);
    assert!(h.engine.original.is_none());
}

#[test]
fn sessions_opened_on_the_driver_one_after_another_have_the_process_list_read_once_a_beat() {
    let mut h = harness();
    h.start();
    let scans = h.fake().scans;
    // A program that opens a session of its own for every sound it plays: fifty in a second.
    for _ in 0..50 {
        h.now += Duration::from_millis(20);
        h.event(Event::Session(fxsound().id));
    }
    assert_eq!(h.fake().scans, scans + 1, "read at the first, not at each");
    // The original starting among them is still found on the beat after that first look.
    h.fake().original = Some("FxSound.exe (process 12364)".to_owned());
    h.event(Event::Session(fxsound().id));
    assert!(h.engine.original.is_none());
    h.tick(ORIGINAL_EVERY);
    assert!(h.engine.original.is_some());
    assert_eq!(h.fake().scans, scans + 2);
}

#[test]
fn sessions_out_of_step_with_the_beat_have_the_process_list_read_once_a_beat_too() {
    // A session every 330 ms, or every 130 ms, with the supervisor's ticks between them: neither
    // pace divides the beat, so a session comes just after the look a waiting one had on it.
    for period in [Duration::from_millis(330), Duration::from_millis(130)] {
        let mut h = harness();
        h.start();
        let start = h.now;
        let end = start + Duration::from_secs(20);
        let mut scans = h.fake().scans;
        let mut reads = Vec::new();
        let mut next_tick = start + SUPERVISOR_PERIOD;
        let mut next_session = start + period;
        while next_tick.min(next_session) <= end {
            if next_session < next_tick {
                h.now = next_session;
                h.event(Event::Session(fxsound().id));
                next_session += period;
            } else {
                let by = next_tick - h.now;
                h.tick(by);
                next_tick += SUPERVISOR_PERIOD;
            }
            if h.fake().scans > scans {
                scans = h.fake().scans;
                reads.push(h.now - start);
            }
        }
        let gaps: Vec<Duration> = reads.windows(2).map(|pair| pair[1] - pair[0]).collect();
        assert!(
            gaps.iter().all(|&gap| gap >= ORIGINAL_EVERY),
            "{period:?}: no two reads within a beat, read at {reads:?}"
        );
        // And on every beat: the original starting among them is found within one.
        assert!(
            gaps.iter()
                .all(|&gap| gap <= ORIGINAL_EVERY + SUPERVISOR_PERIOD),
            "{period:?}: read at {reads:?}"
        );
        assert!(reads.len() >= 9, "{period:?}: read at {reads:?}");
    }
}

#[test]
fn a_default_moved_onto_the_driver_by_another_program_has_the_original_looked_for_at_once() {
    // The power is off: CrossFX holds no default, and its process list is read on the fallback.
    let mut h = harness_with(
        vec![speakers(), headphones(), fxsound(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            want_default: false,
            ..StartOptions::default()
        },
    );
    h.start();
    let scans = h.fake().scans;
    // The original starts and claims its driver.
    h.fake().original = Some("FxSound.exe (process 12364)".to_owned());
    h.fake().defaults.output = playback_on(&fxsound().id, &speakers().id);
    h.burst(playback_default_changed(&fxsound().id));
    assert_eq!(h.fake().scans, scans + 1, "looked for at the first move");
    assert!(h.engine.original.is_some());
    // It quits, handing the default back to the headphones it played to: not the user's pick.
    h.fake().defaults.output = playback_on(&headphones().id, &speakers().id);
    h.burst(playback_default_changed(&headphones().id));
    assert!(
        !h.messages()
            .iter()
            .any(|message| matches!(message, AudioToUi::DesktopPick { .. })),
        "the original's hand-back is its own"
    );
}

#[test]
fn an_original_taken_to_run_is_let_go_of_with_its_driver() {
    let mut h = harness();
    h.fake().original = Some("FxSound.exe (process 12364)".to_owned());
    h.start();
    assert!(h.engine.original.is_some());
    // Its driver is uninstalled: without it the original cannot run.
    h.fake()
        .endpoints
        .retain(|endpoint| endpoint.id != fxsound().id);
    h.event(Event::Devices);
    assert!(h.engine.original.is_none());
    assert!(
        h.fake().watched.is_empty(),
        "nothing of the driver's left to watch"
    );
}

#[test]
fn a_device_the_desktop_picks_is_the_users_pick_and_the_default_is_taken_back() {
    let mut h = harness_with(
        vec![speakers(), headphones(), fxsound(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    // CrossFX's own writes come back first, and are no pick.
    for &role in Role::claimed_by(OUT) {
        h.event(Event::DefaultChanged {
            direction: OUT,
            role,
            id: Some(fxsound().id),
        });
    }
    h.forget();
    // The sound settings pick the headphones.
    for role in [Role::Console, Role::Multimedia] {
        h.fake().defaults.output.set(role, Some(headphones().id));
        h.event(Event::DefaultChanged {
            direction: OUT,
            role,
            id: Some(headphones().id),
        });
    }
    let messages = h.messages();
    assert_eq!(
        messages
            .iter()
            .filter(|message| matches!(message, AudioToUi::DesktopPick { .. }))
            .collect::<Vec<_>>(),
        [&AudioToUi::DesktopPick {
            direction: OUT,
            node_name: headphones().id,
            in_apo_mode: false,
        }]
    );
    let did = h.did();
    assert_eq!(
        did[..2],
        [
            Did::Stopped(OUT, Duration::ZERO),
            Did::Started(OUT, fxsound().id, headphones().id)
        ],
        "moved, the default kept on the virtual device in between: {did:?}"
    );
    assert_eq!(
        did[2..],
        [
            Did::SetDefault(OUT, fxsound().id, Role::Console),
            Did::SetDefault(OUT, fxsound().id, Role::Multimedia),
        ],
        "and the two roles the desktop moved are taken back"
    );
    // Given back at the end to the device the user picked last.
    h.forget();
    h.engine.shutdown();
    assert_eq!(
        h.defaults(OUT).get(Role::Console),
        Some(headphones().id.as_str())
    );
    assert_eq!(
        h.defaults(OUT).get(Role::Multimedia),
        Some(headphones().id.as_str())
    );
}

#[test]
fn with_a_ranking_a_desktop_pick_moves_nothing() {
    let mut h = harness_with(
        vec![speakers(), headphones(), fxsound(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            output_priority: DevicePriority {
                names: vec![speakers().id],
                new_devices_first: false,
            },
            ..StartOptions::default()
        },
    );
    h.start();
    h.forget();
    h.fake()
        .defaults
        .output
        .set(Role::Multimedia, Some(headphones().id));
    h.event(Event::DefaultChanged {
        direction: OUT,
        role: Role::Multimedia,
        id: Some(headphones().id),
    });
    assert_eq!(h.did(), []);
    assert!(
        !h.messages()
            .iter()
            .any(|message| matches!(message, AudioToUi::DesktopPick { .. }))
    );
    // Nor is the default taken back however often the rules run after it: the ranking decides
    // the lane's device, and the user decided the default.
    h.event(Event::Devices);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(h.did(), []);
    h.engine.shutdown();
    assert_eq!(
        h.defaults(OUT).get(Role::Multimedia),
        Some(headphones().id.as_str()),
        "and it is not written over at the exit"
    );
}

/// A headset's microphone, for calls: what a user may record calls from instead of CrossFX.
fn headset_microphone() -> Endpoint {
    Endpoint {
        enumerator: "USB".to_owned(),
        ..endpoint(
            "{0.0.1.00000000}.{fifine-mic}",
            IN,
            "Микрофон (3- fifine Microphone)",
            "Микрофон",
            "3- fifine Microphone",
        )
    }
}

/// A USB headset's headphones, plugged in during a test.
fn usb_headset() -> Endpoint {
    Endpoint {
        enumerator: "USB".to_owned(),
        form_factor: Some(3),
        ..endpoint(
            "{0.0.0.00000000}.{usb-headset}",
            OUT,
            "Наушники (USB Headset)",
            "Наушники",
            "USB Headset",
        )
    }
}

/// Windows making `id` the default for the playback roles the output lane holds.
fn playback_default_changed(id: &str) -> impl Iterator<Item = Event> + '_ {
    Role::claimed_by(OUT)
        .iter()
        .map(move |&role| Event::DefaultChanged {
            direction: OUT,
            role,
            id: Some(id.to_owned()),
        })
}

/// What the engine did and said when `usb_headset()` was plugged in and Windows made it the
/// default: the notifications in one burst, or the device's apart from its default's.
fn plug_in_the_headset(one_burst: bool) -> (Vec<Did>, Vec<AudioToUi>, Defaults) {
    let mut h = harness();
    h.start();
    h.forget();
    h.fake().endpoints.push(usb_headset());
    for &role in Role::claimed_by(OUT) {
        h.fake().defaults.output.set(role, Some(usb_headset().id));
    }
    let headset = usb_headset().id;
    if one_burst {
        h.burst(std::iter::once(Event::Devices).chain(playback_default_changed(&headset)));
    } else {
        h.event(Event::Devices);
        h.burst(playback_default_changed(&headset));
    }
    h.tick(SUPERVISOR_PERIOD);
    (h.did(), h.messages(), h.defaults(OUT))
}

#[test]
fn a_device_plugged_in_and_made_the_default_in_one_burst_is_followed_as_when_the_two_come_apart() {
    let (apart, _, apart_defaults) = plug_in_the_headset(false);
    let (burst, messages, defaults) = plug_in_the_headset(true);
    assert_eq!(burst, apart, "the same physical event, the same outcome");
    assert_eq!(defaults, apart_defaults);
    assert!(
        burst.contains(&Did::Started(OUT, fxsound().id, usb_headset().id)),
        "{burst:?}"
    );
    assert!(messages.contains(&AudioToUi::DesktopPick {
        direction: OUT,
        node_name: usb_headset().id,
        in_apo_mode: false,
    }));
    assert_eq!(
        defaults,
        playback_on(&fxsound().id, &speakers().id),
        "the playback roles are CrossFX's again: the headset is heard through it"
    );
}

#[test]
fn a_default_on_an_endpoint_not_readable_yet_waits_for_it_and_is_never_left_with_the_user() {
    let mut h = harness();
    h.start();
    h.forget();
    // Windows makes the headset the default before its property store can be read: the list
    // the engine reads does not have it yet.
    for &role in Role::claimed_by(OUT) {
        h.fake().defaults.output.set(role, Some(usb_headset().id));
    }
    let headset = usb_headset().id;
    h.burst(playback_default_changed(&headset));
    assert_eq!(h.did(), [], "neither followed nor taken back");
    let claim = h
        .engine
        .lanes
        .output
        .claim
        .as_ref()
        .expect("the claim stands");
    assert!(!claim.has_yielded(Role::Console) && !claim.has_yielded(Role::Multimedia));
    // A moment later it can be read: the next read finds it, and the pick is followed.
    h.fake().endpoints.push(usb_headset());
    h.tick(SUPERVISOR_PERIOD);
    assert!(h.messages().contains(&AudioToUi::DesktopPick {
        direction: OUT,
        node_name: usb_headset().id,
        in_apo_mode: false,
    }));
    assert_eq!(h.defaults(OUT), playback_on(&fxsound().id, &speakers().id));

    // One that never becomes readable is let go of once its wait is up: never yielded, and the
    // endpoints are no longer read on every tick for it.
    let mut h = harness();
    h.start();
    let ghost = "{0.0.0.00000000}.{never-readable}";
    for &role in Role::claimed_by(OUT) {
        h.fake().defaults.output.set(role, Some(ghost.to_owned()));
    }
    h.burst(playback_default_changed(ghost));
    for _ in 0..=(PICK_WAIT.as_millis() / SUPERVISOR_PERIOD.as_millis()) {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert!(h.engine.pending.output.is_empty());
    let claim = h
        .engine
        .lanes
        .output
        .claim
        .as_ref()
        .expect("the claim stands");
    assert!(!claim.has_yielded(Role::Console) && !claim.has_yielded(Role::Multimedia));
}

#[test]
fn windows_moving_a_default_off_a_device_that_went_is_no_pick_and_the_saved_device_stays() {
    let mut h = harness_with(
        vec![speakers(), headphones(), fxsound(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    // The user listens on the headphones, picked in CrossFX.
    h.send(UiToAudio::SelectDevice {
        node_name: headphones().id,
        direction: OUT,
    });
    h.forget();
    // "FxSound Speakers" is disabled, and Windows moves the playback roles to the speakers.
    h.fake()
        .endpoints
        .retain(|endpoint| endpoint.id != fxsound().id);
    for &role in Role::claimed_by(OUT) {
        h.fake().defaults.output.set(role, Some(speakers().id));
    }
    let to = speakers().id;
    h.burst(std::iter::once(Event::Devices).chain(playback_default_changed(&to)));
    assert!(
        !h.messages()
            .iter()
            .any(|message| matches!(message, AudioToUi::DesktopPick { .. })),
        "Windows' fallback is not the user's pick"
    );
    assert_eq!(h.engine.memory.output.user_selected, headphones().id);
    // It comes back: the lane plays where the user picked, not where Windows fell back to.
    h.fake().endpoints.push(fxsound());
    h.forget();
    h.event(Event::Devices);
    assert_eq!(
        h.did().first(),
        Some(&Did::Started(OUT, fxsound().id, headphones().id)),
        "{:?}",
        h.did()
    );
}

/// The power off, the original FxSound not running — installed or not (review R2: 1.0 gave it back
/// in both cases, and Windows' fallback is no program's pick, K8's "never move that default" being
/// the original's own default).
#[test]
fn a_fallback_onto_fxsound_s_driver_with_the_power_off_is_given_back_rather_than_left_silent() {
    for original_installed in [false, true] {
        a_fallback_onto_fxsound_s_driver_is_given_back(original_installed);
    }
}

fn a_fallback_onto_fxsound_s_driver_is_given_back(original_installed: bool) {
    // The power is off: the lane plays nothing, the default is on the headphones.
    let mut h = harness_with(
        vec![speakers(), headphones(), fxsound(), microphone()],
        all_roles(&headphones().id),
        all_roles(&microphone().id),
        &StartOptions {
            want_default: false,
            ..StartOptions::default()
        },
    );
    h.fake().scan.install.original_installed = original_installed;
    h.start();
    h.forget();
    // They are unplugged, and Windows falls back to the endpoint last made the default before
    // them: FxSound's driver, which nothing captures now.
    h.fake()
        .endpoints
        .retain(|endpoint| endpoint.id != headphones().id);
    h.fake().defaults.output = all_roles(&fxsound().id);
    let to = fxsound().id;
    h.burst(
        std::iter::once(Event::Devices).chain(Role::ALL.into_iter().map(|role| {
            Event::DefaultChanged {
                direction: OUT,
                role,
                id: Some(to.clone()),
            }
        })),
    );
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(
        h.defaults(OUT),
        all_roles(&speakers().id),
        "original installed {original_installed}: given back to a device that plays"
    );
    assert!(
        !h.messages()
            .iter()
            .any(|message| matches!(message, AudioToUi::DesktopPick { .. }))
    );
}

/// The original FxSound installed and not running (K8, §4.5's window): a role that falls off its
/// device onto another FxSound endpoint — its device under a new id — or onto an FxSound endpoint
/// that arrives with the move — its installer creating the device again — is the original's
/// default, and stays where Windows put it. Not installed, both are given back (review R2).
#[test]
fn with_the_original_installed_its_device_under_a_new_id_keeps_the_default() {
    let new_id = || {
        let mut endpoint = fxsound();
        endpoint.id = "{0.0.0.00000000}.{f5f5f5f5}".to_owned();
        endpoint
    };
    for original_installed in [true, false] {
        for arrives in [false, true] {
            let mut listed = vec![speakers(), fxsound(), microphone()];
            if !arrives {
                listed.push(new_id());
            }
            let (from, to) = if arrives {
                (speakers().id, new_id())
            } else {
                (fxsound().id, new_id())
            };
            let mut h = harness_with(
                listed,
                all_roles(&from),
                all_roles(&microphone().id),
                &StartOptions {
                    want_default: false,
                    ..StartOptions::default()
                },
            );
            h.fake().scan.install.original_installed = original_installed;
            h.start();
            h.tick(PICK_WAIT + REPAIR_PATIENCE);
            h.forget();
            if arrives {
                // The original's installer: the old device and the speakers' role go, the new
                // device comes, Windows gives it every role.
                h.fake()
                    .endpoints
                    .retain(|endpoint| endpoint.id != speakers().id);
                h.fake().endpoints.push(to.clone());
                h.fake().endpoints.push(headphones());
            } else {
                h.fake()
                    .endpoints
                    .retain(|endpoint| endpoint.id != fxsound().id);
                h.fake().endpoints.push(headphones());
            }
            h.fake().defaults.output = all_roles(&to.id);
            let id = to.id.clone();
            h.burst(
                std::iter::once(Event::Devices).chain(Role::ALL.into_iter().map(|role| {
                    Event::DefaultChanged {
                        direction: OUT,
                        role,
                        id: Some(id.clone()),
                    }
                })),
            );
            h.tick(SUPERVISOR_PERIOD);
            h.tick(REPAIR_PATIENCE);
            let label = format!("installed {original_installed}, arrives {arrives}");
            if original_installed {
                assert_eq!(h.defaults(OUT), all_roles(&to.id), "{label}: {:?}", h.did());
            } else {
                assert_ne!(
                    h.defaults(OUT).get(Role::Console),
                    Some(to.id.as_str()),
                    "{label}: given back: {:?}",
                    h.did()
                );
            }
        }
    }
}

#[test]
fn a_virtual_device_renamed_in_the_sound_settings_is_still_the_device_the_lanes_stand_on() {
    // A ranking decides the speakers' device, so the user's own pick of a default is theirs: the
    // claim on FxSound's driver yields it, and must stand.
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            headphones(),
            fxsound(),
            microphone(),
            cable_in.clone(),
            cable_out,
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            output_priority: DevicePriority {
                names: vec![speakers().id],
                new_devices_first: false,
            },
            ..StartOptions::default()
        },
    );
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    h.fake()
        .defaults
        .output
        .set(Role::Multimedia, Some(headphones().id));
    h.event(Event::DefaultChanged {
        direction: OUT,
        role: Role::Multimedia,
        id: Some(headphones().id),
    });
    h.forget();
    // "FxSound Speakers" renamed "Music", and "CABLE Input" "Voice": the same endpoints.
    for endpoint in &mut h.fake().endpoints {
        if endpoint.id == fxsound().id {
            endpoint.friendly_name = "Music (FxSound Audio Enhancer)".to_owned();
            endpoint.description = "Music".to_owned();
        } else if endpoint.id == cable_in.id {
            endpoint.friendly_name = "Voice (VB-Audio Virtual Cable)".to_owned();
            endpoint.description = "Voice".to_owned();
        }
    }
    // Nothing reads the rename until the endpoints are read again for something else.
    h.event(Event::Devices);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(
        h.did(),
        [],
        "neither lane handed its default back, stopped or claimed again"
    );
    assert!(
        !h.messages()
            .iter()
            .any(|message| matches!(message, AudioToUi::RememberedDefault { .. }))
    );
    assert_eq!(
        h.defaults(OUT).get(Role::Multimedia),
        Some(headphones().id.as_str()),
        "the role the user took stays theirs"
    );
    assert_eq!(
        h.engine
            .lanes
            .output
            .virtual_device
            .as_ref()
            .map(|device| device.name.as_str()),
        Some("Music (FxSound Audio Enhancer)"),
        "the new name is the one the log uses"
    );
}

#[test]
fn calls_the_user_moves_while_crossfx_holds_them_stay_where_they_were_put() {
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            headset_microphone(),
            cable_in,
            cable_out.clone(),
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    for &role in Role::claimed_by(IN) {
        h.event(Event::DefaultChanged {
            direction: IN,
            role,
            id: Some(cable_out.id.clone()),
        });
    }
    h.forget();
    // A call application's microphone, picked in the sound settings.
    h.fake()
        .defaults
        .input
        .set(Role::Communications, Some(headset_microphone().id));
    h.event(Event::DefaultChanged {
        direction: IN,
        role: Role::Communications,
        id: Some(headset_microphone().id),
    });
    // A device comes and goes, and the rules run again; so does a supervisor tick.
    h.event(Event::Devices);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(
        h.did(),
        [],
        "calls are not taken back, and the microphone never moved"
    );
    assert!(
        !h.messages()
            .iter()
            .any(|message| matches!(message, AudioToUi::DesktopPick { .. })),
        "calls are not where the lane records"
    );
    h.engine.shutdown();
    assert_eq!(
        h.defaults(IN).get(Role::Communications),
        Some(headset_microphone().id.as_str())
    );
    assert_eq!(
        h.defaults(IN).get(Role::Multimedia),
        Some(microphone().id.as_str())
    );
}

#[test]
fn the_playback_roles_go_back_to_the_device_the_user_picked_in_crossfx() {
    let mut defaults = all_roles(&speakers().id);
    defaults.set(Role::Communications, Some(microphone_speakers().id));
    let mut h = harness_with(
        vec![
            speakers(),
            headphones(),
            microphone_speakers(),
            fxsound(),
            microphone(),
        ],
        defaults,
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: headphones().id,
        direction: OUT,
    });
    assert_eq!(
        h.engine.lanes.output.attachment(),
        Some(headphones().id.as_str())
    );
    h.engine.shutdown();
    let after = h.defaults(OUT);
    assert_eq!(
        after.get(Role::Console),
        Some(headphones().id.as_str()),
        "where the user listened through CrossFX, as the original gives it back"
    );
    assert_eq!(after.get(Role::Multimedia), Some(headphones().id.as_str()));
    assert_eq!(
        after.get(Role::Communications),
        Some(microphone_speakers().id.as_str()),
        "calls where they went before"
    );
}

/// The speakers of a USB microphone, as this machine's fifine has them: the communications
/// default the original FxSound left alone.
fn microphone_speakers() -> Endpoint {
    Endpoint {
        enumerator: "USB".to_owned(),
        ..endpoint(
            "{0.0.0.00000000}.{9acba1b5}",
            OUT,
            "Динамики (3- fifine Microphone)",
            "Динамики",
            "3- fifine Microphone",
        )
    }
}

#[test]
fn the_record_is_written_before_a_claim_s_first_write_and_struck_after_its_hand_back() {
    let mut h = harness();
    h.start();
    let all = h.did_all();
    let recorded = all
        .iter()
        .position(|did| *did == Did::Recorded(Some(fxsound().id), None))
        .expect("the claim is recorded");
    let first_write = all
        .iter()
        .position(|did| matches!(did, Did::SetDefault(..)))
        .expect("the claim writes");
    assert!(recorded < first_write, "{all:?}");
    h.forget();
    h.engine.shutdown();
    let all = h.did_all();
    let last_write = all
        .iter()
        .rposition(|did| matches!(did, Did::SetDefault(..)))
        .expect("the hand-back writes");
    let struck = all
        .iter()
        .position(|did| *did == Did::Recorded(None, None))
        .expect("the claim is struck out");
    assert!(struck > last_write, "{all:?}");
    assert_eq!(h.fake().record, PerDirection::default());
}

#[test]
fn a_cable_the_user_made_their_default_is_never_taken_for_one_a_killed_run_left() {
    // FxSound's driver for the speakers, VB-Cable for the microphone — and "CABLE Output" the
    // user's own default recording device, which they record the desktop with. The input lane is
    // detached, as it is at every start until a microphone is picked. At the start nothing tells
    // their default from one Windows put there; CrossFX never held either, and repairs neither.
    let [cable_in, cable_out] = cable();
    let endpoints = vec![
        speakers(),
        fxsound(),
        microphone(),
        cable_in.clone(),
        cable_out.clone(),
    ];
    let mut h = harness_with(
        endpoints.clone(),
        all_roles(&speakers().id),
        all_roles(&cable_out.id),
        &StartOptions::default(),
    );
    h.start();
    for _ in 0..=(REPAIR_PATIENCE.as_millis() / SUPERVISOR_PERIOD.as_millis()) {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert!(
        !h.did()
            .iter()
            .any(|did| matches!(did, Did::SetDefault(IN, ..))),
        "the user's recording default is theirs"
    );
    assert_eq!(h.defaults(IN), all_roles(&cable_out.id));

    // The same machine after a run that was killed holding the microphone's default there: the
    // record says so, and it is given back.
    let mut h = harness_recorded(
        endpoints,
        all_roles(&speakers().id),
        all_roles(&cable_out.id),
        &StartOptions::default(),
        PerDirection {
            output: None,
            input: Some(cable_out.id.clone()),
        },
    );
    h.start();
    for _ in 0..=(REPAIR_PATIENCE.as_millis() / SUPERVISOR_PERIOD.as_millis()) {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert_eq!(h.defaults(IN), all_roles(&microphone().id));
    assert_eq!(h.fake().record.input, None, "and struck from the record");
}

/// The names of the devices the GUI was last offered.
fn offered(h: &Harness) -> Vec<String> {
    h.engine
        .devices()
        .into_iter()
        .map(|device| device.name)
        .collect()
}

/// Whether `messages` say that `name` was the default from before CrossFX, for the settings to
/// keep.
fn remembered(messages: &[AudioToUi], name: &str) -> bool {
    messages.iter().any(|message| {
        matches!(message, AudioToUi::RememberedDefault { node_name, .. } if node_name == name)
    })
}

#[test]
fn a_cable_the_user_plays_into_is_a_device_the_lane_plays_to_and_their_default_comes_back_there() {
    // FxSound's driver and VB-Cable; the user plays everything into "CABLE Input", which a
    // streaming program records from "CABLE Output" — and the settings remember "CABLE Input" as
    // their default from before CrossFX, which is what says it is theirs: its being the default
    // says nothing, Windows giving a cable it has just installed every role by itself.
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            cable_in.clone(),
            cable_out.clone(),
        ],
        all_roles(&cable_in.id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    assert_eq!(
        h.did().first(),
        Some(&Did::Started(OUT, fxsound().id, speakers().id)),
        "before the app has spoken nothing says the cable is the user's: the speakers, not silence"
    );
    assert!(!remembered(&h.messages(), &cable_in.id));
    h.forget();
    // The app's first word: the default from before CrossFX, as the settings keep it.
    h.send(UiToAudio::SeedRememberedDefaults {
        output: cable_in.id.clone(),
        input: String::new(),
    });
    assert_eq!(
        h.did(),
        [
            Did::Stopped(OUT, Duration::ZERO),
            Did::Started(OUT, fxsound().id, cable_in.id.clone())
        ],
        "the lane plays into the cable, as the original would"
    );
    let devices = offered(&h);
    assert!(devices.contains(&cable_in.id) && devices.contains(&cable_out.id));
    assert!(!devices.contains(&fxsound().id));
    // The microphone is not mixed into the user's cable: with no other, it has none, and is told
    // the cable is in use rather than missing.
    h.forget();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    assert!(
        !h.did()
            .iter()
            .any(|did| matches!(did, Did::Started(IN, ..) | Did::SetDefault(IN, ..))),
        "{:?}",
        h.did()
    );
    assert!(h.messages().contains(&AudioToUi::Error {
        direction: Some(IN),
        message: AudioError::VirtualInputDeviceInUse.to_string(),
    }));
    // Given back where it was.
    h.engine.shutdown();
    assert_eq!(h.defaults(OUT), all_roles(&cable_in.id));
}

/// VB-Cable installed while CrossFX runs, and Windows giving it every role of both directions in
/// the same burst of notifications, as it gives a device just installed the first chance at the
/// default (module docs, "Whose default it is"); and a moment after.
fn windows_gives_a_new_cable_every_role(
    h: &mut Harness,
    cable_in: &Endpoint,
    cable_out: &Endpoint,
) {
    h.fake()
        .endpoints
        .extend([cable_in.clone(), cable_out.clone()]);
    h.fake().defaults.output = all_roles(&cable_in.id);
    h.fake().defaults.input = all_roles(&cable_out.id);
    let mut events = vec![Event::Devices];
    for (direction, id) in [(OUT, &cable_in.id), (IN, &cable_out.id)] {
        events.extend(Role::ALL.into_iter().map(|role| Event::DefaultChanged {
            direction,
            role,
            id: Some(id.clone()),
        }));
    }
    h.burst(events);
    h.tick(SUPERVISOR_PERIOD);
}

#[test]
fn a_cable_windows_makes_the_default_as_it_is_installed_is_no_pick_and_the_microphone_takes_it() {
    // FxSound's driver for the speakers, and the microphone's lane picked with no cable for it
    // yet — until the user installs VB-Cable, as the window tells them to. Whether the speakers'
    // lane follows the system's default or a ranking decides it, Windows' default is no pick.
    let [cable_in, cable_out] = cable();
    let ranked = StartOptions {
        output_priority: DevicePriority {
            names: vec![speakers().id],
            new_devices_first: false,
        },
        input_priority: DevicePriority {
            names: vec![microphone().id],
            new_devices_first: false,
        },
        ..StartOptions::default()
    };
    for options in [StartOptions::default(), ranked] {
        let mut h = harness_with(
            vec![speakers(), fxsound(), microphone()],
            all_roles(&speakers().id),
            all_roles(&microphone().id),
            &options,
        );
        h.start();
        h.send(UiToAudio::SelectDevice {
            node_name: microphone().id,
            direction: IN,
        });
        assert!(h.messages().contains(&AudioToUi::Error {
            direction: Some(IN),
            message: AudioError::NoVirtualInputDevice.to_string(),
        }));
        windows_gives_a_new_cable_every_role(&mut h, &cable_in, &cable_out);
        let messages = h.messages();
        assert!(
            !messages
                .iter()
                .any(|message| matches!(message, AudioToUi::DesktopPick { .. })),
            "{options:?}: Windows' default is not the user's pick: {messages:?}"
        );
        assert!(!remembered(&messages, &cable_in.id) && !remembered(&messages, &cable_out.id));
        assert_eq!(h.engine.memory.output.user_selected, "", "nothing picked");
        assert_eq!(
            h.engine.memory.input.user_selected,
            microphone().id,
            "the microphone the user picked stays theirs"
        );
        // The speakers' lane plays on to the speakers, and has the playback roles back; calls go
        // back to the speakers they were on.
        let output = h
            .engine
            .lanes
            .output
            .stream
            .as_ref()
            .map(|s| s.plan().clone());
        assert_eq!(
            output.map(|plan| (plan.capture, plan.render)),
            Some((fxsound().id, speakers().id))
        );
        assert_eq!(h.defaults(OUT), playback_on(&fxsound().id, &speakers().id));
        // The microphone has its cable at last, its recording default adopted where Windows put
        // it.
        assert_eq!(
            h.engine
                .lanes
                .input
                .claim
                .as_ref()
                .map(|c| c.endpoint.clone()),
            Some(cable_out.id.clone())
        );
        assert_eq!(h.defaults(IN), all_roles(&cable_out.id));
        assert_eq!(
            h.engine.lanes.input.attachment(),
            Some(microphone().id.as_str())
        );
        assert!(
            !messages
                .iter()
                .any(|message| matches!(message, AudioToUi::Error { .. }))
        );
        // Every default on a real device again at the exit.
        h.engine.shutdown();
        assert_eq!(h.defaults(OUT), all_roles(&speakers().id), "{options:?}");
        assert_eq!(h.defaults(IN), all_roles(&microphone().id), "{options:?}");
    }
}

/// Both lanes ranked, the speakers and the microphone first.
fn ranked_options() -> StartOptions {
    StartOptions {
        output_priority: DevicePriority {
            names: vec![speakers().id],
            new_devices_first: false,
        },
        input_priority: DevicePriority {
            names: vec![microphone().id],
            new_devices_first: false,
        },
        ..StartOptions::default()
    }
}

#[test]
fn a_second_cable_windows_makes_the_default_leaves_the_user_s_cable_theirs() {
    // VB-Cable has long been there, and the user sends every playback role to "CABLE Input" for
    // a streaming program; picking the microphone then says that cable is in use, and the user
    // installs Cable A for it, as the notice asks. Windows gives Cable A every role as it
    // arrives: its placement, which takes nothing of the user's.
    let [cable_in, cable_out] = cable();
    let [a_in, a_out] = cable_a();
    for options in [StartOptions::default(), ranked_options()] {
        for pick_microphone in [false, true] {
            let mut h = harness_with(
                vec![
                    speakers(),
                    fxsound(),
                    microphone(),
                    cable_in.clone(),
                    cable_out.clone(),
                ],
                all_roles(&speakers().id),
                all_roles(&microphone().id),
                &options,
            );
            h.start();
            h.send(UiToAudio::SeedRememberedDefaults {
                output: speakers().id,
                input: microphone().id,
            });
            h.tick(PICK_WAIT + SUPERVISOR_PERIOD);
            h.fake().defaults.output = all_roles(&cable_in.id);
            h.burst(Role::ALL.into_iter().map(|role| Event::DefaultChanged {
                direction: OUT,
                role,
                id: Some(cable_in.id.clone()),
            }));
            h.tick(SUPERVISOR_PERIOD);
            let label = format!("{options:?}, microphone picked: {pick_microphone}");
            if pick_microphone {
                h.send(UiToAudio::SelectDevice {
                    node_name: microphone().id,
                    direction: IN,
                });
                assert!(
                    h.messages().contains(&AudioToUi::Error {
                        direction: Some(IN),
                        message: AudioError::VirtualInputDeviceInUse.to_string(),
                    }),
                    "{label}"
                );
            }
            let defaults = h.defaults(OUT);
            let users_cables = h.engine.users_cables.clone();
            assert_eq!(
                users_cables.output.get(Role::Communications),
                Some(cable_in.id.as_str()),
                "{label}: the user's cable is recorded"
            );
            h.tick(PICK_WAIT);
            windows_gives_a_new_cable_every_role(&mut h, &a_in, &a_out);
            assert_eq!(
                h.defaults(OUT),
                defaults,
                "{label}: the playback roles go back where they were"
            );
            assert_eq!(h.engine.users_cables, users_cables, "{label}");
            assert_eq!(h.fake().users_cables, users_cables, "{label}: the record");
            if pick_microphone {
                // The microphone takes the cable just installed for it, never the user's.
                assert_eq!(
                    h.engine
                        .lanes
                        .input
                        .claim
                        .as_ref()
                        .map(|claim| claim.endpoint.clone()),
                    Some(a_out.id.clone()),
                    "{label}"
                );
                assert_eq!(h.defaults(IN), all_roles(&a_out.id), "{label}");
                h.engine.shutdown();
                assert_eq!(h.defaults(IN), all_roles(&microphone().id), "{label}");
            }
        }
    }
}

#[test]
fn a_cable_windows_made_the_default_while_no_crossfx_ran_leaves_the_user_s_cable_theirs() {
    // The record says the user had every playback role on "CABLE Input"; Cable A was installed
    // while CrossFX was not running, and Windows gave it every role.
    let [cable_in, cable_out] = cable();
    let [a_in, a_out] = cable_a();
    let users_cables = PerDirection {
        output: all_roles(&cable_in.id),
        input: Defaults::default(),
    };
    let mut h = harness_kept(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            cable_in.clone(),
            cable_out.clone(),
            a_in.clone(),
            a_out.clone(),
        ],
        all_roles(&a_in.id),
        all_roles(&microphone().id),
        &ranked_options(),
        PerDirection::default(),
        users_cables.clone(),
    );
    h.start();
    h.send(UiToAudio::SeedRememberedDefaults {
        output: speakers().id,
        input: microphone().id,
    });
    h.tick(REPAIR_PATIENCE + SUPERVISOR_PERIOD);
    assert_eq!(h.engine.users_cables, users_cables, "the record is kept");
    assert_eq!(
        h.defaults(OUT).get(Role::Communications),
        Some(cable_in.id.as_str()),
        "back on the user's cable"
    );
    // VB-Cable is the user's: the microphone takes Cable A.
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(
        h.engine
            .lanes
            .input
            .claim
            .as_ref()
            .map(|claim| claim.endpoint.clone()),
        Some(a_out.id.clone())
    );
}

#[test]
fn a_role_windows_moves_from_one_cable_it_installed_to_the_next_is_still_from_the_user_s_device() {
    // The power is off, so CrossFX holds no default and puts nothing back; VB-Cable is installed,
    // then Cable A, and Windows gives each every role in turn.
    let [cable_in, cable_out] = cable();
    let [a_in, a_out] = cable_a();
    let mut h = harness_with(
        vec![speakers(), fxsound(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            want_default: false,
            ..StartOptions::default()
        },
    );
    h.start();
    windows_gives_a_new_cable_every_role(&mut h, &cable_in, &cable_out);
    windows_gives_a_new_cable_every_role(&mut h, &a_in, &a_out);
    assert_eq!(h.did(), [], "nothing written with the power off");
    // The power on: the default from before CrossFX is the speakers, never a cable.
    h.forget();
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: true,
    });
    let messages = h.messages();
    assert!(
        messages.contains(&AudioToUi::RememberedDefault {
            direction: OUT,
            node_name: speakers().id,
        }),
        "{messages:?}"
    );
    assert!(!remembered(&messages, &cable_in.id) && !remembered(&messages, &a_in.id));
    h.engine.shutdown();
    assert_eq!(
        h.defaults(OUT).get(Role::Multimedia),
        Some(speakers().id.as_str())
    );
}

#[test]
fn a_cable_installed_while_the_microphone_runs_on_another_moves_neither_lane() {
    // The microphone runs on Cable A in a call; VB-Cable is installed meanwhile, and Windows
    // gives it every role.
    let [cable_in, cable_out] = cable();
    let [a_in, a_out] = cable_a();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            a_in.clone(),
            a_out.clone(),
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    h.record_from(&a_out.id);
    h.forget();
    windows_gives_a_new_cable_every_role(&mut h, &cable_in, &cable_out);
    assert!(
        !h.messages()
            .iter()
            .any(|message| matches!(message, AudioToUi::DesktopPick { .. }))
    );
    assert_eq!(h.engine.memory.input.user_selected, microphone().id);
    let streams = |h: &Harness| {
        h.engine
            .lanes
            .iter()
            .filter_map(|(_, lane)| lane.stream.as_ref())
            .map(|stream| (stream.plan().capture.clone(), stream.plan().render.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        streams(&h),
        [
            (fxsound().id, speakers().id),
            (microphone().id, a_in.id.clone())
        ],
        "the call still hears the user, and only the user: {:?}",
        h.did()
    );
    assert!(
        !h.did()
            .iter()
            .any(|did| matches!(did, Did::Started(..) | Did::Stopped(..))),
        "{:?}",
        h.did()
    );
    // Every role back where it was: the recorders on Cable A, the speakers' on FxSound's driver,
    // calls on the speakers.
    assert_eq!(h.defaults(IN), all_roles(&a_out.id));
    assert_eq!(h.defaults(OUT), playback_on(&fxsound().id, &speakers().id));
}

#[test]
fn defaults_found_on_a_cable_at_the_start_are_windows_and_the_cable_is_the_microphone_s() {
    // FxSound's driver, and VB-Cable installed before CrossFX started, with every default on it:
    // what Windows does with a device just installed, and nothing says the user wanted it.
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            cable_in.clone(),
            cable_out.clone(),
        ],
        all_roles(&cable_in.id),
        all_roles(&cable_out.id),
        &StartOptions::default(),
    );
    h.start();
    assert_eq!(
        h.did().first(),
        Some(&Did::Started(OUT, fxsound().id, speakers().id)),
        "the speakers are played to, not the cable"
    );
    assert!(!remembered(&h.messages(), &cable_in.id));
    // The microphone takes the cable: its recording roles adopted where Windows put them, and the
    // calls' default moved off the side the microphone plays into.
    h.forget();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    assert!(
        !h.messages()
            .iter()
            .any(|message| matches!(message, AudioToUi::Error { .. }))
    );
    assert_eq!(
        h.engine
            .lanes
            .input
            .claim
            .as_ref()
            .map(|c| c.endpoint.clone()),
        Some(cable_out.id.clone())
    );
    assert_eq!(
        h.did(),
        [Did::SetDefault(OUT, speakers().id, Role::Communications)],
        "nothing else to write: the recording roles are on the cable already"
    );
    assert_eq!(h.defaults(OUT), playback_on(&fxsound().id, &speakers().id));
    // At the exit every default is on a real device.
    h.engine.shutdown();
    assert_eq!(h.defaults(OUT), all_roles(&speakers().id));
    assert_eq!(h.defaults(IN), all_roles(&microphone().id));
}

#[test]
fn a_default_found_on_a_cable_the_start_could_not_list_yet_is_windows_once_it_is_listed() {
    // VB-Cable had every default before CrossFX started, but its endpoints are listed only by the
    // read after the first.
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![speakers(), fxsound(), microphone()],
        all_roles(&cable_in.id),
        all_roles(&cable_out.id),
        &StartOptions::default(),
    );
    h.start();
    h.fake()
        .endpoints
        .extend([cable_in.clone(), cable_out.clone()]);
    h.event(Event::Devices);
    h.forget();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    assert_eq!(
        h.engine
            .lanes
            .input
            .claim
            .as_ref()
            .map(|c| c.endpoint.clone()),
        Some(cable_out.id.clone()),
        "the cable is the microphone's: {:?}",
        h.messages()
    );
    assert_eq!(h.defaults(OUT), playback_on(&fxsound().id, &speakers().id));
    h.engine.shutdown();
    assert_eq!(h.defaults(OUT), all_roles(&speakers().id));
    assert_eq!(h.defaults(IN), all_roles(&microphone().id));
}

#[test]
fn on_a_machine_with_only_a_cable_a_default_windows_put_on_it_is_given_back_to_the_speakers() {
    // No FxSound driver: VB-Cable is the speakers' lane's device, and Windows made it the default
    // for every role as it was installed — nothing says the user did.
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            microphone(),
            cable_in.clone(),
            cable_out.clone(),
        ],
        all_roles(&cable_in.id),
        all_roles(&cable_out.id),
        &StartOptions::default(),
    );
    h.start();
    assert_eq!(
        h.did(),
        [Did::Started(OUT, cable_in.id.clone(), speakers().id)],
        "nothing to write: the playback roles are on the cable already"
    );
    assert!(
        h.did_all()
            .contains(&Did::Recorded(Some(cable_in.id.clone()), None)),
        "CrossFX holds them, and a run killed now leaves them for the next start to give back: {:?}",
        h.did_all()
    );
    assert!(!remembered(&h.messages(), &cable_in.id));
    let devices = offered(&h);
    assert!(!devices.contains(&cable_in.id) && !devices.contains(&cable_out.id));
    h.forget();
    h.engine.shutdown();
    assert_eq!(
        h.defaults(OUT),
        all_roles(&speakers().id),
        "given back to the speakers: no silence once CrossFX has quit"
    );
    assert_eq!(h.fake().record.output, None);
    assert_eq!(
        h.defaults(IN),
        all_roles(&microphone().id),
        "and the recording roles, which Windows put on the recording side of CrossFX's own cable \
         — where every recorder records the desktop's sound — are on the microphone again"
    );

    // The same while it runs, once the app has had its say: whatever records, records the
    // microphone, not the desktop.
    let mut h = harness_with(
        vec![
            speakers(),
            microphone(),
            cable_in.clone(),
            cable_out.clone(),
        ],
        all_roles(&cable_in.id),
        all_roles(&cable_out.id),
        &StartOptions::default(),
    );
    h.start();
    h.forget();
    h.send(UiToAudio::SeedRememberedDefaults {
        output: String::new(),
        input: String::new(),
    });
    assert_eq!(h.did(), every_role(IN, &microphone().id), "{:?}", h.did());
    assert_eq!(
        h.defaults(OUT),
        all_roles(&cable_in.id),
        "the playback roles are CrossFX's, and calls heard through it"
    );
}

#[test]
fn a_cable_s_default_is_the_user_s_once_it_moves_there_after_the_cable_has_arrived() {
    // VB-Cable installed while CrossFX runs, and the playback default moved onto it in the burst
    // of its arrival, a moment later, or once the cable has been there a while: only the last is
    // the user making it their default. The speakers' lane follows the system's default.
    let [cable_in, cable_out] = cable();
    for after in [Duration::ZERO, PICK_WAIT / 2, PICK_WAIT + SUPERVISOR_PERIOD] {
        let mut h = harness();
        h.start();
        h.fake()
            .endpoints
            .extend([cable_in.clone(), cable_out.clone()]);
        h.event(Event::Devices);
        if !after.is_zero() {
            h.tick(after);
        }
        h.forget();
        for &role in Role::claimed_by(OUT) {
            h.fake()
                .defaults
                .output
                .set(role, Some(cable_in.id.clone()));
        }
        h.burst(playback_default_changed(&cable_in.id));
        h.tick(SUPERVISOR_PERIOD);
        let picked = after > PICK_WAIT;
        let messages = h.messages();
        assert_eq!(
            messages.contains(&AudioToUi::DesktopPick {
                direction: OUT,
                node_name: cable_in.id.clone(),
                in_apo_mode: false,
            }),
            picked,
            "{after:?}: {messages:?}"
        );
        assert_eq!(
            remembered(&messages, &cable_in.id),
            picked,
            "{after:?}: the user's own default is remembered, Windows' never"
        );
        let target = if picked { &cable_in.id } else { &speakers().id };
        assert_eq!(
            h.engine.lanes.output.attachment(),
            Some(target.as_str()),
            "{after:?}"
        );
        assert_eq!(
            h.defaults(OUT),
            playback_on(&fxsound().id, &speakers().id),
            "{after:?}: the playback roles are CrossFX's either way"
        );
        // The microphone mixes itself into no cable the user plays into, and says so; one Windows
        // made the default by itself is its own.
        h.send(UiToAudio::SelectDevice {
            node_name: microphone().id,
            direction: IN,
        });
        let in_use = h.messages().contains(&AudioToUi::Error {
            direction: Some(IN),
            message: AudioError::VirtualInputDeviceInUse.to_string(),
        });
        assert_eq!(in_use, picked, "{after:?}");
        assert_eq!(h.engine.lanes.input.claim.is_some(), !picked, "{after:?}");
        h.engine.shutdown();
        assert_eq!(
            h.defaults(OUT),
            playback_on(target, &speakers().id),
            "{after:?}: given back where the user listened"
        );
    }
}

#[test]
fn a_cable_s_recording_side_made_the_default_is_never_the_microphone_the_lane_follows() {
    // The microphone runs on VB-Cable, following the system's default; Cable A has long been
    // there, and the user makes "CABLE-A Output" the default for the program that records the
    // desktop with it.
    let [cable_in, cable_out] = cable();
    let [a_in, a_out] = cable_a();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            cable_in.clone(),
            cable_out.clone(),
            a_in,
            a_out.clone(),
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    h.record_from(&cable_out.id);
    h.tick(PICK_WAIT);
    h.forget();
    h.fake().defaults.input = all_roles(&a_out.id);
    h.burst(Role::ALL.into_iter().map(|role| Event::DefaultChanged {
        direction: IN,
        role,
        id: Some(a_out.id.clone()),
    }));
    h.tick(SUPERVISOR_PERIOD);
    assert!(
        !h.messages()
            .iter()
            .any(|message| matches!(message, AudioToUi::DesktopPick { .. })),
        "the microphone stays the user's"
    );
    assert_eq!(h.engine.memory.input.user_selected, microphone().id);
    assert_eq!(
        h.engine
            .lanes
            .input
            .stream
            .as_ref()
            .map(|stream| (stream.plan().capture.clone(), stream.plan().render.clone())),
        Some((microphone().id, cable_in.id.clone())),
        "never the recording side of a cable recorded in the microphone's place"
    );
    assert_eq!(h.did(), [], "and the recorders' default is theirs");
    // At the exit too.
    h.engine.shutdown();
    assert_eq!(h.defaults(IN), all_roles(&a_out.id));
}

#[test]
fn a_device_picked_on_the_desktop_with_the_power_off_is_where_the_lane_plays_once_it_is_on() {
    // The power is off: the lane holds no default, and the user picks the headphones in the sound
    // settings. The pick is theirs as much as with the power on (`docs/spec/12-audio-io.md` §21,
    // 4a), and the settings keep it.
    let mut h = harness_with(
        vec![speakers(), headphones(), fxsound(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            want_default: false,
            ..StartOptions::default()
        },
    );
    h.start();
    h.forget();
    for &role in Role::claimed_by(OUT) {
        h.fake().defaults.output.set(role, Some(headphones().id));
    }
    h.burst(playback_default_changed(&headphones().id));
    assert!(h.messages().contains(&AudioToUi::DesktopPick {
        direction: OUT,
        node_name: headphones().id,
        in_apo_mode: false,
    }));
    assert_eq!(h.did(), [], "nothing written with the power off");
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: true,
    });
    assert_eq!(
        h.did().first(),
        Some(&Did::Started(OUT, fxsound().id, headphones().id)),
        "{:?}",
        h.did()
    );
    h.engine.shutdown();
    assert_eq!(
        h.defaults(OUT),
        playback_on(&headphones().id, &speakers().id)
    );
}

#[test]
fn the_microphone_leaves_alone_a_cable_the_user_records_from_and_adopts_one_a_killed_run_left() {
    let [cable_in, cable_out] = cable();
    let machine = vec![
        speakers(),
        fxsound(),
        microphone(),
        cable_in.clone(),
        cable_out.clone(),
    ];
    // The user records the desktop from "CABLE Output": they made it their default recording
    // device while CrossFX ran, the cable having long been there.
    let mut h = harness_with(
        machine.clone(),
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    h.tick(PICK_WAIT);
    h.fake().defaults.input = all_roles(&cable_out.id);
    h.burst(Role::ALL.into_iter().map(|role| Event::DefaultChanged {
        direction: IN,
        role,
        id: Some(cable_out.id.clone()),
    }));
    h.forget();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    assert_eq!(h.did(), [], "{:?}", h.did());
    assert!(h.messages().contains(&AudioToUi::Error {
        direction: Some(IN),
        message: AudioError::VirtualInputDeviceInUse.to_string(),
    }));
    assert_eq!(h.defaults(IN), all_roles(&cable_out.id));

    // The same default found there at the start, with the settings remembering it as theirs from
    // before CrossFX: theirs as much.
    let mut h = harness_with(
        machine.clone(),
        all_roles(&speakers().id),
        all_roles(&cable_out.id),
        &StartOptions::default(),
    );
    h.start();
    h.send(UiToAudio::SeedRememberedDefaults {
        output: String::new(),
        input: cable_out.id.clone(),
    });
    h.forget();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    assert_eq!(h.did(), [], "{:?}", h.did());
    assert!(h.messages().contains(&AudioToUi::Error {
        direction: Some(IN),
        message: AudioError::VirtualInputDeviceInUse.to_string(),
    }));

    // A run of CrossFX was killed holding the microphone's default there: the record says so,
    // and the lane attached at the start adopts it, and gives it back at the end.
    let mut h = harness_recorded(
        machine,
        all_roles(&speakers().id),
        all_roles(&cable_out.id),
        &StartOptions::default(),
        PerDirection {
            output: None,
            input: Some(cable_out.id.clone()),
        },
    );
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    // The call it was killed in is still being recorded.
    h.record_from(&cable_out.id);
    assert!(
        h.did()
            .contains(&Did::Started(IN, microphone().id, cable_in.id.clone())),
        "{:?}",
        h.did()
    );
    h.engine.shutdown();
    assert_eq!(h.defaults(IN), all_roles(&microphone().id));
    assert_eq!(h.fake().record.input, None);
}

#[test]
fn a_cable_installed_while_the_speakers_follow_the_system_is_no_device_just_added_to_them() {
    // FxSound's driver for the speakers' lane, which follows the system's default with nothing
    // picked in CrossFX — the state after a fresh install. VB-Cable is installed meanwhile, for the
    // microphone.
    let [cable_in, cable_out] = cable();
    let mut h = harness();
    h.start();
    h.forget();
    h.fake()
        .endpoints
        .extend([cable_in.clone(), cable_out.clone()]);
    h.event(Event::Devices);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(h.did(), [], "the speakers' lane plays on where it played");
    // Offered all the same, both sides: the user's to pick.
    let devices = offered(&h);
    assert!(devices.contains(&cable_in.id) && devices.contains(&cable_out.id));

    // The microphone has it: the speakers' lane does not play into it.
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    assert_eq!(h.did(), claimed(IN, &cable_out.id), "{:?}", h.did());
    assert!(!h.messages().contains(&AudioToUi::Error {
        direction: Some(IN),
        message: AudioError::NoVirtualInputDevice.to_string(),
    }));
    // And at the exit every default goes back where it was.
    h.engine.shutdown();
    assert_eq!(h.defaults(OUT), all_roles(&speakers().id));
    assert_eq!(h.defaults(IN), all_roles(&microphone().id));
}

#[test]
fn a_blind_start_takes_a_real_device_for_the_first_there_is_not_a_cable_listed_before_it() {
    // A killed original left the default on its driver, nothing is remembered, and Windows lists
    // VB-Cable before the speakers, as the IDs of its endpoints may sort.
    let [cable_in, cable_out] = cable();
    let machine = vec![cable_in, cable_out, speakers(), fxsound(), microphone()];
    let mut h = harness_with(
        machine.clone(),
        all_roles(&fxsound().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    assert_eq!(
        h.did().first(),
        Some(&Did::Started(OUT, fxsound().id, speakers().id)),
        "{:?}",
        h.did()
    );
    h.engine.shutdown();
    assert_eq!(h.defaults(OUT), all_roles(&speakers().id));

    // The power is off: a default on the FxSound device that CrossFX's record does not name is
    // left where it is — another program may process that device (the driver design §4.8, the
    // record's premise; 1.0 gave it back) …
    let power_off = StartOptions {
        want_default: false,
        ..StartOptions::default()
    };
    let mut h = harness_with(
        machine.clone(),
        all_roles(&fxsound().id),
        all_roles(&microphone().id),
        &power_off,
    );
    h.start();
    for _ in 0..=(REPAIR_PATIENCE.as_millis() / SUPERVISOR_PERIOD.as_millis()) {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert_eq!(h.did(), []);
    // … and one a killed run of CrossFX left, by its record, goes to the speakers, not a cable.
    let mut h = harness_recorded(
        machine,
        all_roles(&fxsound().id),
        all_roles(&microphone().id),
        &power_off,
        PerDirection {
            output: Some(fxsound().id),
            input: None,
        },
    );
    h.start();
    for _ in 0..=(REPAIR_PATIENCE.as_millis() / SUPERVISOR_PERIOD.as_millis()) {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert_eq!(h.did(), every_role(OUT, &speakers().id));
}

#[test]
fn the_microphone_s_last_resort_is_a_real_microphone_not_a_cable_listed_before_it() {
    // FxSound's driver for the speakers, VB-Cable for the microphone, and Cable A free — listed
    // first. The user records from their USB microphone, their default, through CrossFX.
    let [cable_in, cable_out] = cable();
    let [cable_a_in, cable_a_out] = cable_a();
    let mut h = harness_with(
        vec![
            cable_a_in,
            cable_a_out.clone(),
            speakers(),
            fxsound(),
            headset_microphone(),
            microphone(),
            cable_in.clone(),
            cable_out.clone(),
        ],
        all_roles(&speakers().id),
        all_roles(&headset_microphone().id),
        &StartOptions::default(),
    );
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: headset_microphone().id,
        direction: IN,
    });
    h.record_from(&cable_out.id);
    assert!(
        h.did().contains(&Did::Started(
            IN,
            headset_microphone().id,
            cable_in.id.clone()
        )),
        "{:?}",
        h.did()
    );
    // It is unplugged: nothing remembered is left, and the lane takes the first microphone there
    // is — the one in the laptop, never the recording side of a cable.
    h.forget();
    h.fake()
        .endpoints
        .retain(|endpoint| endpoint.id != headset_microphone().id);
    h.event(Event::Devices);
    assert!(
        h.did()
            .contains(&Did::Started(IN, microphone().id, cable_in.id.clone())),
        "{:?}",
        h.did()
    );
    assert!(
        !h.did()
            .iter()
            .any(|did| matches!(did, Did::Started(IN, capture, _) if *capture == cable_a_out.id)),
        "{:?}",
        h.did()
    );
}

#[test]
fn a_cable_the_user_picks_in_crossfx_is_played_to_and_given_the_default_back() {
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            cable_in.clone(),
            cable_out,
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    h.forget();
    h.send(UiToAudio::SelectDevice {
        node_name: cable_in.id.clone(),
        direction: OUT,
    });
    assert_eq!(
        h.did(),
        [
            Did::Stopped(OUT, Duration::ZERO),
            Did::Started(OUT, fxsound().id, cable_in.id.clone())
        ]
    );
    h.engine.shutdown();
    assert_eq!(h.defaults(OUT), playback_on(&cable_in.id, &speakers().id));
}

#[test]
fn with_a_ranking_a_cable_the_user_makes_the_default_is_no_newcomer_to_take_the_lane() {
    // New devices go first, and the ranking does not name VB-Cable: were it a device just added
    // once the user made it the default, it would take the lane from the speakers.
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            cable_in.clone(),
            cable_out,
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            output_priority: DevicePriority {
                names: vec![speakers().id],
                new_devices_first: true,
            },
            ..StartOptions::default()
        },
    );
    h.start();
    assert_eq!(
        h.did().first(),
        Some(&Did::Started(OUT, fxsound().id, speakers().id))
    );
    // Past the moment a cable found at the start counts as just installed.
    h.tick(PICK_WAIT);
    h.forget();
    // A streaming program's setup: the sound settings make "CABLE Input" the default.
    for role in [Role::Console, Role::Multimedia] {
        h.fake()
            .defaults
            .output
            .set(role, Some(cable_in.id.clone()));
        h.event(Event::DefaultChanged {
            direction: OUT,
            role,
            id: Some(cable_in.id.clone()),
        });
    }
    h.event(Event::Devices);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(h.did(), [], "the lane stays on the speakers");
    h.engine.shutdown();
    assert_eq!(
        h.defaults(OUT).get(Role::Multimedia),
        Some(cable_in.id.as_str()),
        "and the user's default stays theirs"
    );
}

#[test]
fn a_default_a_killed_run_left_on_a_cable_the_speakers_no_longer_stand_on_is_not_the_user_s() {
    // A run on VB-Cable was killed holding the default there; FxSound's driver has been installed
    // since, and the speakers' lane stands on it now. The cable's default is the record's.
    let [cable_in, cable_out] = cable();
    let mut h = harness_recorded(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            cable_in.clone(),
            cable_out,
        ],
        playback_on(&cable_in.id, &speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
        PerDirection {
            output: Some(cable_in.id.clone()),
            input: None,
        },
    );
    h.start();
    assert_eq!(
        h.did().first(),
        Some(&Did::Started(OUT, fxsound().id, speakers().id)),
        "{:?}",
        h.did()
    );
    h.engine.shutdown();
    assert_eq!(h.defaults(OUT), all_roles(&speakers().id));
    assert_eq!(h.fake().record.output, None);
}

#[test]
fn the_original_fxsound_moving_the_default_is_no_pick_of_the_user_s() {
    let mut h = harness_with(
        vec![speakers(), headphones(), fxsound(), microphone()],
        all_roles(&fxsound().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.fake().original = Some("FxSound.exe (process 12364)".to_owned());
    h.start();
    h.forget();
    // It quits, and gives its default back to the headphones it played to.
    h.fake().defaults.output = all_roles(&headphones().id);
    for role in [Role::Console, Role::Multimedia] {
        h.event(Event::DefaultChanged {
            direction: OUT,
            role,
            id: Some(headphones().id),
        });
    }
    assert!(
        !h.messages()
            .iter()
            .any(|message| matches!(message, AudioToUi::DesktopPick { .. })),
        "the original's hand-back is not the user's pick"
    );
    h.fake().original = None;
    h.tick(ORIGINAL_EVERY);
    assert_eq!(
        h.did().first(),
        Some(&Did::Started(OUT, fxsound().id, headphones().id)),
        "the lane takes over where the original played"
    );
}

#[test]
fn once_the_original_fxsound_is_gone_a_default_it_was_killed_holding_is_given_back() {
    // The power is off, and the original holds the default when CrossFX starts.
    let mut h = harness_with(
        vec![speakers(), fxsound(), microphone()],
        all_roles(&fxsound().id),
        all_roles(&microphone().id),
        &StartOptions {
            want_default: false,
            ..StartOptions::default()
        },
    );
    h.fake().original = Some("FxSound.exe (process 12364)".to_owned());
    h.start();
    for _ in 0..=(REPAIR_PATIENCE.as_millis() / SUPERVISOR_PERIOD.as_millis()) {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert_eq!(h.did(), [], "the original's default is the original's");
    // It is killed: its driver is still the default, and nothing plays it.
    h.fake().original = None;
    h.tick(ORIGINAL_EVERY);
    for _ in 0..=(REPAIR_PATIENCE.as_millis() / SUPERVISOR_PERIOD.as_millis()) {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert_eq!(h.did(), every_role(OUT, &speakers().id));
}

/// Review N2: on the cable with the power on, the calls' role falls onto FxSound's device while the
/// lane holds its claim, so nothing looks at it then (`Engine::seen_left` is kept). The power goes
/// off, the original FxSound — installed — starts and takes every role, and is killed: what it
/// leaves on its device is its own (K8), never given back on the strength of the mark from before
/// it ran.
#[test]
fn a_fallback_seen_before_an_installed_original_ran_never_gives_back_its_default() {
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            headphones(),
            fxsound(),
            cable_in.clone(),
            cable_out,
            microphone(),
        ],
        playback_on(&speakers().id, &headphones().id),
        all_roles(&microphone().id),
        &StartOptions {
            audio_mode: AudioMode::Cable,
            ..StartOptions::default()
        },
    );
    h.fake().scan.install.original_installed = true;
    h.start();
    h.tick(PICK_WAIT + REPAIR_PATIENCE);
    assert_eq!(
        h.defaults(OUT).get(Role::Console),
        Some(cable_in.id.as_str()),
        "the lane holds the playback roles on the cable: {:?}",
        h.did()
    );
    // The headphones go: Windows moves the calls onto FxSound's device.
    h.fake()
        .endpoints
        .retain(|endpoint| endpoint.id != headphones().id);
    h.fake()
        .defaults
        .output
        .set(Role::Communications, Some(fxsound().id));
    h.burst([
        Event::Devices,
        Event::DefaultChanged {
            direction: OUT,
            role: Role::Communications,
            id: Some(fxsound().id),
        },
    ]);
    h.tick(SUPERVISOR_PERIOD);
    // The power goes off: the lane gives its playback roles back.
    h.send(UiToAudio::DetachLane(OUT));
    h.tick(SUPERVISOR_PERIOD);
    // The original starts and takes every role.
    h.fake().original = Some("FxSound.exe (process 12364)".to_owned());
    h.fake().defaults.output = all_roles(&fxsound().id);
    h.tick(ORIGINAL_FALLBACK);
    assert!(
        h.engine.original.is_some(),
        "a cable lane looks for it every 30 s"
    );
    h.forget();
    // It is killed holding them.
    h.fake().original = None;
    h.tick(ORIGINAL_EVERY);
    for _ in 0..=(REPAIR_PATIENCE.as_millis() / SUPERVISOR_PERIOD.as_millis()) {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert!(
        !h.did()
            .iter()
            .any(|did| matches!(did, Did::SetDefault(OUT, ..))),
        "the installed original's defaults are its own: {:?}",
        h.did()
    );
    assert_eq!(h.defaults(OUT), all_roles(&fxsound().id));
}

#[test]
fn a_default_a_killed_run_left_on_the_virtual_device_is_given_back_once_the_app_has_spoken() {
    // The power was left off, and a run before this one was killed holding the default: its
    // record names the endpoint (the driver design §4.8).
    let mut h = harness_recorded(
        vec![speakers(), headphones(), fxsound(), microphone()],
        all_roles(&fxsound().id),
        all_roles(&microphone().id),
        &StartOptions {
            want_default: false,
            ..StartOptions::default()
        },
        PerDirection {
            output: Some(fxsound().id),
            input: None,
        },
    );
    h.start();
    h.send(UiToAudio::SeedRememberedDefaults {
        output: headphones().id,
        input: String::new(),
    });
    assert_eq!(h.did(), [], "not before the app has had its moment");
    for _ in 0..(REPAIR_PATIENCE.as_millis() / SUPERVISOR_PERIOD.as_millis()) {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert_eq!(h.did(), every_role(OUT, &headphones().id));
    assert_eq!(h.defaults(OUT), all_roles(&headphones().id));
    // Once.
    h.forget();
    h.tick(REPAIR_PATIENCE);
    assert_eq!(h.did(), []);
}

#[test]
fn a_default_a_killed_run_left_on_the_virtual_device_is_adopted_by_a_lane_that_takes_it() {
    let mut h = harness_with(
        vec![speakers(), fxsound(), microphone()],
        all_roles(&fxsound().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    assert_eq!(
        h.did(),
        [Did::Started(OUT, fxsound().id, speakers().id)],
        "every role is on the virtual device already: nothing to write, nothing to remember"
    );
    assert!(
        !h.messages()
            .iter()
            .any(|message| matches!(message, AudioToUi::RememberedDefault { .. }))
    );
    h.tick(REPAIR_PATIENCE);
    // And at the exit it goes to the device the lane played to.
    h.forget();
    h.engine.shutdown();
    assert_eq!(h.defaults(OUT), all_roles(&speakers().id));
}

#[test]
fn a_stream_whose_device_went_has_the_endpoints_read_again_and_moves_keeping_the_default() {
    let mut h = harness_with(
        vec![speakers(), headphones(), fxsound(), microphone()],
        all_roles(&headphones().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    assert_eq!(
        h.did().first(),
        Some(&Did::Started(OUT, fxsound().id, headphones().id))
    );
    h.forget();
    // The headphones are unplugged: the endpoint goes, and the stream ends with it.
    h.fake()
        .endpoints
        .retain(|endpoint| endpoint.id != headphones().id);
    if let Some((ended, outcome)) = h.fake().ended.output.as_ref() {
        *outcome.lock().expect("the outcome") = Outcome::DeviceGone;
        ended.store(true, Ordering::Relaxed);
    }
    let generation = h.engine.generation;
    h.event(Event::StreamEnded {
        direction: OUT,
        generation,
    });
    assert_eq!(
        h.did(),
        [Did::Started(OUT, fxsound().id, speakers().id)],
        "on the speakers, the default never moved"
    );
    assert!(
        !h.messages()
            .iter()
            .any(|message| matches!(message, AudioToUi::Error { .. })),
        "a device unplugged is not an error"
    );
}

#[test]
fn a_stream_that_will_not_start_is_reported_once_and_retried_with_backoff() {
    let mut h = harness();
    h.fake().refuse_streams = true;
    h.start();
    assert!(h.messages().contains(&AudioToUi::Error {
        direction: Some(OUT),
        message: AudioError::DeviceUnavailable.to_string(),
    }));
    assert_eq!(h.did(), [], "no default for a lane that does not run");
    // Retried when the backoff is up, and still failing, not reported again.
    h.tick(SUPERVISOR_PERIOD);
    h.tick(Duration::from_millis(400));
    assert!(
        !h.messages()
            .iter()
            .any(|message| matches!(message, AudioToUi::Error { .. }))
    );
    // The device comes good.
    h.fake().refuse_streams = false;
    h.tick(Duration::from_secs(6));
    assert_eq!(
        h.did().first(),
        Some(&Did::Started(OUT, fxsound().id, speakers().id))
    );
}

#[test]
fn endpoints_that_cannot_be_read_are_read_again_until_they_can_and_no_device_is_called_missing() {
    let mut h = harness();
    h.fake().service_gone = true;
    h.start();
    let service = AudioToUi::Error {
        direction: None,
        message: AudioError::WindowsAudioUnavailable("the RPC server is unavailable".to_owned())
            .to_string(),
    };
    let errors = |messages: Vec<AudioToUi>| -> Vec<AudioToUi> {
        messages
            .into_iter()
            .filter(|message| matches!(message, AudioToUi::Error { .. }))
            .collect()
    };
    assert_eq!(
        errors(h.messages()),
        [service],
        "the service's error, and no lane's: nothing is known to be missing"
    );
    assert_eq!(h.did(), []);
    // Still gone: read again with the backoff, and said once.
    for _ in 0..10 {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert_eq!(errors(h.messages()), []);
    assert_eq!(h.did(), []);
    // Back: read again with nothing else asking, and the output lane starts as it would have.
    h.fake().service_gone = false;
    h.tick(Duration::from_secs(6));
    let did = h.did();
    assert_eq!(
        did.first(),
        Some(&Did::Started(OUT, fxsound().id, speakers().id)),
        "{did:?}"
    );
    assert!(
        h.messages()
            .iter()
            .any(|message| matches!(message, AudioToUi::Devices(devices) if devices.len() == 2))
    );
}

#[test]
fn a_stream_stuck_in_wasapi_keeps_the_lane_waiting_not_dead_and_it_moves_once_it_is_back() {
    let mut h = harness_with(
        vec![speakers(), headphones(), fxsound(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    h.forget();
    let (release, stuck) = crossbeam_channel::bounded::<()>(0);
    if let Ok(mut slot) = h.fake().stuck.lock() {
        *slot = Some(stuck);
    }
    h.send(UiToAudio::SelectDevice {
        node_name: headphones().id,
        direction: OUT,
    });
    let did = h.did();
    assert_eq!(
        did.first(),
        Some(&Did::Stopped(OUT, Duration::ZERO)),
        "{did:?}"
    );
    assert!(
        !did.iter().any(|did| matches!(did, Did::Started(..))),
        "nothing started without the DSP: {did:?}"
    );
    // Nothing plays through the virtual device meanwhile: the default is not left on it, and
    // the user is told (review C, d2-1).
    assert!(
        !h.fake().defaults.output.any_is(&fxsound().id),
        "the default handed back: {:?}",
        h.fake().defaults.output
    );
    assert!(h.engine.lanes.output.claim.is_none());
    assert_eq!(
        errors(&h.messages(), OUT),
        [AudioError::DeviceUnavailable.to_string()]
    );
    assert!(h.engine.lanes.output.dsp.is_none());
    h.forget();
    // WASAPI lets the thread go.
    drop(release);
    while !h
        .engine
        .lanes
        .output
        .left_behind
        .as_ref()
        .is_some_and(LeftBehind::has_ended)
    {
        std::thread::yield_now();
    }
    h.tick(SUPERVISOR_PERIOD);
    assert!(h.engine.lanes.output.left_behind.is_none());
    let did = h.did();
    assert_eq!(
        did.first(),
        Some(&Did::Started(OUT, fxsound().id, headphones().id)),
        "the user's pick, kept for when the DSP came back: {did:?}"
    );
    assert!(
        did.contains(&Did::SetDefault(OUT, fxsound().id, Role::Console)),
        "claimed again: {did:?}"
    );
}

#[test]
fn messages_with_no_windows_meaning_are_taken_and_change_nothing() {
    let mut h = harness();
    h.start();
    h.forget();
    h.send(UiToAudio::SetAppRoutes(Vec::new()));
    h.send(UiToAudio::SeedTargetVolumes(Vec::new()));
    assert_eq!(h.did(), []);
    assert_eq!(h.messages(), []);
    // Echo cancellation has a Windows meaning now (`stream::EchoPlan`), and is answered at once,
    // as the message promises: not running, with no stream to run it.
    h.send(UiToAudio::SetEchoCancel(true));
    assert_eq!(
        h.messages(),
        [AudioToUi::EchoCancel {
            running: false,
            detail: String::new(),
        }],
        "answered, as the message promises"
    );
    assert_eq!(h.did(), [], "no stream to restart");
}

/// The microphone's stream runs the echo canceller with the output lane's real device as its far
/// end while echo cancellation is on, and none while it is off; switching it while the stream
/// runs restarts the stream with the new plan, never inside the running one.
#[test]
fn echo_cancellation_is_part_of_the_microphone_stream_s_plan_and_a_switch_restarts_it() {
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            cable_in.clone(),
            cable_out.clone(),
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    h.record_from(&cable_out.id);
    let echo = |h: &Harness| {
        h.engine
            .lanes
            .input
            .stream
            .as_ref()
            .map(|stream| stream.plan().echo.clone())
    };
    assert_eq!(echo(&h), Some(None), "off until asked for");
    assert!(
        h.engine.lanes.output.target.is_some(),
        "the speakers' lane has a target"
    );

    h.forget();
    h.send(UiToAudio::SetEchoCancel(true));
    assert_eq!(
        h.did(),
        [
            Did::Stopped(IN, Duration::ZERO),
            Did::Started(IN, microphone().id, cable_in.id.clone()),
        ],
        "restarted with the canceller"
    );
    assert_eq!(
        echo(&h),
        Some(Some(EchoPlan {
            far: speakers().id,
            headphones: false
        })),
        "the far end is the device the output lane plays to"
    );

    h.forget();
    h.send(UiToAudio::SetEchoCancel(true));
    assert_eq!(h.did(), [], "the same again changes nothing");

    h.forget();
    h.send(UiToAudio::SetEchoCancel(false));
    assert_eq!(
        h.did(),
        [
            Did::Stopped(IN, Duration::ZERO),
            Did::Started(IN, microphone().id, cable_in.id.clone()),
        ],
        "restarted without it"
    );
    assert_eq!(echo(&h), Some(None));
}

#[test]
fn the_sleep_silences_both_lanes_and_the_wake_rebuilds_them_silent_until_attached() {
    let mut h = harness();
    h.start();
    h.send(UiToAudio::SystemSleeping(true));
    let muted = |h: &Harness| {
        h.engine
            .lanes
            .output
            .stream
            .as_ref()
            .map(|stream| stream.shared().system_muted())
    };
    assert_eq!(muted(&h), Some(true));
    assert!(
        h.events.output.is_empty() && h.events.input.is_empty(),
        "nothing is cleared on the way down"
    );
    h.forget();
    h.send(UiToAudio::SystemSleeping(false));
    // Every tail goes with the filters, the Slowed + Reverb Hall's included: the event lands
    // while the lane is still silent.
    for (direction, queue) in h.events.iter() {
        assert_eq!(
            queue.try_iter().collect::<Vec<_>>(),
            [DspEvent::ResetAfterWake],
            "the {} lane",
            direction.key()
        );
    }
    let did = h.did();
    assert_eq!(
        did,
        [
            Did::Stopped(OUT, Duration::ZERO),
            Did::Started(OUT, fxsound().id, speakers().id)
        ],
        "rebuilt, the default kept"
    );
    assert_eq!(muted(&h), Some(true), "silent until attached");
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(muted(&h), Some(false));
}

#[test]
fn the_virtual_device_s_volume_is_what_the_output_lane_plays_at() {
    let mut h = harness();
    h.fake().gain = Some(0.5);
    h.start();
    let gain = |h: &Harness| {
        h.engine
            .lanes
            .output
            .stream
            .as_ref()
            .map(|stream| stream.shared().gain())
    };
    assert_eq!(gain(&h), Some(0.5));
    h.engine.lanes.output.volume = Some(Box::new(Volume(0.25)));
    h.event(Event::Volume(OUT));
    assert_eq!(gain(&h), Some(0.25));
}

#[test]
fn one_bluetooth_headset_on_both_lanes_is_warned_of_once() {
    let headset_out = Endpoint {
        enumerator: "BTHENUM".to_owned(),
        container: Some("{headset}".to_owned()),
        form_factor: Some(3),
        ..endpoint(
            "{0.0.0.00000000}.{bt-a2dp}",
            OUT,
            "Наушники (HECATE G2000 PRO)",
            "Наушники",
            "HECATE G2000 PRO",
        )
    };
    let headset_in = Endpoint {
        enumerator: "BTHHFENUM".to_owned(),
        container: Some("{headset}".to_owned()),
        form_factor: Some(5),
        ..endpoint(
            "{0.0.1.00000000}.{bt-hfp}",
            IN,
            "Головной телефон (HECATE G2000 PRO Hands-Free)",
            "Головной телефон",
            "HECATE G2000 PRO Hands-Free",
        )
    };
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            headset_out.clone(),
            headset_in.clone(),
            fxsound(),
            cable_in,
            cable_out,
        ],
        all_roles(&headset_out.id),
        all_roles(&headset_in.id),
        &StartOptions::default(),
    );
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: headset_in.id.clone(),
        direction: IN,
    });
    h.tick(SUPERVISOR_PERIOD);
    h.tick(SUPERVISOR_PERIOD);
    let warnings: Vec<AudioToUi> = h
        .messages()
        .into_iter()
        .filter(|message| matches!(message, AudioToUi::Warning { .. }))
        .collect();
    assert_eq!(
        warnings,
        [AudioToUi::Warning {
            direction: None,
            message: crossfx_core::i18n::tr(ONE_HEADSET_ON_BOTH_LANES),
        }]
    );
}

#[test]
fn a_new_voice_chain_is_built_in_place_while_the_lane_is_off_and_handed_over_while_it_runs() {
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            cable_in,
            cable_out.clone(),
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    h.send(UiToAudio::SetInputChain("podcast".to_owned()));
    let spec = |h: &mut Harness| {
        h.engine
            .lanes
            .input
            .dsp
            .as_mut()
            .and_then(LaneDsp::as_input_mut)
            .map(|dsp| dsp.engine().spec())
    };
    assert_eq!(spec(&mut h), Some(ChainSpec::podcast()), "in place");
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    h.record_from(&cable_out.id);
    assert!(h.engine.lanes.input.stream.is_some());
    h.send(UiToAudio::SetInputChain("broadcast".to_owned()));
    assert!(
        h.engine.handover.replacement.is_full(),
        "built here and sent to the stream"
    );
    assert!(!h.engine.input_spec_pending);
}

// ---------------------------------------------------------------------------------------------
// Whose a default on a cable is: the evidence, and Windows' defaults put back
// ---------------------------------------------------------------------------------------------

/// Both lanes ranked, as the app's settings are by default: a lane's device the ranking decides,
/// the speakers and the laptop's microphone first.
fn both_ranked() -> StartOptions {
    StartOptions {
        output_priority: DevicePriority {
            names: vec![speakers().id],
            new_devices_first: false,
        },
        input_priority: DevicePriority {
            names: vec![microphone().id],
            new_devices_first: false,
        },
        ..StartOptions::default()
    }
}

/// The streams the lanes run, as (capture, render).
fn streams(h: &Harness) -> Vec<(String, String)> {
    h.engine
        .lanes
        .iter()
        .filter_map(|(_, lane)| lane.stream.as_ref())
        .map(|stream| (stream.plan().capture.clone(), stream.plan().render.clone()))
        .collect()
}

/// Every device the rules of `direction` remember, the user's word and their own choices alike.
fn remembered_slots(h: &Harness, direction: DeviceDirection) -> Vec<String> {
    let memory = h.engine.memory.get(direction);
    [
        &memory.user_selected,
        &memory.most_recent_playback,
        &memory.most_recent_default,
        &memory.prior_default,
        &memory.original_default,
    ]
    .into_iter()
    .filter(|slot| !slot.is_empty())
    .cloned()
    .collect()
}

/// The endpoint the input lane holds its claim on.
fn input_claim(h: &Harness) -> Option<String> {
    h.engine
        .lanes
        .input
        .claim
        .as_ref()
        .map(|claim| claim.endpoint.clone())
}

/// Whether `messages` hold an error of any lane's, or a pick the desktop made.
fn any_error_or_pick(messages: &[AudioToUi]) -> bool {
    messages.iter().any(|message| {
        matches!(
            message,
            AudioToUi::Error { .. } | AudioToUi::DesktopPick { .. }
        )
    })
}

#[test]
fn a_cable_installed_while_the_original_fxsound_runs_is_windows_and_the_microphone_s() {
    // This machine: the original FxSound runs and holds the playback roles on its driver, calls on
    // the speakers. CrossFX's microphone lane is on, with no cable yet; the user installs
    // VB-Cable, Windows gives it every role, and the original takes its two back onto its driver.
    // Then the original quits, handing its default back to the speakers.
    let [cable_in, cable_out] = cable();
    for options in [StartOptions::default(), both_ranked()] {
        let mut h = harness_with(
            vec![speakers(), fxsound(), microphone()],
            playback_on(&fxsound().id, &speakers().id),
            all_roles(&microphone().id),
            &options,
        );
        h.fake().original = Some("FxSound.exe (process 12364)".to_owned());
        h.start();
        h.send(UiToAudio::SelectDevice {
            node_name: microphone().id,
            direction: IN,
        });
        h.forget();
        windows_gives_a_new_cable_every_role(&mut h, &cable_in, &cable_out);
        // The microphone has the cable at once, and Windows' playback roles on it go back where
        // they were: the original's two onto its driver, where it plays from.
        assert_eq!(input_claim(&h), Some(cable_out.id.clone()), "{options:?}");
        assert_eq!(
            h.defaults(OUT),
            playback_on(&fxsound().id, &speakers().id),
            "{options:?}: {:?}",
            h.did()
        );
        for &role in Role::claimed_by(OUT) {
            h.fake().defaults.output.set(role, Some(fxsound().id));
        }
        h.burst(playback_default_changed(&fxsound().id));
        h.tick(SUPERVISOR_PERIOD);
        let messages = h.messages();
        assert!(
            !any_error_or_pick(&messages),
            "{options:?}: the cable is no use of the user's: {messages:?}"
        );
        assert_eq!(input_claim(&h), Some(cable_out.id.clone()), "{options:?}");
        assert_eq!(
            h.defaults(OUT),
            playback_on(&fxsound().id, &speakers().id),
            "{options:?}: calls back on the speakers, the original's two on its driver"
        );
        assert!(!h.engine.in_users_use(&cable_in.id), "{options:?}");
        // The held speakers' lane took no cable for its device, and remembers none.
        assert_eq!(
            h.engine.lanes.output.target.as_deref(),
            Some(speakers().id.as_str()),
            "{options:?}"
        );
        assert!(
            !remembered_slots(&h, OUT).contains(&cable_in.id),
            "{options:?}: {:?}",
            h.engine.memory.output
        );

        // The original quits.
        h.forget();
        h.fake().original = None;
        for &role in Role::claimed_by(OUT) {
            h.fake().defaults.output.set(role, Some(speakers().id));
        }
        h.tick(ORIGINAL_EVERY);
        h.burst(playback_default_changed(&speakers().id));
        h.tick(REPAIR_PATIENCE);
        assert_eq!(
            streams(&h),
            [(fxsound().id, speakers().id)],
            "{options:?}: the speakers, never the cable"
        );
        assert!(!any_error_or_pick(&h.messages()), "{options:?}");
        h.engine.shutdown();
        assert_eq!(h.defaults(OUT), all_roles(&speakers().id), "{options:?}");
        assert_eq!(h.defaults(IN), all_roles(&microphone().id), "{options:?}");
    }
}

#[test]
fn the_rules_own_choice_of_a_cable_never_makes_it_the_user_s() {
    // What the rules remember having played to, or found the default on, is no word of the
    // user's: a cable they came to by mistake would be the user's for good.
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            cable_in.clone(),
            cable_out,
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    let memory = &mut h.engine.memory.output;
    memory.most_recent_playback.clone_from(&cable_in.id);
    memory.most_recent_default.clone_from(&cable_in.id);
    memory.prior_default.clone_from(&cable_in.id);
    memory.original_default.clone_from(&cable_in.id);
    assert!(!h.engine.remembers(OUT, &cable_in.id));
    assert!(!h.engine.chosen(OUT, &cable_in.id));
    // The user's word is: a pick, or the settings'.
    h.engine
        .memory
        .output
        .user_selected
        .clone_from(&cable_in.id);
    assert!(h.engine.chosen(OUT, &cable_in.id));
    h.engine.memory.output.user_selected.clear();
    h.send(UiToAudio::SeedRememberedDefaults {
        output: cable_in.id.clone(),
        input: String::new(),
    });
    assert!(h.engine.chosen(OUT, &cable_in.id));
}

#[test]
fn a_cable_listed_only_after_its_wait_is_windows_once_it_is_listed() {
    // VB-Cable installed while CrossFX runs, Windows' default heard at once and the cable's
    // endpoints readable only after PICK_WAIT: no pick was decided, and the default is Windows'.
    // Calls were on the headphones, which the lane's hand-back would not know to go back to.
    let [cable_in, cable_out] = cable();
    for options in [StartOptions::default(), both_ranked()] {
        let mut h = harness_with(
            vec![speakers(), headphones(), fxsound(), microphone()],
            playback_on(&speakers().id, &headphones().id),
            all_roles(&microphone().id),
            &options,
        );
        h.start();
        h.send(UiToAudio::SelectDevice {
            node_name: microphone().id,
            direction: IN,
        });
        h.forget();
        h.fake().defaults.output = all_roles(&cable_in.id);
        h.fake().defaults.input = all_roles(&cable_out.id);
        let mut events = vec![Event::Devices];
        for (direction, id) in [(OUT, &cable_in.id), (IN, &cable_out.id)] {
            events.extend(Role::ALL.into_iter().map(|role| Event::DefaultChanged {
                direction,
                role,
                id: Some(id.clone()),
            }));
        }
        h.burst(events);
        for _ in 0..=(PICK_WAIT.as_millis() / SUPERVISOR_PERIOD.as_millis()) {
            h.tick(SUPERVISOR_PERIOD);
        }
        assert!(h.engine.pending.output.is_empty() && h.engine.pending.input.is_empty());
        h.fake()
            .endpoints
            .extend([cable_in.clone(), cable_out.clone()]);
        h.event(Event::Devices);
        h.tick(SUPERVISOR_PERIOD);
        let messages = h.messages();
        assert!(!any_error_or_pick(&messages), "{options:?}: {messages:?}");
        assert!(!remembered(&messages, &cable_in.id) && !remembered(&messages, &cable_out.id));
        assert_eq!(
            h.defaults(OUT),
            playback_on(&fxsound().id, &headphones().id),
            "{options:?}: the playback roles back, calls back on the headphones"
        );
        assert_eq!(
            streams(&h),
            [(fxsound().id, speakers().id)],
            "{options:?}: the microphone waits on its cable for a recorder"
        );
        assert_eq!(input_claim(&h), Some(cable_out.id.clone()), "{options:?}");
        h.engine.shutdown();
        assert_eq!(
            h.defaults(OUT),
            playback_on(&speakers().id, &headphones().id),
            "{options:?}"
        );
        assert_eq!(h.defaults(IN), all_roles(&microphone().id), "{options:?}");
    }

    // A real device read late is no cable, and nothing of Windows' to put back: the rules take it
    // for the device just added that it is.
    let mut h = harness();
    h.start();
    for &role in Role::claimed_by(OUT) {
        h.fake().defaults.output.set(role, Some(usb_headset().id));
    }
    h.burst(playback_default_changed(&usb_headset().id));
    for _ in 0..=(PICK_WAIT.as_millis() / SUPERVISOR_PERIOD.as_millis()) {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert!(h.engine.placed.output.get(Role::Console).is_some());
    h.fake().endpoints.push(usb_headset());
    h.event(Event::Devices);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(h.engine.placed.output, Placements::default());
    assert_eq!(streams(&h), [(fxsound().id, usb_headset().id)]);
    assert_eq!(h.defaults(OUT), playback_on(&fxsound().id, &speakers().id));
}

#[test]
fn a_role_windows_moves_off_a_cable_it_had_put_it_on_never_goes_back_onto_that_cable() {
    // VB-Cable's defaults found at the start, then Cable A installed while CrossFX runs: Windows
    // moves the calls' role from one cable to the next. It goes to a real device, never back onto
    // VB-Cable — which would make that cable the user's in use, and the microphone avoid it.
    let [cable_in, cable_out] = cable();
    let [a_in, a_out] = cable_a();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            cable_in.clone(),
            cable_out.clone(),
        ],
        all_roles(&cable_in.id),
        all_roles(&cable_out.id),
        &StartOptions::default(),
    );
    h.start();
    h.forget();
    windows_gives_a_new_cable_every_role(&mut h, &a_in, &a_out);
    assert!(
        !h.did().contains(&Did::SetDefault(
            OUT,
            cable_in.id.clone(),
            Role::Communications
        )),
        "{:?}",
        h.did()
    );
    assert_eq!(h.defaults(OUT), playback_on(&fxsound().id, &speakers().id));
    assert!(!h.engine.in_users_use(&cable_in.id));
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    assert_eq!(
        input_claim(&h),
        Some(cable_out.id.clone()),
        "VB-Cable, which sorts first, is the microphone's"
    );
    h.engine.shutdown();
    assert_eq!(h.defaults(OUT), all_roles(&speakers().id));
    assert_eq!(h.defaults(IN), all_roles(&microphone().id));

    // VB-Cable installed with the power off, the power on, then Cable A: where Windows put the
    // calls is followed back to the speakers they were on.
    let mut h = harness_with(
        vec![speakers(), fxsound(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            want_default: false,
            ..StartOptions::default()
        },
    );
    h.start();
    windows_gives_a_new_cable_every_role(&mut h, &cable_in, &cable_out);
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: true,
    });
    assert_eq!(
        h.defaults(OUT),
        playback_on(&fxsound().id, &speakers().id),
        "CrossFX in the playback roles' path: calls off the cable too"
    );
    h.forget();
    windows_gives_a_new_cable_every_role(&mut h, &a_in, &a_out);
    assert!(
        !h.did()
            .iter()
            .any(|did| matches!(did, Did::SetDefault(OUT, id, _) if *id == cable_in.id)),
        "{:?}",
        h.did()
    );
    assert_eq!(h.defaults(OUT), playback_on(&fxsound().id, &speakers().id));
    assert!(!h.engine.in_users_use(&cable_in.id) && !h.engine.in_users_use(&a_in.id));
}

#[test]
fn calls_windows_left_on_a_cable_at_the_start_go_back_once_the_app_has_had_its_say() {
    // VB-Cable installed before CrossFX started, every default on it, the microphone never
    // picked. The speakers' lane holds its claim: calls in the cable are in CrossFX's path.
    let [cable_in, cable_out] = cable();
    let machine = vec![
        speakers(),
        fxsound(),
        microphone(),
        cable_in.clone(),
        cable_out.clone(),
    ];
    let mut h = harness_with(
        machine.clone(),
        all_roles(&cable_in.id),
        all_roles(&cable_out.id),
        &StartOptions::default(),
    );
    h.start();
    assert_eq!(
        h.defaults(OUT).get(Role::Communications),
        Some(cable_in.id.as_str()),
        "not before the app has said whether the settings know the cable"
    );
    h.forget();
    h.send(UiToAudio::SeedRememberedDefaults {
        output: speakers().id,
        input: microphone().id,
    });
    assert_eq!(
        h.did(),
        [Did::SetDefault(OUT, speakers().id, Role::Communications)]
    );
    assert_eq!(
        h.defaults(IN),
        all_roles(&cable_out.id),
        "the recording roles, which no lane holds, on a cable no lane uses, are left to Windows"
    );
    h.engine.shutdown();
    assert_eq!(h.defaults(OUT), all_roles(&speakers().id));

    // The app never speaks: the wait for it is up as the repair's is.
    let mut h = harness_with(
        machine.clone(),
        all_roles(&cable_in.id),
        all_roles(&cable_out.id),
        &StartOptions::default(),
    );
    h.start();
    h.forget();
    for _ in 0..=(REPAIR_PATIENCE.as_millis() / SUPERVISOR_PERIOD.as_millis()) {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert_eq!(
        h.did(),
        [Did::SetDefault(OUT, speakers().id, Role::Communications)]
    );

    // The settings remember "CABLE Input" as the user's default from before CrossFX: theirs, and
    // their calls stay in it.
    let mut h = harness_with(
        machine,
        all_roles(&cable_in.id),
        all_roles(&cable_out.id),
        &StartOptions::default(),
    );
    h.start();
    h.send(UiToAudio::SeedRememberedDefaults {
        output: cable_in.id.clone(),
        input: String::new(),
    });
    h.tick(REPAIR_PATIENCE + SUPERVISOR_PERIOD);
    assert_eq!(
        h.defaults(OUT).get(Role::Communications),
        Some(cable_in.id.as_str())
    );
    h.engine.shutdown();
    assert_eq!(h.defaults(OUT), all_roles(&cable_in.id));
}

#[test]
fn a_claim_that_adopts_windows_roles_tells_the_settings_where_they_were() {
    // VB-Cable installed with the microphone's lane on: Windows gave the cable every recording
    // role, the lane adopts them on its cable and writes none — and the settings learn where they
    // were, for a run killed before the hand-back.
    let [cable_in, cable_out] = cable();
    let mut h = harness();
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    h.forget();
    windows_gives_a_new_cable_every_role(&mut h, &cable_in, &cable_out);
    assert!(
        !h.did()
            .iter()
            .any(|did| matches!(did, Did::SetDefault(IN, ..))),
        "adopted, not written: {:?}",
        h.did()
    );
    let messages = h.messages();
    assert!(
        messages.contains(&AudioToUi::RememberedDefault {
            direction: IN,
            node_name: microphone().id,
        }),
        "{messages:?}"
    );
    assert_eq!(h.engine.memory.input.most_recent_default, microphone().id);
    // Said once: a later run of the rules that learns nothing new says nothing.
    h.forget();
    h.engine.lanes.input.reclaim = true;
    h.event(Event::Devices);
    assert!(
        !h.messages()
            .iter()
            .any(|message| matches!(message, AudioToUi::RememberedDefault { .. }))
    );
}

#[test]
fn a_default_moved_onto_the_cable_the_microphone_stands_on_is_never_the_user_s() {
    // VB-Cable installed while CrossFX runs, its endpoints listed at once, the microphone's lane
    // taking it — and Windows' default for it heard only 2.5 s later, past PICK_WAIT. Whoever made
    // it the default, the cable is CrossFX's own now: whatever plays into it goes out with the
    // voice.
    let [cable_in, cable_out] = cable();
    let mut h = harness();
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    h.fake()
        .endpoints
        .extend([cable_in.clone(), cable_out.clone()]);
    h.event(Event::Devices);
    assert!(h.engine.lanes.input.claim.is_some());
    h.tick(Duration::from_millis(2500));
    h.forget();
    h.fake().defaults.output = all_roles(&cable_in.id);
    h.burst(Role::ALL.into_iter().map(|role| Event::DefaultChanged {
        direction: OUT,
        role,
        id: Some(cable_in.id.clone()),
    }));
    h.tick(SUPERVISOR_PERIOD);
    let messages = h.messages();
    assert!(!any_error_or_pick(&messages), "{messages:?}");
    assert_eq!(h.defaults(OUT), playback_on(&fxsound().id, &speakers().id));
    assert_eq!(input_claim(&h), Some(cable_out.id.clone()));
    assert!(!h.engine.in_users_use(&cable_in.id));
    h.engine.shutdown();
    assert_eq!(h.defaults(OUT), all_roles(&speakers().id));
}

#[test]
fn a_cable_the_user_made_their_default_while_crossfx_ran_stays_theirs_at_the_next_start() {
    // A ranking decides the speakers' device, as the app's settings have it by default. The
    // cable long installed, the user sends everything into "CABLE Input" for a streaming program:
    // theirs for the run, and — CrossFX's record keeping it — for the next.
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            cable_in.clone(),
            cable_out.clone(),
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &both_ranked(),
    );
    h.start();
    h.tick(PICK_WAIT + SUPERVISOR_PERIOD);
    h.fake().defaults.output = all_roles(&cable_in.id);
    h.burst(Role::ALL.into_iter().map(|role| Event::DefaultChanged {
        direction: OUT,
        role,
        id: Some(cable_in.id.clone()),
    }));
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(h.fake().users_cables.output, all_roles(&cable_in.id));
    h.forget();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    assert!(h.messages().contains(&AudioToUi::Error {
        direction: Some(IN),
        message: AudioError::VirtualInputDeviceInUse.to_string(),
    }));
    h.engine.shutdown();
    assert_eq!(h.defaults(OUT), all_roles(&cable_in.id), "left theirs");

    // The next start, on what that run left: the cable is theirs still.
    let mut h = harness_after(&mut h, &both_ranked());
    h.start();
    h.send(UiToAudio::SeedRememberedDefaults {
        output: speakers().id,
        input: microphone().id,
    });
    let messages = h.messages();
    assert!(
        messages.contains(&AudioToUi::RememberedDefault {
            direction: OUT,
            node_name: cable_in.id.clone(),
        }),
        "the default from before CrossFX, which the settings keep: {messages:?}"
    );
    assert_eq!(
        h.defaults(OUT),
        playback_on(&fxsound().id, &cable_in.id),
        "the playback roles CrossFX's, as at any start; the calls left in the cable"
    );
    h.forget();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    assert!(h.messages().contains(&AudioToUi::Error {
        direction: Some(IN),
        message: AudioError::VirtualInputDeviceInUse.to_string(),
    }));
    h.engine.shutdown();
    assert_eq!(
        h.defaults(OUT),
        playback_on(&speakers().id, &cable_in.id),
        "the playback roles to the lane's own device, as for any default; calls theirs"
    );

    // And the one after: the record forgets the roles found elsewhere, and keeps the calls'.
    let mut h = harness_after(&mut h, &both_ranked());
    h.start();
    let mut calls = Defaults::default();
    calls.set(Role::Communications, Some(cable_in.id.clone()));
    assert_eq!(h.fake().users_cables.output, calls);
    h.tick(REPAIR_PATIENCE + SUPERVISOR_PERIOD);
    assert_eq!(
        h.defaults(OUT).get(Role::Communications),
        Some(cable_in.id.as_str())
    );
}

#[test]
fn a_lane_standing_on_a_cable_just_installed_plays_to_the_device_the_user_had() {
    // No FxSound driver: VB-Cable, installed while CrossFX runs, is the speakers' lane's device,
    // and takes the place of the default the user had on the headphones. That default is where
    // the lane plays, and where it is given back.
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![speakers(), headphones(), microphone()],
        all_roles(&headphones().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    windows_gives_a_new_cable_every_role(&mut h, &cable_in, &cable_out);
    assert_eq!(streams(&h), [(cable_in.id.clone(), headphones().id)]);
    assert!(h.messages().contains(&AudioToUi::RememberedDefault {
        direction: OUT,
        node_name: headphones().id,
    }));
    assert_eq!(
        h.defaults(IN),
        all_roles(&microphone().id),
        "the recorders off the cable's recording side, which records the desktop"
    );
    h.engine.shutdown();
    assert_eq!(h.defaults(OUT), all_roles(&headphones().id));
}

#[test]
fn a_lane_ending_leaves_the_other_lane_s_defaults_to_its_claim() {
    // The speakers' lane plays on FxSound's driver and the microphone's waits on VB-Cable; Cable A
    // has the playback roles, unheard yet, when the microphone's lane is switched off. Its
    // hand-back puts Windows' defaults in CrossFX's path right — the speakers' roles back on
    // FxSound's driver, which still plays, not straight to the speakers past it.
    let [cable_in, cable_out] = cable();
    let [a_in, a_out] = cable_a();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            cable_in,
            cable_out.clone(),
            a_in.clone(),
            a_out,
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    assert_eq!(input_claim(&h), Some(cable_out.id.clone()));
    h.fake().defaults.output = all_roles(&a_in.id);
    h.forget();
    h.send(UiToAudio::DetachLane(IN));
    assert_eq!(h.defaults(OUT), playback_on(&fxsound().id, &speakers().id));
    assert_eq!(h.defaults(IN), all_roles(&microphone().id));
    assert_eq!(streams(&h), [(fxsound().id, speakers().id)]);
}

/// The status a lane published last, from what the engine sent since the last `forget`.
fn last_status_of(h: &Harness, direction: DeviceDirection) -> Option<AudioStatus> {
    h.messages()
        .into_iter()
        .rev()
        .filter_map(|message| match message {
            AudioToUi::Status {
                direction: lane,
                status,
            } if lane == direction => Some(status),
            _ => None,
        })
        .next()
}

#[test]
fn the_gui_is_told_what_the_microphone_s_endpoint_says_and_when_its_level_moves() {
    use crossfx_core::messages::MicrophoneFacts;

    let [cable_in, cable_out] = cable();
    let array = Endpoint {
        jack_subtype: "{DFF21BE5-F70F-11D0-B917-00A0C9223196}".to_owned(),
        ..microphone()
    };
    let mut h = harness_with(
        vec![speakers(), fxsound(), array, cable_in, cable_out.clone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    let id = microphone().id;
    let set = |h: &mut Harness, master: f32| {
        let level = super::levelling::EndpointLevel {
            muted: false,
            scalar: 0.5,
            master,
            channels: vec![master],
            lowest: -96.0,
            highest: 30.0,
            own: true,
        };
        let mixer = Arc::clone(&h.fake().mixer);
        mixer
            .lock()
            .expect("the mixer")
            .devices
            .insert(microphone().id, level);
    };
    let told = |h: &Harness| -> Vec<Option<MicrophoneFacts>> {
        h.messages()
            .into_iter()
            .filter_map(|message| match message {
                AudioToUi::Microphone(facts) => Some(facts),
                _ => None,
            })
            .collect()
    };
    set(&mut h, -6.2);
    h.fake().mic_raw = Some(true);
    h.start();
    h.fake().recorders.push(cable_out.id);
    h.send(UiToAudio::SelectDevice {
        node_name: id.clone(),
        direction: IN,
    });
    h.tick(SUPERVISOR_PERIOD);
    let mut facts = MicrophoneFacts {
        node_name: id.clone(),
        bluetooth: false,
        built_in: true,
        raw: Some(true),
        level_db: Some(-6.0),
    };
    assert_eq!(told(&h).last(), Some(&Some(facts.clone())));
    let watched = Arc::clone(&h.fake().microphone_watched);
    assert_eq!(*watched.lock().expect("watched"), [id]);

    // A level that moved is read once, with the next beat; a hair's breadth is not told.
    h.forget();
    for master in [-8.0, -11.0] {
        set(&mut h, master);
        let now = h.now;
        h.engine.event(Event::MicrophoneVolume, now);
    }
    h.tick(SUPERVISOR_PERIOD);
    facts.level_db = Some(-11.0);
    assert_eq!(told(&h), [Some(facts)]);
    h.forget();
    set(&mut h, -11.1);
    let now = h.now;
    h.engine.event(Event::MicrophoneVolume, now);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(told(&h), []);

    h.send(UiToAudio::DetachLane(IN));
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(told(&h), [None]);
    assert!(watched.lock().expect("watched").is_empty());
}

#[test]
fn the_microphone_lane_s_status_says_whether_its_stream_captures_raw() {
    // The owner's answer of 2026-11-23, «Сразу RAW»: the stream says how it opened the microphone
    // (`Opened::raw`, from `super::raw::open_microphone`), and the input lane's status carries it;
    // the output lane's loopback is never RAW and says nothing.
    for raw in [Some(true), Some(false)] {
        let [cable_in, cable_out] = cable();
        let mut h = harness_with(
            vec![
                speakers(),
                fxsound(),
                microphone(),
                cable_in,
                cable_out.clone(),
            ],
            all_roles(&speakers().id),
            all_roles(&microphone().id),
            &StartOptions::default(),
        );
        h.fake().mic_raw = raw;
        h.start();
        h.fake().recorders.push(cable_out.id.clone());
        h.send(UiToAudio::SelectDevice {
            node_name: microphone().id,
            direction: IN,
        });
        assert!(microphone_open(&h));
        h.forget();
        h.tick(SUPERVISOR_PERIOD);
        assert_eq!(h.engine.lanes.input.last_status.capture_raw, raw);
        assert_eq!(h.engine.lanes.output.last_status.capture_raw, None);
        // A lane without a stream says nothing of it.
        h.send(UiToAudio::DetachLane(IN));
        h.forget();
        h.tick(SUPERVISOR_PERIOD);
        assert!(!microphone_open(&h));
        assert_eq!(
            last_status_of(&h, IN).map(|status| status.capture_raw),
            Some(None),
            "said at once when the stream goes ({raw:?})"
        );
    }
}

#[test]
fn each_lane_s_status_carries_its_ring_s_jumps_the_device_s_starvation_and_the_drift() {
    let mut h = harness();
    h.start();
    {
        let shared = h
            .engine
            .lanes
            .output
            .stream
            .as_ref()
            .expect("the output lane plays")
            .shared();
        shared.frames.store(96_000, Ordering::Relaxed);
        shared.dropped.store(7000, Ordering::Relaxed);
        shared.starved.store(2, Ordering::Relaxed);
        shared.jumps.store(1, Ordering::Relaxed);
        shared.ppm.store((-37.5_f32).to_bits(), Ordering::Relaxed);
        shared.fill.store(1270, Ordering::Relaxed);
    }
    h.forget();
    h.tick(SUPERVISOR_PERIOD);
    let status = h
        .messages()
        .into_iter()
        .find_map(|message| match message {
            AudioToUi::Status {
                direction: OUT,
                status,
            } => Some(status),
            _ => None,
        })
        .expect("the output lane's status");
    assert_eq!(status.processed_secs, 2);
    assert_eq!(status.dropped_frames, 7000);
    assert_eq!(status.device_starved, 2);
    assert_eq!(status.overflow_jumps, 1);
    assert_eq!(status.drift_ppm, -37.5);
    assert_eq!(status.ring_fill_frames, 1270);
    // The fake stream never ran a pump, so it published no goal: what a real one does at its
    // start (`stream::stream`).
    assert_eq!(status.ring_target_frames, 0);

    // A stream that ends hands its counts to the lane; where its ring stood goes with it.
    h.send(UiToAudio::DetachLane(OUT));
    h.forget();
    h.tick(SUPERVISOR_PERIOD);
    let status = h.engine.lanes.output.last_status;
    assert_eq!(
        (
            status.device_starved,
            status.overflow_jumps,
            status.dropped_frames
        ),
        (2, 1, 7000),
        "summed over the lane's streams"
    );
    assert_eq!(
        (status.drift_ppm, status.ring_fill_frames),
        (0.0, 0),
        "no stream, no ring"
    );
}

#[test]
fn a_status_that_only_the_ring_moved_goes_out_once_a_second_and_a_counter_at_once() {
    let mut h = harness();
    h.start();
    fn shared(h: &Harness) -> &StreamShared {
        h.engine
            .lanes
            .output
            .stream
            .as_ref()
            .expect("the output lane plays")
            .shared()
    }
    let statuses = |h: &mut Harness| {
        h.messages()
            .into_iter()
            .filter(|message| matches!(message, AudioToUi::Status { direction: OUT, .. }))
            .count()
    };
    h.tick(SUPERVISOR_PERIOD);
    h.forget();
    // Where the ring stands moves at every tick: a status a second, not five.
    let mut sent = 0;
    for tick in 0..10_u16 {
        shared(&h)
            .ppm
            .store((f32::from(tick) * 0.1).to_bits(), Ordering::Relaxed);
        shared(&h)
            .fill
            .store(1264 + u32::from(tick), Ordering::Relaxed);
        h.tick(SUPERVISOR_PERIOD);
        sent += statuses(&mut h);
    }
    assert_eq!(sent, 2, "two seconds of ticks");
    // A counter goes out at the next tick, whatever the second.
    shared(&h).starved.store(1, Ordering::Relaxed);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(statuses(&mut h), 1);
    assert_eq!(h.engine.lanes.output.last_status.device_starved, 1);
}

// ---- the echo canceller's far end and its report (`echo`) --------------------------------------

/// A machine with the speakers, headphones and a USB headset to play to, the original's driver,
/// the microphone and a cable; the output lane on the speakers; the microphone picked, echo
/// cancellation on, and a call application (process 42) to record from the cable.
fn echo_harness(options: &StartOptions) -> (Harness, Endpoint) {
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            headphones(),
            super::endpoints::tests::usb_headset(),
            fxsound(),
            microphone(),
            cable_in,
            cable_out.clone(),
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        options,
    );
    h.fake().recorder_pids = vec![42];
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    h.send(UiToAudio::SetEchoCancel(true));
    (h, cable_out)
}

/// The far device the microphone's stream runs its canceller with, if it runs one.
fn far_of(h: &Harness) -> Option<String> {
    h.engine
        .lanes
        .input
        .stream
        .as_ref()
        .and_then(|stream| stream.plan().echo.as_ref())
        .map(|echo| echo.far.clone())
}

/// The microphone's stream was restarted: stopped, the defaults kept, and started again.
fn restarted(h: &Harness) -> bool {
    let [cable_in, _] = cable();
    h.did()
        == [
            Did::Stopped(IN, Duration::ZERO),
            Did::Started(IN, microphone().id, cable_in.id),
        ]
}

/// A new far device was chosen just now: nothing restarts within [`echo::FAR_CHANGE_HOLD`]
/// (Q3-F10, «Да, 0,5 с»), and the microphone's stream restarts with it once the hold is over —
/// at the first beat after it, the 200 ms tick's.
fn restarted_after_the_hold(h: &mut Harness) -> bool {
    h.tick(SUPERVISOR_PERIOD);
    h.tick(SUPERVISOR_PERIOD);
    if !h.did().is_empty() {
        return false;
    }
    h.tick(SUPERVISOR_PERIOD);
    restarted(h)
}

fn echo_reports(h: &Harness) -> Vec<(bool, String)> {
    h.messages()
        .into_iter()
        .filter_map(|message| match message {
            AudioToUi::EchoCancel { running, detail } => Some((running, detail)),
            _ => None,
        })
        .collect()
}

/// The PC-sound reports the GUI was told.
fn pc_sound_reports(h: &Harness) -> Vec<(bool, String)> {
    h.messages()
        .into_iter()
        .filter_map(|message| match message {
            AudioToUi::PcSoundInMic { running, detail } => Some((running, detail)),
            _ => None,
        })
        .collect()
}

/// The PC sound mixed into the microphone: off by default (no field in the plan), switched on it
/// carries the tap of the output lane (the virtual device programs play into), the stream is
/// restarted for it, and the report follows the PC-sound thread's state.
#[test]
fn pc_sound_setting_is_in_the_microphone_plan_and_its_report_follows() {
    let (mut h, cable_out) = echo_harness(&StartOptions::default());
    h.record_from(&cable_out.id);
    let plan_of = |h: &Harness| {
        h.engine
            .lanes
            .input
            .stream
            .as_ref()
            .and_then(|stream| stream.plan().pc_mix.clone())
    };
    assert_eq!(plan_of(&h), None, "off by default");
    h.send(UiToAudio::SetPcSoundInMic(true));
    let plan = plan_of(&h).expect("the microphone's stream carries the PC sound");
    let tap = h
        .engine
        .lanes
        .output
        .stream
        .as_ref()
        .map(|stream| stream.plan().capture.clone())
        .expect("the output lane runs");
    assert_eq!(plan.tap, tap, "the virtual device programs play into");
    assert!(pc_sound_reports(&h).contains(&(false, "starting".to_owned())));
    // The PC-sound thread says it mixes: the next beat reports it running, once.
    let stream = h
        .engine
        .lanes
        .input
        .stream
        .as_ref()
        .expect("the microphone's stream");
    stream
        .shared()
        .pc
        .set_state(crate::pc_mix::PcState::MixingProcess);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(h.engine.pc_sound_report(), (true, String::new()));
    assert!(pc_sound_reports(&h).contains(&(true, String::new())));
    // Toggled off: the plan loses it and the stream restarts without it.
    h.send(UiToAudio::SetPcSoundInMic(false));
    assert_eq!(plan_of(&h), None);
    assert_eq!(h.engine.pc_sound_report(), (false, String::new()));
    // The microphone closes: asked for, reported as not running because it is off.
    h.send(UiToAudio::SetPcSoundInMic(true));
    h.stop_recording_from(&cable_out.id);
    h.tick(RECORDER_LINGER + SUPERVISOR_PERIOD);
    assert_eq!(
        h.engine.pc_sound_report(),
        (false, "microphone_off".to_owned())
    );
}

/// Set the state the microphone's stream found its canceller's far end in.
fn far_state_now(h: &Harness, state: stream::EchoState) {
    if let Some(stream) = h.engine.lanes.input.stream.as_ref() {
        stream.shared().far.set_state(state);
    }
}

/// Design §2.1 rule 2: the far end is the device the call application recording from the cable
/// plays to, found by its process ID; when it moves to another device, the microphone's stream is
/// restarted with that one once the move has held [`echo::FAR_CHANGE_HOLD`] — and the report says
/// running.
#[test]
fn the_far_end_is_the_call_application_s_device_and_follows_it_by_a_restart() {
    let (mut h, cable_out) = echo_harness(&StartOptions::default());
    h.fake().playing.insert(headphones().id, vec![42, 7]);
    h.fake().playing.insert(speakers().id, vec![7]);
    h.record_from(&cable_out.id);
    assert_eq!(far_of(&h), Some(headphones().id), "where process 42 plays");
    assert!(
        echo_reports(&h).contains(&(true, String::new())),
        "running, once fed"
    );

    // The call application moves to the USB headset: heard on the next look, two seconds on.
    h.forget();
    let headset = super::endpoints::tests::usb_headset();
    h.fake().playing.remove(&headphones().id);
    h.fake().playing.insert(headset.id.clone(), vec![42]);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(h.did(), [], "not asked again before its time");
    h.tick(echo::CALLS_CHECK);
    assert!(restarted_after_the_hold(&mut h), "{:?}", h.did());
    assert_eq!(far_of(&h), Some(headset.id.clone()));

    // It stops playing: the output lane's device (rule 3).
    h.forget();
    h.fake().playing.clear();
    h.tick(echo::CALLS_CHECK);
    assert!(restarted_after_the_hold(&mut h), "{:?}", h.did());
    assert_eq!(far_of(&h), Some(speakers().id));
    // Nothing changes: nothing restarts.
    h.forget();
    h.tick(echo::CALLS_CHECK);
    assert_eq!(h.did(), []);
    // Nothing records: where things play is not asked at all.
    h.stop_recording_from(&cable_out.id);
    let asked = h.fake().playing_asked;
    h.tick(echo::CALLS_CHECK);
    h.tick(echo::CALLS_CHECK);
    assert_eq!(h.fake().playing_asked, asked);
}

/// The user's pick ("Echo reference") comes first, after the hold as every change; "Automatic"
/// goes back to the rules.
#[test]
fn the_user_s_pick_of_the_far_device_comes_first() {
    let (mut h, cable_out) = echo_harness(&StartOptions::default());
    h.record_from(&cable_out.id);
    assert_eq!(far_of(&h), Some(speakers().id), "the output lane's device");
    h.forget();
    h.send(UiToAudio::SetEchoReference(Some(headphones().id)));
    assert!(restarted_after_the_hold(&mut h), "{:?}", h.did());
    assert_eq!(far_of(&h), Some(headphones().id));
    h.forget();
    h.send(UiToAudio::SetEchoReference(None));
    assert!(restarted_after_the_hold(&mut h), "{:?}", h.did());
    assert_eq!(far_of(&h), Some(speakers().id));
    // A pick that is not a real playback device is passed over.
    h.forget();
    h.send(UiToAudio::SetEchoReference(Some(fxsound().id)));
    assert_eq!(h.did(), []);
}

/// [`crossfx_core::EchoListening`]: by what Windows says of the far device, unless the user says
/// otherwise; the microphone's stream is restarted with the other canceller.
#[test]
fn the_canceller_counts_on_headphones_by_the_device_or_by_the_users_word() {
    use crossfx_core::EchoListening as L;
    let (mut h, cable_out) = echo_harness(&StartOptions::default());
    h.record_from(&cable_out.id);
    let worn = |h: &Harness| h.engine.echo_plan().map(|plan| plan.headphones);
    assert_eq!(worn(&h), Some(false), "the speakers");
    h.forget();
    h.send(UiToAudio::SetEchoListening(L::Headphones));
    for _ in 0..5 {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert_ne!(h.did(), [], "the running stream takes it");
    assert_eq!(worn(&h), Some(true));
    assert!(h.engine.effect_in_headphones());
    h.send(UiToAudio::SetEchoListening(L::Automatic));
    for _ in 0..5 {
        h.tick(SUPERVISOR_PERIOD);
    }
    h.forget();
    h.send(UiToAudio::SetEchoReference(Some(headphones().id)));
    assert!(restarted_after_the_hold(&mut h), "{:?}", h.did());
    assert_eq!(worn(&h), Some(true), "Windows says headphones");
    assert!(
        !h.engine.effect_in_headphones(),
        "the effect goes by the default devices"
    );
    h.send(UiToAudio::SetEchoListening(L::Speakers));
    assert_eq!(worn(&h), Some(false));
}

/// Q3-F10, «Да, 0,5 с»: a far device chosen and taken back within [`echo::FAR_CHANGE_HOLD`]
/// restarts nothing — the user's pick flicked to the headphones and back to "Automatic".
#[test]
fn a_far_device_chosen_and_taken_back_within_the_hold_restarts_nothing() {
    let (mut h, cable_out) = echo_harness(&StartOptions::default());
    h.record_from(&cable_out.id);
    assert_eq!(far_of(&h), Some(speakers().id));
    h.forget();
    h.send(UiToAudio::SetEchoReference(Some(headphones().id)));
    h.tick(SUPERVISOR_PERIOD);
    h.tick(SUPERVISOR_PERIOD);
    h.send(UiToAudio::SetEchoReference(None));
    for _ in 0..10 {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert_eq!(h.did(), [], "the microphone ran on throughout");
    assert_eq!(far_of(&h), Some(speakers().id));
    assert_eq!(h.engine.far.change, None, "nothing left waiting");
}

/// A choice that holds restarts the microphone once, after the hold; another choice made during
/// the wait starts it again, from when that one was made.
#[test]
fn a_far_device_that_holds_restarts_the_microphone_once_and_another_change_waits_afresh() {
    let (mut h, cable_out) = echo_harness(&StartOptions::default());
    h.record_from(&cable_out.id);
    h.forget();
    // The headphones, then the USB headset 400 ms later: the headphones' hold would have ended
    // at 600 ms; the headset's ends at 900 ms, and only it is restarted for.
    let headset = super::endpoints::tests::usb_headset();
    h.send(UiToAudio::SetEchoReference(Some(headphones().id)));
    h.tick(SUPERVISOR_PERIOD);
    h.tick(SUPERVISOR_PERIOD);
    h.send(UiToAudio::SetEchoReference(Some(headset.id.clone())));
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(h.did(), [], "600 ms: the headphones never held");
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(h.did(), [], "800 ms: the headset has held 400 ms");
    h.tick(SUPERVISOR_PERIOD);
    assert!(restarted(&h), "1000 ms: {:?}", h.did());
    assert_eq!(far_of(&h), Some(headset.id.clone()));
    // Once: the stream that runs now has the device chosen.
    h.forget();
    for _ in 0..10 {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert_eq!(h.did(), []);
    assert_eq!(h.engine.far.change, None);
}

/// The automatic choice waits the same: the output lane moves to the headphones at once, and
/// the microphone follows its far end there only after the hold.
#[test]
fn the_output_lane_s_move_moves_the_far_end_only_after_the_hold() {
    let (mut h, cable_out) = echo_harness(&StartOptions::default());
    h.record_from(&cable_out.id);
    assert_eq!(far_of(&h), Some(speakers().id), "the output lane's device");
    h.forget();
    h.send(UiToAudio::SelectDevice {
        node_name: headphones().id,
        direction: OUT,
    });
    assert_eq!(
        h.engine.lanes.output.target.as_deref(),
        Some(headphones().id.as_str()),
        "the speakers' lane moves at once"
    );
    let microphone_restarts = |h: &Harness| {
        h.did()
            .iter()
            .filter(|did| matches!(did, Did::Started(IN, ..)))
            .count()
    };
    assert_eq!(microphone_restarts(&h), 0, "{:?}", h.did());
    assert_eq!(far_of(&h), Some(speakers().id));
    h.tick(SUPERVISOR_PERIOD);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(microphone_restarts(&h), 0, "{:?}", h.did());
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(microphone_restarts(&h), 1, "{:?}", h.did());
    assert_eq!(far_of(&h), Some(headphones().id));
    for _ in 0..10 {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert_eq!(microphone_restarts(&h), 1, "{:?}", h.did());
}

/// A microphone stream that starts takes the far device chosen at once: the hold is for a stream
/// that runs, which a restart would cut.
#[test]
fn a_microphone_stream_that_starts_takes_the_far_device_chosen_at_once() {
    let (mut h, cable_out) = echo_harness(&StartOptions::default());
    assert!(!microphone_open(&h), "nothing records yet");
    h.send(UiToAudio::SetEchoReference(Some(headphones().id)));
    h.forget();
    h.record_from(&cable_out.id);
    let [cable_in, _] = cable();
    assert_eq!(h.did(), [Did::Started(IN, microphone().id, cable_in.id)]);
    assert_eq!(far_of(&h), Some(headphones().id), "no wait");
    assert_eq!(h.engine.far.change, None);
}

/// Design r5: the original FxSound runs with its virtual endpoint as every playback default. The
/// output lane stands aside, held on its device, which is the far end (rule 3); after a detach,
/// the last device it played to (rule 5); never the virtual endpoint.
#[test]
fn with_the_original_fxsound_running_the_far_end_is_the_output_lane_s_device_then_its_last() {
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            cable_in,
            cable_out.clone(),
        ],
        all_roles(&fxsound().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.fake().original = Some("FxSound.exe (process 12364)".to_owned());
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: speakers().id,
        direction: OUT,
    });
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    h.send(UiToAudio::SetEchoCancel(true));
    h.record_from(&cable_out.id);
    assert!(h.engine.lanes.output.held, "the output lane stands aside");
    assert_eq!(far_of(&h), Some(speakers().id));
    h.forget();
    h.send(UiToAudio::DetachLane(OUT));
    assert_eq!(h.engine.lanes.output.target, None);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(far_of(&h), Some(speakers().id), "the last one, kept");
    assert_eq!(
        h.engine.far.choice,
        endpoints::FarChoice::Device {
            id: speakers().id,
            rule: endpoints::FarRule::LastOutput,
        }
    );
    assert!(
        !h.did().contains(&Did::Stopped(IN, Duration::ZERO)),
        "the same device: the microphone is not restarted"
    );
}

/// Rule 6: no device to take the far end from — the output lane off, every playback default on a
/// virtual endpoint — runs the microphone without the canceller, and the report says why; a device
/// that becomes known restarts it with the canceller.
#[test]
fn with_no_far_device_the_microphone_runs_without_the_canceller_and_says_so() {
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            cable_in,
            cable_out.clone(),
        ],
        all_roles(&fxsound().id),
        all_roles(&microphone().id),
        &StartOptions {
            output_enabled: false,
            ..StartOptions::default()
        },
    );
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    h.send(UiToAudio::SetEchoCancel(true));
    h.record_from(&cable_out.id);
    assert!(h.engine.lanes.input.stream.is_some(), "the microphone runs");
    assert_eq!(far_of(&h), None, "without a canceller");
    assert!(
        echo_reports(&h).contains(&(false, echo::NO_REFERENCE.to_owned())),
        "and says why"
    );
    h.forget();
    h.send(UiToAudio::SetEchoReference(Some(speakers().id)));
    assert!(restarted_after_the_hold(&mut h), "{:?}", h.did());
    assert_eq!(far_of(&h), Some(speakers().id));
    // While the pick waits its hold, a device is known and the canceller is about to start:
    // nothing to explain; then running.
    assert_eq!(
        echo_reports(&h),
        [(false, String::new()), (true, String::new())]
    );
}

/// A far device another application holds in exclusive mode: the microphone runs on, the report
/// says so, and the device is probed on the backoff — never reopened on the running stream —
/// with the stream restarted only once the probe succeeds.
#[test]
fn a_busy_far_device_is_probed_and_the_microphone_restarted_once_it_is_free() {
    let (mut h, cable_out) = echo_harness(&StartOptions::default());
    h.fake().far_state = stream::EchoState::FarInUse;
    h.fake().far_refused = Some(FarRefused::InUse);
    h.record_from(&cable_out.id);
    assert_eq!(
        echo_reports(&h).last(),
        Some(&(false, echo::SPEAKERS_IN_USE.to_owned()))
    );
    h.forget();
    // Seen at the next tick, probed a backoff's first step later.
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(h.fake().probed, Vec::<String>::new());
    h.tick(Duration::from_millis(BACKOFF_MS[0]));
    assert_eq!(h.fake().probed, [speakers().id], "probed");
    assert_eq!(h.did(), [], "and refused: nothing restarted");
    h.tick(Duration::from_millis(BACKOFF_MS[0]));
    assert_eq!(h.fake().probed.len(), 1, "the backoff grows");
    // Free: the next probe succeeds, and the stream restarts with it.
    h.fake().far_refused = None;
    h.fake().far_state = stream::EchoState::Running;
    h.tick(Duration::from_millis(BACKOFF_MS[1]));
    assert_eq!(h.fake().probed.len(), 2);
    assert!(restarted(&h), "{:?}", h.did());
    assert!(
        !h.engine.far.forget_learnt,
        "it never had a loopback to lose"
    );
    assert_eq!(echo_reports(&h).last(), Some(&(true, String::new())));
}

/// Fix round 3, ra4: while another far device waits its [`echo::FAR_CHANGE_HOLD`], the running
/// stream's far device that cannot be had is not probed, and its backoff is left as it was — a
/// choice taken back within the hold finds the next probe where it was due; a choice that holds
/// restarts the microphone once, with no probe of the old device in between.
#[test]
fn a_far_device_change_that_waits_its_hold_leaves_the_old_device_s_probe_alone() {
    let (mut h, cable_out) = echo_harness(&StartOptions::default());
    h.record_from(&cable_out.id);
    assert_eq!(far_of(&h), Some(speakers().id));
    h.fake().far_refused = Some(FarRefused::Unavailable);
    far_state_now(&h, stream::EchoState::FarUnavailable);
    h.forget();
    // Seen at the next tick, probed a backoff's first step later, and refused.
    h.tick(SUPERVISOR_PERIOD);
    h.tick(Duration::from_millis(BACKOFF_MS[0]));
    assert_eq!(h.fake().probed, [speakers().id], "probed once");
    let (attempts, due) = (h.engine.far.attempts, h.engine.far.next_probe);
    assert_eq!(attempts, 1);
    assert_eq!(due, Some(h.now + Duration::from_millis(BACKOFF_MS[1])));

    // The user picks the headphones: two ticks reach the old device's next probe, and neither
    // probes it nor restarts anything.
    h.send(UiToAudio::SetEchoReference(Some(headphones().id)));
    h.tick(SUPERVISOR_PERIOD);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(Some(h.now), due, "the old device's probe is due by now");
    assert_eq!(
        h.fake().probed.len(),
        1,
        "not probed while the change waits"
    );
    assert_eq!(h.did(), [], "nothing restarted");
    assert_eq!(
        (h.engine.far.attempts, h.engine.far.next_probe),
        (attempts, due),
        "the backoff left as it was"
    );

    // Taken back to "Automatic" within the hold: no restart, and the old device is probed at
    // the probe that was due, on the backoff it had.
    h.send(UiToAudio::SetEchoReference(None));
    assert_eq!(h.engine.far.change, None, "nothing left waiting");
    assert_eq!(h.fake().probed.len(), 2, "probed at the old next probe");
    assert_eq!(h.engine.far.attempts, attempts + 1, "the backoff goes on");
    assert_eq!(h.did(), [], "refused again: nothing restarted");

    // Picked again, and held: exactly one restart, with no probe in between.
    h.send(UiToAudio::SetEchoReference(Some(headphones().id)));
    assert!(restarted_after_the_hold(&mut h), "{:?}", h.did());
    assert_eq!(h.fake().probed.len(), 2, "no probe during the hold");
    assert_eq!(far_of(&h), Some(headphones().id));
    h.forget();
    for _ in 0..10 {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert_eq!(h.did(), [], "once");
}

/// A far device gone under the running stream: the endpoints are read again, the report waits
/// for the speakers once the grace is up, and when the device can be looped back again the
/// stream restarts, its canceller started from the hint rather than from the delay the last one
/// learnt (Q3-F3); a loopback that failed otherwise says the canceller stopped.
#[test]
fn a_far_device_gone_is_waited_for_and_its_canceller_starts_afresh() {
    let (mut h, cable_out) = echo_harness(&StartOptions::default());
    h.record_from(&cable_out.id);
    let _ = h.messages();
    h.fake().far_refused = Some(FarRefused::Unavailable);
    far_state_now(&h, stream::EchoState::FarGone);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(echo_reports(&h), [(false, String::new())], "not said yet");
    h.tick(echo::SPEAKERS_GRACE);
    assert_eq!(
        echo_reports(&h),
        [(false, echo::WAITING_FOR_SPEAKERS.to_owned())]
    );
    h.forget();
    h.fake().far_refused = None;
    h.tick(Duration::from_millis(BACKOFF_MS[2]));
    assert!(restarted(&h), "{:?}", h.did());
    assert!(
        !h.engine.far.forget_learnt,
        "set for the stream it restarted, and taken by it"
    );
    // Failed otherwise: the Linux text.
    let _ = h.messages();
    far_state_now(&h, stream::EchoState::FarFailed);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(echo_reports(&h), [(false, echo::STOPPED.to_owned())]);
}

/// Review a2: a far device whose loopback opens and fails again a second after every restart is
/// probed on a growing backoff, not every 200 ms (each restart is a hole in the user's voice); a
/// canceller that has held for `echo::FAR_STABLE` has the backoff forgiven.
#[test]
fn a_far_end_that_fails_again_after_each_restart_is_retried_on_a_growing_backoff() {
    let (mut h, cable_out) = echo_harness(&StartOptions::default());
    h.record_from(&cable_out.id);
    h.tick(SUPERVISOR_PERIOD);
    // Restart, run a second, fail; how long until the probe that restarts it.
    let fail_and_wait = |h: &mut Harness| {
        h.tick(Duration::from_secs(1));
        far_state_now(h, stream::EchoState::FarFailed);
        h.forget();
        let probes = h.fake().probed.len();
        let mut waited = Duration::ZERO;
        while h.fake().probed.len() == probes {
            h.tick(SUPERVISOR_PERIOD);
            waited += SUPERVISOR_PERIOD;
            assert!(waited < Duration::from_secs(20), "never probed");
        }
        assert!(restarted(h), "{:?}", h.did());
        waited
    };
    let waits: Vec<Duration> = (0..5).map(|_| fail_and_wait(&mut h)).collect();
    assert!(
        waits.windows(2).all(|pair| pair[1] > pair[0]),
        "the backoff grows: {waits:?}"
    );
    assert!(
        waits[4] >= Duration::from_millis(BACKOFF_MS[4]),
        "{waits:?}"
    );
    // Held for FAR_STABLE: forgiven, and the next failure is probed at the first step again.
    h.tick(SUPERVISOR_PERIOD);
    h.tick(echo::FAR_STABLE);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(h.engine.far.attempts, 0, "forgiven");
    let again = fail_and_wait(&mut h);
    assert!(again <= waits[0], "{again:?} against {waits:?}");
}

/// Review a3, design §2.1 rule 5: the output lane's last device is kept whenever it targets one,
/// not only while the microphone runs. The original FxSound runs with every playback default on
/// its virtual endpoint; the output lane moves from the speakers to the headphones and is
/// detached before anything records: when a call opens the microphone, the far end is the
/// headphones (rule 5), not the stale speakers and not "no device".
#[test]
fn the_output_lane_s_last_device_is_kept_while_the_microphone_is_closed() {
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            headphones(),
            fxsound(),
            microphone(),
            cable_in,
            cable_out.clone(),
        ],
        all_roles(&fxsound().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.fake().original = Some("FxSound.exe (process 12364)".to_owned());
    h.fake().recorder_pids = vec![42];
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: speakers().id,
        direction: OUT,
    });
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    // Echo cancellation switched on while the output lane is on the speakers; then it moves.
    h.send(UiToAudio::SetEchoCancel(true));
    h.send(UiToAudio::SelectDevice {
        node_name: headphones().id,
        direction: OUT,
    });
    assert!(h.engine.lanes.input.stream.is_none(), "nothing records yet");
    h.send(UiToAudio::DetachLane(OUT));
    assert_eq!(h.engine.lanes.output.target, None);
    h.tick(SUPERVISOR_PERIOD);
    h.record_from(&cable_out.id);
    assert!(h.engine.lanes.input.stream.is_some(), "the call opens it");
    assert_eq!(far_of(&h), Some(headphones().id));
    assert_eq!(
        h.engine.far.choice,
        endpoints::FarChoice::Device {
            id: headphones().id,
            rule: endpoints::FarRule::LastOutput,
        }
    );
}

/// The running canceller's findings go to the GUI once a second, with the far device's name and
/// the rule that chose it, the delay hint and the far FIFO's counters (review a1, a4); none
/// before the stream thread has published any.
#[test]
fn the_running_canceller_s_findings_are_sent_once_a_second() {
    let (mut h, cable_out) = echo_harness(&StartOptions::default());
    h.record_from(&cable_out.id);
    let findings = |h: &Harness| {
        h.messages()
            .into_iter()
            .filter_map(|message| match message {
                AudioToUi::EchoCancelStats(stats) => Some(stats),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    h.tick(echo::STATS_EVERY);
    assert_eq!(findings(&h), [], "nothing published yet");
    let verdict = super::presence::Verdict {
        floor_db: Some(-70.25),
        echo_heard: Some(true),
        echo_removed: Some(true),
        removed_db: Some(13.5),
        echo_left: false,
        cap_held: false,
        judged: 14,
    };
    let stats = crossfx_aec::AecStats {
        erle_db: Some(8.0),
        delay_ms: Some(120),
        converged: true,
        echo_found: true,
        ..crossfx_aec::AecStats::default()
    };
    let fifo = super::far_end::FarStats {
        packets: 1_000,
        late_frames: 48,
        quiet_spells: 2,
        ..super::far_end::FarStats::default()
    };
    if let Some(stream) = h.engine.lanes.input.stream.as_ref() {
        let far = &stream.shared().far;
        far.publish_findings(&stats, &verdict, false);
        far.hint_ms.store(26, std::sync::atomic::Ordering::Relaxed);
        far.publish(&fifo, -12.5, 14.0, 13.375);
    }
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(
        findings(&h),
        [crossfx_core::messages::EchoCancelStats {
            far_end: speakers().label().to_owned(),
            far_end_from: "output lane".to_owned(),
            floor_db: Some(-70.25),
            echo_heard: Some(true),
            removed_db: Some(13.5),
            echo_removed: Some(true),
            echo_left: false,
            gain_capped: false,
            erle_db: Some(8.0),
            delay_ms: Some(120),
            converged: true,
            echo_found: true,
            non_finite_samples: 0,
            delay_hint_ms: Some(26),
            far_fifo: crossfx_core::messages::EchoFarFifo {
                packets: 1_000,
                late_frames: 48,
                quiet_spells: 2,
                ppm: -12.5,
                fill_ms: 14.0,
                set_point_ms: 13.375,
                ..crossfx_core::messages::EchoFarFifo::default()
            },
        }]
    );
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(findings(&h), [], "not again within the second");
    h.tick(echo::STATS_EVERY);
    assert_eq!(findings(&h).len(), 1);
}

/// Design §9.2's restart policy, the other half: a far end that goes quiet, loses packets or is
/// marked discontinuous is the stream thread's own business (its FIFO fills the time with zeros,
/// `super::far_end`). The control thread restarts nothing for it, probes nothing, builds no new
/// canceller and tells the GUI nothing new: the same stream runs on, its canceller with it.
#[test]
fn a_quiet_or_broken_far_end_restarts_nothing_and_keeps_its_canceller() {
    let (mut h, cable_out) = echo_harness(&StartOptions::default());
    h.record_from(&cable_out.id);
    assert_eq!(far_of(&h), Some(speakers().id));
    let stream_at = |h: &Harness| {
        h.engine
            .lanes
            .input
            .stream
            .as_ref()
            .map(|stream| std::ptr::from_ref(stream.shared()))
    };
    let before = stream_at(&h);
    assert!(before.is_some());
    h.forget();
    let stats = super::far_end::FarStats {
        packets: 2_000,
        gap_frames: 4_800,
        late_frames: 960,
        dropped_frames: 480,
        jumps: 0,
        discontinuities: 2,
        quiet_spells: 5,
    };
    if let Some(stream) = h.engine.lanes.input.stream.as_ref() {
        stream.shared().far.publish(&stats, 312.5, 13.4, 13.4);
    }
    for _ in 0..10 {
        h.tick(echo::CALLS_CHECK);
    }
    assert_eq!(h.did(), [], "nothing restarted");
    assert_eq!(h.fake().probed, Vec::<String>::new(), "nothing probed");
    assert_eq!(echo_reports(&h), [], "still running: nothing to tell");
    assert_eq!(
        stream_at(&h),
        before,
        "the same stream, so the same canceller"
    );
    assert!(!h.engine.far.forget_learnt);
    assert_eq!(h.engine.far.attempts, 0);
}

/// `SetEchoCancel` on Windows is answered every time, with where the canceller stands then, and
/// the report follows the microphone's stream after it: not running (and nothing to explain)
/// while nobody records, running once a call application records and the stream is fed, not
/// running again when the call ends or echo cancellation is switched off.
#[test]
fn echo_cancellation_is_answered_at_every_switch_and_its_report_follows_the_microphone() {
    let (mut h, cable_out) = echo_harness(&StartOptions::default());
    let quiet = (false, String::new());
    let running = (true, String::new());
    assert_eq!(
        echo_reports(&h).last(),
        Some(&quiet),
        "answered: nobody records yet"
    );
    h.send(UiToAudio::SetEchoCancel(true));
    assert_eq!(
        echo_reports(&h),
        std::slice::from_ref(&quiet),
        "the same again, answered again"
    );
    h.record_from(&cable_out.id);
    assert_eq!(
        echo_reports(&h),
        std::slice::from_ref(&running),
        "fed: running"
    );
    h.tick(echo::CALLS_CHECK);
    assert_eq!(echo_reports(&h), [], "told once");

    h.send(UiToAudio::SetEchoCancel(false));
    assert_eq!(echo_reports(&h), std::slice::from_ref(&quiet), "off");
    assert_eq!(far_of(&h), None);
    h.send(UiToAudio::SetEchoCancel(true));
    assert_eq!(
        echo_reports(&h),
        [quiet.clone(), running.clone()],
        "answered while its stream restarts, then running"
    );
    assert_eq!(far_of(&h), Some(speakers().id));

    // The call ends: the microphone stays open a moment for a recorder that starts again, and
    // running with it; then it closes.
    h.stop_recording_from(&cable_out.id);
    assert_eq!(echo_reports(&h), [], "still open");
    h.tick(RECORDER_LINGER + SUPERVISOR_PERIOD);
    assert_eq!(echo_reports(&h), [quiet], "the call ended");
    h.record_from(&cable_out.id);
    assert_eq!(echo_reports(&h), [running], "and the next one");
}

/// No message in the lanes' sources breaks a line by mistake: a string meant to go on with a
/// backslash at its line's end, written instead as an escaped line break and the next line's
/// indentation, logs one entry split over two lines, the second without the timestamp and lane
/// a line-based reader of crossfx.log looks for (fix round 3, N1: the far end's stop line).
#[test]
fn no_message_breaks_its_line_by_mistake() {
    let sources = [
        ("com.rs", include_str!("com.rs")),
        ("deadline.rs", include_str!("deadline.rs")),
        ("defaults.rs", include_str!("defaults.rs")),
        ("echo.rs", include_str!("echo.rs")),
        ("endpoints.rs", include_str!("endpoints.rs")),
        ("far_end.rs", include_str!("far_end.rs")),
        ("format.rs", include_str!("format.rs")),
        ("mod.rs", include_str!("mod.rs")),
        ("original.rs", include_str!("original.rs")),
        ("presence.rs", include_str!("presence.rs")),
        ("probe.rs", include_str!("probe.rs")),
        ("pump.rs", include_str!("pump.rs")),
        ("raw.rs", include_str!("raw.rs")),
        ("record.rs", include_str!("record.rs")),
        ("ring.rs", include_str!("ring.rs")),
        ("stream.rs", include_str!("stream.rs")),
    ];
    // An escaped line break followed by indentation; built here so this file never matches.
    let broken = format!("{}n  ", char::from(0x5c));
    let found: Vec<String> = sources
        .iter()
        .flat_map(|(name, source)| {
            source
                .lines()
                .enumerate()
                .filter(|(_, line)| line.contains(&broken))
                .map(move |(n, _)| format!("{name}:{}", n + 1))
        })
        .collect();
    assert_eq!(
        found,
        Vec::<String>::new(),
        "a message split by an escaped line break"
    );
}

// ---- the sound mode (the selector design §7.5, §7.6; S1) ------------------------------------

/// FxSound's driver, VB-Cable and the Realtek devices, every default on the speakers and the
/// microphone, started with the sound mode `mode`.
fn driver_and_cable(mode: AudioMode) -> Harness {
    let [cable_in, cable_out] = cable();
    harness_with(
        vec![speakers(), fxsound(), microphone(), cable_in, cable_out],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            audio_mode: mode,
            ..StartOptions::default()
        },
    )
}

/// The resolutions the GUI was told of, in order.
fn resolutions(messages: &[AudioToUi]) -> Vec<Resolution> {
    messages
        .iter()
        .filter_map(|message| match message {
            AudioToUi::AudioMode(resolution) => Some(resolution.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn auto_stands_on_fxsound_s_driver_before_the_cable_as_1_0_did_and_says_so() {
    let mut h = driver_and_cable(AudioMode::Auto);
    h.start();
    assert_eq!(
        h.did().first(),
        Some(&Did::Started(OUT, fxsound().id, speakers().id))
    );
    let told = resolutions(&h.messages());
    assert_eq!(told.len(), 1, "told once: {told:?}");
    let resolution = &told[0];
    assert_eq!(resolution.effective, Some(Entry::FxsoundOther));
    assert_eq!(resolution.unavailable, None);
    assert!(resolution.status(Entry::Cable).available());
    assert_eq!(
        resolution.status(Entry::Apo).reason,
        Some(Reason::Windows10),
        "the fake host reports no Windows 11 APO facts"
    );
    assert!(!resolution.apo_offer);
    // Nothing changed: not told again.
    h.send(UiToAudio::RescanDevices);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(resolutions(&h.messages()), []);
}

#[test]
fn an_explicit_cable_starts_the_output_lane_on_the_cable_beside_fxsound_s_driver() {
    let [cable_in, cable_out] = cable();
    let mut h = driver_and_cable(AudioMode::Cable);
    h.start();
    let did = h.did();
    assert_eq!(
        did.first(),
        Some(&Did::Started(OUT, cable_in.id.clone(), speakers().id)),
        "never first on the FxSound device: {did:?}"
    );
    assert!(
        !did.iter()
            .any(|did| matches!(did, Did::SetDefault(OUT, id, _) if *id == fxsound().id)),
        "{did:?}"
    );
    assert_eq!(h.defaults(OUT), playback_on(&cable_in.id, &speakers().id));
    let told = resolutions(&h.messages());
    assert_eq!(told.last().and_then(|r| r.effective), Some(Entry::Cable));
    // The cable is CrossFX's now, never a device to pick; FxSound's driver never is either.
    let devices = h.engine.devices();
    assert!(devices.iter().all(|device| {
        device.name != cable_in.id && device.name != cable_out.id && device.name != fxsound().id
    }));
}

#[test]
fn switching_the_sound_mode_moves_the_output_lane_and_hands_the_old_device_s_default_back() {
    let [cable_in, cable_out] = cable();
    let mut h = driver_and_cable(AudioMode::Auto);
    h.start();
    assert_eq!(h.defaults(OUT), playback_on(&fxsound().id, &speakers().id));
    h.forget();

    h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
    let did = h.did();
    let handed_back = did
        .iter()
        .position(|did| *did == Did::SetDefault(OUT, speakers().id, Role::Console))
        .unwrap_or_else(|| panic!("the FxSound device's default goes back first: {did:?}"));
    let started = did
        .iter()
        .position(|did| *did == Did::Started(OUT, cable_in.id.clone(), speakers().id))
        .unwrap_or_else(|| panic!("then the lane starts on the cable: {did:?}"));
    assert!(handed_back < started, "{did:?}");
    assert_eq!(h.defaults(OUT), playback_on(&cable_in.id, &speakers().id));
    let told = resolutions(&h.messages());
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].chosen, AudioMode::Cable);
    assert_eq!(told[0].effective, Some(Entry::Cable));
    assert!(
        h.engine
            .devices()
            .iter()
            .all(|device| device.name != cable_in.id && device.name != cable_out.id),
        "the lane's cable is no device"
    );

    // The same choice again does nothing.
    h.forget();
    h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
    assert_eq!(h.did(), []);
    assert_eq!(resolutions(&h.messages()), []);

    // Back to automatic: FxSound's driver again, and the cable a device once more.
    h.send(UiToAudio::SetAudioMode(AudioMode::Auto));
    assert_eq!(h.defaults(OUT), playback_on(&fxsound().id, &speakers().id));
    assert!(
        h.did()
            .contains(&Did::Started(OUT, fxsound().id, speakers().id))
    );
    assert!(
        h.engine
            .devices()
            .iter()
            .any(|device| device.name == cable_in.id),
        "a cable no lane stands on is offered, as in 1.0"
    );
}

#[test]
fn an_explicit_apo_runs_as_auto_and_says_it_is_in_development() {
    let mut h = driver_and_cable(AudioMode::Apo);
    h.start();
    assert_eq!(
        h.did().first(),
        Some(&Did::Started(OUT, fxsound().id, speakers().id))
    );
    let told = resolutions(&h.messages());
    let resolution = told.last().expect("told");
    assert_eq!(resolution.chosen, AudioMode::Apo, "the choice stays");
    assert_eq!(resolution.effective, Some(Entry::FxsoundOther));
    assert_eq!(
        resolution.unavailable,
        Some(Unavailable {
            entry: Entry::Apo,
            reason: Reason::Windows10,
        })
    );
}

#[test]
fn an_unavailable_explicit_entry_falls_back_and_comes_back_when_it_does() {
    // The cable chosen, none installed: FxSound's driver, with the reason.
    let mut h = harness_with(
        vec![speakers(), fxsound(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            audio_mode: AudioMode::Cable,
            ..StartOptions::default()
        },
    );
    h.start();
    let told = resolutions(&h.messages());
    assert_eq!(
        told.last().and_then(|r| r.effective),
        Some(Entry::FxsoundOther)
    );
    assert_eq!(
        told.last().and_then(|r| r.unavailable),
        Some(Unavailable {
            entry: Entry::Cable,
            reason: Reason::NoCable,
        })
    );
    // VB-Cable installed: the chosen cable, without a restart or a new choice.
    let [cable_in, cable_out] = cable();
    h.fake().endpoints.extend([cable_in.clone(), cable_out]);
    h.forget();
    h.event(Event::Devices);
    assert!(
        h.did()
            .contains(&Did::Started(OUT, cable_in.id.clone(), speakers().id))
    );
    let told = resolutions(&h.messages());
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].effective, Some(Entry::Cable));
    assert_eq!(told[0].unavailable, None);
}

#[test]
fn the_original_fxsound_running_changes_no_sound_mode() {
    let mut h = driver_and_cable(AudioMode::Auto);
    h.fake().original = Some(r"C:\Program Files\FxSound LLC\FxSound\FxSound.exe".to_owned());
    h.start();
    assert_eq!(h.did(), [], "the lane stands aside");
    let told = resolutions(&h.messages());
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].effective, Some(Entry::FxsoundOther));
    // It quits: the same mode, nothing told, and the lane takes over.
    h.fake().original = None;
    h.tick(ORIGINAL_EVERY);
    assert_eq!(resolutions(&h.messages()), []);
    assert_eq!(
        h.did().first(),
        Some(&Did::Started(OUT, fxsound().id, speakers().id))
    );
}

#[test]
fn the_mode_moving_the_speakers_onto_the_microphone_s_cable_stops_the_microphone_first() {
    // FxSound's driver for the speakers, VB-Cable with its two ways in for the microphone, which
    // stands on "CABLE In 16ch" (it sorts first) with a call recording from "CABLE Output". Then
    // the user chooses the cable for the speakers: they take "CABLE In 16ch" too, and the
    // microphone may not stay on "CABLE Input", which plays into the same "CABLE Output".
    let [cable_in, cable_out] = cable();
    let in_16ch = cable_16ch();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            microphone(),
            cable_in.clone(),
            in_16ch.clone(),
            cable_out.clone(),
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    h.record_from(&cable_out.id);
    assert_eq!(
        h.engine
            .lanes
            .input
            .virtual_device
            .as_ref()
            .map(|device| device.render.clone()),
        Some(in_16ch.id.clone())
    );
    h.forget();
    h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
    let did = h.did();
    let (stopped, started) = microphone_stopped_and_speakers_started(&did, &in_16ch.id);
    assert!(stopped < started, "{did:?}");
    assert!(
        !did.iter()
            .any(|did| matches!(did, Did::Started(IN, _, render) if *render == cable_in.id)),
        "never onto the other way into the same cable: {did:?}"
    );
    assert!(h.messages().contains(&AudioToUi::Error {
        direction: Some(IN),
        message: AudioError::NoVirtualInputDevice.to_string(),
    }));
}

#[test]
fn the_speakers_on_one_way_into_the_cable_leave_the_microphone_none_of_the_other() {
    // The cable chosen for the speakers; VB-Cable alone, with its two ways in. A microphone picked
    // then has no cable of its own: never "CABLE Input" while the speakers play into "CABLE In
    // 16ch", both heard from "CABLE Output".
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            microphone(),
            cable_in.clone(),
            cable_16ch(),
            cable_out.clone(),
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            audio_mode: AudioMode::Cable,
            ..StartOptions::default()
        },
    );
    h.start();
    assert_eq!(
        h.did().first(),
        Some(&Did::Started(OUT, cable_16ch().id, speakers().id))
    );
    h.forget();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    assert_eq!(
        h.did(),
        [],
        "no recording default moved onto the speakers' cable"
    );
    assert!(h.messages().contains(&AudioToUi::Error {
        direction: Some(IN),
        message: AudioError::NoVirtualInputDevice.to_string(),
    }));
    assert_ne!(h.defaults(IN), all_roles(&cable_out.id));
}

#[test]
fn a_microphone_chosen_before_there_was_a_cable_runs_once_one_is_installed() {
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![speakers(), fxsound(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    // The saved choice, as the application sends it at its start.
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    assert!(h.messages().contains(&AudioToUi::Error {
        direction: Some(IN),
        message: AudioError::NoVirtualInputDevice.to_string(),
    }));
    h.forget();
    h.fake().endpoints.extend([cable_in, cable_out.clone()]);
    h.event(Event::Devices);
    for _ in 0..20 {
        h.tick(Duration::from_millis(200));
    }
    // The stream itself starts with the first recorder.
    assert_eq!(h.defaults(IN), all_roles(&cable_out.id));
}

/// The GUI greys the microphones until it is told the device list after a cable came, whatever the
/// output lane does, and whether or not the list shows the cable.
#[test]
fn a_cable_that_comes_or_goes_is_told_whatever_the_lanes_do() {
    for has_driver in [false, true] {
        for off in [None, Some("the output"), Some("the power")] {
            let mut there = vec![speakers(), microphone()];
            there.extend(has_driver.then(fxsound));
            let mut h = harness_with(
                there.clone(),
                all_roles(&speakers().id),
                all_roles(&microphone().id),
                &StartOptions::default(),
            );
            h.start();
            match off {
                Some("the output") => h.send(UiToAudio::DetachLane(OUT)),
                Some(_) => h.send(UiToAudio::SetAsDefault {
                    direction: OUT,
                    want: false,
                }),
                None => {}
            }
            let mut with_cable = there.clone();
            with_cable.extend(cable());
            for endpoints in [with_cable, there] {
                h.fake().endpoints = endpoints;
                for comes in [true, false] {
                    h.forget();
                    h.event(Event::Devices);
                    for _ in 0..5 {
                        h.tick(Duration::from_millis(200));
                    }
                    let told = h.messages();
                    let told = told.iter().any(|it| matches!(it, AudioToUi::Devices(_)));
                    assert_eq!(told, comes, "driver: {has_driver}, off: {off:?}");
                }
            }
        }
    }
}

// ---- the exclusive-mode back-off (the driver design §4.6, T-U10 to T-U13) ---------------------

/// How many times the lane of `direction` tried to start a stream: started or refused.
fn attempts(did: &[Did], direction: DeviceDirection) -> usize {
    did.iter()
        .filter(|did| matches!(did, Did::Started(d, ..) | Did::Refused(d, ..) if *d == direction))
        .count()
}

/// The errors the GUI was told of for `direction`, by their text.
fn errors(messages: &[AudioToUi], direction: DeviceDirection) -> Vec<String> {
    messages
        .iter()
        .filter_map(|message| match message {
            AudioToUi::Error {
                direction: Some(d),
                message,
            } if *d == direction => Some(message.clone()),
            _ => None,
        })
        .collect()
}

/// Many supervisor beats, a minute and a half of them: what a retry on a timer would use.
fn many_ticks(h: &mut Harness) {
    for _ in 0..450 {
        h.tick(SUPERVISOR_PERIOD);
    }
}

/// The machine of [`harness`] with another application holding `held` in exclusive mode.
fn harness_holding(held: &str) -> Harness {
    let mut h = harness();
    h.fake().exclusive.push(held.to_owned());
    h
}

/// End the output lane's running stream as though by itself, with `outcome`.
fn end_output_stream(h: &mut Harness, outcome: Outcome) {
    if let Some((ended, slot)) = h.fake().ended.output.as_ref() {
        *slot.lock().expect("the outcome") = outcome;
        ended.store(true, Ordering::Relaxed);
    }
    let generation = h.engine.generation;
    h.event(Event::StreamEnded {
        direction: OUT,
        generation,
    });
}

/// T-U10: a virtual endpoint held at the start — exactly one attempt, nothing claimed (the
/// defaults stay on the speakers), one error, and no attempt through many supervisor beats.
#[test]
fn a_virtual_device_held_exclusively_is_tried_once_reported_once_and_never_retried_on_a_timer() {
    let mut h = harness_holding(&fxsound().id);
    h.start();
    many_ticks(&mut h);
    let did = h.did();
    assert_eq!(
        did,
        [Did::Refused(OUT, fxsound().id, speakers().id)],
        "one attempt, no default written"
    );
    assert_eq!(h.defaults(OUT), all_roles(&speakers().id));
    assert_eq!(
        errors(&h.messages(), OUT),
        [AudioError::VirtualDeviceInExclusiveUse.to_string()]
    );
    assert!(h.engine.lanes.output.exclusive.is_some());
}

/// T-U10: a hold met while the lane runs — its stream ends (`DEVICE_INVALIDATED`), the reopen at
/// once is the one attempt, and its refusal latches with no backoff: the defaults go back to the
/// speakers, one error, and nothing more through many beats.
#[test]
fn a_hold_taken_while_the_lane_runs_latches_on_the_reopen_and_hands_the_default_back() {
    let mut h = harness();
    h.start();
    assert_eq!(h.defaults(OUT), playback_on(&fxsound().id, &speakers().id));
    h.forget();
    h.fake().exclusive.push(fxsound().id);
    end_output_stream(&mut h, Outcome::DeviceGone);
    many_ticks(&mut h);
    let did = h.did();
    assert_eq!(attempts(&did, OUT), 1, "{did:?}");
    assert!(did.contains(&Did::Refused(OUT, fxsound().id, speakers().id)));
    assert_eq!(
        h.defaults(OUT),
        all_roles(&speakers().id),
        "the defaults back on the real device: other programs keep their sound"
    );
    assert_eq!(
        errors(&h.messages(), OUT),
        [AudioError::VirtualDeviceInExclusiveUse.to_string()]
    );
}

/// T-U11: unrelated device events — a burst of them, a USB headset and Bluetooth headphones coming
/// and going — and the echoes of CrossFX's own hand-back clear nothing and start no stream.
#[test]
fn unrelated_device_events_and_the_hand_back_s_own_echoes_never_clear_the_latch() {
    let mut h = harness();
    h.start();
    h.fake().exclusive.push(fxsound().id);
    end_output_stream(&mut h, Outcome::DeviceGone);
    h.forget();
    // The hand-back's writes, coming back as Windows' reports.
    let echoes: Vec<Event> = Role::claimed_by(OUT)
        .iter()
        .map(|&role| Event::DefaultChanged {
            direction: OUT,
            role,
            id: Some(speakers().id),
        })
        .collect();
    h.burst(echoes);
    for _ in 0..5 {
        h.fake().endpoints.push(usb_headset());
        h.fake().endpoints.push(bluetooth_headphones());
        h.burst(std::iter::repeat_n(Event::Devices, 10));
        h.fake()
            .endpoints
            .retain(|endpoint| endpoint.id != usb_headset().id);
        h.burst([Event::Devices, Event::Volume(OUT), Event::Devices]);
        h.fake()
            .endpoints
            .retain(|endpoint| endpoint.id != bluetooth_headphones().id);
        h.event(Event::Devices);
        h.tick(SUPERVISOR_PERIOD);
    }
    many_ticks(&mut h);
    assert_eq!(attempts(&h.did(), OUT), 0, "{:?}", h.did());
    assert!(h.engine.lanes.output.exclusive.is_some());
}

/// T-U12: each event that clears the latch allows exactly one attempt; a hold met again latches
/// again at once, with no backoff.
#[test]
fn each_clearing_event_allows_exactly_one_attempt() {
    fn once(h: &mut Harness, what: &str) {
        many_ticks(h);
        let did = h.did();
        assert_eq!(attempts(&did, OUT), 1, "{what}: {did:?}");
        assert!(h.engine.lanes.output.exclusive.is_some(), "{what}");
        h.forget();
    }
    let mut h = harness_holding(&fxsound().id);
    h.start();
    h.forget();
    // "Try again".
    h.send(UiToAudio::Restart);
    once(&mut h, "try again");
    // The power off and on.
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: false,
    });
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: true,
    });
    once(&mut h, "the power");
    // A device pick.
    h.send(UiToAudio::SelectDevice {
        node_name: speakers().id,
        direction: OUT,
    });
    once(&mut h, "a device pick");
    // A mode change.
    h.send(UiToAudio::SetAudioMode(AudioMode::FxsoundOther));
    once(&mut h, "a mode change");
    // The held endpoint going and coming back: one attempt, on its return.
    h.fake()
        .endpoints
        .retain(|endpoint| endpoint.id != fxsound().id);
    h.event(Event::Devices);
    h.fake().endpoints.push(fxsound());
    h.event(Event::Devices);
    once(&mut h, "the held endpoint changed");
    // The lane's real device changing (another name in its store).
    for endpoint in &mut h.fake().endpoints {
        if endpoint.id == speakers().id {
            endpoint.friendly_name = "Колонки (Realtek(R) Audio)".to_owned();
        }
    }
    h.event(Event::Devices);
    once(&mut h, "the real device changed");
    // A wake from sleep.
    h.send(UiToAudio::SystemSleeping(true));
    h.send(UiToAudio::SystemSleeping(false));
    h.tick(RETURN_WAIT);
    once(&mut h, "the wake");
    // The hold released: the next clear starts the lane, which claims the default again.
    h.fake().exclusive.clear();
    h.send(UiToAudio::Restart);
    assert_eq!(
        h.did().first(),
        Some(&Did::Started(OUT, fxsound().id, speakers().id))
    );
    assert!(h.engine.lanes.output.exclusive.is_none());
    assert_eq!(h.defaults(OUT), playback_on(&fxsound().id, &speakers().id));
}

/// T-U12: a default change by the user that moves the lane's plan — the speakers' lane follows the
/// system's default onto the headphones — is the one attempt; one that leaves the plan as it was
/// is not.
#[test]
fn a_default_change_clears_the_latch_only_when_it_changes_the_lane_s_plan() {
    let mut h = harness_with(
        vec![speakers(), headphones(), fxsound(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.fake().exclusive.push(fxsound().id);
    h.start();
    h.forget();
    // Calls moved to the headphones: the lane plays music, its plan stays.
    h.fake()
        .defaults
        .output
        .set(Role::Communications, Some(headphones().id));
    h.event(Event::DefaultChanged {
        direction: OUT,
        role: Role::Communications,
        id: Some(headphones().id),
    });
    many_ticks(&mut h);
    assert_eq!(attempts(&h.did(), OUT), 0, "{:?}", h.did());
    // Everything moved to the headphones: the lane's device changes, one attempt.
    for role in [Role::Console, Role::Multimedia] {
        h.fake().defaults.output.set(role, Some(headphones().id));
        h.event(Event::DefaultChanged {
            direction: OUT,
            role,
            id: Some(headphones().id),
        });
    }
    many_ticks(&mut h);
    let did = h.did();
    assert_eq!(attempts(&did, OUT), 1, "{did:?}");
    assert!(did.contains(&Did::Refused(OUT, fxsound().id, headphones().id)));
}

/// T-U10: the real device held — the speakers taken by an exclusive-mode player — is the other
/// error, latched the same way.
#[test]
fn the_real_device_held_exclusively_latches_with_its_own_error() {
    let mut h = harness_holding(&speakers().id);
    h.start();
    many_ticks(&mut h);
    assert_eq!(h.did(), [Did::Refused(OUT, fxsound().id, speakers().id)]);
    assert_eq!(
        errors(&h.messages(), OUT),
        [AudioError::DeviceInExclusiveUse.to_string()]
    );
    assert_eq!(
        h.engine
            .lanes
            .output
            .exclusive
            .as_ref()
            .map(|latch| latch.held.clone()),
        Some(speakers().id)
    );
}

/// T-U13: the `ExclusiveOverride` path — a running stream's own session taken over: the lane
/// stops, hands the default back and reports once; an older stream's event is stale.
#[test]
fn a_lane_s_session_taken_over_exclusively_latches_and_a_stale_event_does_nothing() {
    let mut h = harness();
    h.start();
    h.forget();
    let generation = h.engine.generation;
    h.event(Event::ExclusiveOverride {
        direction: OUT,
        generation: generation - 1,
        endpoint: fxsound().id,
    });
    assert_eq!(h.did(), [], "an older stream's");
    assert!(h.engine.lanes.output.exclusive.is_none());
    h.fake().exclusive.push(fxsound().id);
    h.event(Event::ExclusiveOverride {
        direction: OUT,
        generation,
        endpoint: fxsound().id,
    });
    many_ticks(&mut h);
    let did = h.did();
    let mut expected = claimed(OUT, &speakers().id);
    expected.push(Did::Stopped(OUT, HAND_BACK_TAIL));
    assert_eq!(did, expected, "handed back, stopped, no attempt after");
    assert_eq!(
        errors(&h.messages(), OUT),
        [AudioError::VirtualDeviceInExclusiveUse.to_string()]
    );
    // The stream's own end, arriving after: nothing more.
    h.forget();
    h.event(Event::StreamEnded {
        direction: OUT,
        generation,
    });
    many_ticks(&mut h);
    assert_eq!(attempts(&h.did(), OUT), 0);
}

/// T-U10, the microphone: the microphone held — the input lane's own error, no recording default
/// on its cable.
#[test]
fn the_microphone_lane_backs_off_the_same_way() {
    let [_, cable_out] = cable();
    let mut h = microphone_on_its_cable();
    h.fake().exclusive.push(microphone().id);
    h.forget();
    h.record_from(&cable_out.id);
    many_ticks(&mut h);
    let did = h.did();
    assert_eq!(attempts(&did, IN), 1, "{did:?}");
    assert_eq!(
        errors(&h.messages(), IN),
        [AudioError::DeviceInExclusiveUse.to_string()]
    );
    assert!(h.engine.lanes.input.exclusive.is_some());
    assert!(!microphone_open(&h));
}

// ---- the driver's provenance and the lane modes (the driver design §4.2–§4.4) -----------------

/// A machine with CrossFX's FxSound devnode, another program's, the speakers and a microphone, and
/// the scan that finds both: entry 3 and entry 4 side by side.
fn two_drivers(mode: AudioMode) -> Harness {
    use super::driver::tests::{
        our_devnode, our_fxsound, setup_install, their_devnode, their_fxsound,
    };
    let mut h = harness_with(
        vec![speakers(), our_fxsound(), their_fxsound(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            audio_mode: mode,
            ..StartOptions::default()
        },
    );
    h.fake().scan = driver::Scan {
        devnodes: vec![our_devnode(), their_devnode()],
        install: setup_install(),
    };
    h
}

/// T-U8's driver rows in the engine: `auto` takes the devnode CrossFX owns before another
/// program's, the lane stands on its endpoint only, and neither FxSound endpoint is a device.
#[test]
fn auto_takes_crossfx_s_own_driver_before_another_program_s() {
    use super::driver::tests::{our_fxsound, their_fxsound};
    let mut h = two_drivers(AudioMode::Auto);
    h.start();
    assert_eq!(
        h.did().first(),
        Some(&Did::Started(OUT, our_fxsound().id, speakers().id))
    );
    assert_eq!(
        h.defaults(OUT),
        playback_on(&our_fxsound().id, &speakers().id)
    );
    let told = resolutions(&h.messages());
    assert_eq!(
        told.last().and_then(|r| r.effective),
        Some(Entry::FxsoundCrossfx)
    );
    assert_eq!(h.engine.crossfx_owned, [our_fxsound().id]);
    assert!(
        h.engine
            .devices()
            .iter()
            .all(|device| { device.name != our_fxsound().id && device.name != their_fxsound().id })
    );
}

/// T-U7's 1.1.0 rows (§4.4): a switch between the two driver entries moves the lane from one
/// devnode's endpoint to the other's, the old one's default handed back first; never both at once.
#[test]
fn switching_between_the_driver_entries_hands_back_first_and_never_runs_two_lanes() {
    use super::driver::tests::{our_fxsound, their_fxsound};
    let mut h = two_drivers(AudioMode::Auto);
    h.start();
    h.forget();
    h.send(UiToAudio::SetAudioMode(AudioMode::FxsoundOther));
    let did = h.did();
    let stopped = did
        .iter()
        .position(|did| matches!(did, Did::Stopped(OUT, _)))
        .unwrap_or_else(|| panic!("the old stream stops: {did:?}"));
    let handed_back = did
        .iter()
        .position(|did| *did == Did::SetDefault(OUT, speakers().id, Role::Console))
        .unwrap_or_else(|| panic!("the old device's default goes back: {did:?}"));
    let started = did
        .iter()
        .position(|did| *did == Did::Started(OUT, their_fxsound().id, speakers().id))
        .unwrap_or_else(|| panic!("then the lane starts on the other driver: {did:?}"));
    assert!(handed_back < started && stopped < started, "{did:?}");
    assert_eq!(attempts(&did, OUT), 1, "one lane at a time: {did:?}");
    assert_eq!(
        h.defaults(OUT),
        playback_on(&their_fxsound().id, &speakers().id)
    );
    // And back.
    h.forget();
    h.send(UiToAudio::SetAudioMode(AudioMode::FxsoundCrossfx));
    assert!(
        h.did()
            .contains(&Did::Started(OUT, our_fxsound().id, speakers().id))
    );
    assert_eq!(
        h.defaults(OUT),
        playback_on(&our_fxsound().id, &speakers().id)
    );
}

/// §4.2: CrossFX's devnode losing its driver (a problem code, its endpoint gone) — `auto` moves to
/// another program's at run time without a prompt; explicit entry 3 runs as `auto` with its reason.
#[test]
fn crossfx_s_driver_lost_at_run_time_moves_auto_to_the_next_entry() {
    use super::driver::tests::{our_devnode, our_fxsound, their_devnode, their_fxsound};
    for mode in [AudioMode::Auto, AudioMode::FxsoundCrossfx] {
        let mut h = two_drivers(mode.clone());
        h.start();
        h.forget();
        let mut broken = our_devnode();
        broken.problem = Some(52);
        h.fake().scan.devnodes = vec![broken, their_devnode()];
        h.fake()
            .endpoints
            .retain(|endpoint| endpoint.id != our_fxsound().id);
        h.event(Event::Devices);
        assert!(
            h.did()
                .contains(&Did::Started(OUT, their_fxsound().id, speakers().id)),
            "{mode:?}: {:?}",
            h.did()
        );
        let told = resolutions(&h.messages());
        let last = told.last().expect("told");
        assert_eq!(last.effective, Some(Entry::FxsoundOther), "{mode:?}");
        assert_eq!(
            last.status(Entry::FxsoundCrossfx).reason,
            Some(Reason::ProblemCode(52))
        );
        if mode == AudioMode::FxsoundCrossfx {
            assert_eq!(
                last.unavailable,
                Some(Unavailable {
                    entry: Entry::FxsoundCrossfx,
                    reason: Reason::ProblemCode(52),
                })
            );
        }
        assert!(h.engine.crossfx_owned.is_empty());
    }
}

/// "Same device, new GUID" (§4.3, AGENTS.md §6): CrossFX's devnode re-creating its endpoint under a
/// new id — the lane follows it there, still entry 3, nothing pinned.
#[test]
fn crossfx_s_endpoint_under_a_new_id_is_found_again_by_its_devnode() {
    use super::driver::tests::{OURS, fxsound_on, our_fxsound};
    let mut h = two_drivers(AudioMode::Auto);
    h.start();
    h.forget();
    let recreated = fxsound_on(
        "{0.0.0.00000000}.{c0ffee0a}",
        "FxSound Speakers (FxSound Audio Enhancer)",
        OURS,
    );
    h.fake()
        .endpoints
        .retain(|endpoint| endpoint.id != our_fxsound().id);
    h.fake().endpoints.push(recreated.clone());
    h.event(Event::Devices);
    assert!(
        h.did()
            .contains(&Did::Started(OUT, recreated.id.clone(), speakers().id)),
        "{:?}",
        h.did()
    );
    assert_eq!(h.engine.crossfx_owned, [recreated.id]);
    let told = resolutions(&h.messages());
    assert!(
        told.iter()
            .all(|r| r.effective == Some(Entry::FxsoundCrossfx)),
        "{told:?}"
    );
}

/// §4.4's invariants in every lane mode: the output lane stands on the effective entry's kind only,
/// claims console and multimedia only, and the microphone takes a cable whatever the mode.
#[test]
fn every_lane_mode_keeps_its_invariants() {
    use super::driver::tests::{
        our_devnode, our_fxsound, setup_install, their_devnode, their_fxsound,
    };
    let [cable_in, cable_out] = cable();
    let [cable_a_in, cable_a_out] = cable_a();
    for (mode, render) in [
        (AudioMode::FxsoundCrossfx, our_fxsound().id),
        (AudioMode::FxsoundOther, their_fxsound().id),
        (AudioMode::Cable, cable_in.id.clone()),
    ] {
        let mut h = harness_with(
            vec![
                speakers(),
                our_fxsound(),
                their_fxsound(),
                microphone(),
                cable_in.clone(),
                cable_out.clone(),
                cable_a_in.clone(),
                cable_a_out.clone(),
            ],
            playback_on(&speakers().id, &speakers().id),
            all_roles(&microphone().id),
            &StartOptions {
                audio_mode: mode.clone(),
                ..StartOptions::default()
            },
        );
        h.fake().scan = driver::Scan {
            devnodes: vec![our_devnode(), their_devnode()],
            install: setup_install(),
        };
        h.start();
        h.send(UiToAudio::SelectDevice {
            node_name: microphone().id,
            direction: IN,
        });
        h.record_from(&cable_out.id);
        h.record_from(&cable_a_out.id);
        let output = h
            .engine
            .lanes
            .output
            .virtual_device
            .clone()
            .expect("the output lane stands on a virtual device");
        assert_eq!(output.render, render, "{mode:?}");
        let did = h.did();
        assert!(
            !did.iter()
                .any(|did| matches!(did, Did::SetDefault(OUT, _, Role::Communications))),
            "{mode:?}: calls are never the lane's: {did:?}"
        );
        let input = h
            .engine
            .lanes
            .input
            .virtual_device
            .clone()
            .expect("the input lane stands on a cable");
        assert!(input.kind.is_cable(), "{mode:?}");
        assert_ne!(input.render, output.render, "{mode:?}");
        assert!(
            [&cable_in.id, &cable_a_in.id].contains(&&input.render),
            "{mode:?}: {input:?}"
        );
    }
}

/// The names the notices N1 and N2 show (rev 2 §4.9; the owner's decision of 2026-12-06): just
/// before the error, and only with it, the friendly names of the device held and, for N1, of the
/// real device the sound went back to.
#[test]
fn an_exclusive_hold_names_its_devices_just_before_its_error() {
    let names = |messages: &[AudioToUi]| -> Vec<(Option<String>, Option<String>)> {
        messages
            .iter()
            .filter_map(|message| match message {
                AudioToUi::TroubleDevices {
                    direction,
                    device,
                    given_back_to,
                    ..
                } if *direction == OUT => Some((device.clone(), given_back_to.clone())),
                _ => None,
            })
            .collect()
    };
    let just_before_the_error = |messages: &[AudioToUi]| {
        messages.windows(2).any(|pair| {
            matches!(pair[0], AudioToUi::TroubleDevices { .. })
                && matches!(pair[1], AudioToUi::Error { .. })
        })
    };
    let mut h = harness_holding(&fxsound().id);
    h.start();
    many_ticks(&mut h);
    let messages = h.messages();
    assert_eq!(
        names(&messages),
        [(
            Some(fxsound().friendly_name),
            Some(speakers().friendly_name)
        )]
    );
    assert!(just_before_the_error(&messages), "{messages:?}");

    let mut h = harness_holding(&speakers().id);
    h.start();
    many_ticks(&mut h);
    let messages = h.messages();
    assert_eq!(names(&messages), [(Some(speakers().friendly_name), None)]);
    assert!(just_before_the_error(&messages), "{messages:?}");
}
