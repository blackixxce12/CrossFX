//! The engine's side of the calibration window's test sound on Linux (AGENTS.md 3.13, design
//! §4.3 and §4.4).
//!
//! A request is checked here and handed to the output lane through its event queue
//! (`DspEvent::Probe`); the lane plays it after the volume, under its cap, and says in its meters
//! how it went. What is left to the engine:
//!
//! * **The place.** A request names the device and port it was asked for; on any other, or with the
//!   lane on none, it is refused ([`ProbeRefusal::Elsewhere`]).
//! * **Above 100 %.** A real device whose own volume stands above 100 % would raise the test sound
//!   past its cap, so a request is refused while it does ([`ProbeRefusal::AboveFull`]), and a sound
//!   is stopped when the device rises there ([`stop_above_full`]): its port changes, or its volume
//!   on the same port does. The real device's volume is only read, never written.
//! * **A lane that stands still.** NODE 1 runs only while something plays into it. So, like any
//!   player, the engine plays a stream of silence into its own sink ([`Silence`]) for the request,
//!   and for [`PROBE_SILENCE_AFTER`] after it is over: the lane runs, the sound is played and the
//!   music, if any, comes back. Never longer than the longest a request can last
//!   ([`SILENCE_LONGEST`]). It is one of CrossFX's own nodes ([`crate::PROBE_NODE_NAME`]): no
//!   device, no application, no rule.

use std::time::{Duration, Instant};

use crossfx_core::calibration::{
    PROBE_SILENCE_AFTER, PROBE_START_LIMIT, ProbeArm, ProbeRefusal, ProbeRequest, ProbeSound,
    ProbeVolume,
};

use super::*;

/// The longest the stream of silence plays for one request: its wait to start, the longest a test
/// sound lasts, and the second after it.
pub(super) const SILENCE_LONGEST: Duration = Duration::from_millis(
    PROBE_START_LIMIT.as_millis() as u64
        + (crossfx_dsp::probe::LONGEST_SECONDS * 1000.0) as u64
        + PROBE_SILENCE_AFTER.as_millis() as u64,
);

/// [`SILENCE_LONGEST`] for `sound`: more for the sweep, which lasts longer than any other.
pub(super) fn silence_longest(sound: ProbeSound) -> Duration {
    let more = crossfx_dsp::probe::longest_seconds(sound) - crossfx_dsp::probe::LONGEST_SECONDS;
    SILENCE_LONGEST + Duration::from_secs_f64(more.max(0.0))
}

/// The stream of silence the engine plays into its own sink while a test sound is asked for (module
/// docs). Field order is drop order: the listener first.
pub(super) struct Silence {
    _listener: pw::stream::StreamListener<usize>,
    _stream: pw::stream::StreamRc,
    /// When it goes, at the latest.
    pub(super) ends: Instant,
}

/// The stream off the data thread before its listener, and the stride its `process()` reads, is
/// freed ([`leave_data_thread`]).
impl Drop for Silence {
    fn drop(&mut self) {
        leave_data_thread(&self._stream, crate::PROBE_NODE_NAME);
    }
}

impl Silence {
    /// Play silence at the output pair's `format` into CrossFX's own sink, until `ends`.
    fn start(
        core: &pw::core::CoreRc,
        format: &PairFormat,
        ends: Instant,
    ) -> Result<Self, AudioError> {
        let stream =
            pw::stream::StreamRc::new(core.clone(), crate::PROBE_NODE_NAME, silence_props())
                .map_err(|error| AudioError::PipewireUnavailable(error.to_string()))?;
        let listener = stream
            .add_local_listener_with_user_data(format.channels as usize * size_of::<f32>())
            .state_changed(|_stream, _, _old, new| {
                log::debug!("{}: {new:?}", crate::PROBE_NODE_NAME);
            })
            .process(on_silence_process)
            .register()
            .map_err(|error| AudioError::PipewireUnavailable(error.to_string()))?;
        let values = format_pod(format.rate, format.channels, &format.positions);
        let Some(pod) = Pod::from_bytes(&values) else {
            return Err(AudioError::FormatNegotiation);
        };
        stream
            .connect(
                libspa::utils::Direction::Output,
                None,
                StreamFlags::AUTOCONNECT | StreamFlags::MAP_BUFFERS | StreamFlags::RT_PROCESS,
                &mut [pod],
            )
            .map_err(|error| AudioError::PipewireUnavailable(error.to_string()))?;
        Ok(Self {
            _listener: listener,
            _stream: stream,
            ends,
        })
    }
}

/// The properties of the stream of silence: a player targeted at CrossFX's sink by name, kept there
/// (`node.dont-reconnect`, `node.dont-move`, `node.dont-fallback`), not passive — it is what makes
/// the sink run — and nothing of it remembered by WirePlumber (`state.restore-props`,
/// `state.restore-target`).
fn silence_props() -> PropertiesBox {
    properties! {
        *pw::keys::MEDIA_CLASS         => "Stream/Output/Audio",
        *pw::keys::MEDIA_TYPE          => "Audio",
        *pw::keys::MEDIA_CATEGORY      => "Playback",
        *pw::keys::MEDIA_ROLE          => "Production",
        *pw::keys::MEDIA_NAME          => crate::PROBE_STREAM_DESCRIPTION,
        *pw::keys::NODE_NAME           => crate::PROBE_NODE_NAME,
        *pw::keys::NODE_DESCRIPTION    => crate::PROBE_STREAM_DESCRIPTION,
        *pw::keys::NODE_AUTOCONNECT    => "true",
        *pw::keys::NODE_PASSIVE        => "false",
        *pw::keys::NODE_DONT_RECONNECT => "true",
        "node.dont-fallback"           => "true",
        "node.dont-move"               => "true",
        "node.linger"                  => "true",
        "state.restore-props"          => "false",
        "state.restore-target"         => "false",
        *pw::keys::TARGET_OBJECT       => SINK_NODE_NAME,
        *pw::keys::APP_NAME            => crossfx_core::identity::PRODUCT,
        *pw::keys::APP_ID              => crate::APP_ID,
    }
}

/// The stream of silence's `process()`: a buffer of zeros, as long as the server asks for, in
/// frames of `stride` bytes.
///
/// Same real-time rules as [`on_sink_process`]: no allocation, no lock.
fn on_silence_process(stream: &pw::stream::Stream, stride: &mut usize) {
    let Some(mut buffer) = stream.dequeue_buffer() else {
        return;
    };
    let requested = buffer.requested() as usize;
    let Some(data) = buffer.datas_mut().first_mut() else {
        return;
    };
    let stride = *stride;
    let written = match data.data() {
        Some(bytes) => {
            let whole = bytes.len() / stride.max(1) * stride;
            let length = if requested == 0 {
                whole
            } else {
                (requested * stride).min(whole)
            };
            if let Some(silence) = bytes.get_mut(..length) {
                silence.fill(0);
            }
            length
        }
        None => 0,
    };
    let chunk = data.chunk_mut();
    *chunk.offset_mut() = 0;
    *chunk.stride_mut() = i32::try_from(stride).unwrap_or(0);
    *chunk.size_mut() = u32::try_from(written).unwrap_or(0);
}

/// A test sound handed to the output lane, and the real device it plays on: what
/// [`stop_above_full`] watches, until the sound has surely ended or is stopped.
pub(super) struct Live {
    /// The real device's `node.name` and `object.serial` when the sound was asked for.
    target: String,
    serial: Option<u64>,
    /// The latest the sound can still be playing: its wait to start and its longest.
    until: Instant,
}

impl Live {
    /// A test sound on the real device `target`, which may play until `until`.
    #[cfg(test)]
    pub(super) fn for_tests(target: &str, serial: Option<u64>, until: Instant) -> Self {
        Self {
            target: target.to_owned(),
            serial,
            until,
        }
    }
}

/// The longest a test sound can play after it is asked for.
const SOUND_LONGEST: Duration = Duration::from_millis(
    PROBE_START_LIMIT.as_millis() as u64 + (crossfx_dsp::probe::LONGEST_SECONDS * 1000.0) as u64,
);

/// [`UiToAudio::PlayProbe`]: refused, or handed to the output lane with a stream of silence to run
/// it (module docs).
pub(super) fn play(shared: &mut Shared, request: &ProbeRequest, now: Instant) {
    // A channel-check test sound replaces any measurement under way, as on Windows
    // (`wasapi::test_sound::play_probe` interrupts it first).
    if shared.measure.is_some() {
        super::measure::abandon(shared);
        stop(shared, now);
    }
    let lane = shared.lanes.get(DeviceDirection::Output);
    let format = lane.nodes.as_ref().map(|nodes| nodes.format);
    let target = lane
        .nodes
        .as_ref()
        .map(|nodes| (nodes.target.clone(), nodes.target_serial));
    let refusal = if format.is_none() || !shared.calibration.is_at(&request.device, &request.port) {
        Some(ProbeRefusal::Elsewhere)
    } else if target
        .as_ref()
        .is_some_and(|(target, serial)| above_full(shared, target, *serial))
    {
        Some(ProbeRefusal::AboveFull)
    } else {
        None
    };
    if let Some(reason) = refusal {
        log::info!(
            "calibration: test sound {} refused: {reason:?}",
            request.generation
        );
        shared.notify(AudioToUi::ProbeRefused {
            generation: request.generation,
            reason,
        });
        return;
    }
    let arm = ProbeArm {
        generation: request.generation,
        sound: request.sound,
        listening: request.listening,
        step: request.step,
        asked: now,
        measure: matches!(request.sound, ProbeSound::Measure(_)),
    };
    shared.tone_volume = None;
    if matches!(request.sound, ProbeSound::Tone { .. }) {
        tell_tone_volume(shared);
    }
    if let Some(events) = shared.lane_events.get(DeviceDirection::Output)
        && events.try_send(DspEvent::Probe(arm)).is_err()
    {
        log::warn!("calibration: the output lane's queue is full; the test sound is not played");
        return;
    }
    shared.probe_live = target.map(|(target, serial)| Live {
        target,
        serial,
        until: now + SOUND_LONGEST + (silence_longest(request.sound) - SILENCE_LONGEST),
    });
    let ends = now + silence_longest(request.sound);
    if let Some(silence) = shared.probe_silence.as_mut() {
        silence.ends = ends;
        return;
    }
    let Some(core) = shared.session.as_ref().map(|session| session.core.clone()) else {
        return;
    };
    let Some(format) = format else {
        return;
    };
    match Silence::start(&core, &format, ends) {
        Ok(silence) => shared.probe_silence = Some(silence),
        // The lane plays the sound anyway if something else plays into it; otherwise the window
        // says, after its wait, that the sound could not be played.
        Err(error) => log::warn!("calibration: no stream of silence for the test sound: {error}"),
    }
}

/// Keep the output lane running with a stream of silence for `longest` from `now`: what a
/// measurement probe needs so the lane plays its bursts even with no player running.
pub(super) fn hold_silence(shared: &mut Shared, now: Instant, longest: Duration) {
    let ends = now + longest;
    if let Some(silence) = shared.probe_silence.as_mut() {
        silence.ends = ends;
        return;
    }
    let format = shared
        .lanes
        .get(DeviceDirection::Output)
        .nodes
        .as_ref()
        .map(|nodes| nodes.format);
    let target = shared
        .lanes
        .get(DeviceDirection::Output)
        .nodes
        .as_ref()
        .map(|nodes| (nodes.target.clone(), nodes.target_serial));
    let Some(core) = shared.session.as_ref().map(|session| session.core.clone()) else {
        return;
    };
    let Some(format) = format else {
        return;
    };
    match Silence::start(&core, &format, ends) {
        Ok(silence) => shared.probe_silence = Some(silence),
        Err(error) => log::warn!("calibration: no stream of silence for the measurement: {error}"),
    }
    shared.probe_live = target.map(|(target, serial)| Live {
        target,
        serial,
        until: ends,
    });
}

/// Watch the real output device while a measurement plays, so a device that rises above 100 %
/// stops it too (`stop_above_full`).
pub(super) fn watch_measurement(shared: &mut Shared, until: Instant) {
    let lane = shared.lanes.get(DeviceDirection::Output);
    if let Some(nodes) = lane.nodes.as_ref() {
        shared.probe_live = Some(Live {
            target: nodes.target.clone(),
            serial: nodes.target_serial,
            until,
        });
    }
}

/// [`UiToAudio::StopProbe`]: the lane fades the sound out, and the stream of silence goes a second
/// later.
pub(super) fn stop(shared: &mut Shared, now: Instant) {
    shared.probe_live = None;
    if let Some(events) = shared.lane_events.get(DeviceDirection::Output)
        && events.try_send(DspEvent::StopProbe).is_err()
    {
        log::warn!("calibration: the output lane's queue is full; the test sound is not stopped");
    }
    if let Some(silence) = shared.probe_silence.as_mut() {
        silence.ends = silence.ends.min(now + PROBE_SILENCE_AFTER);
    }
}

/// Tell the GUI the volumes a tone of the hearing check is heard through
/// ([`AudioToUi::ToneVolume`]), when they are not what it was told: the output lane's own, which is
/// CrossFX's sink's, and the real device's on its active port, where its card says it. Only read. A
/// card sends its list of routes one by one, and the device's may not be in it yet: the device then
/// stands at what it said last, since this must not cost the user every answer given so far.
fn tell_tone_volume(shared: &mut Shared) {
    let lane = shared.lanes.get(DeviceDirection::Output);
    let own = lane.volume.snapshot();
    let own = ProbeVolume {
        levels_db: (own.effective(lane.volume.channels()).into_iter())
            .map(ProbeVolume::db)
            .collect(),
        muted: own.mute,
    };
    let target = (lane.nodes.as_ref()).map(|nodes| (nodes.target.clone(), nodes.target_serial));
    let real = target.map(|(target, serial)| {
        let device = shared.devices.iter().find(|device| {
            device.direction == DeviceDirection::Output && is_same_node(&target, serial, device)
        });
        let levels = device.and_then(|device| {
            let card = shared.card_routes.get(&device.card_id?)?;
            Some(card.levels_cdb(device.profile_device?))
        });
        let read = levels
            .filter(|levels| !levels.is_empty())
            .map(|levels| ProbeVolume {
                levels_db: (levels.iter().map(|level| *level as f32 / 100.0)).collect(),
                muted: false,
            });
        (format!("{target} {serial:?}"), read)
    });
    let volume = (shared.tone_volumes)
        .through(std::iter::once((SINK_NODE_NAME.to_owned(), Some(own))).chain(real));
    if shared.tone_volume.as_ref() != Some(&volume) {
        shared.notify(AudioToUi::ToneVolume(volume.clone()));
        shared.tone_volume = Some(volume);
    }
}

/// On the supervisor's beat: the stream of silence goes once it is due, and a tone's volumes are
/// looked at while it is there.
pub(super) fn tend(shared: &mut Shared, now: Instant) {
    if shared
        .probe_silence
        .as_ref()
        .is_some_and(|silence| now >= silence.ends)
    {
        shared.probe_silence = None;
    }
    if shared.probe_silence.is_none() {
        shared.tone_volume = None;
    } else if shared.tone_volume.is_some() {
        tell_tone_volume(shared);
    }
}

/// A card's port or the volume on it changed: a test sound that may still play is stopped if its
/// device now stands above 100 % (module docs).
pub(super) fn stop_above_full(shared: &mut Shared, now: Instant) {
    let rose = shared
        .probe_live
        .as_ref()
        .is_some_and(|live| now < live.until && above_full(shared, &live.target, live.serial));
    if rose {
        log::info!("calibration: the device rose above 100 %; the test sound stops");
        super::measure::abandon(shared);
        stop(shared, now);
    }
}

/// Whether the real output device `target` (its `node.name` and `object.serial`) stands above
/// 100 % on its active port.
pub(super) fn above_full(shared: &Shared, target: &str, serial: Option<u64>) -> bool {
    shared
        .devices
        .iter()
        .find(|device| {
            device.direction == DeviceDirection::Output && is_same_node(target, serial, device)
        })
        .is_some_and(|device| {
            device
                .card_id
                .and_then(|id| shared.card_routes.get(&id))
                .zip(device.profile_device)
                .is_some_and(|(card, profile)| card.above_full(profile))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stream_of_silence_lasts_no_longer_than_a_request_can() {
        // Three seconds to start, 3.6 s of sound at most, one second after.
        assert_eq!(SILENCE_LONGEST, Duration::from_millis(7_600));
    }

    #[test]
    fn the_stream_of_silence_is_crossfxs_own_and_never_remembered() {
        let props = silence_props();
        assert_eq!(props.get("node.name"), Some(crate::PROBE_NODE_NAME));
        assert_eq!(props.get("target.object"), Some(SINK_NODE_NAME));
        assert_eq!(props.get("node.passive"), Some("false"));
        assert_eq!(props.get("state.restore-props"), Some("false"));
        assert_eq!(props.get("state.restore-target"), Some("false"));
        assert!(crate::is_crossfx_node(crate::PROBE_NODE_NAME));
    }
}
