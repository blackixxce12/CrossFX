//! Microphone measurement on Linux (K5, design §5.1–§5.3): a temporary PipeWire capture client
//! on the chosen source, driven by the shared [`crate::measure_session`] workflow, and the
//! engine's `Measure`/`StopMeasure` handling around it.
//!
//! * The worker thread runs its own PipeWire main loop, connects to the server, opens one
//!   `Stream/Input/Audio` capture stream aimed at the chosen source by `target.object`
//!   (`node.dont-fallback`, `node.dont-reconnect`, `node.dont-move`), asks for 48 kHz stereo f32
//!   and pushes channel 0 of every captured frame into the bounded ring. It reports the open
//!   result, then runs until the stop flag is set (checked by a 30 ms timer), and quits its loop,
//!   closing the stream. Monitor nodes, CrossFX's own nodes, Bluetooth, echo-cancel and virtual
//!   (`Audio/Source/Virtual`) sources are refused before a worker is started.
//! * The orchestration mirrors the Windows engine: the output lane is armed with the measurement
//!   probe once 0.3 s of frames are in, the silence stream keeps the lane running for up to
//!   [`MEASURE_SILENCE_LONGEST`], and the capture is decoded when the planned probe plus the
//!   trailing 1.5 s have elapsed. `StopMeasure`, sleep, a place/device change or a sound rising
//!   above 100 % ends it: the probe fades out in 20 ms with `DspEvent::StopProbe`, the worker is
//!   stopped and joined and the frames are dropped with no outcome; a mute during the probe
//!   becomes the lane's `Muted` report and refuses the attempt (`OutputMuted`) or interrupts it
//!   in the tail.
//! * No device volume is read or written.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossfx_core::DeviceDirection;
use crossfx_core::calibration::{
    Listening, MEASURE_LONGEST, MeasureFault, MeasureRefusal, MeasureRequest, PROBE_SILENCE_AFTER,
    PROBE_START_LIMIT, ProbeArm, ProbeSound,
};
use crossfx_core::messages::{AudioToUi, DspEvent};

use super::*;
use crate::measure_capture::CaptureError;
use crate::measure_session::{CaptureRing, MeasureStep, Measurement, ReadySender, Worker};

/// CrossFX's temporary capture client while measuring.
const MEASURE_CAPTURE_NODE_NAME: &str = "crossfx-measure-capture";
/// The rate the temporary capture asks PipeWire for (the server converts the source to it).
const MEASURE_CAPTURE_RATE: u32 = 48_000;
/// The longest the stream of silence plays for one measurement: the wait to start, the longest a
/// request may last, and the second after it.
pub(super) const MEASURE_SILENCE_LONGEST: Duration = Duration::from_millis(
    PROBE_START_LIMIT.as_millis() as u64
        + MEASURE_LONGEST.as_millis() as u64
        + PROBE_SILENCE_AFTER.as_millis() as u64,
);
/// How often the capture worker's timer checks whether it is to stop.
const STOP_CHECK: Duration = Duration::from_millis(30);

/// What the capture stream's process callback shares: the lock-free ring and the frame stride.
struct CaptureData {
    ring: Arc<CaptureRing>,
    stride: usize,
}

/// The properties of the temporary measurement capture client.
fn capture_props(target: &str) -> PropertiesBox {
    properties! {
        *pw::keys::MEDIA_CLASS         => "Stream/Input/Audio",
        *pw::keys::MEDIA_TYPE          => "Audio",
        *pw::keys::MEDIA_CATEGORY      => "Capture",
        *pw::keys::MEDIA_ROLE          => "Production",
        *pw::keys::MEDIA_NAME          => "CrossFX measurement",
        *pw::keys::NODE_NAME           => MEASURE_CAPTURE_NODE_NAME,
        *pw::keys::NODE_DESCRIPTION    => "CrossFX measurement",
        *pw::keys::NODE_AUTOCONNECT    => "true",
        *pw::keys::NODE_PASSIVE        => "false",
        *pw::keys::NODE_DONT_RECONNECT => "true",
        "node.dont-fallback"           => "true",
        "node.dont-move"               => "true",
        "node.linger"                  => "false",
        "state.restore-props"          => "false",
        "state.restore-target"         => "true",
        *pw::keys::TARGET_OBJECT       => target,
        *pw::keys::STREAM_CAPTURE_SINK => "false",
        *pw::keys::APP_NAME            => crossfx_core::identity::PRODUCT,
        *pw::keys::APP_ID              => crate::APP_ID,
    }
}

/// The capture stream's `process()`: push channel 0 of every frame of the captured block into
/// the lock-free ring. Never blocks and never takes a mutex: the real-time callback only stores
/// atomics, so a supervisor poll cannot stall or drop a block.
fn on_capture_process(stream: &pw::stream::Stream, data: &mut CaptureData) {
    let Some(mut buffer) = stream.dequeue_buffer() else {
        return;
    };
    let Some(chunk) = buffer.datas_mut().first_mut() else {
        return;
    };
    let offset = chunk.chunk().offset() as usize;
    let size = chunk.chunk().size() as usize;
    let corrupted = chunk
        .chunk()
        .flags()
        .contains(libspa::buffer::ChunkFlags::CORRUPTED);
    if size == 0 || corrupted {
        return;
    }
    let Some(bytes) = chunk
        .data()
        .and_then(|bytes| bytes.get(offset..offset.saturating_add(size)))
    else {
        return;
    };
    for frame in bytes.chunks_exact(data.stride.max(size_of::<f32>())) {
        if let Some(head) = frame.first_chunk::<4>() {
            data.ring.push(f32::from_le_bytes(*head));
        }
    }
}

/// Spawn the temporary PipeWire capture worker aimed at source `mic`.
pub(super) fn start_worker(mic: &str) -> Worker {
    let target = mic.to_owned();
    Worker::spawn(move |stop, ring, ready| {
        run_capture(&target, stop, ring, ready);
    })
}

fn run_capture(target: &str, stop: Arc<AtomicBool>, ring: Arc<CaptureRing>, ready: ReadySender) {
    pw::init();
    let fail = |ready: &ReadySender, error: CaptureError| {
        let _ = ready.send(Err(error));
    };
    let Ok(mainloop) = pw::main_loop::MainLoopRc::new(None) else {
        fail(&ready, CaptureError::Unsupported);
        return;
    };
    let Ok(context) = pw::context::ContextRc::new(&mainloop, None) else {
        fail(&ready, CaptureError::Unsupported);
        return;
    };
    let Ok(core) = context.connect_rc(None) else {
        fail(&ready, CaptureError::Unsupported);
        return;
    };
    let Ok(stream) = pw::stream::StreamRc::new(
        core.clone(),
        MEASURE_CAPTURE_NODE_NAME,
        capture_props(target),
    ) else {
        fail(&ready, CaptureError::Unsupported);
        return;
    };
    ring.configure(f64::from(MEASURE_CAPTURE_RATE));
    let data = CaptureData {
        ring: Arc::clone(&ring),
        stride: 2 * size_of::<f32>(),
    };
    let listener = stream
        .add_local_listener_with_user_data(data)
        .state_changed(|_stream, _, _old, new| {
            log::debug!("{MEASURE_CAPTURE_NODE_NAME}: {new:?}");
        })
        .process(on_capture_process)
        .register();
    let Ok(listener) = listener else {
        fail(&ready, CaptureError::Unsupported);
        return;
    };
    let positions = ChannelMap::default_for(2);
    let values = format_pod(MEASURE_CAPTURE_RATE, 2, &positions);
    let Some(pod) = Pod::from_bytes(&values) else {
        fail(&ready, CaptureError::Unsupported);
        return;
    };
    if stream
        .connect(
            libspa::utils::Direction::Input,
            None,
            StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS | StreamFlags::RT_PROCESS,
            &mut [pod],
        )
        .is_err()
    {
        fail(&ready, CaptureError::Unsupported);
        return;
    }
    let timer_loop = mainloop.clone();
    let stop_timer = Arc::clone(&stop);
    let timer = mainloop.loop_().add_timer(move |_| {
        if stop_timer.load(Ordering::Relaxed) {
            timer_loop.quit();
        }
    });
    if timer
        .update_timer(Some(STOP_CHECK), Some(STOP_CHECK))
        .into_result()
        .is_err()
    {
        // Never run a capture we cannot stop on request or deadline: report the failure and
        // close the stream with the loop dropped.
        fail(&ready, CaptureError::Unsupported);
        return;
    }
    if ready.send(Ok(())).is_err() {
        return;
    }
    mainloop.run();
    drop(timer);
    drop(listener);
    drop(stream);
}

/// The chosen source's node name, or why it cannot be measured: absent, CrossFX's own node, a
/// monitor, or a Bluetooth, echo-cancel or virtual (`Audio/Source/Virtual`) source.
pub(super) fn resolve_mic(shared: &Shared, mic: &str) -> Result<String, MeasureRefusal> {
    let name = mic.trim();
    if name.is_empty() {
        return Err(MeasureRefusal::NoCapture);
    }
    let Some(device) = shared
        .devices
        .iter()
        .find(|device| device.direction == DeviceDirection::Input && device.name == name)
    else {
        return Err(MeasureRefusal::NoCapture);
    };
    if crate::is_crossfx_node(name) || name.ends_with(".monitor") {
        return Err(MeasureRefusal::NoCapture);
    }
    if device
        .input_facts()
        .is_some_and(|facts| facts.echo_cancel || facts.virtual_node)
    {
        return Err(MeasureRefusal::NoCapture);
    }
    if device.bluez_headset
        || device.bluez.own
        || device.bluez.card
        || device.bluez_address.is_some()
    {
        return Err(MeasureRefusal::BluetoothMic);
    }
    Ok(device.name.clone())
}

/// [`UiToAudio::Measure`]: refused with the closed reason, or starts the temporary capture
/// worker and the shared workflow. Refusals here: the output lane not on the request's device
/// and port ([`MeasureRefusal::OutputBusy`]), and the microphone (Bluetooth, CrossFX's own, a
/// monitor, or not a known input: [`MeasureRefusal::BluetoothMic`]/[`MeasureRefusal::NoCapture`]),
/// and an output the kind of measurement does not suit (`CalibrationFeed::measure_refusal`).
/// The window refuses a non-separate-speakers answer, a built-in microphone for built-in
/// speakers, active device effects and muted output before asking.
pub(super) fn start(shared: &mut Shared, request: &MeasureRequest, now: Instant) {
    if shared.measure.is_some() {
        interrupt(shared, now);
    }
    let lane = shared.lanes.get(DeviceDirection::Output);
    let at_lane = lane.nodes.is_some()
        && lane.enabled
        && shared.calibration.is_at(&request.device, &request.port);
    let muted = lane.volume.snapshot().mute || lane.system_mute.load(Ordering::Relaxed);
    let full = lane
        .nodes
        .as_ref()
        .is_some_and(|nodes| test_sound::above_full(shared, &nodes.target, nodes.target_serial));
    let refusal = if request.listening != Listening::Speakers {
        Some(MeasureRefusal::NotSeparateSpeakers)
    } else if !at_lane {
        Some(MeasureRefusal::OutputBusy)
    } else if muted {
        Some(MeasureRefusal::OutputMuted)
    } else if full {
        Some(MeasureRefusal::AboveFull)
    } else {
        let bluetooth = (shared.devices.iter()).any(|device| {
            device.direction == DeviceDirection::Output
                && device.name == request.device
                && (device.bluez.is_bluetooth() || device.bluez_address.is_some())
        });
        (shared.calibration)
            .measure_refusal(request.kind, bluetooth)
            .or_else(|| resolve_mic(shared, &request.mic).err())
    };
    if let Some(reason) = refusal {
        log::info!(
            "calibration: measurement {} refused: {reason:?}",
            request.generation
        );
        shared.notify(AudioToUi::MeasureRefused {
            generation: request.generation,
            reason,
        });
        return;
    }
    let mic = request.mic.trim().to_owned();
    let worker = start_worker(&mic);
    shared.measure = Some(Measurement::start(request.clone(), worker, now));
    shared.measurement_hold = true;
    log::info!(
        "calibration: measurement {} started on {:?}",
        request.generation,
        mic
    );
}

/// Cancel the armed measurement because the output rose above 100 %; the caller stops the probe.
/// The window is told the attempt was interrupted so it never waits for an outcome.
pub(super) fn abandon(shared: &mut Shared) {
    if let Some(mut measurement) = shared.measure.take() {
        let generation = measurement.request().generation;
        measurement.cancel();
        shared.measurement_hold = false;
        shared.notify(AudioToUi::Measurement {
            generation,
            outcome: Err(MeasureFault::Interrupted),
        });
    }
}

/// End the measurement of `generation` (or any when `None`) because the window asked with
/// `StopMeasure`: stop and join the worker (closing the capture), fade the probe out over 20 ms
/// with `StopProbe`, gate the silence, and report nothing.
pub(super) fn stop_generation(shared: &mut Shared, generation: Option<u32>, now: Instant) {
    let matches = shared.measure.as_ref().is_some_and(|measurement| {
        generation.is_none_or(|generation| measurement.request().generation == generation)
    });
    if !matches {
        return;
    }
    if let Some(mut measurement) = shared.measure.take() {
        measurement.cancel();
        shared.measurement_hold = false;
        test_sound::stop(shared, now);
        log::info!(
            "calibration: measurement {} stopped",
            measurement.request().generation
        );
    }
}

/// Stop every measurement for an internal reason (sleep, teardown, sound-mode or place loss):
/// the same cleanup as [`stop_generation`] plus a generation-matched `Interrupted` outcome so the
/// window never waits for a result.
pub(super) fn interrupt(shared: &mut Shared, now: Instant) {
    if let Some(mut measurement) = shared.measure.take() {
        let generation = measurement.request().generation;
        measurement.cancel();
        shared.measurement_hold = false;
        test_sound::stop(shared, now);
        log::info!("calibration: measurement {generation} interrupted internally");
        shared.notify(AudioToUi::Measurement {
            generation,
            outcome: Err(MeasureFault::Interrupted),
        });
    }
}

/// Start the probe with a stream of silence, watching the target for above-100 %.
fn arm_probe(
    shared: &mut Shared,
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
    if let Some(events) = shared.lane_events.get(DeviceDirection::Output)
        && events.try_send(DspEvent::Probe(arm)).is_err()
    {
        log::warn!(
            "calibration: the output lane's queue is full; the measurement probe is not played"
        );
        return false;
    }
    let longest = MEASURE_SILENCE_LONGEST;
    test_sound::hold_silence(shared, now, longest);
    test_sound::watch_measurement(shared, now + longest);
    true
}

/// The supervisor beat: advance the armed measurement, end it when the output lane left its
/// device or port, and deliver the outcome. Every terminal branch stops the probe, gates the
/// silence and clears `measurement_hold`.
pub(super) fn tend(shared: &mut Shared, now: Instant) {
    let Some(mut measurement) = shared.measure.take() else {
        return;
    };
    let lane = shared.lanes.get(DeviceDirection::Output);
    let place_ok = lane.nodes.is_some()
        && shared
            .calibration
            .is_at(&measurement.request().device, &measurement.request().port);
    if !place_ok {
        let generation = measurement.request().generation;
        measurement.cancel();
        shared.measurement_hold = false;
        test_sound::stop(shared, now);
        log::info!("calibration: measurement {generation} ended by a device or lane change");
        shared.notify(AudioToUi::Measurement {
            generation,
            outcome: Err(MeasureFault::Interrupted),
        });
        return;
    }
    let report = shared.probe_status.load();
    match measurement.poll(now, report) {
        MeasureStep::None => shared.measure = Some(measurement),
        MeasureStep::Arm { sound } => {
            let target = shared
                .lanes
                .get(DeviceDirection::Output)
                .nodes
                .as_ref()
                .map(|nodes| (nodes.target.clone(), nodes.target_serial));
            let above = target
                .as_ref()
                .is_some_and(|(target, serial)| test_sound::above_full(shared, target, *serial));
            if above {
                let generation = measurement.request().generation;
                measurement.cancel();
                shared.measurement_hold = false;
                test_sound::stop(shared, now);
                log::info!(
                    "calibration: measurement {generation} refused: the device stands above 100 %"
                );
                shared.notify(AudioToUi::MeasureRefused {
                    generation,
                    reason: MeasureRefusal::AboveFull,
                });
                return;
            }
            if arm_probe(shared, measurement.request(), sound, now) {
                shared.measure = Some(measurement);
            } else {
                let generation = measurement.request().generation;
                measurement.cancel();
                shared.measurement_hold = false;
                test_sound::stop(shared, now);
                shared.notify(AudioToUi::Measurement {
                    generation,
                    outcome: Err(MeasureFault::Interrupted),
                });
            }
        }
        MeasureStep::Finished {
            generation,
            outcome,
        } => {
            shared.measurement_hold = false;
            test_sound::stop(shared, now);
            shared.notify(AudioToUi::Measurement {
                generation,
                outcome,
            });
        }
        MeasureStep::Refused { generation, reason } => {
            shared.measurement_hold = false;
            test_sound::stop(shared, now);
            shared.notify(AudioToUi::MeasureRefused { generation, reason });
        }
    }
}
