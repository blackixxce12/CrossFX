//! What the output lane plays besides the presets, in APO mode (1.3.0): the engine's side of the
//! output calibration, the soft stop and the calibration window's sounds when the effect plays them.
//!
//! The effect gets them with the control blob (`crossfx_core::apo::ApoStages`). What is left here:
//!
//! * **The place.** There is no stream whose start would say where the lane plays, so the device the
//!   effect runs on is the calibration's place from the moment APO mode wants to run there, and its
//!   rate and channels are the effect's own word (the heartbeat's), or the device's shared format
//!   until the effect has said something.
//! * **An older effect.** Windows keeps the DLL it has loaded until its audio service restarts, so a
//!   new CrossFX may find the 1.2 effect running: it ignores the extension and plays the presets
//!   only. The heartbeat says which blob the effect knows; with one that is too old, a sound or a
//!   measurement is refused with [`ProbeRefusal::EffectOutdated`].
//! * **The power.** Off, it hands the sound back to Windows as it does everywhere else: the effect is
//!   disengaged, and neither the calibration nor a test sound plays.
//! * **A test sound**, the measurement's included. A silent stream into the real device makes Windows
//!   run the effect although nothing plays (`super::test_sound`, whose stream goes into the virtual
//!   device). The request is written into the blob only once the effect has answered since then:
//!   an effect plays nothing asked for before it was set up. Where the sound stands comes back in a
//!   property of its own (`APO_PROBE_PID`); the request leaves the blob when it is over, which is
//!   also what stops it.
//!
//! The effect works in front of the device's own volume and cannot see it, so the request carries it,
//! and a change is told while the sound plays. The limits are the effect's (`crossfx_dsp::probe`).

use std::time::{Duration, Instant};

use crossfx_core::DeviceDirection;
use crossfx_core::apo::{
    APO_BLOB_MINOR_V1_2, APO_BLOB_MINOR_V1_3, APO_PROBE_LOWEST_VOLUME_DB, ApoHeartbeat,
    ApoProbeArm, ApoStages, least_minor_for,
};
use crossfx_core::calibration::{
    MeasureRefusal, PROBE_START_LIMIT, ProbeArm, ProbePhase, ProbeRefusal, ProbeReport,
};
use crossfx_core::messages::{AudioToUi, DspCompat, DspParams};

use super::{Engine, System, apo};

/// How long the effect may take over [`PROBE_START_LIMIT`] to say that a sound it was asked for
/// plays: its watcher's wake and the engine's beat.
const ANSWER_SLACK: Duration = Duration::from_millis(500);
/// How often the device's own volume is read while a test sound lives.
const VOLUME_EVERY: Duration = Duration::from_millis(100);
/// How long the silent stream may run by itself. The engine ends it by its own clock
/// (`Engine::tend_probe`); this only bounds one whose engine is stuck.
const SILENCE_RUNS: Duration = Duration::from_secs(120);

/// The engine's state of it.
#[derive(Default)]
pub(super) struct StagesLink {
    /// The calibration's place was set by APO mode.
    placed: bool,
    /// The rate, channels and channel mask the place's calibration was last given.
    format: Option<(u32, u32, u32)>,
    /// The effect's last heartbeat on an endpoint, however old: which blob it knows.
    heard: Option<(String, ApoHeartbeat)>,
    request: Option<Request>,
    /// [`ApoProbeArm::id`] of the last request written.
    last_id: u64,
    /// The stream of silence in `Engine::probe_silence`, in every sound mode.
    silence: Option<SilentStream>,
}

/// The silent stream that makes Windows run the effect, or the output lane (`test_sound`).
struct SilentStream {
    /// The endpoint it runs into.
    device: String,
    /// Since when the endpoint has had one (UTC `FILETIME`): what the effect there runs for.
    since: u64,
    /// When the stream ends by itself.
    ends: Instant,
}

/// A test sound asked for.
struct Request {
    arm: ProbeArm,
    target: String,
    /// It in the blob, and since when; `None` while the effect has not answered yet.
    sent: Option<(ApoProbeArm, Instant)>,
    volume_read: Instant,
}

impl StagesLink {
    /// The newest identity: the moment `now`, but never one given before. A clock set back far
    /// starts over, since the effect plays nothing asked for in its future.
    pub(super) fn next_id(&mut self, now: u64) -> u64 {
        const FAR: u64 = 10_000_000;
        self.last_id = if self.last_id >= now.saturating_add(FAR) {
            now
        } else {
            now.max(self.last_id + 1)
        };
        self.last_id
    }

    /// The effect's last heartbeat on `target`.
    fn heard_on(&self, target: &str) -> Option<&ApoHeartbeat> {
        self.heard
            .as_ref()
            .filter(|(id, _)| id == target)
            .map(|(_, heartbeat)| heartbeat)
    }

    /// Whether the effect on `target` plays the stages; `None` before it was ever heard there.
    fn plays_stages(&self, target: &str) -> Option<bool> {
        self.heard_on(target)
            .map(|heartbeat| heartbeat.known_minor >= APO_BLOB_MINOR_V1_2)
    }
}

impl<S: System> Engine<S> {
    /// Whether the effect plays a tuning by ear, by the last it said on its target: one of 1.3.0 to
    /// 1.3.4 plays everything but that. One never heard is believed to be this version's.
    pub(super) fn apo_effect_plays_tuning(&self) -> bool {
        (self.lanes.get(DeviceDirection::Output).target.as_deref())
            .and_then(|target| self.apo_stages.heard_on(target))
            .is_none_or(|heartbeat| heartbeat.known_minor >= APO_BLOB_MINOR_V1_3)
    }

    /// The device a test sound is heard from, as what keeps it running: the virtual device of the
    /// output lane's stream, or the real one the effect runs on. `None` while there is neither.
    pub(super) fn probe_runs_on(&self) -> Option<String> {
        if self.apo_effective() {
            return self
                .lanes
                .get(DeviceDirection::Output)
                .target
                .clone()
                .filter(|_| self.apo_stages.placed && self.should_engage_apo());
        }
        self.lanes
            .get(DeviceDirection::Output)
            .stream
            .as_ref()
            .map(|stream| stream.plan().capture.clone())
    }

    /// Whether the effect running now says it is too old for the calibration. Not by an old word of
    /// it: the audio service may have loaded the new one since, and the next sound will tell.
    pub(super) fn apo_effect_outdated(&mut self) -> bool {
        let now_ft = self.system.now_filetime();
        self.apo_effect_was_outdated()
            && self
                .apo_stages
                .heard
                .as_ref()
                .is_some_and(|(_, heartbeat)| apo::heartbeat_fresh(heartbeat, now_ft))
    }

    /// The same, by the last the effect said, however long ago.
    pub(super) fn apo_effect_was_outdated(&self) -> bool {
        self.apo_effective()
            && self
                .lanes
                .get(DeviceDirection::Output)
                .target
                .as_deref()
                .and_then(|target| self.apo_stages.plays_stages(target))
                == Some(false)
    }

    /// Ask the effect for `arm`, in place of any other sound.
    pub(super) fn ask_apo_probe(&mut self, arm: ProbeArm, target: String, now: Instant) {
        self.tell_probe(ProbeReport {
            generation: arm.generation,
            phase: ProbePhase::Waiting,
            slider_limits: false,
        });
        self.apo_stages.request = Some(Request {
            arm,
            target,
            sent: None,
            volume_read: now,
        });
        // A renewal wakes an effect that is running, and it answers at once rather than within its
        // second; and that answer is read on the next beat.
        self.apo_session.last_push = None;
        self.apo_last_heartbeat_read = None;
    }

    /// Stop the test sound: it leaves the blob, and the effect fades it out.
    pub(super) fn stop_apo_probe(&mut self) {
        if let Some(request) = self.apo_stages.request.take() {
            self.end_apo_probe(&request, ProbePhase::Ended);
        }
    }

    fn end_apo_probe(&mut self, request: &Request, phase: ProbePhase) {
        if phase == ProbePhase::Dropped {
            self.drop_apo_silence();
        }
        let last = self.probe_status.load();
        self.tell_probe(ProbeReport {
            generation: request.arm.generation,
            phase,
            slider_limits: last.generation == request.arm.generation && last.slider_limits,
        });
    }

    /// The sound was not played: whatever ran the effect may be what failed (a stream that never
    /// opened, or died with a format change), so the next sound opens its own.
    fn drop_apo_silence(&mut self) {
        self.probe_silence = None;
        self.apo_stages.silence = None;
    }

    /// Keep the silent stream on `target` running until `ends`, for a request of any sound mode.
    /// One that would end by itself before is replaced with the next already open, so the effect or
    /// the lane runs on; one on another device runs another, and goes.
    pub(super) fn run_silence(&mut self, target: &str, now: Instant, ends: Instant) {
        let lasts = self
            .apo_stages
            .silence
            .as_ref()
            .filter(|silence| self.probe_silence.is_some() && silence.device == target)
            .map(|silence| (silence.since, silence.ends));
        if lasts.is_some_and(|(_, own_end)| own_end >= ends) {
            if let Some((_, until)) = self.probe_silence.as_mut() {
                *until = ends;
            }
            return;
        }
        let since = lasts.map_or_else(|| self.system.now_filetime(), |(since, _)| since);
        let next = self.system.play_silence(target, SILENCE_RUNS);
        self.apo_stages.silence = Some(SilentStream {
            device: target.to_owned(),
            since,
            ends: now + SILENCE_RUNS,
        });
        // The one before goes only now.
        self.probe_silence = next.map(|silence| (silence, ends));
    }

    /// The output lane's word on a test sound, when the effect plays it: to the measurement and, in
    /// the meters, to the window.
    fn tell_probe(&mut self, report: ProbeReport) {
        if self.probe_status.load() == report {
            return;
        }
        self.probe_status.store(report);
        let meters = self
            .apo_last_meters
            .filter(|_| self.apo_meters_active)
            .map(|meters| meters.to_meters());
        self.write_apo_lane_meters(meters);
    }

    /// Hand the GUI the output lane's meters in APO mode: `meters`, or silence, with where a test
    /// sound stands.
    pub(super) fn write_apo_lane_meters(&mut self, meters: Option<crossfx_core::messages::Meters>) {
        let probe = self.probe_status.load();
        let meters = meters.unwrap_or_else(|| crossfx_core::messages::Meters {
            sample_rate: crate::DEFAULT_SAMPLE_RATE,
            ..crossfx_core::messages::Meters::default()
        });
        if let Some(dsp) = self.lanes.output.dsp.as_mut() {
            dsp.write_synthetic_meters(crossfx_core::messages::Meters { probe, ..meters });
        }
    }

    /// On the APO beat, before the blob is written: the effect's device (`target`), what it plays
    /// besides the presets while it may run (`eligible`), and the test sound asked for. Whether the
    /// effect is to run at all.
    pub(super) fn tend_apo_stages(
        &mut self,
        target: Option<&str>,
        eligible: bool,
        params: &DspParams,
        now: Instant,
    ) -> bool {
        // As a lane's, the place outlasts a sleep: the calibration window stays open.
        self.place_apo(target);
        // And so does what the window lists: with the power off it opens too, and says why no
        // sound can be asked for.
        if let Some(target) = target {
            self.follow_apo_format(target);
        }
        let target = target.filter(|_| eligible);
        let mut stages = ApoStages::default();
        if let Some(target) = target {
            stages.soft_stop = params.power && params.compat != DspCompat::Windows;
            stages.calibration = *self.calibration.spec();
            if self.apo_stages.request.is_some() {
                self.hear_apo(target);
            }
        }
        self.tend_apo_request(target, now);
        stages.probe = self
            .apo_stages
            .request
            .as_ref()
            .and_then(|request| request.sent)
            .map(|(arm, _)| arm);
        self.apo_session.stages = stages;
        target.is_some() && params.power
    }

    /// The calibration's place in APO mode ([`Self::tend_apo_stages`]).
    fn place_apo(&mut self, target: Option<&str>) {
        match target {
            Some(target) => {
                self.apo_stages.placed = true;
                if !self.calibration.is_at(target, "") {
                    self.apo_stages.format = None;
                    self.calibration.set_place(Some((target, "")));
                }
            }
            None if self.apo_stages.placed => {
                self.apo_stages.placed = false;
                self.apo_stages.format = None;
                // A lane that has taken over since has said its own.
                if self.lanes.output.stream.is_none() {
                    self.calibration.set_place(None);
                }
            }
            None => {}
        }
        if self.probe_silence.is_none() {
            self.apo_stages.silence = None;
        }
    }

    /// Keep the effect's last heartbeat on `target`: the engaged session's, or read here, while the
    /// effect is asked for something and its blob could not be written yet.
    fn hear_apo(&mut self, target: &str) {
        if self.apo_session.engaged {
            return;
        }
        let heartbeat = self.system.read_apo_heartbeat(target);
        self.note_apo_heartbeat(target, heartbeat);
    }

    /// A heartbeat was read from `target`.
    pub(super) fn note_apo_heartbeat(&mut self, target: &str, heartbeat: Option<ApoHeartbeat>) {
        if let Some(heartbeat) = heartbeat {
            self.apo_stages.heard = Some((target.to_owned(), heartbeat));
        }
    }

    /// The rate and the channels the effect runs at on `target`, for the calibration's design and
    /// what the window lists.
    fn follow_apo_format(&mut self, target: &str) {
        let now_ft = self.system.now_filetime();
        let heard = self
            .apo_stages
            .heard_on(target)
            .filter(|heartbeat| apo::heartbeat_fresh(heartbeat, now_ft))
            .filter(|heartbeat| heartbeat.sample_rate > 0 && heartbeat.channels > 0)
            .map(|heartbeat| {
                (
                    heartbeat.sample_rate,
                    heartbeat.channels,
                    heartbeat.channel_mask,
                )
            });
        let format = match heard {
            Some(format) => format,
            None if self.apo_stages.format.is_some() => return,
            None => match self.system.shared_format(target) {
                Some(format) => format,
                None => return,
            },
        };
        if self.apo_stages.format == Some(format) {
            return;
        }
        self.apo_stages.format = Some(format);
        let (rate, channels, mask) = format;
        let channels = usize::try_from(channels).unwrap_or(usize::MAX);
        self.calibration
            .set_layout(&super::format::channel_map(mask, channels));
        self.calibration.set_rate(f64::from(rate));
    }

    /// Advance the test sound asked for (module docs).
    fn tend_apo_request(&mut self, target: Option<&str>, now: Instant) {
        let Some(mut request) = self.apo_stages.request.take() else {
            return;
        };
        if target != Some(request.target.as_str()) {
            // The effect is not to run there any more.
            self.end_apo_probe(&request, ProbePhase::Dropped);
            return;
        }
        let asked = now.saturating_duration_since(request.arm.asked);
        match request.sent.as_mut() {
            None => {
                let now_ft = self.system.now_filetime();
                let since =
                    (self.apo_stages.silence.as_ref()).map_or(u64::MAX, |silence| silence.since);
                let answer = self
                    .apo_stages
                    .heard_on(&request.target)
                    .filter(|heartbeat| apo::heartbeat_fresh(heartbeat, now_ft))
                    .filter(|heartbeat| heartbeat.mode == 0 && heartbeat.written_at >= since)
                    .map(|heartbeat| heartbeat.known_minor >= least_minor_for(request.arm.sound));
                match answer {
                    Some(true) => {
                        let arm = ApoProbeArm {
                            id: self.apo_stages.next_id(now_ft),
                            generation: request.arm.generation,
                            sound: request.arm.sound,
                            listening: request.arm.listening,
                            step: request.arm.step,
                            volume_db: self.apo_probe_volume(&request.target),
                        };
                        request.sent = Some((arm, now));
                        request.volume_read = now;
                    }
                    Some(false) => {
                        self.refuse_outdated(&request);
                        return;
                    }
                    None if asked > PROBE_START_LIMIT => {
                        log::warn!("calibration: the effect does not answer; no test sound");
                        self.end_apo_probe(&request, ProbePhase::Dropped);
                        return;
                    }
                    None => {
                        // The next heartbeat is read on the next beat.
                        self.apo_last_heartbeat_read = None;
                    }
                }
            }
            Some((arm, at)) => {
                let waited = now.saturating_duration_since(*at);
                let status = self
                    .system
                    .read_apo_probe(&request.target)
                    .filter(|status| status.id == arm.id);
                if let Some(status) = status {
                    if status.phase == ProbePhase::Dropped {
                        self.drop_apo_silence();
                    }
                    self.tell_probe(status.report());
                    if status.phase.is_over() {
                        return;
                    }
                }
                let started = self.probe_status.load().phase == ProbePhase::Playing;
                let longest = if request.arm.measure {
                    super::measure::MEASURE_SILENCE_LONGEST
                } else {
                    super::test_sound::silence_longest(request.arm.sound)
                };
                if waited > longest || (!started && waited > PROBE_START_LIMIT + ANSWER_SLACK) {
                    log::warn!("calibration: the effect did not play the test sound to its end");
                    self.end_apo_probe(&request, ProbePhase::Dropped);
                    return;
                }
                if now.saturating_duration_since(request.volume_read) >= VOLUME_EVERY {
                    request.volume_read = now;
                    arm.volume_db = self.apo_probe_volume(&request.target);
                }
            }
        }
        self.apo_stages.request = Some(request);
    }

    /// The loaded effect is older than the sound asked for.
    fn refuse_outdated(&mut self, request: &Request) {
        self.end_apo_probe(request, ProbePhase::Dropped);
        let generation = request.arm.generation;
        log::info!(
            "calibration: test sound {generation} refused: Windows still runs an older version of \
             the effect"
        );
        if !request.arm.measure {
            self.notify(AudioToUi::ProbeRefused {
                generation,
                reason: ProbeRefusal::EffectOutdated,
            });
            return;
        }
        if let Some(mut measure) = self.measure.take() {
            measure.cancel();
            self.measurement_hold = false;
        }
        self.notify(AudioToUi::MeasureRefused {
            generation,
            reason: MeasureRefusal::EffectOutdated,
        });
    }

    /// The device's own volume as a request carries it: its loudest channel's; full while it is not
    /// known, and the effect then turns nothing up.
    fn apo_probe_volume(&mut self, target: &str) -> f32 {
        self.system
            .endpoint_level(target)
            .filter(super::levelling::EndpointLevel::is_known)
            .map_or(0.0, |level| {
                level.loudest().clamp(APO_PROBE_LOWEST_VOLUME_DB, 0.0)
            })
    }
}
