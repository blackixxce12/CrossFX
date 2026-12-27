//! The capture APO ("CrossFX microphone") in the engine (design rev 4 6.4/7.8, plan 3.1/3.2):
//! D31 microphone path selection on `crossfx_core::audio_mode::resolve_mic_path` (the cable
//! wins), the `CaptureApoSession` blob writer (engage, 33 ms coalesced parameter writes, 2 s
//! lease renewals, disengage on power off/sleep/exit/original/console loss/leaving APO/mic
//! switch/cable arrival/suspend), the capture heartbeat view, the calibration wizard's hold and
//! acknowledgement bound, the capture load watchdog and path U, and the additive
//! `AudioToUi::ApoMicrophone` status snapshot.
//!
//! The control thread calls these methods from `settle` and `control`; the pure rules live in
//! [`super::capture_apo`].

use std::time::{Duration, Instant};

use crossfx_core::DeviceDirection;
use crossfx_core::apo::{
    ApoCaptureHeartbeat, ApoMicrophoneSnapshot, CLSID_CAPTURE_APO, CaptureApoHoldOutcome,
    CaptureHeartbeats, MIC_APO,
};
use crossfx_core::audio_mode::{InputFacts, MicApoPath, SelectedMicrophone, resolve_input};
use crossfx_core::messages::{AudioToUi, InputDspParams};

use super::capture_apo::{
    self, CAPTURE_DISENGAGE_BOUND, CAPTURE_LOAD_TIMEOUT, CaptureHeartbeatView, CaptureProbe,
};
use super::endpoints::Endpoint;
use super::{Engine, System};
use crate::devices;

/// The calibration wizard's hold on the capture blob: the disengaged blob's generation, the
/// lock counter observed before disengagement (a new lock must be seen), and the outcome once
/// decided. While present the blob stays disengaged; releasing it clears this and lets
/// `sync_capture` engage exactly once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CaptureHold {
    token: u64,
    since: Instant,
    /// The locks whose heartbeats were fresh before disengagement, as `(host pid, lock_serial)`:
    /// of the DEFAULT and of the RAW object. A confirmation needs a new lock (another pid or lock
    /// serial; the serial is counted across the objects of a host).
    baseline_locks: Vec<(u32, u32)>,
    disengage_generation: Option<u32>,
    outcome: Option<CaptureApoHoldOutcome>,
}

/// The longest the wizard's RAW stream waits for an effect that already runs to stop processing: it
/// hears of a new blob at once, or in its next poll 250 ms later at the latest. A heartbeat that
/// still says otherwise after that was left behind by an audio engine that is gone.
const LET_GO_WITHIN: Duration = Duration::from_secs(1);

fn path_label(path: MicApoPath) -> &'static str {
    match path {
        MicApoPath::Cable => "cable",
        MicApoPath::Apo => "apo",
        MicApoPath::None { reason } => reason,
    }
}

impl<S: System> Engine<S> {
    /// The microphone the effect is for: the one the user picked, the settings' remembered one,
    /// or the followed default, if it is listed now.
    ///
    /// Never a virtual cable, a mixer's output or a device of CrossFX's own
    /// ([`Endpoint::may_have_the_effect`]), by whichever of the three it is named: the default is
    /// CrossFX's own cable while the input lane stands on it, and VoiceMeeter's output where that
    /// is in use, and the settings may have kept a cable picked before there was an effect. No
    /// effect can be on one, so it says nothing about which microphone the user speaks into, and
    /// that is the lane's to say ([`Self::lanes_microphone`]).
    fn capture_selected_microphone_id(&self) -> Option<String> {
        let picked = match self
            .memory
            .get(DeviceDirection::Input)
            .user_selected
            .as_str()
        {
            "" => self.saved.input.as_str(),
            picked => picked,
        };
        let named = if picked.is_empty() {
            self.defaults.get(DeviceDirection::Input).main()?
        } else {
            picked
        };
        // CrossFX's own recording endpoints are among them: every one is a virtual device's.
        if self.virtual_inputs.contains(named) {
            return self.lanes_microphone();
        }
        self.endpoints
            .iter()
            .any(|endpoint| endpoint.direction == DeviceDirection::Input && endpoint.id == named)
            .then(|| named.to_owned())
    }

    /// The real microphone the input lane processes, or the one its rules would choose
    /// ([`devices::choose_device`]) were there no virtual device to choose; `None` with no real
    /// microphone.
    fn lanes_microphone(&self) -> Option<String> {
        let real = self.offered_infos(Endpoint::may_have_the_effect);
        let lane = &self.lanes.input;
        let processed = lane.target.as_ref().filter(|target| {
            lane.stream
                .as_ref()
                .is_some_and(|stream| !stream.plan().capture_only)
                && real.iter().any(|device| device.name == **target)
        });
        if let Some(target) = processed {
            return Some(target.clone());
        }
        devices::choose_device(
            &real,
            DeviceDirection::Input,
            "",
            self.users_default(DeviceDirection::Input, &real).as_deref(),
            // No device is a newcomer to a question asked anew each time.
            &[],
            self.memory.get(DeviceDirection::Input),
            self.preference.get(DeviceDirection::Input),
        )
        .ok()
        .map(|selection| selection.target)
    }

    fn read_capture_probe(&mut self, selected_id: Option<&str>) -> CaptureProbe {
        let install = self.scan.install.clone();
        let mut probe =
            self.system
                .probe_capture_apo(&self.endpoints, selected_id, self.console, &install);
        probe.selected_id = selected_id.map(str::to_owned);
        if probe.selected_id.is_none() {
            probe.selected = None;
        }
        probe.console = self.console;
        probe
    }

    /// Re-read the capture facts, run path U once per episode for a registration that stays broken
    /// (console only), and resolve the path. Returns whether
    /// anything changed.
    pub(crate) fn reprobe_capture_facts(&mut self, now: Instant) -> bool {
        let selected_id = self.capture_selected_microphone_id();
        let old_selected = self.capture_probe.selected_id.clone();
        let mut fresh = self.read_capture_probe(selected_id.as_deref());
        let set_up = |probe: &capture_apo::CaptureProbe| {
            let selected = probe.selected_id.as_ref();
            selected.is_some_and(|id| probe.listed.contains(id) || probe.registered.contains(id))
        };
        if old_selected != fresh.selected_id || set_up(&self.capture_probe) != set_up(&fresh) {
            self.capture_restart_verified = false;
        }
        if !fresh.restart_pending {
            self.capture_restart_verified = false;
        } else if !self.capture_restart_verified {
            // A positive heartbeat (fresh, in the build's processing mode) proves the listed
            // effect is already loaded: a pending add ended by pickup/restart without the helper
            // state being rewritten yet. Any fresh heartbeat counts as load evidence.
            // Several microphones may be set up, and one whose effect runs says nothing of the one
            // in use that was set up after it.
            let now_ft = self.system.now_filetime();
            let asked: Vec<_> = if set_up(&fresh) {
                fresh.selected_id.iter().collect()
            } else {
                fresh.registered.iter().chain(&fresh.listed).collect()
            };
            let id = asked.into_iter().find(|id| {
                self.system
                    .read_capture_heartbeats(id)
                    .fresh(now_ft)
                    .any(|hb| capture_apo::heartbeat_mode_matches(&hb, MIC_APO))
            });
            if id.is_some() {
                self.capture_restart_verified = true;
                fresh.restart_pending = false;
            }
        } else {
            fresh.restart_pending = false;
        }
        let old = std::mem::replace(&mut self.capture_probe, fresh);
        let selected_changed = old_selected != self.capture_probe.selected_id;
        if selected_changed {
            self.reset_capture_heartbeat();
            self.capture_load_evidence = false;
            self.capture_restart_verified = false;
            if self.capture_hold.is_some() {
                self.abort_capture_measurement_and_hold(now, "the selected microphone changed");
            }
        }
        let probe = self.capture_probe.clone();
        // A broken registration: SAC enforcement is a reason the effect cannot load, as for render;
        // restart_pending suppresses path U (a pending add is never removed by U, D28).
        // Marker decision (MIC-B8): no context-key "removed by U" marker is written here or for
        // render. The table simplification of the capture task C never re-adds, E is explicit
        // (UAC), and the U removal itself is the durable "not registered" state; a marker would
        // add a second state to every reader for no re-add path to suppress. Documented in
        // ARCHITECTURE.md.
        let broken = !probe.listed.is_empty()
            && (probe.smart_app_control || !probe.com_ok || !probe.missing_context.is_empty())
            && !probe.restart_pending;
        let mut changed = probe != old || selected_changed;
        // What is wrong with one microphone's own keys is not the others' fault.
        let everywhere = !probe.com_ok || probe.smart_app_control;
        let mut ids = if everywhere {
            probe.listed.clone()
        } else {
            probe.missing_context.clone()
        };
        // In a row: a reading before the computer slept and one after it are two moments, and
        // another fault has a time and an attempt of its own.
        let before = self.capture_broken.take();
        let same = before.filter(|before| before.everywhere == everywhere && before.ids == ids);
        if broken && same.is_none() {
            self.capture_broken_removal_attempted = false;
        }
        let since = same
            .filter(|before| {
                now.saturating_duration_since(before.last) <= capture_apo::CAPTURE_BROKEN_GAP
            })
            .map_or(now, |before| before.since);
        let confirmed =
            broken && now.saturating_duration_since(since) >= capture_apo::CAPTURE_BROKEN_CONFIRM;
        self.capture_broken = broken.then(|| capture_apo::BrokenRegistration {
            everywhere,
            ids: ids.clone(),
            since,
            last: now,
        });
        if confirmed && !self.capture_broken_removal_attempted && self.console {
            self.capture_broken_removal_attempted = true;
            if everywhere
                && let Some(active) = self.capture_session.active_endpoint.clone()
                && !ids.iter().any(|id| id == &active)
            {
                ids.push(active);
            }
            self.capture_load_failed.extend(ids.iter().cloned());
            if everywhere {
                self.capture_load_failed.extend(probe.selected_id.clone());
            }
            log::warn!(
                "capture APO path U: the registration probe shows a broken capture registration: \
                 marking the capture APO not loaded and removing {CLSID_CAPTURE_APO} from {} \
                 microphone(s)",
                ids.len()
            );
            self.run_capture_path_u(&ids, "broken capture registration");
            let selected_id = self.capture_selected_microphone_id();
            self.capture_probe = self.read_capture_probe(selected_id.as_deref());
            if self.capture_restart_verified {
                self.capture_probe.restart_pending = false;
            }
            changed = true;
        } else if !broken && !probe.listed.is_empty() && probe.com_ok {
            // Healthy registration: a later break is a new episode with its own attempt.
            self.capture_broken_removal_attempted = false;
        }
        // PC-sound-in-mic policy: with the setting on, the capture APO path becomes `none` with
        // reason `pc_sound_in_mic`, and status marks the mix unavailable; the cable/lane path
        // carries the mixing.
        self.resolve_capture_path(now);
        changed
    }

    /// Whether Windows did not load the effect on the selected microphone.
    pub(crate) fn capture_load_failed(&self) -> bool {
        let selected = self.capture_probe.selected_id.as_ref();
        selected.is_some_and(|id| self.capture_load_failed.contains(id))
    }

    fn run_capture_path_u(&mut self, ids: &[String], why: &str) -> bool {
        let mut removed_all = true;
        for id in ids {
            if !self.system.remove_capture_clsid_from_endpoint(id) {
                removed_all = false;
                log::warn!(
                    "capture APO path U: could not remove {CLSID_CAPTURE_APO} from {id} ({why})"
                );
            }
        }
        if removed_all {
            log::info!(
                "capture APO path U: removed the capture CLSID from all {} microphone(s) ({why})",
                ids.len()
            );
        } else {
            log::warn!(
                "capture APO path U: removed the capture CLSID from some microphones only ({why})"
            );
        }
        removed_all
    }

    /// Resolve the capture path on the current facts and publish the microphone status when it
    /// changed. PC-sound-in-mic has no mix point in the capture APO path: the pure resolver
    /// returns `None { reason: "pc_sound_in_mic" }` when the setting is on; the cable/lane path
    /// carries the mixing. The policy is documented in [`capture_apo`].
    pub(crate) fn resolve_capture_path(&mut self, now: Instant) {
        let cable_installed = crate::InstalledCables::among(&self.endpoints).cable;
        let plan = super::endpoints::plan(
            &self.endpoints,
            self.output_kinds(),
            self.lanes.output.enabled,
            None,
            |id| self.in_users_use(id),
        );
        let cable_free = plan.input.is_some();
        // Even before the output lane has rebuilt its stream (for instance while an APO
        // disengagement is acknowledged), the plan names the cable it takes: that is what makes
        // the cable unavailable to the input.
        let output_claims_cable = cable_installed
            && !cable_free
            && self.lanes.output.enabled
            && plan
                .output
                .as_ref()
                .is_some_and(|device| device.kind.is_cable());
        let cable_in_use = plan.input_in_use && !cable_free;
        let facts = InputFacts {
            cable_installed,
            cable_free,
            output_claims_cable,
            cable_in_use,
            output_apo: self.output_apo_for_capture(),
            windows_11: self.capture_probe.windows_11,
            arm64: self.capture_probe.arm64,
            installed: self.capture_probe.installed,
            smart_app_control: self.capture_probe.smart_app_control,
            outside_console: !self.console,
            mic_apo: MIC_APO,
            input_enabled: self.lanes.input.enabled,
            selected: self
                .capture_probe
                .selected
                .unwrap_or(SelectedMicrophone::None),
            pc_sound_in_mic: self.pc_sound_in_mic,
            restart_pending: self.capture_probe.restart_pending,
            load_failed: self.capture_load_failed(),
            capture_registered: self.capture_probe.com_ok
                || !self.capture_probe.listed.is_empty()
                || !self.capture_probe.registered.is_empty()
                || !self.capture_probe.missing_context.is_empty()
                || self.capture_probe.restart_pending,
            capture_pending: self.capture_probe.restart_pending,
        };
        let resolution = resolve_input(&self.audio_input_mode, &facts);
        let decision = capture_apo::decide_path(resolution);
        if self.capture_path.as_ref() == Some(&decision) {
            return;
        }
        let old = self.capture_path.replace(decision.clone());
        let path_changed = old.as_ref().map(|old| old.path) != Some(decision.path);
        if path_changed {
            self.capture_watchdog.reset();
            self.reset_capture_heartbeat();
            self.capture_load_evidence = false;
            self.capture_measurement_failed = false;
            self.stop_capture_measurement("the microphone path changed");
            if let Some(hold) = self.capture_hold.take() {
                self.notify(AudioToUi::CaptureApoHold {
                    token: hold.token,
                    outcome: CaptureApoHoldOutcome::Released,
                });
            }
        }
        log::info!(
            "capture APO: microphone path {} ({:?})",
            path_label(decision.path),
            decision.reason
        );
        self.notify(AudioToUi::AudioInput(decision.resolution.clone()));
        self.publish_capture_status(now, true);
        self.publish_attachment(crossfx_core::DeviceDirection::Input);
        if self.input_uses_capture_rules() {
            // The original FxSound's process is checked on the frequent beat while the input
            // runs or targets the capture APO, whatever the output mode (1.2.1). Arm it now so a
            // start directly in a non-APO output does not wait for the slow fallback beat.
            self.next_original_check = self.next_original_check.min(now);
        }
        let input = &mut self.lanes.input;
        input.needs_rules |= input.enabled;
    }

    /// Whether the input path uses the capture rules (path `apo`, or the capture APO is the
    /// set-up target `intended`): no virtual input lane, no stream and no error; the lane target
    /// is the selected microphone.
    pub(crate) fn input_uses_capture_rules(&self) -> bool {
        self.capture_path.as_ref().is_some_and(|decision| {
            matches!(decision.path, MicApoPath::Apo)
                || decision.resolution.intended == Some(crossfx_core::audio_mode::InputEntry::Apo)
        })
    }

    /// The selected microphone the capture blob may be written to: the resolved path is `apo`
    /// and the probe names this microphone registered.
    fn capture_target(&self) -> Option<String> {
        if !matches!(
            self.capture_path.as_ref().map(|decision| decision.path),
            Some(MicApoPath::Apo)
        ) {
            return None;
        }
        let id = self.capture_probe.selected_id.clone()?;
        self.capture_probe
            .registered
            .iter()
            .any(|registered| registered == &id)
            .then_some(id)
    }

    /// Whether the capture blob should be engaged now.
    pub(super) fn should_engage_capture(&self) -> bool {
        !self.capture_suspended
            && !self.capture_probe.restart_pending
            && self.capture_hold.is_none()
            && !self.raw_measurement_needs_the_effect_off()
            && matches!(
                self.capture_path.as_ref().map(|decision| decision.path),
                Some(MicApoPath::Apo)
            )
            && self.lanes.input.enabled
            && self.lanes.input.want_default
            && self.asleep_since.is_none()
            && self.console
            && self.original.is_none()
    }

    /// Whether a RAW measurement of the effect's microphone runs or is asked for while the effect
    /// processes RAW streams too: the wizard's own, or the output calibration's. It would measure
    /// the voice chain instead of the microphone, so the effect stays off for as long.
    ///
    /// No confirmation is waited for, unlike the wizard's hold on a microphone without RAW: Windows
    /// decides whether it runs the effect for RAW at all, and with another program's RAW stream
    /// open there is no new lock to see. An object made for the measurement reads the disengaged
    /// blob as it is locked.
    fn raw_measurement_needs_the_effect_off(&self) -> bool {
        let probe = &self.capture_probe;
        // A measurement that could not open, or whose stream ended, hears nothing.
        let wizard = self.capture_measurement
            && !self.capture_measurement_failed
            && probe.raw_supported == Some(true);
        let output = self
            .measure
            .as_ref()
            .is_some_and(|measure| Some(&measure.request().mic) == probe.selected_id.as_ref());
        probe.raw_processed && (wizard || output)
    }

    /// Have the effect off `mic` before the output calibration opens its RAW stream there, where
    /// the effect would process that too; [`Self::should_engage_capture`] keeps it off while the
    /// measurement runs and brings it back however it ends. `false` when Windows did not take the
    /// word: the effect may go on with the last one until its lease is up.
    pub(super) fn release_microphone_for_measure(&mut self, mic: &str, now: Instant) -> bool {
        if !self.capture_probe.raw_processed
            || self.capture_probe.selected_id.as_deref() != Some(mic)
        {
            return true;
        }
        self.disengage_capture(now, "the output calibration measures with the microphone");
        !self.capture_disengage_pending(mic)
    }

    /// Whether the last disengaged blob has not reached `id` yet.
    fn capture_disengage_pending(&self, id: &str) -> bool {
        self.capture_disengage_retry
            .iter()
            .any(|pending| pending == id)
    }

    /// Whether an effect that ran on `target` before the last blob may still process.
    fn capture_effect_still_runs(&mut self, target: &str, now: Instant) -> bool {
        let told_lately = self
            .capture_session
            .last_push
            .is_some_and(|at| now.saturating_duration_since(at) < LET_GO_WITHIN);
        if !told_lately {
            return false;
        }
        let now_ft = self.system.now_filetime();
        self.system
            .read_capture_heartbeats(target)
            .fresh(now_ft)
            .any(|heartbeat| heartbeat.chain_runs())
    }

    /// Whether the control loop should wake on the 33 ms APO beat for the capture blob: the
    /// capture APO is engaged or wants to be, or a calibration hold waits for its ack.
    pub(crate) fn capture_wants_fast_sync(&self) -> bool {
        (matches!(
            self.capture_path.as_ref().map(|decision| decision.path),
            Some(MicApoPath::Apo)
        ) || self.capture_session.engaged
            || self.capture_hold.is_some())
            && self.lanes.input.enabled
            && self.lanes.input.want_default
            && self.asleep_since.is_none()
            && self.original.is_none()
            && self.console
    }

    /// The input lane's newest voice parameters (the shared triple buffer), drained while the
    /// input lane has no stream in the capture APO path.
    fn drain_capture_params(&mut self) -> InputDspParams {
        let snapshot = self
            .lanes
            .input
            .dsp
            .as_mut()
            .and_then(|dsp| dsp.read_input_snapshot());
        match snapshot {
            Some(mut params) => {
                params.sanitise();
                params
            }
            None => {
                let mut params = self.capture_session.last_params;
                params.sanitise();
                params
            }
        }
    }

    /// Every microphone endpoint a disengaged capture blob goes to: the active one, `also`,
    /// every registered and listed one; sorted and deduplicated.
    fn capture_disengage_endpoints(&self, also: Option<&str>) -> Vec<String> {
        let mut ids: Vec<String> = Vec::new();
        if let Some(active) = self.capture_session.active_endpoint.as_ref() {
            ids.push(active.clone());
        }
        if let Some(extra) = also {
            ids.push(extra.to_owned());
        }
        ids.extend(self.capture_probe.registered.iter().cloned());
        ids.extend(self.capture_probe.listed.iter().cloned());
        ids.sort();
        ids.dedup();
        ids
    }

    fn note_capture_write_error(&mut self, error: &str) -> bool {
        if self.capture_session.last_write_error.as_deref() == Some(error) {
            return false;
        }
        self.capture_session.last_write_error = Some(error.to_owned());
        self.capture_write_warn_count = self.capture_write_warn_count.saturating_add(1);
        true
    }

    /// Clear the heartbeat view, read timestamp and watchdog (engage/disengage/target change).
    fn reset_capture_heartbeat(&mut self) {
        self.capture_heartbeats = CaptureHeartbeats::default();
        self.capture_last_heartbeat = None;
        self.capture_hb_view = CaptureHeartbeatView::default();
        self.capture_last_hb_read = None;
        self.capture_watchdog.reset();
        self.capture_retry_at = None;
        self.capture_session.last_write_error = None;
    }

    /// Close the temporary capture-only calibration stream if one runs (never touches a lane
    /// stream). Idempotent.
    fn stop_capture_measurement(&mut self, why: &str) {
        let active = self
            .lanes
            .input
            .stream
            .as_ref()
            .is_some_and(|stream| stream.plan().capture_only);
        if active {
            log::info!("capture APO: closing the calibration measurement microphone ({why})");
            self.stop_lane(crossfx_core::DeviceDirection::Input, super::Stop::Keep);
        }
    }

    /// Whether the temporary capture-only calibration stream should run now: capture APO path
    /// effective, the calibration wizard asked for its measurement stream
    /// (`CaptureMeasurement`, deliberately not `KeepInputAwake`: that one is for the live meters,
    /// `super::capture_meters`, and hears the processed microphone), a registered target exists,
    /// and the effect is out of the way: a RAW stream passes it by unless the microphone's mode
    /// list names RAW, where the disengaged blob must have been written first; a microphone that
    /// is not RAW-capable needs the hold to have disengaged the blob (the wizard's own shared
    /// capture stream then creates the new lock the hold waits for).
    fn capture_measurement_wanted(&self) -> Option<String> {
        if !self.capture_measurement
            || self.capture_suspended
            || self.asleep_since.is_some()
            || !self.console
            || self.original.is_some()
            || !self.lanes.input.enabled
            || !self.lanes.input.want_default
        {
            return None;
        }
        if !matches!(
            self.capture_path.as_ref().map(|decision| decision.path),
            Some(MicApoPath::Apo)
        ) {
            return None;
        }
        let target = self.capture_target()?;
        let engaged = self.capture_session.engaged;
        let ready = if self.capture_probe.raw_supported != Some(true) {
            self.capture_hold.is_some() && !engaged
        } else if self.capture_probe.raw_processed {
            !engaged && !self.capture_disengage_pending(&target)
        } else {
            true
        };
        ready.then_some(target)
    }

    /// Start the capture-only measurement stream for `target` (no render/cable stream, no
    /// device write): forced RAW when the microphone supports it, else forced non-RAW processed
    /// while the capture blob is disengaged. Feeds the input DSP and its meters for the wizard.
    fn start_capture_measurement(&mut self, target: &str, now: Instant) -> Result<(), String> {
        let raw = self.capture_probe.raw_supported == Some(true);
        let Some(mut dsp) = self.lanes.input.dsp.take() else {
            return Err("the input lane's DSP is not available".to_owned());
        };
        if let Some(input) = dsp.as_input_mut()
            && self.input_spec_pending
        {
            input.set_spec(self.input_spec);
            self.input_spec_pending = false;
        }
        dsp.reset();
        self.generation += 1;
        let plan = super::stream::StreamPlan {
            direction: crossfx_core::DeviceDirection::Input,
            capture: target.to_owned(),
            render: String::new(),
            generation: self.generation,
            echo: None,
            pc_mix: None,
            capture_only: true,
            raw_override: Some(raw),
        };
        let started = self.system.start_stream(plan, dsp, false, 1.0);
        match started {
            Ok(stream) => {
                let opened = stream.opened();
                if opened.raw != Some(raw) {
                    let ended = stream.stop(Duration::ZERO);
                    self.take_back(crossfx_core::DeviceDirection::Input, ended);
                    return Err(format!(
                        "the microphone opened {} instead of the requested {} capture",
                        if raw { "processed" } else { "RAW" },
                        if raw { "RAW" } else { "processed" }
                    ));
                }
                let generation = self.generation;
                let lane = &mut self.lanes.input;
                lane.stream = Some(stream);
                lane.generation = generation;
                lane.last_cycles = 0;
                lane.last_format = Some((opened.format.rate, opened.format.channels));
                lane.built_at = Some(now);
                log::info!(
                    "capture APO: calibration measurement microphone opened on {target} ({})",
                    if raw {
                        "RAW"
                    } else {
                        "Windows-processed, blob disengaged"
                    }
                );
                Ok(())
            }
            Err((ended, error)) => {
                self.take_back(crossfx_core::DeviceDirection::Input, *ended);
                Err(error.to_string())
            }
        }
    }

    /// Keep the capture-only calibration measurement stream matched to the wizard's awake/hold
    /// state, target and path; failures are honest (the wizard fails by timeout/NotStarted).
    fn sync_capture_measurement(&mut self, now: Instant) {
        let active_plan = self.lanes.input.stream.as_ref().and_then(|stream| {
            stream
                .plan()
                .capture_only
                .then(|| stream.plan().capture.clone())
        });
        if !self.capture_measurement {
            self.capture_measurement_failed = false;
        }
        if self.capture_hold.is_some()
            && (self.capture_target().is_none() || self.capture_measurement_failed)
        {
            // The mic went or the measurement cannot open while the wizard waits: tell it now
            // instead of letting the acknowledgement bound expire as a false negative.
            self.abort_capture_measurement_and_hold(now, "the calibration measurement cannot run");
            return;
        }
        let wanted = self.capture_measurement_wanted();
        if let Some(active_target) = active_plan
            && wanted.as_deref() != Some(active_target.as_str())
        {
            self.stop_capture_measurement("the calibration hold or microphone changed");
        }
        if let Some(target) = wanted {
            let active = self
                .lanes
                .input
                .stream
                .as_ref()
                .is_some_and(|stream| stream.plan().capture_only);
            if !active
                && !self.capture_measurement_failed
                && !(self.capture_probe.raw_processed
                    && self.capture_probe.raw_supported == Some(true)
                    && self.capture_effect_still_runs(&target, now))
                && let Err(error) = self.start_capture_measurement(&target, now)
            {
                self.capture_measurement_failed = true;
                log::warn!(
                    "capture APO: the calibration measurement microphone could not be opened on {target}: {error}"
                );
            }
        }
    }

    /// The calibration-only measurement stream ended on its own: mark the failure and answer
    /// any active hold at once (`CouldNotConfirm`) so the wizard does not wait out its bound.
    pub(crate) fn on_capture_measurement_ended(&mut self) {
        self.capture_measurement_failed = true;
        let target = self.capture_probe.selected_id.clone();
        let last_ack = self.capture_last_heartbeat;
        let token = self
            .capture_hold
            .as_ref()
            .filter(|hold| hold.outcome.is_none())
            .map(|hold| hold.token);
        if let Some(token) = token {
            log::info!(
                "capture APO: calibration hold {token} on {} -> CouldNotConfirm (the measurement stream ended; last ack: {:?})",
                target.as_deref().unwrap_or("-"),
                last_ack.map(|heartbeat| (
                    heartbeat.pid,
                    heartbeat.lock_serial,
                    heartbeat.state,
                    heartbeat.applied_generation,
                    heartbeat.mode
                ))
            );
            if let Some(hold) = self.capture_hold.as_mut() {
                hold.outcome = Some(CaptureApoHoldOutcome::CouldNotConfirm);
            }
            self.notify(AudioToUi::CaptureApoHold {
                token,
                outcome: CaptureApoHoldOutcome::CouldNotConfirm,
            });
        }
    }

    /// Abort the calibration hold (if any) because a condition changed (power/sleep/leave/mic
    /// switch/cable/shutdown): stop the measurement stream, clear the hold and notify `Released`
    /// so the wizard fails promptly instead of waiting for its timeout; the next `sync_capture`
    /// re-engages or disengages the blob exactly once per the new state.
    pub(crate) fn abort_capture_measurement_and_hold(&mut self, now: Instant, why: &str) {
        self.stop_capture_measurement(why);
        self.capture_measurement_failed = true;
        if let Some(hold) = self.capture_hold.take() {
            log::info!(
                "capture APO: calibration hold {} released early ({why})",
                hold.token
            );
            self.notify(AudioToUi::CaptureApoHold {
                token: hold.token,
                outcome: CaptureApoHoldOutcome::Released,
            });
        }
        self.publish_capture_status(now, true);
    }

    /// Write a disengaged capture blob to `endpoints` with the next generation, stamping the
    /// session as disengaged. A failed write is kept in `capture_disengage_retry` and retried
    /// until it succeeds, so a failed disengage never silently leaves a stale engaged blob.
    /// Returns the generation written.
    fn write_disengage_capture(
        &mut self,
        endpoints: &[String],
        params: &InputDspParams,
        now: Instant,
    ) -> u32 {
        // Whatever has the effect let go of this microphone, the live meters' own stream goes too.
        self.leave_capture_meters("the effect is disengaged");
        let now_ft = self.system.now_filetime();
        let blob = self
            .capture_session
            .next_blob(false, *params, self.echo_cancel, false, now_ft);
        let bytes = crossfx_core::apo::encode_capture_blob(&blob);
        for id in endpoints {
            match self.system.write_capture_blob(id, &bytes) {
                Ok(()) => {
                    self.capture_disengage_retry.retain(|pending| pending != id);
                }
                Err(error) => {
                    log::warn!("capture APO: could not write the disengaged blob to {id}: {error}");
                    if !self
                        .capture_disengage_retry
                        .iter()
                        .any(|pending| pending == id)
                    {
                        self.capture_disengage_retry.push(id.clone());
                    }
                }
            }
        }
        if self.capture_disengage_retry.is_empty() {
            self.capture_disengage_retry_at = None;
        } else {
            self.capture_disengage_retry_at = Some(now + Duration::from_millis(200));
        }
        let generation = blob.generation;
        self.capture_session.record_write(None, blob, now);
        self.reset_capture_heartbeat();
        generation
    }

    /// Retry any disengaged blob writes that failed earlier, at the 200 ms retry cadence.
    fn retry_disengage_capture_writes(&mut self, now: Instant) {
        if self.capture_disengage_retry.is_empty()
            || self.capture_disengage_retry_at.is_some_and(|at| now < at)
        {
            return;
        }
        let Some(blob) = self.capture_session.last_blob.filter(|blob| !blob.engaged) else {
            return;
        };
        let bytes = crossfx_core::apo::encode_capture_blob(&blob);
        let endpoints: Vec<String> = self.capture_disengage_retry.clone();
        for id in endpoints {
            match self.system.write_capture_blob(&id, &bytes) {
                Ok(()) => {
                    self.capture_disengage_retry
                        .retain(|pending| pending != &id);
                    // The effect hears of it only now ([`LET_GO_WITHIN`]).
                    self.capture_session.last_push = Some(now);
                }
                Err(error) => {
                    log::debug!(
                        "capture APO: retrying the disengaged blob on {id} failed: {error}"
                    );
                }
            }
        }
        self.capture_disengage_retry_at = if self.capture_disengage_retry.is_empty() {
            None
        } else {
            Some(now + Duration::from_millis(200))
        };
    }

    /// Disengage the capture APO at once (power off, detach, sleep, shutdown, the original
    /// FxSound, console loss, leaving APO, the remove helper): one disengaged blob to every
    /// active, registered and listed microphone.
    pub(crate) fn disengage_capture(&mut self, now: Instant, why: &str) -> Option<u32> {
        self.last_now = now;
        self.leave_capture_meters(why);
        if !self.capture_session.engaged
            && self.capture_session.active_endpoint.is_none()
            && self.capture_disengage_retry.is_empty()
        {
            return None;
        }
        let params = self.drain_capture_params();
        let endpoints = self.capture_disengage_endpoints(None);
        let generation = self.write_disengage_capture(&endpoints, &params, now);
        log::info!(
            "capture APO: disengaged on {} microphone(s) ({why})",
            endpoints.len()
        );
        self.publish_capture_status(now, true);
        Some(generation)
    }

    /// `DisengageApo`: leave the capture APO for its removal and stay disengaged until
    /// [`Engine::refresh_apo`].
    pub(crate) fn suspend_capture_apo(&mut self, now: Instant) {
        self.capture_suspended = true;
        self.abort_capture_measurement_and_hold(now, "the APO is being removed");
        self.disengage_capture(now, "the APO is being removed");
        self.publish_capture_status(now, true);
    }

    /// `RefreshApo`: clear the capture load verdict, release any hold, read the capture facts
    /// again and resolve the path.
    pub(crate) fn refresh_capture_apo(&mut self, now: Instant) {
        self.capture_suspended = false;
        self.capture_load_failed.clear();
        self.capture_broken_removal_attempted = false;
        self.capture_load_evidence = false;
        self.capture_restart_verified = false;
        self.capture_watchdog.reset();
        self.capture_retry_at = None;
        self.forget_old_capture_effect();
        self.stop_capture_measurement("the APO facts were refreshed");
        if let Some(hold) = self.capture_hold.take() {
            self.notify(AudioToUi::CaptureApoHold {
                token: hold.token,
                outcome: CaptureApoHoldOutcome::Released,
            });
        }
        self.reprobe_capture_facts(now);
        self.publish_capture_status(now, true);
    }

    /// Start the calibration wizard's hold: read the current lock counter, write a disengaged
    /// blob (bumping the generation), keep the session disengaged and wait for the ack.
    pub(crate) fn start_capture_hold(&mut self, token: u64, now: Instant) {
        self.last_now = now;
        if let Some(active) = self.capture_hold.as_ref() {
            if active.token == token {
                // A repeated hold for the active token is idempotent.
                return;
            }
            // Never overwrite an active hold's baseline, generation or waiting wizard with a
            // different request: the active hold stays until its own token releases it.
            log::warn!(
                "capture APO: ignoring calibration hold {token} while hold {} is still active",
                active.token
            );
            return;
        }
        // A new hold is a new wizard run (Retry/start): clear a previous measurement-open
        // failure so it can try again instead of failing immediately as CouldNotConfirm.
        self.capture_measurement_failed = false;
        // Closed before the locks are counted: the graph it kept running is not the wizard's.
        self.leave_capture_meters("the calibration needs the microphone");
        let now_ft = self.system.now_filetime();
        let target = self.capture_probe.selected_id.clone();
        let baseline = target
            .as_deref()
            .map(|id| self.system.read_capture_heartbeats(id))
            .unwrap_or_default()
            .fresh(now_ft)
            .map(|heartbeat| (heartbeat.pid, heartbeat.lock_serial))
            .collect::<Vec<_>>();
        let mut endpoints = self.capture_disengage_endpoints(target.as_deref());
        if let Some(target) = &target
            && !endpoints.iter().any(|id| id == target)
        {
            endpoints.push(target.clone());
            endpoints.sort();
        }
        let params = self.drain_capture_params();
        // Same write + retry-on-failure path as every other disengage: a failed hold blob stays
        // in `capture_disengage_retry` and is retried every 200 ms, never silently left engaged.
        let generation = self.write_disengage_capture(&endpoints, &params, now);
        log::info!(
            "capture APO: calibration hold {token} disengaged (generation {generation}, baseline locks {baseline:?})"
        );
        self.capture_hold = Some(CaptureHold {
            token,
            since: now,
            baseline_locks: baseline,
            disengage_generation: Some(generation),
            outcome: None,
        });
        self.notify(AudioToUi::CaptureApoHold {
            token,
            outcome: CaptureApoHoldOutcome::Pending,
        });
        self.publish_capture_status(now, true);
    }

    /// The calibration wizard asked for the capture-only measurement stream (`on = true`) or
    /// stopped measuring (`on = false`). Kept apart from [`UiToAudio::KeepInputAwake`], which is
    /// for the live meters of the processed microphone (`super::capture_meters`): those give way
    /// to it. A fresh request clears a previous open failure so Retry/start can run again.
    pub(crate) fn set_capture_measurement(&mut self, on: bool, now: Instant) {
        self.last_now = now;
        if on {
            self.capture_measurement_failed = false;
            self.leave_capture_meters("the calibration measures the microphone");
        }
        self.capture_measurement = on;
        log::info!(
            "capture APO: calibration measurement stream {}",
            if on { "requested" } else { "released" }
        );
    }

    /// Release the calibration wizard's hold: answer `Released` and let `sync_capture` engage
    /// the blob again exactly once. A release with another token than the active hold is
    /// ignored; with no active hold it answers `Released` without writing anything.
    pub(crate) fn release_capture_hold(&mut self, token: u64, now: Instant) {
        self.last_now = now;
        match &self.capture_hold {
            Some(hold) if hold.token != token => return,
            Some(_) => {}
            None => {
                self.notify(AudioToUi::CaptureApoHold {
                    token,
                    outcome: CaptureApoHoldOutcome::Released,
                });
                self.sync_capture(now);
                return;
            }
        }
        self.capture_hold = None;
        self.notify(AudioToUi::CaptureApoHold {
            token,
            outcome: CaptureApoHoldOutcome::Released,
        });
        self.sync_capture(now);
    }

    /// Poll the capture heartbeat on `target` (throttled to the render heartbeat cadence) and
    /// refresh the derived view. A fresh `Processing` heartbeat clears the load verdict and
    /// re-reads the facts.
    fn poll_capture_heartbeat(&mut self, target: &str, now: Instant) {
        let due = self
            .capture_last_hb_read
            .is_none_or(|at| now.saturating_duration_since(at) >= super::apo::APO_HEARTBEAT_POLL);
        if due {
            self.capture_heartbeats = self.system.read_capture_heartbeats(target);
            self.capture_last_hb_read = Some(now);
        }
        let now_ft = self.system.now_filetime();
        self.capture_last_heartbeat = self.capture_heartbeats.leading(now_ft);
        self.capture_hb_view = match self.capture_last_heartbeat.as_ref() {
            Some(heartbeat) => capture_apo::heartbeat_view(heartbeat, now_ft, MIC_APO),
            None => CaptureHeartbeatView::default(),
        };
        if self.capture_hb_view.fresh {
            // Any fresh heartbeat while the registration/target is armed proves the capture
            // effect loaded (even pass_through/disengaged: an engage takes effect on the next
            // lock), so the watchdog gives no negative verdict.
            self.capture_load_evidence = true;
            if self.capture_probe.restart_pending
                && let Some(heartbeat) = self.capture_last_heartbeat
                && capture_apo::heartbeat_mode_matches(&heartbeat, MIC_APO)
            {
                self.capture_restart_verified = true;
                self.capture_probe.restart_pending = false;
                self.reprobe_capture_facts(now);
            }
        }
        if self.capture_hb_view.processing && self.capture_load_failed.remove(target) {
            self.capture_broken_removal_attempted = false;
            self.reprobe_capture_facts(now);
        }
    }

    /// Advance the calibration hold: poll the heartbeat, confirm on a fresh non-processing ack
    /// with the disengage generation applied and a lock counter newer than the baseline, or
    /// decide the outcome at [`CAPTURE_DISENGAGE_BOUND`].
    fn tick_capture_hold(&mut self, now: Instant) {
        let Some(hold) = self.capture_hold.as_ref() else {
            return;
        };
        if hold.outcome.is_some() {
            return;
        }
        let token = hold.token;
        let target = self.capture_probe.selected_id.clone();
        if let Some(target) = target.as_deref() {
            self.poll_capture_heartbeat(target, now);
        }
        let now_ft = self.system.now_filetime();
        let Some(hold) = self.capture_hold.as_ref() else {
            return;
        };
        let generation = hold.disengage_generation.unwrap_or(0);
        let baseline = hold.baseline_locks.clone();
        let last_ack = self.capture_last_heartbeat;
        // The measurement hears the microphone through one of the two objects: which one, the
        // engine cannot tell, so neither may still process.
        let fresh: Vec<ApoCaptureHeartbeat> = self.capture_heartbeats.fresh(now_ft).collect();
        let is_new_lock = |heartbeat: &ApoCaptureHeartbeat| {
            !baseline.contains(&(heartbeat.pid, heartbeat.lock_serial))
        };
        let mut outcome = None;
        if !fresh.iter().any(ApoCaptureHeartbeat::chain_runs)
            && fresh.iter().any(|heartbeat| {
                is_new_lock(heartbeat)
                    && capture_apo::heartbeat_acknowledges_disengage(heartbeat, now_ft, generation)
            })
        {
            outcome = Some(CaptureApoHoldOutcome::Confirmed);
        }
        if outcome.is_none() && now.saturating_duration_since(hold.since) >= CAPTURE_DISENGAGE_BOUND
        {
            let in_use = fresh
                .iter()
                .any(|heartbeat| heartbeat.chain_runs() && !is_new_lock(heartbeat));
            outcome = Some(if in_use {
                CaptureApoHoldOutcome::MicrophoneInUse
            } else {
                CaptureApoHoldOutcome::CouldNotConfirm
            });
        }
        if let Some(outcome) = outcome {
            if let Some(hold) = self.capture_hold.as_mut() {
                hold.outcome = Some(outcome);
            }
            log::info!(
                "capture APO: calibration hold {token} on {} -> {outcome:?} (baseline locks {baseline:?}, \
                 last ack: {:?}, generation {generation})",
                target.as_deref().unwrap_or("-"),
                last_ack.map(|heartbeat| (
                    heartbeat.pid,
                    heartbeat.lock_serial,
                    heartbeat.state,
                    heartbeat.applied_generation,
                    heartbeat.mode
                ))
            );
            self.notify(AudioToUi::CaptureApoHold { token, outcome });
            self.publish_capture_status(now, true);
        }
    }

    /// The capture load watchdog (design rev 4 6.4): only a microphone that does not support
    /// RAW (`raw_supported == Some(false)`) with an active shared capture stream and no fresh
    /// Processing heartbeat for [`CAPTURE_LOAD_TIMEOUT`] reaches the negative verdict. Terminal
    /// states (`unsupported_format`, `out_of_memory`, `reference_format`) prove the effect loaded
    /// and are not negative evidence.
    fn tend_capture_watchdog(&mut self, target: &str, now: Instant) {
        if self.capture_load_failed()
            || self.capture_hold.is_some()
            || !self.console
            || self.capture_probe.smart_app_control
            || self.capture_probe.restart_pending
        {
            // Path U is console-only, a pending add is never removed by the watchdog, and SAC is
            // handled as a broken registration (not as a load watchdog verdict).
            return;
        }
        let view = self.capture_hb_view;
        let raw_supported = self.capture_probe.raw_supported;
        let engaged = self.capture_session.engaged;
        let loaded_evidence = self.capture_load_evidence;
        let system = std::cell::RefCell::new(&mut self.system);
        let fired = self.capture_watchdog.step(
            now,
            view,
            raw_supported,
            engaged,
            loaded_evidence,
            || {
                let sessions = system.borrow_mut().sessions(target);
                Some(sessions.iter().any(|(_, active)| *active))
            },
            || system.borrow_mut().probe_capture_shared(target),
        );
        if fired {
            self.capture_negative_load_verdict(target, now);
        }
    }

    fn capture_negative_load_verdict(&mut self, target: &str, now: Instant) {
        self.last_now = now;
        log::warn!(
            "capture APO: no fresh Processing heartbeat while {target} is captured for \
             {CAPTURE_LOAD_TIMEOUT:?}: marking the capture APO not loaded and removing \
             {CLSID_CAPTURE_APO} from it (path U)"
        );
        self.capture_load_failed.insert(target.to_owned());
        self.capture_broken_removal_attempted = true;
        // The other microphones' effects have not failed.
        self.run_capture_path_u(
            &[target.to_owned()],
            "capture without a Processing heartbeat",
        );
        self.reprobe_capture_facts(now);
        self.publish_capture_status(now, true);
    }

    /// The capture blob writer, heartbeat poll, calibration hold and watchdog (plan 3.1/3.22).
    pub(crate) fn sync_capture(&mut self, now: Instant) {
        self.last_now = now;
        // Retry a failed disengaged-blob write even outside the capture APO path (power off,
        // exit, path changed): a stale engaged blob must not survive a transient CAPX failure.
        self.retry_disengage_capture_writes(now);
        self.tick_capture_hold(now);
        self.sync_capture_measurement(now);
        let mut params = self.drain_capture_params();
        let active = self
            .capture_path
            .as_ref()
            .is_some_and(|decision| matches!(decision.path, MicApoPath::Apo));
        let target = if active && self.lanes.input.enabled {
            self.capture_target()
        } else {
            None
        };
        let hold_active = self.capture_hold.is_some();
        let meters = self.capture_meters_wanted();
        let desired =
            self.should_engage_capture() && params.power && target.is_some() && !hold_active;
        let mut disengaged_now: Vec<String> = Vec::new();

        if self.capture_session.engaged
            && (!desired || target.as_deref() != self.capture_session.active_endpoint.as_deref())
        {
            let mut ids = self.capture_disengage_endpoints(None);
            if desired && let Some(new_target) = target.as_deref() {
                ids.retain(|id| id != new_target);
            }
            params = self.drain_capture_params();
            let old = self.capture_session.active_endpoint.clone();
            self.write_disengage_capture(&ids, &params, now);
            disengaged_now.extend(ids);
            log::info!(
                "capture APO: disengaged{}",
                old.map_or_else(String::new, |id| format!(
                    " from {}",
                    self.friendly_name(&id)
                ))
            );
            self.publish_capture_status(now, true);
        }

        if desired && let Some(target) = target {
            let ready = self.capture_retry_at.is_none_or(|at| now >= at);
            if !self.capture_session.engaged && ready {
                let now_ft = self.system.now_filetime();
                let mut others = self.capture_disengage_endpoints(None);
                others.retain(|id| id != &target && !disengaged_now.contains(id));
                if !others.is_empty() {
                    let off = self.capture_session.next_blob(
                        false,
                        params,
                        self.echo_cancel,
                        false,
                        now_ft,
                    );
                    let bytes = crossfx_core::apo::encode_capture_blob(&off);
                    for id in &others {
                        if let Err(error) = self.system.write_capture_blob(id, &bytes) {
                            log::debug!("capture APO: disengaged blob to {id} failed: {error}");
                        }
                    }
                    self.capture_session.generation = off.generation;
                }
                let blob =
                    self.capture_session
                        .next_blob(true, params, self.echo_cancel, meters, now_ft);
                let bytes = crossfx_core::apo::encode_capture_blob(&blob);
                match self.system.write_capture_blob(&target, &bytes) {
                    Ok(()) => {
                        self.capture_session
                            .record_write(Some(target.clone()), blob, now);
                        self.capture_session.last_write_error = None;
                        self.capture_retry_at = None;
                        self.reset_capture_heartbeat();
                        log::info!("capture APO: engaged on {}", self.friendly_name(&target));
                        self.effects.devices_changed(now);
                        self.publish_capture_status(now, true);
                    }
                    Err(error) => {
                        if self.note_capture_write_error(&error) {
                            log::warn!(
                                "capture APO: writing the engaged blob to {target} failed: {error}"
                            );
                        }
                        self.capture_retry_at = Some(now + Duration::from_millis(200));
                    }
                }
            } else if self.capture_session.engaged
                && self.capture_session.active_endpoint.as_deref() == Some(target.as_str())
            {
                self.poll_capture_heartbeat(&target, now);
                self.tend_capture_watchdog(&target, now);
                if self.capture_session.engaged
                    && self.capture_session.active_endpoint.as_deref() == Some(target.as_str())
                    && self.capture_retry_at.is_none_or(|at| now >= at)
                    && self.capture_session.write_due(
                        &target,
                        true,
                        &params,
                        self.echo_cancel,
                        meters,
                        now,
                    )
                {
                    let now_ft = self.system.now_filetime();
                    let blob = self.capture_session.next_blob(
                        true,
                        params,
                        self.echo_cancel,
                        meters,
                        now_ft,
                    );
                    let bytes = crossfx_core::apo::encode_capture_blob(&blob);
                    match self.system.write_capture_blob(&target, &bytes) {
                        Ok(()) => {
                            self.capture_session
                                .record_write(Some(target.clone()), blob, now);
                            self.capture_session.last_write_error = None;
                            self.capture_retry_at = None;
                        }
                        Err(error) => {
                            if self.note_capture_write_error(&error) {
                                log::warn!(
                                    "capture APO: writing the blob to {target} failed: {error}"
                                );
                            }
                            self.capture_retry_at = Some(now + Duration::from_millis(200));
                        }
                    }
                }
            }
        }
        if !self.capture_session.engaged
            && self.capture_hold.is_none()
            && self.capture_last_heartbeat.is_none()
        {
            self.capture_hb_view = CaptureHeartbeatView::default();
        }
        self.tend_capture_meters(now);
        self.publish_capture_status(now, false);
    }

    /// The microphone (capture APO) status snapshot for `--status --json`, `--watch`, the
    /// selector and the Settings > Microphone pane.
    pub(crate) fn capture_status_snapshot(&self) -> ApoMicrophoneSnapshot {
        let fallback = capture_apo::decide_path(resolve_input(
            &self.audio_input_mode,
            &InputFacts {
                mic_apo: MIC_APO,
                selected: self
                    .capture_probe
                    .selected
                    .unwrap_or(SelectedMicrophone::None),
                ..InputFacts::default()
            },
        ));
        let decision = self.capture_path.as_ref().unwrap_or(&fallback);
        let selected_id = self.capture_probe.selected_id.as_deref();
        let reference_name = self.capture_last_heartbeat.and_then(|heartbeat| {
            let id = heartbeat.reference_id_text();
            if id.is_empty() {
                None
            } else {
                Some(
                    self.endpoints
                        .iter()
                        .find(|endpoint| endpoint.id == id)
                        .map_or_else(|| id.clone(), |endpoint| endpoint.friendly_name.clone()),
                )
            }
        });
        let mut snapshot = capture_apo::status_snapshot(
            decision,
            selected_id,
            self.capture_probe.selected_name.as_deref(),
            self.capture_probe.raw_supported,
            self.capture_session.engaged,
            self.capture_last_heartbeat.as_ref(),
            self.capture_hb_view,
            self.capture_load_failed(),
            reference_name.as_deref(),
            MIC_APO,
        );
        if matches!(
            decision.path,
            MicApoPath::None {
                reason: "not_set_up"
            }
        ) && let Some(id) = selected_id
            && self.capture_probe.listed.iter().any(|listed| listed == id)
        {
            snapshot.state = "not_registered".to_owned();
        }
        snapshot.raw_processed =
            matches!(decision.path, MicApoPath::Apo) && self.capture_probe.raw_processed;
        snapshot
            .microphones
            .clone_from(&self.capture_probe.microphones);
        snapshot.meters = self.capture_meters.state;
        snapshot.alignment = self.capture_meters.live().map(|meters| meters.alignment);
        snapshot
    }

    fn capture_heartbeat_meaningful_eq(
        a: Option<&ApoCaptureHeartbeat>,
        b: Option<&ApoCaptureHeartbeat>,
    ) -> bool {
        match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.pid == b.pid
                    && a.lock_serial == b.lock_serial
                    && a.mode == b.mode
                    && a.state == b.state
                    && a.sample_rate == b.sample_rate
                    && a.channels == b.channels
                    && a.echo_cancel == b.echo_cancel
                    && a.cap_held == b.cap_held
                    && a.echo_verdict == b.echo_verdict
                    && a.reference_len == b.reference_len
                    && a.reference_id == b.reference_id
                    && a.ref_rate == b.ref_rate
                    && a.ref_channels == b.ref_channels
                    && (a.budget_left_frames != 0) == (b.budget_left_frames != 0)
            }
            _ => false,
        }
    }

    fn capture_status_meaningful_eq(a: &ApoMicrophoneSnapshot, b: &ApoMicrophoneSnapshot) -> bool {
        a.path == b.path
            && a.endpoint == b.endpoint
            && a.state == b.state
            && a.reference == b.reference
            && a.echo == b.echo
            && a.cap_held == b.cap_held
            && a.raw_supported == b.raw_supported
            && a.raw_processed == b.raw_processed
            && a.fresh == b.fresh
            && a.engaged == b.engaged
            && a.processing == b.processing
            && a.load_failed == b.load_failed
            && a.reason == b.reason
            && a.pc_sound_in_mic_blocked == b.pc_sound_in_mic_blocked
            && a.meters == b.meters
            && a.microphones == b.microphones
            && Self::capture_heartbeat_meaningful_eq(a.heartbeat.as_ref(), b.heartbeat.as_ref())
    }

    /// Tell the GUI the microphone status when it changed: meaningful changes (path, state,
    /// echo verdict, cap, reference, freshness, identity/format) at once; frames, packets,
    /// renewal generation and `written_at` moves coalesced to at most once a second; `force`
    /// bypasses the time gate (still only when the snapshot changed).
    pub(crate) fn publish_capture_status(&mut self, now: Instant, force: bool) {
        let snapshot: Option<ApoMicrophoneSnapshot> = if capture_apo::capture_shipped() {
            Some(self.capture_status_snapshot())
        } else {
            None
        };
        let Some(told) = self.capture_status_told.as_ref() else {
            self.capture_status_at = Some(now);
            self.capture_status_told = Some(snapshot.clone());
            self.notify(AudioToUi::ApoMicrophone(snapshot));
            return;
        };
        if *told == snapshot {
            return;
        }
        let meaningful = match (told.as_ref(), snapshot.as_ref()) {
            (Some(a), Some(b)) => !Self::capture_status_meaningful_eq(a, b),
            (None, None) => false,
            _ => true,
        };
        let due = force
            || meaningful
            || self
                .capture_status_at
                .is_none_or(|at| now.saturating_duration_since(at) >= Duration::from_secs(1));
        if due {
            self.capture_status_at = Some(now);
            self.capture_status_told = Some(snapshot.clone());
            self.notify(AudioToUi::ApoMicrophone(snapshot));
        }
    }

    /// The input lane's rules in APO mode when the resolved microphone path is not the cable:
    /// no virtual lane, no stream and no error; the lane's target is the selected microphone
    /// (for the UI's attachment and the microphone status).
    pub(crate) fn apply_apo_input_rules(&mut self, now: Instant) {
        self.last_now = now;
        let measurement = self
            .lanes
            .input
            .stream
            .as_ref()
            .is_some_and(|stream| stream.plan().capture_only);
        if measurement {
            // The calibration wizard's capture-only stream is not a lane: its lifecycle belongs
            // to `sync_capture_measurement`, and the lane rules must not stop it under the
            // wizard's hold.
            let selected = self.capture_probe.selected_id.clone();
            self.lanes.input.target = selected;
            self.publish_attachment(crossfx_core::DeviceDirection::Input);
            return;
        }
        self.stop_lane(crossfx_core::DeviceDirection::Input, super::Stop::HandBack);
        let selected = self.capture_probe.selected_id.clone();
        let asleep = self.asleep_since.is_some();
        {
            let lane = &mut self.lanes.input;
            lane.held = false;
            lane.dormant = false;
            lane.waiting = false;
            lane.exclusive = None;
            lane.wake = None;
            lane.wake_mute_until = None;
            if !asleep {
                // As in `apply_apo_output_rules`: the cable that follows must not start silent.
                lane.system_mute = false;
            }
            lane.missing.clear();
            lane.last_error = None;
            lane.attempts = 0;
            if lane.virtual_device.take().is_some() {
                self.list_dirty = true;
            }
            lane.target = selected;
            lane.blind = false;
        }
        self.publish_attachment(crossfx_core::DeviceDirection::Input);
    }
}
