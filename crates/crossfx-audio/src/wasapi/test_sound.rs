//! The engine's side of the calibration window's test sound on Windows (AGENTS.md 3.13, design
//! §4.3 and §4.4).
//!
//! A request is checked here and handed to the output lane through its event queue
//! (`DspEvent::Probe`); the lane plays it after the volume, under its cap, and says in its meters
//! how it went. What is left to the engine:
//!
//! * **The place.** A request names the real device it was asked for; on another, or with the lane
//!   on none, it is refused (`ProbeRefusal::Elsewhere`).
//! * **A lane that stands still.** A loopback delivers no packets while nothing plays into the
//!   virtual device, and an output lane a second without a sound is idle (`super::stream`, "Idle").
//!   So, like any player, the engine plays a stream of silence into the lane's own virtual device
//!   ([`Silence`]) for the request, and for [`PROBE_SILENCE_AFTER`] after it is over. Packets flow
//!   and the pump's silence path is left as it is: it only counts a request as sound
//!   (`LaneDsp::wants_to_run`). This is not a second stream to the real device; its session is
//!   hidden, and CrossFX's own process is in no list of applications. In APO mode the effect plays
//!   the sound on the real device, and the silence goes there ([`super::apo_stages`]).
//! * **How long the silence stays.** For as long as sounds are asked for one after another — the
//!   hearing check's tones, for minutes — one stream runs on ([`Engine::run_silence`]), and the
//!   engine ends it on its beat ([`Engine::tend_probe`]): a second after a stop, and otherwise no
//!   later than the longest the last request can last ([`SILENCE_LONGEST`]). It goes at once with
//!   the lane: another device, sleep, the end. Its thread ends by itself too, after two minutes,
//!   but only for an engine that is stuck; a chain longer than that is given the next stream first.
//!
//! The thread that plays the silence is the real system's ([`Silence::start`]); the engine reaches
//! it through `System::play_silence`, which the tests fake. No device's volume is written; for a
//! tone of the hearing check they are read and told to the GUI ([`AudioToUi::ToneVolume`]), since
//! its thresholds hold at one volume only.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossfx_core::DeviceDirection;
use crossfx_core::calibration::{
    LastVolumes, PROBE_SILENCE_AFTER, PROBE_START_LIMIT, ProbeArm, ProbeRefusal, ProbeRequest,
    ProbeSound, ProbeVolume,
};
use crossfx_core::messages::{AudioToUi, DspEvent};

use super::com::{self, Woken};
use super::format::StreamFormat;
use super::levelling::EndpointLevel;
use super::{Engine, System};

/// The longest the stream of silence stays after the last request: its wait to start, the longest a
/// test sound lasts, and the second after it.
pub(crate) const SILENCE_LONGEST: Duration = Duration::from_millis(
    PROBE_START_LIMIT.as_millis() as u64
        + (crossfx_dsp::probe::LONGEST_SECONDS * 1000.0) as u64
        + PROBE_SILENCE_AFTER.as_millis() as u64,
);

/// [`SILENCE_LONGEST`] for `sound`: more for the sweep, which lasts longer than any other.
pub(super) fn silence_longest(sound: ProbeSound) -> Duration {
    let more = crossfx_dsp::probe::longest_seconds(sound) - crossfx_dsp::probe::LONGEST_SECONDS;
    SILENCE_LONGEST + Duration::from_secs_f64(more.max(0.0))
}

/// How often the silence thread looks whether it is to stop, at the longest.
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// How often the volumes a tone is heard through are read while it lives.
const TONE_VOLUME_EVERY: Duration = Duration::from_millis(200);

/// The stream of silence (module docs): a thread of its own, which stops when this is dropped or
/// when its time is up, whichever comes first.
pub(crate) struct Silence {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Silence {
    /// Play silence into the endpoint `id` for `longest` at most, on a thread of its own. `None`
    /// when the thread could not be made; a stream the endpoint refuses ends the thread at once,
    /// and the window says, after its wait, that the sound could not be played.
    pub(crate) fn start(id: &str, longest: Duration) -> Option<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let id = id.to_owned();
        let stopped = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("crossfx-test-sound".to_owned())
            .spawn(move || {
                if let Err(error) = play(&id, longest, &stopped) {
                    log::warn!("calibration: no stream of silence for the test sound: {error}");
                }
            })
            .map_err(|error| log::warn!("calibration: no thread for the test sound: {error}"))
            .ok()?;
        Some(Self {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Silence {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            // Back within [`LOOK_EVERY`]: the thread waits on its stream's event no longer.
            let _ = thread.join();
        }
    }
}

/// The silence thread: a shared-mode render stream on `id` at the device's own format, kept full
/// of zeros until `stop` or `longest`.
fn play(id: &str, longest: Duration, stop: &AtomicBool) -> windows_core::Result<()> {
    let _apartment = com::Apartment::join()?;
    let device = com::Enumerator::new()?.device(id)?;
    let mix = device.mix_format()?;
    let Some(format) = StreamFormat::for_loopback(&mix) else {
        return Err(windows::Win32::Foundation::E_INVALIDARG.into());
    };
    let stream = com::RenderStream::open(&device, &format)?;
    let fill = |stream: &com::RenderStream| -> windows_core::Result<()> {
        let free = stream.buffer().saturating_sub(stream.padding()?);
        stream.write(free, |bytes| bytes.fill(0))
    };
    fill(&stream)?;
    stream.start()?;
    let ends = Instant::now() + longest;
    let outcome = loop {
        if stop.load(Ordering::Relaxed) || Instant::now() >= ends {
            break Ok(());
        }
        if com::wait_any(&[stream.event()], LOOK_EVERY) == Woken::Failed {
            break Err(windows::Win32::Foundation::E_FAIL.into());
        }
        if let Err(error) = fill(&stream) {
            break Err(error);
        }
    };
    stream.stop();
    outcome
}

impl<S: System> Engine<S> {
    /// `UiToAudio::PlayProbe`: refused, or handed to the output lane with a stream of silence to
    /// run it (module docs).
    pub(super) fn play_probe(&mut self, request: &ProbeRequest, now: Instant) {
        // A test sound of the channel check replaces any measurement under way.
        self.interrupt_measure(now);
        let Some(runs_on) = self
            .probe_runs_on()
            .filter(|_| self.calibration.is_at(&request.device, &request.port))
        else {
            log::info!(
                "calibration: test sound {} refused: the output lane is not on its device",
                request.generation
            );
            self.notify(AudioToUi::ProbeRefused {
                generation: request.generation,
                reason: ProbeRefusal::Elsewhere,
            });
            return;
        };
        let arm = ProbeArm {
            generation: request.generation,
            sound: request.sound,
            listening: request.listening,
            step: request.step,
            asked: now,
            measure: matches!(request.sound, ProbeSound::Measure(_)),
        };
        self.tone_volume = None;
        if matches!(request.sound, ProbeSound::Tone { .. }) {
            self.tell_tone_volume(&runs_on, now);
        }
        self.hand_probe(arm, runs_on, silence_longest(request.sound), now);
    }

    /// Read the volumes a tone is heard through — of the device `runs_on`, the lane's own virtual
    /// one, and of the real one, which are the same in APO mode — and tell the GUI when they are
    /// not what it was told. A device that does not answer stands at what it said last: one failed
    /// reading must not cost the user every answer given so far.
    fn tell_tone_volume(&mut self, runs_on: &str, now: Instant) {
        let real = self.lanes.get(DeviceDirection::Output).target.clone();
        let system = &mut self.system;
        let devices = std::iter::once(runs_on).chain(real.as_deref().filter(|id| *id != runs_on));
        let volume = self.tone_volumes.through(devices.map(|id| {
            let level = (system.endpoint_level(id)).filter(EndpointLevel::is_known);
            let read = level.map(|level| ProbeVolume {
                levels_db: level.channels,
                muted: level.muted,
            });
            (id.to_owned(), read)
        }));
        let told = self.tone_volume.take();
        if told.as_ref().is_none_or(|(told, _)| *told != volume) {
            self.notify(AudioToUi::ToneVolume(volume.clone()));
        }
        self.tone_volume = Some((volume, now));
    }

    /// Hand `arm` to what plays it, the output lane or the effect, with silence into `runs_on` for
    /// `longest` to run it. Whether it was taken.
    pub(super) fn hand_probe(
        &mut self,
        arm: ProbeArm,
        runs_on: String,
        longest: Duration,
        now: Instant,
    ) -> bool {
        let ends = now + longest;
        if self.apo_effective() {
            self.run_silence(&runs_on, now, ends);
            self.ask_apo_probe(arm, runs_on, now);
            return true;
        }
        if self
            .lane_events
            .get(DeviceDirection::Output)
            .try_send(DspEvent::Probe(arm))
            .is_err()
        {
            log::warn!(
                "calibration: the output lane's queue is full; the test sound is not played"
            );
            return false;
        }
        self.run_silence(&runs_on, now, ends);
        // An idle lane waits long for its packets: it is told at once.
        self.wake_output_stream();
        true
    }

    /// `UiToAudio::StopProbe`: the lane fades the sound out, and the stream of silence goes a
    /// second later.
    pub(super) fn stop_probe(&mut self, now: Instant) {
        self.stop_apo_probe();
        // With no stream there is nobody to take it, and the queue would keep it for the next.
        if !self.apo_effective()
            && self
                .lane_events
                .get(DeviceDirection::Output)
                .try_send(DspEvent::StopProbe)
                .is_err()
        {
            log::warn!(
                "calibration: the output lane's queue is full; the test sound is not stopped"
            );
        }
        if let Some((_, until)) = self.probe_silence.as_mut() {
            *until = (*until).min(now + PROBE_SILENCE_AFTER);
        }
        self.wake_output_stream();
    }

    /// On the engine's beat: the stream of silence goes once it is due.
    pub(super) fn tend_probe(&mut self, now: Instant) {
        if self
            .probe_silence
            .as_ref()
            .is_some_and(|(_, until)| now >= *until)
        {
            self.probe_silence = None;
        }
        if self.probe_silence.is_none() {
            self.tone_volume = None;
        }
        let due = (self.tone_volume.as_ref())
            .is_some_and(|(_, read)| now.saturating_duration_since(*read) >= TONE_VOLUME_EVERY);
        if due && let Some(runs_on) = self.probe_runs_on() {
            self.tell_tone_volume(&runs_on, now);
        }
    }

    /// The output lane stops, or the system goes to sleep: the test sound and the silence behind it
    /// go, and any measurement is ended (the capture closed, the probe faded out).
    pub(super) fn forget_probe(&mut self) {
        self.interrupt_measure(Instant::now());
        self.stop_apo_probe();
        self.probe_silence = None;
        self.tone_volumes = LastVolumes::default();
    }

    pub(super) fn wake_output_stream(&self) {
        if let Some(stream) = self.lanes.get(DeviceDirection::Output).stream.as_ref() {
            stream.shared().wake();
        }
    }
}
