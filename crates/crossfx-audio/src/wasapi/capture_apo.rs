//! The capture APO "CrossFX microphone" controller (design rev 4 §6.4, D31, plan W12-D): pure
//! path selection on `crossfx_core::audio_mode::resolve_mic_path`, the capture blob writer's
//! session state (renewal, disengage, generation), the heartbeat view (freshness, processing,
//! reference format, echo verdict/cap/reference), the load watchdog/path U rules and the honest
//! PC-sound-in-mic policy. The engine's control thread calls this module's functions; the
//! Windows CAPX calls live in `apo.rs` and the fakes in the tests.

use std::time::{Duration, Instant};

use crossfx_core::apo::{
    APO_CAPTURE_BLOB_MINOR, APO_CAPTURE_MODE_RAW, APO_LEASE_MS, APO_RENEW_MS, ApoAckState,
    ApoCaptureBlob, ApoCaptureHeartbeat, ApoMicrophoneSnapshot, BROWSER_RAW, CaptureMetersState,
    MIC_APO, MicApo, REF_ROLE,
};
use crossfx_core::audio_mode::{MicApoPath, SelectedMicrophone};
use crossfx_core::messages::InputDspParams;
use crossfx_core::microphone_fit::MicrophoneFit;

/// The capture APO fact probe as the engine reads it (Windows backend; fake in tests).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CaptureProbe {
    /// Eligibility of the selected microphone (`None` when no microphone is selected).
    pub selected: Option<SelectedMicrophone>,
    /// The selected microphone's endpoint id.
    pub selected_id: Option<String>,
    /// Its friendly name.
    pub selected_name: Option<String>,
    /// Whether the selected microphone supports RAW processing (`RawProcessingSupported`).
    pub raw_supported: Option<bool>,
    /// Whether CrossFX's effect is on the selected microphone and its mode list lets RAW streams
    /// through it: they are processed too then, a measurement's included, while the blob is
    /// engaged.
    pub raw_processed: bool,
    /// Capture endpoints listing the capture CLSID in composite MFX `,14`.
    pub listed: Vec<String>,
    /// Eligible capture endpoints listing the capture CLSID with their context key.
    pub registered: Vec<String>,
    /// Listed capture endpoints missing their context key.
    pub missing_context: Vec<String>,
    /// Every connected microphone and what stands in the effect's way on it.
    pub microphones: Vec<MicrophoneFit>,
    /// The capture COM class/AudioEngine/DLL registration is present and valid.
    pub com_ok: bool,
    /// Windows 11 (build >= 22000).
    pub windows_11: bool,
    /// Native ARM64 host (the capture APO is x64 only).
    pub arm64: bool,
    /// Installed setup/MSI copy (the portable zip never registers).
    pub installed: bool,
    /// Smart App Control is enforcing (state 1): no removal (path U) and no new setup.
    pub smart_app_control: bool,
    /// A capture registration is listed while its add waits for an Audiosrv restart (separate
    /// `CaptureRestartPending` keyed to `CaptureAudiosrvPid`/`CaptureBootId` in EngineState).
    pub restart_pending: bool,
    /// The console session owns the capture registration (path U runs only there).
    pub console: bool,
}

/// Result of the non-elevated shared-mode Initialize-only capture probe (§4.4): only a shared
/// start can load the capture APO; an exclusive-mode stream bypasses every APO and must never
/// count toward "listed but not loadable".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SharedCaptureProbe {
    /// A fresh shared-mode capture client initialized (never started, no sound read).
    Shared,
    /// `AUDCLNT_E_DEVICE_IN_USE`: the device is held in exclusive mode.
    Exclusive,
    /// Any other failure: no verdict (never negative).
    Unavailable,
}

/// The capture blob writer's pure session state (mirrors `ApoSession` for render).
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct CaptureApoSession {
    /// Generation of the last blob written (0 before the first write; every write bumps it).
    pub generation: u32,
    /// Whether the last blob written was engaged.
    pub engaged: bool,
    /// Endpoint the last engaged blob went to.
    pub active_endpoint: Option<String>,
    /// Parameters last written.
    pub last_params: InputDspParams,
    /// Echo cancellation flag last written.
    pub last_echo_cancel: bool,
    /// Last blob written.
    pub last_blob: Option<ApoCaptureBlob>,
    /// When the last blob was written.
    pub last_push: Option<Instant>,
    /// Last CAPX write error, logged once by the caller.
    pub last_write_error: Option<String>,
    /// Generation of the last **disengage** blob written (waited for by the calibration wizard's
    /// P6 bound and the lane/APO switch).
    pub disengage_generation: Option<u32>,
}

impl CaptureApoSession {
    /// Next engaged/disengaged blob: generation bumped, lease stamped, params sanitised. `meters`
    /// asks an engaged effect for its live meters.
    pub(crate) fn next_blob(
        &self,
        engaged: bool,
        mut params: InputDspParams,
        echo_cancel: bool,
        meters: bool,
        now_ft: u64,
    ) -> ApoCaptureBlob {
        params.sanitise();
        let next = self.generation.wrapping_add(1);
        ApoCaptureBlob {
            engaged,
            generation: if next == 0 { 1 } else { next },
            renewed_at: now_ft,
            lease_ms: APO_LEASE_MS,
            echo_cancel: engaged && echo_cancel,
            params,
            minor: APO_CAPTURE_BLOB_MINOR,
            meters: engaged && meters,
            budget_frames: 0,
        }
    }

    /// Whether another blob must be written now for `target`: a transition, the live meters asked
    /// for or no longer, a parameter or `echo_cancel` change (at most every 33 ms), or the 2 s
    /// lease renewal. A disengaged session
    /// writes nothing periodically.
    pub(crate) fn write_due(
        &self,
        target: &str,
        desired_engaged: bool,
        params: &InputDspParams,
        echo_cancel: bool,
        meters: bool,
        now: Instant,
    ) -> bool {
        if self.engaged != desired_engaged {
            return true;
        }
        if !desired_engaged {
            return false;
        }
        if self.active_endpoint.as_deref() != Some(target) {
            return true;
        }
        let Some(last) = self.last_blob else {
            return true;
        };
        if last.meters != meters {
            return true;
        }
        let mut current = *params;
        current.sanitise();
        if last.params != current || last.echo_cancel != echo_cancel {
            return self
                .last_push
                .is_none_or(|at| now.saturating_duration_since(at) >= Duration::from_millis(33));
        }
        self.last_push.is_none_or(|at| {
            now.saturating_duration_since(at) >= Duration::from_millis(APO_RENEW_MS)
        })
    }

    /// Record a blob written successfully.
    pub(crate) fn record_write(
        &mut self,
        endpoint: Option<String>,
        blob: ApoCaptureBlob,
        now: Instant,
    ) {
        self.generation = blob.generation;
        self.engaged = blob.engaged;
        self.active_endpoint = if blob.engaged { endpoint } else { None };
        if !blob.engaged {
            self.disengage_generation = Some(blob.generation);
        }
        self.last_params = blob.params;
        self.last_echo_cancel = blob.echo_cancel;
        self.last_blob = Some(blob);
        self.last_push = Some(now);
    }
}

/// The heartbeat's derived view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct CaptureHeartbeatView {
    /// Fresh at `now`: non-zero pid, written_at non-zero, not future, at most 5 s old.
    pub fresh: bool,
    /// Load evidence: fresh, processing mode, and the voice chain runs
    /// ([`ApoCaptureHeartbeat::chain_runs`]).
    pub processing: bool,
    /// Fresh terminal state (`unsupported_format`, `out_of_memory`, `reference_format`): loaded,
    /// deliberately not processing (not negative load evidence).
    pub terminal: bool,
}

/// The mode code a heartbeat reports for the build's processing mode (`0` DEFAULT, `1`
/// COMMUNICATIONS for the communications-only outcome).
#[must_use]
pub(crate) const fn processing_mode_code(mic_apo: MicApo) -> u32 {
    match mic_apo {
        MicApo::CommunicationsOnly => 1,
        MicApo::Default | MicApo::None => 0,
    }
}

/// Whether an object of the heartbeat's mode is one that processes under `mic_apo`.
#[must_use]
pub(crate) const fn heartbeat_mode_matches(
    heartbeat: &ApoCaptureHeartbeat,
    mic_apo: MicApo,
) -> bool {
    heartbeat.mode == processing_mode_code(mic_apo)
        || (matches!(mic_apo, MicApo::Default) && heartbeat.mode == APO_CAPTURE_MODE_RAW)
}

/// Derive the heartbeat view at `now_ft` for the build's `mic_apo`.
#[must_use]
pub(crate) fn heartbeat_view(
    heartbeat: &ApoCaptureHeartbeat,
    now_ft: u64,
    mic_apo: MicApo,
) -> CaptureHeartbeatView {
    let fresh = heartbeat.fresh_at(now_ft);
    let processing = heartbeat_mode_matches(heartbeat, mic_apo)
        && heartbeat.processing_at_mode(now_ft, heartbeat.mode);
    let terminal = fresh
        && !heartbeat.chain_runs()
        && matches!(
            heartbeat.state,
            ApoAckState::UnsupportedFormat
                | ApoAckState::OutOfMemory
                | ApoAckState::ReferenceFormat
        );
    CaptureHeartbeatView {
        fresh,
        processing,
        terminal,
    }
}

/// Whether a fresh heartbeat acknowledges a disengage blob of `generation`: the applied
/// generation reached it (modular wrap-safe comparison) and the state is an acceptable
/// unprocessed state — PassThrough, Disengaged (the real DLL's answer for a disengaged blob) or a
/// terminal loaded state; Processing and FxSoundEndpoint never confirm it.
#[must_use]
pub(crate) fn heartbeat_acknowledges_disengage(
    heartbeat: &ApoCaptureHeartbeat,
    now_ft: u64,
    generation: u32,
) -> bool {
    let reached = heartbeat.applied_generation.wrapping_sub(generation) < 0x8000_0000;
    heartbeat.fresh_at(now_ft)
        && reached
        && !heartbeat.chain_runs()
        && matches!(
            heartbeat.state,
            ApoAckState::PassThrough
                | ApoAckState::Disengaged
                | ApoAckState::UnsupportedFormat
                | ApoAckState::OutOfMemory
                | ApoAckState::ReferenceFormat
        )
}

/// The capture APO load watchdog (design §4.4, D31): negative path-U evidence only when **all**
/// hold — the microphone does not support RAW (`raw_supported == Some(false)`); no fresh
/// heartbeat of any state has been seen since the registration/target was armed (a fresh
/// pass_through/disengaged lock, a pre-engaged lock or a joined client's heartbeat all prove the
/// effect loaded); a **fresh graph** was observed (all sessions inactive, then active — a client
/// joining an already active session never counts) after arming; the shared-mode Initialize-only
/// probe confirms the start was shared (an exclusive-mode stream bypasses every APO and is never
/// counted; any other probe error is no verdict); and the verdict window elapsed with no fresh
/// heartbeat. Two such observed negative transitions under the same registration produce the
/// negative verdict; one only keeps waiting. RAW-capable microphones never count. Returns `true`
/// when the negative verdict is reached (path U runs once, console and non-SAC only).
#[derive(Debug, Clone, Default)]
pub(crate) struct CaptureWatchdog {
    last_check: Option<Instant>,
    /// Last observed session activity for the target graph: `None` before the first read.
    active: Option<bool>,
    /// Start of the current fresh-graph transition being watched (inactive → active observed).
    transition_since: Option<Instant>,
    /// Whether the current transition already ran its shared probe / was counted.
    transition_probed: bool,
    /// Counted negative transitions under this registration (0 or 1).
    negative_transitions: u8,
}

/// Time a capture stream may run without a fresh heartbeat before one negative transition is
/// counted.
pub(crate) const CAPTURE_LOAD_TIMEOUT: Duration = Duration::from_secs(5);
/// For how long the registration is read as broken before path U takes it off. The DLL is out of
/// place for a moment while the helper puts a new one there, and unreadable while an antivirus
/// looks at it; only another administrator prompt brings a registration back.
pub(crate) const CAPTURE_BROKEN_CONFIRM: Duration = Duration::from_secs(30);
/// Readings farther apart than this, a second being the usual, are not in a row: the computer slept
/// between them.
pub(crate) const CAPTURE_BROKEN_GAP: Duration = Duration::from_secs(5);

/// A capture registration that reads as broken, one reading after another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BrokenRegistration {
    /// What every microphone shares is broken, not only the keys of `ids`.
    pub everywhere: bool,
    pub ids: Vec<String>,
    pub since: Instant,
    /// The last reading that found it.
    pub last: Instant,
}
/// How often the active capture stream check is made.
pub(crate) const CAPTURE_WATCHDOG_POLL: Duration = Duration::from_millis(200);
/// P6-style acknowledgement bound for the calibration wizard's disengage (plan default 2 s; P6
/// was not measured).
pub(crate) const CAPTURE_DISENGAGE_BOUND: Duration = Duration::from_secs(2);

impl CaptureWatchdog {
    /// Drop the transition timer and count (engage/disengage/target change/registration change/
    /// `RefreshApo`); the next step re-reads session activity as a new baseline (no transition is
    /// assumed from an active graph already running when armed).
    pub(crate) fn reset(&mut self) {
        self.last_check = None;
        self.active = None;
        self.transition_since = None;
        self.transition_probed = false;
        self.negative_transitions = 0;
    }

    /// Advance. `sessions_check` returns the active state of the target's sessions (`Some(true)`
    /// if a session is active, `Some(false)` if all are inactive, `None` when unknown → no
    /// transition counted). `shared_probe` is called once per negative-window transition to run
    /// the shared-mode Initialize-only probe. Returns `true` once the second negative transition
    /// completes (the caller runs path U once, guards re-entry).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn step(
        &mut self,
        now: Instant,
        view: CaptureHeartbeatView,
        raw_supported: Option<bool>,
        engaged: bool,
        loaded_evidence: bool,
        mut sessions_check: impl FnMut() -> Option<bool>,
        mut shared_probe: impl FnMut() -> SharedCaptureProbe,
    ) -> bool {
        if view.processing
            || view.terminal
            || view.fresh
            || loaded_evidence
            || !engaged
            || raw_supported != Some(false)
        {
            // Any fresh heartbeat (even pass_through/disengaged), terminal locked state or
            // already-proven load evidence is load evidence: never a negative verdict.
            self.transition_since = None;
            self.transition_probed = false;
            if !engaged || raw_supported != Some(false) {
                self.active = None;
            }
            return false;
        }
        let due = self
            .last_check
            .is_none_or(|at| now.saturating_duration_since(at) >= CAPTURE_WATCHDOG_POLL);
        if due {
            let active = sessions_check();
            self.last_check = Some(now);
            match (self.active, active) {
                (Some(false), Some(true)) => {
                    // Fresh graph: all inactive then one active (rebuild), never a join.
                    self.transition_since = Some(now);
                    self.transition_probed = false;
                }
                (_, Some(false)) => {
                    // Idle: the transition (if any) ended without a count.
                    self.transition_since = None;
                    self.transition_probed = false;
                }
                (_, Some(true)) => {
                    // Active without a previous inactive observation: a join/pre-existing graph
                    // or a graph that started before arming; never counted.
                    if self.active.is_none() {
                        self.transition_since = None;
                        self.transition_probed = false;
                    }
                }
                (_, None) => {
                    // Unknown activity: no verdict; drop any unprobed transition.
                    self.transition_since = None;
                    self.transition_probed = false;
                }
            }
            self.active = active;
        }
        let Some(since) = self.transition_since else {
            return false;
        };
        if self.active != Some(true) || self.transition_probed {
            return false;
        }
        if now.saturating_duration_since(since) < CAPTURE_LOAD_TIMEOUT {
            return false;
        }
        self.transition_probed = true;
        if shared_probe() != SharedCaptureProbe::Shared {
            // Exclusive-mode start or no verdict: never counted; a later fresh graph may be.
            return false;
        }
        // The graph was a shared fresh graph with no fresh heartbeat through the whole window:
        // one counted negative transition. The second ends the pending state.
        self.negative_transitions = self.negative_transitions.saturating_add(1);
        self.negative_transitions >= 2
    }
}

/// The resolved capture path and input resolution plus the honest reason (path `None`'s reason,
/// or the blocked PC-sound-in-mic policy).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CapturePathDecision {
    pub path: MicApoPath,
    /// Reason code (`None` for `Cable`/`Apo`).
    pub reason: Option<&'static str>,
    /// `pc_sound_in_mic` is on while the path is the capture APO's honest block: the capture APO
    /// has no lane/output mixing point, so the feature requires the cable/lane path.
    pub pc_sound_unavailable: bool,
    /// The full input resolution (choice, path, entries, facts) published to the app/UI.
    pub resolution: crossfx_core::audio_mode::InputResolution,
}

impl CapturePathDecision {
    /// A decision from an input resolution (1.2.1): the capture path mirrors `resolution.path`.
    #[must_use]
    pub fn from_resolution(resolution: crossfx_core::audio_mode::InputResolution) -> Self {
        use crossfx_core::audio_mode::{InputPath, InputReason};
        let (path, reason) = match resolution.path {
            InputPath::Cable => (MicApoPath::Cable, None),
            InputPath::Apo => (MicApoPath::Apo, None),
            InputPath::None(reason) => (
                MicApoPath::None {
                    reason: reason.code(),
                },
                Some(reason.code()),
            ),
        };
        let pc_sound_unavailable = resolution.path == InputPath::None(InputReason::PcSoundInMic);
        Self {
            path,
            reason,
            pc_sound_unavailable,
            resolution,
        }
    }
}

/// Resolve the capture path on `resolution` (1.2.1): the engine has already resolved the input
/// choice via `crossfx_core::audio_mode::resolve_input`; this is the thin bridge to the status
/// snapshot and path checks.
#[must_use]
pub(crate) fn decide_path(
    resolution: crossfx_core::audio_mode::InputResolution,
) -> CapturePathDecision {
    CapturePathDecision::from_resolution(resolution)
}

/// Build the app/status snapshot (`--status --json` `apo.microphone`) from the engine's state.
#[allow(clippy::too_many_arguments)]
pub(crate) fn status_snapshot(
    decision: &CapturePathDecision,
    selected_id: Option<&str>,
    _selected_name: Option<&str>,
    raw_supported: Option<bool>,
    session_engaged: bool,
    heartbeat: Option<&ApoCaptureHeartbeat>,
    view: CaptureHeartbeatView,
    load_failed: bool,
    reference_name: Option<&str>,
    mic_apo: MicApo,
) -> ApoMicrophoneSnapshot {
    let endpoint = selected_id.map(str::to_owned);
    let (path, state) = match decision.path {
        MicApoPath::Cable => ("cable", "disengaged".to_owned()),
        MicApoPath::None { reason } => ("none", reason.to_owned()),
        MicApoPath::Apo => {
            let state = if load_failed {
                "not_loaded".to_owned()
            } else if let Some(hb) = heartbeat {
                if !heartbeat_mode_matches(hb, mic_apo) || !view.fresh {
                    "disengaged".to_owned()
                } else {
                    match hb.state {
                        ApoAckState::Processing => "engaged".to_owned(),
                        ApoAckState::UnsupportedFormat => "unsupported_format".to_owned(),
                        ApoAckState::OutOfMemory => "out_of_memory".to_owned(),
                        ApoAckState::ReferenceFormat => "reference_format".to_owned(),
                        ApoAckState::PassThrough
                        | ApoAckState::Disengaged
                        | ApoAckState::FxSoundEndpoint => "disengaged".to_owned(),
                    }
                }
            } else if session_engaged {
                "engaged".to_owned()
            } else {
                "disengaged".to_owned()
            };
            ("apo", state)
        }
    };
    let fresh_hb = if path == "apo" {
        heartbeat.filter(|hb| view.fresh && heartbeat_mode_matches(hb, mic_apo))
    } else {
        None
    };
    ApoMicrophoneSnapshot {
        path: path.to_owned(),
        endpoint,
        state,
        reference: fresh_hb
            .and_then(|_| reference_name.map(str::to_owned))
            .filter(|s| !s.is_empty()),
        echo: fresh_hb.map(|hb| hb.echo_verdict.label().to_owned()),
        cap_held: fresh_hb.map(|hb| hb.cap_held),
        reference_packets: fresh_hb.map(|hb| hb.ref_packets),
        raw_supported,
        // The engine's, from its probe.
        raw_processed: false,
        heartbeat: fresh_hb.copied(),
        fresh: fresh_hb.is_some(),
        engaged: session_engaged,
        processing: view.processing,
        load_failed,
        reason: decision.reason.map(str::to_owned),
        pc_sound_in_mic_blocked: decision.pc_sound_unavailable,
        // The engine's, which has them ([`super::capture_meters`]).
        meters: CaptureMetersState::Off,
        alignment: None,
        microphones: Vec::new(),
    }
}

/// Whether this build ships the capture APO at all (`MIC_APO != None`; the flag constants
/// `REF_ROLE`/`BROWSER_RAW` are pinned to the release-gate record by the packaging tests).
#[must_use]
pub(crate) const fn capture_shipped() -> bool {
    let _ = (REF_ROLE, BROWSER_RAW);
    MIC_APO.shipped()
}

/// Encode a disengaged capture blob for guard/path-U/exit disengagement.
#[must_use]
pub(crate) fn disengage_capture_blob(now_ft: u64) -> ApoCaptureBlob {
    ApoCaptureBlob {
        engaged: false,
        generation: 1,
        renewed_at: now_ft,
        lease_ms: APO_LEASE_MS,
        echo_cancel: false,
        params: InputDspParams::default(),
        minor: APO_CAPTURE_BLOB_MINOR,
        meters: false,
        budget_frames: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossfx_core::apo::{EchoVerdict, decode_capture_blob, encode_capture_blob};
    use crossfx_core::audio_mode::InputFacts;

    #[test]
    fn path_cable_wins_and_none_reports_honest_reasons() {
        use crossfx_core::audio_mode::resolve_input;
        let base = InputFacts {
            cable_installed: false,
            cable_free: false,
            output_claims_cable: false,
            cable_in_use: false,
            output_apo: true,
            windows_11: true,
            arm64: false,
            installed: true,
            smart_app_control: false,
            outside_console: false,
            mic_apo: MicApo::Default,
            input_enabled: true,
            selected: SelectedMicrophone::Eligible { registered: true },
            pc_sound_in_mic: false,
            restart_pending: false,
            load_failed: false,
            capture_registered: true,
            capture_pending: false,
        };
        let path = |facts: InputFacts| {
            let res = resolve_input(&crossfx_core::AudioInputMode::Auto, &facts);
            let d = decide_path(res);
            (d.path, d.reason, d.pc_sound_unavailable)
        };
        assert_eq!(path(base), (MicApoPath::Apo, None, false));
        assert_eq!(
            path(InputFacts {
                cable_installed: true,
                cable_free: true,
                ..base
            })
            .0,
            MicApoPath::Cable
        );
        let blocked = path(InputFacts {
            pc_sound_in_mic: true,
            ..base
        });
        assert_eq!(
            blocked.0,
            MicApoPath::None {
                reason: "pc_sound_in_mic"
            }
        );
        assert!(blocked.2);
        for (edit, reason) in [
            (
                InputFacts {
                    windows_11: false,
                    ..base
                },
                "windows_10",
            ),
            (
                InputFacts {
                    mic_apo: MicApo::None,
                    ..base
                },
                "mic_apo_none",
            ),
            (
                InputFacts {
                    input_enabled: false,
                    ..base
                },
                "input_off",
            ),
            (
                InputFacts {
                    selected: SelectedMicrophone::None,
                    ..base
                },
                "no_microphone",
            ),
            (
                InputFacts {
                    selected: SelectedMicrophone::Ineligible {
                        reason: "vendor_effects",
                    },
                    ..base
                },
                "vendor_effects",
            ),
            (
                InputFacts {
                    selected: SelectedMicrophone::Eligible { registered: false },
                    ..base
                },
                "not_set_up",
            ),
        ] {
            let (p, r, _) = path(edit);
            assert_eq!(p, MicApoPath::None { reason });
            assert_eq!(r, Some(reason));
        }
    }

    #[test]
    fn session_writes_renewal_changes_disengage_and_capture_wire_round_trip() {
        let mut s = CaptureApoSession::default();
        let params = InputDspParams::default();
        let t0 = Instant::now();
        let ft = 134_000_000_000_000_000_u64;
        assert!(s.write_due("mic", true, &params, true, false, t0));
        let blob = s.next_blob(true, params, true, false, ft);
        assert_eq!(blob.generation, 1);
        assert!(blob.engaged && blob.echo_cancel);
        assert_eq!(blob.lease_ms, APO_LEASE_MS);
        let bytes = encode_capture_blob(&blob);
        s.record_write(Some("mic".into()), decode_capture_blob(&bytes).unwrap(), t0);
        assert!(s.engaged);
        assert_eq!(s.active_endpoint.as_deref(), Some("mic"));
        assert!(!s.write_due(
            "mic",
            true,
            &params,
            true,
            false,
            t0 + Duration::from_secs(1)
        ));
        assert!(s.write_due(
            "mic",
            true,
            &params,
            true,
            false,
            t0 + Duration::from_secs(2)
        ));
        // Parameter change coalesced to 33 ms.
        let mut changed = params;
        changed.makeup_db = 3.0;
        assert!(s.write_due(
            "mic",
            true,
            &changed,
            true,
            false,
            t0 + Duration::from_millis(40)
        ));
        // Target switch / disengage immediate.
        assert!(s.write_due("other", true, &params, true, false, t0));
        // The live meters are asked for, and no longer, at once.
        assert!(s.write_due("mic", true, &params, true, true, t0));
        let asking = s.next_blob(true, params, true, true, ft);
        assert!(asking.meters);
        let mut asked = s.clone();
        asked.record_write(Some("mic".to_owned()), asking, t0);
        assert!(!asked.write_due("mic", true, &params, true, true, t0));
        assert!(asked.write_due("mic", true, &params, true, false, t0));
        assert!(!s.next_blob(false, params, true, true, ft).meters);
        assert!(s.write_due("mic", false, &params, true, false, t0));
        let off = s.next_blob(false, params, true, false, ft + 1);
        assert!(!off.engaged && !off.echo_cancel);
        assert!(off.generation >= 2);
        s.record_write(Some("mic".into()), off, t0);
        assert!(!s.engaged);
        assert!(!s.write_due(
            "mic",
            false,
            &params,
            true,
            false,
            t0 + Duration::from_secs(10)
        ));
        assert_eq!(s.disengage_generation, Some(off.generation));
        let guarded =
            decode_capture_blob(&encode_capture_blob(&disengage_capture_blob(ft))).unwrap();
        assert!(!guarded.engaged);
    }

    #[test]
    fn heartbeat_view_freshness_processing_reference_and_echo() {
        let ft = 134_000_000_000_000_000_u64;
        let mut hb = ApoCaptureHeartbeat {
            pid: 77,
            lock_serial: 3,
            mode: 0,
            applied_generation: 9,
            applied_major: 1,
            applied_minor: 0,
            state: ApoAckState::Processing,
            sample_rate: 48_000,
            channels: 1,
            echo_cancel: true,
            cap_held: true,
            echo_verdict: EchoVerdict::Removed,
            ref_rate: 48_000,
            ref_channels: 1,
            ref_packets: 6000,
            frames_total: 100,
            processed_frames: 50,
            written_at: ft,
            budget_left_frames: 4800,
            ..ApoCaptureHeartbeat::default()
        };
        hb.set_reference_id("{0.0.0.00000000}.{abc}");
        let v = heartbeat_view(&hb, ft, MicApo::Default);
        assert!(v.fresh && v.processing && !v.terminal);
        assert!(!heartbeat_view(&hb, ft + 50_000_001, MicApo::Default).fresh);
        for (state, terminal) in [
            (ApoAckState::UnsupportedFormat, true),
            (ApoAckState::OutOfMemory, true),
            (ApoAckState::ReferenceFormat, true),
            (ApoAckState::PassThrough, false),
            (ApoAckState::Disengaged, false),
        ] {
            hb.state = state;
            // The effect of 1.2 processed nothing in any of these.
            hb.processed_frames = 0;
            let v = heartbeat_view(&hb, ft, MicApo::Default);
            assert!(
                v.fresh && !v.processing && v.terminal == terminal,
                "{state:?}"
            );
        }
        // Since 1.3.0 an unusable reference costs the echo cancelling, not the voice chain: the
        // microphone is processed, and a hold must not take it for untouched.
        hb.state = ApoAckState::ReferenceFormat;
        hb.processed_frames = 50;
        let v = heartbeat_view(&hb, ft, MicApo::Default);
        assert!(v.fresh && v.processing && !v.terminal);
        assert!(!heartbeat_acknowledges_disengage(&hb, ft, 0));
        hb.state = ApoAckState::Processing;
        assert!(!heartbeat_acknowledges_disengage(
            &ApoCaptureHeartbeat {
                applied_generation: 9,
                ..hb
            },
            ft,
            9
        ));
        hb.state = ApoAckState::PassThrough;
        assert!(heartbeat_acknowledges_disengage(&hb, ft, 9));
        assert!(!heartbeat_acknowledges_disengage(&hb, ft, 10));
        assert_eq!(EchoVerdict::Absent.label(), "absent");
        assert_eq!(processing_mode_code(MicApo::CommunicationsOnly), 1);
        let decision =
            CapturePathDecision::from_resolution(crossfx_core::audio_mode::resolve_input(
                &crossfx_core::AudioInputMode::Auto,
                &InputFacts {
                    output_apo: true,
                    windows_11: true,
                    installed: true,
                    mic_apo: MicApo::Default,
                    input_enabled: true,
                    selected: SelectedMicrophone::Eligible { registered: true },
                    ..InputFacts::default()
                },
            ));
        let snap = status_snapshot(
            &decision,
            Some("mic"),
            Some("Microphone"),
            Some(true),
            true,
            Some(&ApoCaptureHeartbeat {
                state: ApoAckState::Processing,
                mode: 0,
                ..hb
            }),
            CaptureHeartbeatView {
                fresh: true,
                processing: true,
                terminal: false,
            },
            false,
            Some("Speakers"),
            MicApo::Default,
        );
        assert_eq!(snap.path, "apo");
        assert_eq!(snap.state, "engaged");
        assert_eq!(snap.reference.as_deref(), Some("Speakers"));
        assert_eq!(snap.echo.as_deref(), Some("removed"));
        assert_eq!(snap.cap_held, Some(true));
        assert_eq!(snap.reference_packets, Some(6000));
        assert_eq!(snap.raw_supported, Some(true));
    }

    #[test]
    fn watchdog_negative_needs_two_fresh_shared_graphs_without_any_fresh_heartbeat() {
        let t0 = Instant::now();
        let idle = CaptureHeartbeatView::default();
        let fresh_pass = CaptureHeartbeatView {
            fresh: true,
            processing: false,
            terminal: false,
        };
        let fresh_proc = CaptureHeartbeatView {
            fresh: true,
            processing: true,
            terminal: false,
        };
        let mut active = false;
        let mut probe = SharedCaptureProbe::Shared;
        let mut calls = 0_u32;
        let mut at = t0;
        let mut advance = |w: &mut CaptureWatchdog,
                           view: CaptureHeartbeatView,
                           raw: Option<bool>,
                           engaged: bool,
                           loaded: bool,
                           active: &mut bool,
                           probe: &mut SharedCaptureProbe,
                           calls: &mut u32|
         -> bool {
            at += Duration::from_millis(500);
            w.step(
                at,
                view,
                raw,
                engaged,
                loaded,
                || Some(*active),
                || {
                    *calls += 1;
                    *probe
                },
            )
        };

        let mut w = CaptureWatchdog::default();
        // Fresh Processing, any fresh pass-through/disengaged, terminal states, proven load,
        // RAW-capable, unknown RAW and disengaged never count.
        assert!(!advance(
            &mut w,
            fresh_proc,
            Some(false),
            true,
            false,
            &mut active,
            &mut probe,
            &mut calls
        ));
        assert!(!advance(
            &mut w,
            fresh_pass,
            Some(false),
            true,
            false,
            &mut active,
            &mut probe,
            &mut calls
        ));
        assert!(!advance(
            &mut w,
            idle,
            Some(false),
            true,
            true,
            &mut active,
            &mut probe,
            &mut calls
        ));
        assert!(!advance(
            &mut w,
            idle,
            Some(true),
            true,
            false,
            &mut active,
            &mut probe,
            &mut calls
        ));
        assert!(!advance(
            &mut w,
            idle,
            None,
            true,
            false,
            &mut active,
            &mut probe,
            &mut calls
        ));
        assert!(!advance(
            &mut w,
            idle,
            Some(false),
            false,
            false,
            &mut active,
            &mut probe,
            &mut calls
        ));
        assert_eq!(calls, 0);

        // A session already active when armed (no inactive baseline) never counts.
        w.reset();
        active = true;
        for _ in 0..20 {
            assert!(!advance(
                &mut w,
                idle,
                Some(false),
                true,
                false,
                &mut active,
                &mut probe,
                &mut calls
            ));
        }
        assert_eq!(w.negative_transitions, 0);
        assert_eq!(calls, 0);

        // First fresh graph (inactive → active): probe once after 5 s, count once after 6 s
        // (poll at 500 ms crosses the 5 s threshold on the second active step).
        active = false;
        assert!(!advance(
            &mut w,
            idle,
            Some(false),
            true,
            false,
            &mut active,
            &mut probe,
            &mut calls
        ));
        active = true;
        for _ in 0..11 {
            assert!(!advance(
                &mut w,
                idle,
                Some(false),
                true,
                false,
                &mut active,
                &mut probe,
                &mut calls
            ));
        }
        assert_eq!(calls, 1);
        // Fresh pass-through inside the graph clears the transition; even staying active when
        // it expires no new transition starts without another inactive reading.
        assert!(!advance(
            &mut w,
            fresh_pass,
            Some(false),
            true,
            false,
            &mut active,
            &mut probe,
            &mut calls
        ));
        for _ in 0..20 {
            assert!(!advance(
                &mut w,
                idle,
                Some(false),
                true,
                false,
                &mut active,
                &mut probe,
                &mut calls
            ));
        }
        assert_eq!(w.negative_transitions, 1);
        assert_eq!(calls, 1);

        // Inactive → active again, but an exclusive stream: not counted.
        active = false;
        assert!(!advance(
            &mut w,
            idle,
            Some(false),
            true,
            false,
            &mut active,
            &mut probe,
            &mut calls
        ));
        active = true;
        probe = SharedCaptureProbe::Exclusive;
        for _ in 0..20 {
            assert!(!advance(
                &mut w,
                idle,
                Some(false),
                true,
                false,
                &mut active,
                &mut probe,
                &mut calls
            ));
        }
        assert_eq!(w.negative_transitions, 1);
        assert_eq!(calls, 2);

        // Unavailable probe gives no verdict either.
        active = false;
        assert!(!advance(
            &mut w,
            idle,
            Some(false),
            true,
            false,
            &mut active,
            &mut probe,
            &mut calls
        ));
        active = true;
        probe = SharedCaptureProbe::Unavailable;
        for _ in 0..20 {
            assert!(!advance(
                &mut w,
                idle,
                Some(false),
                true,
                false,
                &mut active,
                &mut probe,
                &mut calls
            ));
        }
        assert_eq!(w.negative_transitions, 1);
        assert_eq!(calls, 3);

        // Inactive → active again, shared, no heartbeat: second transition fires once.
        active = false;
        assert!(!advance(
            &mut w,
            idle,
            Some(false),
            true,
            false,
            &mut active,
            &mut probe,
            &mut calls
        ));
        active = true;
        probe = SharedCaptureProbe::Shared;
        let mut fired = false;
        for _ in 0..20 {
            if advance(
                &mut w,
                idle,
                Some(false),
                true,
                false,
                &mut active,
                &mut probe,
                &mut calls,
            ) {
                fired = true;
            }
        }
        assert!(fired);
        assert_eq!(w.negative_transitions, 2);
        assert_eq!(calls, 4);
    }

    #[test]
    fn path_blocked_by_pc_sound_reports_policy_and_cable_does_not() {
        let inputs = InputFacts {
            output_apo: true,
            windows_11: true,
            arm64: false,
            installed: true,
            smart_app_control: false,
            outside_console: false,
            mic_apo: MicApo::Default,
            input_enabled: true,
            selected: SelectedMicrophone::Eligible { registered: true },
            pc_sound_in_mic: true,
            ..InputFacts::default()
        };
        let d = decide_path(crossfx_core::audio_mode::resolve_input(
            &crossfx_core::AudioInputMode::Auto,
            &inputs,
        ));
        assert_eq!(
            d.path,
            MicApoPath::None {
                reason: "pc_sound_in_mic"
            }
        );
        assert!(d.pc_sound_unavailable);
        let snap = status_snapshot(
            &d,
            Some("mic"),
            None,
            None,
            false,
            None,
            CaptureHeartbeatView::default(),
            false,
            None,
            MicApo::Default,
        );
        assert!(snap.pc_sound_in_mic_blocked);
        assert!(capture_shipped());
    }
}
