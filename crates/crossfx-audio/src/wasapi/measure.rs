//! Microphone measurement on Windows (K5, design §5.1–§5.3): a temporary read-only RAW WASAPI
//! capture stream on the chosen endpoint (no VB-CABLE needed), driven by the shared
//! [`crate::measure_session`] workflow.
//!
//! * The stream is opened RAW only ([`CaptureStream::open_measurement`]): the endpoint must
//!   advertise `PKEY_Devices_AudioDevice_RawProcessingSupported`, and a RAW property or stream
//!   refusal becomes [`CaptureError`], never a processed fallback. The worker reports the open
//!   result to the engine, then reads channel 0 of the stream's native format into the bounded
//!   ring until it is told to stop, and closes the stream before its thread exits.
//! * In APO mode the effect plays the signal (`super::apo_stages`), unless Windows still runs one of
//!   an older CrossFX ([`MeasureRefusal::EffectOutdated`]). A request for another device or port
//!   (or with no output stream) is [`MeasureRefusal::OutputBusy`].
//! * `StopMeasure`, leaving the lane, sleeping, a mode change or another test sound stops the
//!   measurement: the probe is faded out over 20 ms with `DspEvent::StopProbe`, the worker is
//!   stopped and joined (closing the capture), and the files are dropped with no outcome. A mute
//!   during the probe is refused by the lane (`Muted`, mid-signal or in the tail), ending the
//!   attempt with `OutputMuted` or `Interrupted`.
//! * Where CrossFX's effect is on that microphone and is given its RAW streams too, it is disengaged
//!   before the stream opens and until the measurement ends
//!   (`Engine::release_microphone_for_measure`).
//! * No device volume is read or written.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crossfx_core::DeviceDirection;
use crossfx_core::calibration::{
    Listening, MEASURE_LONGEST, MEASURE_PENDING_LIMIT, MeasureFault, MeasureRefusal,
    MeasureRequest, PROBE_SILENCE_AFTER, PROBE_START_LIMIT, ProbeArm, ProbeSound,
};
use crossfx_core::messages::AudioToUi;

use super::com::{self, CaptureStream, Enumerator, Packet, Woken};
use super::endpoints::Endpoint;
use super::{Engine, System};
use crate::measure_capture::CaptureError;
use crate::measure_session::{MeasureStep, Measurement, Worker};

/// The longest the stream of silence plays for one measurement: the wait to start, the longest a
/// request may last, and the second after it.
pub(super) const MEASURE_SILENCE_LONGEST: Duration = Duration::from_millis(
    PROBE_START_LIMIT.as_millis() as u64
        + MEASURE_LONGEST.as_millis() as u64
        + PROBE_SILENCE_AFTER.as_millis() as u64,
);

/// The poll interval of the capture worker while it waits for the next packet or for `stop`.
const POLL: Duration = Duration::from_millis(10);

/// Spawn the temporary RAW capture worker for endpoint `endpoint`. The thread joins a COM
/// apartment of its own, opens the RAW-only stream, configures the ring with its rate, reports
/// `Ok(())` once started, then drains channel-0 frames until stopped. Every exit closes the
/// stream.
pub(super) fn start_worker(endpoint: &str) -> Worker {
    let endpoint = endpoint.to_owned();
    Worker::spawn(move |stop, ring, ready| {
        // Declared before every COM object of this thread: it drops last, after the stream (and
        // the enumerator and device inside `open`) have been released, so the capture stream is
        // never used after CoUninitialize.
        let apartment = match com::Apartment::join() {
            Ok(apartment) => apartment,
            Err(_) => {
                let _ = ready.send(Err(CaptureError::Unsupported));
                return;
            }
        };
        let open =
            |ring: &crate::measure_session::CaptureRing| -> Result<CaptureStream, CaptureError> {
                let enumerator = Enumerator::new().map_err(|_| CaptureError::NoDevice)?;
                let device = enumerator
                    .device(&endpoint)
                    .map_err(|_| CaptureError::NoDevice)?;
                let stream = CaptureStream::open_measurement(&device)?;
                let format = stream.format();
                ring.configure(f64::from(format.rate));
                stream.start().map_err(|_| CaptureError::Unsupported)?;
                Ok(stream)
            };
        let stream = match open(&ring) {
            Ok(stream) => stream,
            Err(error) => {
                let _ = ready.send(Err(error));
                drop(apartment);
                return;
            }
        };
        if ready.send(Ok(())).is_err() {
            stream.stop();
            drop(stream);
            drop(apartment);
            return;
        }
        let block_align = stream.format().block_align();
        read_loop(&stream, block_align, &stop, &ring);
        stream.stop();
        drop(stream);
        drop(apartment);
    })
}

/// Drain packets of `stream` into the lock-free `ring` (channel 0 only: the first little-endian
/// `f32` of each frame; silence packets push zeros) until `stop` is set, the stream fails or the
/// stop flag is raised while waiting. No mutex is held across the drain or the wait; the ring
/// pushes are atomic and bounded.
fn read_loop(
    stream: &CaptureStream,
    block_align: usize,
    stop: &std::sync::atomic::AtomicBool,
    ring: &crate::measure_session::CaptureRing,
) {
    while !stop.load(Ordering::Relaxed) {
        let drained = stream.drain(|packet, _age| match packet {
            Packet::Samples(bytes) => {
                for frame in bytes.chunks_exact(block_align) {
                    if let Some(head) = frame.first_chunk::<4>() {
                        ring.push(f32::from_le_bytes(*head));
                    }
                }
            }
            Packet::Silence(frames) => {
                for _ in 0..frames {
                    ring.push(0.0);
                }
            }
        });
        if drained.is_err() {
            break;
        }
        if let Some(event) = stream.event() {
            if com::wait_any(&[event], POLL) == Woken::Failed {
                break;
            }
        } else {
            std::thread::sleep(POLL / 2);
        }
    }
}

impl<S: System> Engine<S> {
    /// `UiToAudio::Measure` (K5, design §5.2–§5.4): refused with the closed reason, or opens the
    /// temporary RAW capture worker and starts the shared workflow.
    pub(super) fn start_measure(&mut self, request: &MeasureRequest, now: Instant) {
        if self.measure.is_some() {
            self.interrupt_measure(now);
        }
        let endpoint = self
            .endpoints
            .iter()
            .find(|endpoint| {
                endpoint.id == request.mic && endpoint.direction == DeviceDirection::Input
            })
            .cloned();
        let output_effect = self.effects.measure_refusal(&request.device);
        let reason = if request.listening != Listening::Speakers {
            Some(MeasureRefusal::NotSeparateSpeakers)
        } else if self.original.is_some() {
            Some(MeasureRefusal::SoundModeUnsupported)
        } else if self.apo_effect_outdated() {
            Some(MeasureRefusal::EffectOutdated)
        } else if !self.calibration.is_at(&request.device, &request.port)
            || self.probe_runs_on().is_none()
        {
            Some(MeasureRefusal::OutputBusy)
        } else if self.asleep_since.is_some() || self.lanes.get(DeviceDirection::Output).system_mute
        {
            Some(MeasureRefusal::OutputMuted)
        } else if request.mic.trim().is_empty() || endpoint.is_none() {
            Some(MeasureRefusal::NoCapture)
        } else if endpoint.as_ref().is_some_and(Endpoint::is_bluetooth) {
            Some(MeasureRefusal::BluetoothMic)
        } else if self.system.endpoint_raw_support(&request.mic) == Some(false) {
            Some(MeasureRefusal::MicNotRaw)
        } else {
            let bluetooth = self.is_bluetooth(&request.device);
            (self.calibration.measure_refusal(request.kind, bluetooth)).or(output_effect)
        };
        if let Some(reason) = reason {
            log::info!(
                "calibration: measurement {} refused: {reason:?}",
                request.generation
            );
            self.notify(AudioToUi::MeasureRefused {
                generation: request.generation,
                reason,
            });
            return;
        }
        // Before the stream opens: the effect Windows makes for it reads the blob right then.
        if !self.release_microphone_for_measure(&request.mic, now) {
            log::warn!(
                "calibration: measurement {} refused: the microphone's effect could not be \
                 switched off",
                request.generation
            );
            self.notify(AudioToUi::MeasureRefused {
                generation: request.generation,
                reason: MeasureRefusal::MicNotRaw,
            });
            return;
        }
        let worker = self.system.start_measure_worker(&request.mic);
        self.measure = Some(Measurement::start(request.clone(), worker, now));
        self.measurement_hold = true;
        if self.apo_effective()
            && let Some(runs_on) = self.probe_runs_on()
        {
            // Windows sets the effect up while the microphone opens, not when the signal is due.
            self.run_apo_silence(&runs_on, now, now + MEASURE_PENDING_LIMIT);
        }
        log::info!(
            "calibration: measurement {} started on {:?}",
            request.generation,
            request.mic
        );
    }

    /// `UiToAudio::StopMeasure`: when `generation` is `Some` only that request; cancels the
    /// worker (closing the capture) and fades the probe out over 20 ms. Nothing is reported: the
    /// window knows it asked to stop.
    pub(super) fn stop_measure(&mut self, generation: Option<u32>, now: Instant) {
        let matches = self.measure.as_ref().is_some_and(|measure| {
            generation.is_none_or(|generation| measure.request().generation == generation)
        });
        if !matches {
            return;
        }
        if let Some(mut measure) = self.measure.take() {
            measure.cancel();
            self.measurement_hold = false;
            self.stop_probe(now);
            log::info!(
                "calibration: measurement {} stopped",
                measure.request().generation
            );
        }
    }

    /// Stop a measurement for an internal reason (sleep, lazy pair lost, a test sound replacing
    /// it, mode or place loss): cancel the worker, fade the probe out, gate the silence, clear
    /// `measurement_hold` and tell the window with a generation-matched `Interrupted`.
    pub(super) fn interrupt_measure(&mut self, now: Instant) {
        if let Some(mut measure) = self.measure.take() {
            let generation = measure.request().generation;
            measure.cancel();
            self.measurement_hold = false;
            self.stop_probe(now);
            log::info!("calibration: measurement {generation} interrupted internally");
            self.notify(AudioToUi::Measurement {
                generation,
                outcome: Err(MeasureFault::Interrupted),
            });
        }
    }

    /// The supervisor beat: advance an armed measurement (open, pre-roll, arm, follow the lane's
    /// actual probe phase, analyse) or end it if the output lane left the request's place or it
    /// slept.
    pub(super) fn tend_measure(&mut self, now: Instant) {
        let Some(mut measure) = self.measure.take() else {
            return;
        };
        let place_ok = self
            .calibration
            .is_at(&measure.request().device, &measure.request().port)
            && self.probe_runs_on().is_some();
        if self.original.is_some() || !place_ok {
            let generation = measure.request().generation;
            measure.cancel();
            self.measurement_hold = false;
            self.stop_probe(now);
            log::info!(
                "calibration: measurement {generation} ended by a mode, device or lane change"
            );
            self.notify(AudioToUi::Measurement {
                generation,
                outcome: Err(MeasureFault::Interrupted),
            });
            return;
        }
        let report = self.probe_status.load();
        match measure.poll(now, report) {
            MeasureStep::None => self.measure = Some(measure),
            MeasureStep::Arm { sound } => {
                if self.arm_measurement_probe(measure.request(), sound, now) {
                    self.measure = Some(measure);
                } else {
                    let generation = measure.request().generation;
                    measure.cancel();
                    self.measurement_hold = false;
                    self.stop_probe(now);
                    self.notify(AudioToUi::Measurement {
                        generation,
                        outcome: Err(MeasureFault::Interrupted),
                    });
                }
            }
            MeasureStep::Finished {
                generation,
                outcome,
            } => {
                self.measurement_hold = false;
                self.stop_probe(now);
                self.notify(AudioToUi::Measurement {
                    generation,
                    outcome,
                });
            }
            MeasureStep::Refused { generation, reason } => {
                self.measurement_hold = false;
                self.stop_probe(now);
                self.notify(AudioToUi::MeasureRefused { generation, reason });
            }
        }
    }

    fn arm_measurement_probe(
        &mut self,
        request: &MeasureRequest,
        sound: ProbeSound,
        now: Instant,
    ) -> bool {
        let arm = ProbeArm {
            generation: request.generation,
            sound,
            listening: request.listening,
            step: request.step,
            asked: now,
            measure: true,
        };
        self.probe_runs_on()
            .is_some_and(|runs_on| self.hand_probe(arm, runs_on, MEASURE_SILENCE_LONGEST, now))
    }
}
