//! The capture APO ("CrossFX microphone") in the engine (plan 3.1/3.2): D31 path selection
//! (cable wins, honest reasons), the capture blob writer (engage, renewal, disengage on power
//! off/sleep/exit/leaving APO/original/cable), the heartbeat status and echo reference mapping,
//! the calibration wizard's hold and acknowledgement bound, the load watchdog/path U and the
//! additive `AudioToUi::ApoMicrophone` status.

use super::*;
use crate::wasapi::apo;
use crate::wasapi::capture_apo;
use crate::wasapi::endpoints::tests::{mixer_output, software_microphone};
use crossfx_core::apo::{
    ApoAckState, ApoCaptureHeartbeat, ApoMicrophoneSnapshot, CaptureApoHoldOutcome, EchoVerdict,
    MIC_APO,
};
use crossfx_core::audio_mode::{ApoFacts, SelectedMicrophone};

const IN: DeviceDirection = DeviceDirection::Input;

fn capture_is_cable(h: &Harness) -> bool {
    h.engine.capture_path.as_ref().is_some_and(|decision| {
        matches!(decision.path, crossfx_core::audio_mode::MicApoPath::Cable)
    })
}

fn render_probe(registered: &[&str]) -> apo::ApoProbe {
    apo::ApoProbe {
        facts: ApoFacts {
            shipped: true,
            windows_11: true,
            arm64: false,
            installed: true,
            smart_app_control: false,
            outside_console: false,
            eligible_endpoints: u32::try_from(registered.len()).unwrap_or(0),
            registered: !registered.is_empty(),
            registration_present: !registered.is_empty(),
            enhancements_off: false,
            effect_pack: false,
            removed_by_user: false,
            restart_pending: false,
            load_failed: false,
            default_on: true,
        },
        registered: registered.iter().map(|id| (*id).to_owned()).collect(),
        listed: registered.iter().map(|id| (*id).to_owned()).collect(),
        missing_context: Vec::new(),
        dropped: Vec::new(),
        com_ok: true,
    }
}

pub(super) fn mic_probe(mic: &str) -> capture_apo::CaptureProbe {
    capture_apo::CaptureProbe {
        selected: Some(SelectedMicrophone::Eligible { registered: true }),
        selected_id: Some(mic.to_owned()),
        selected_name: Some("Microphone (Realtek(R) Audio)".to_owned()),
        raw_supported: Some(false),
        raw_processed: false,
        microphones: Vec::new(),
        listed: vec![mic.to_owned()],
        registered: vec![mic.to_owned()],
        missing_context: Vec::new(),
        com_ok: true,
        windows_11: true,
        arm64: false,
        installed: true,
        smart_app_control: false,
        restart_pending: false,
        console: true,
    }
}

fn capture_harness_with(
    endpoints: Vec<Endpoint>,
    mode: AudioMode,
    probe: capture_apo::CaptureProbe,
) -> Harness {
    let mut h = harness_with(
        endpoints,
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            audio_mode: mode,
            ..StartOptions::default()
        },
    );
    h.fake().apo_probe = render_probe(&[speakers().id.as_str()]);
    h.fake().capture_probe = probe;
    h
}

fn capture_harness() -> Harness {
    capture_harness_with(
        vec![speakers(), microphone()],
        AudioMode::Apo,
        mic_probe(&microphone().id),
    )
}

fn start_capture(h: &mut Harness) {
    h.start();
    h.send(UiToAudio::SetEchoCancel(true));
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id.clone(),
        direction: IN,
    });
}

fn take_capture_writes(h: &mut Harness) -> Vec<(String, crossfx_core::apo::ApoCaptureBlob)> {
    std::mem::take(&mut h.fake().capture_writes)
}

fn heartbeat(
    state: ApoAckState,
    generation: u32,
    lock_serial: u32,
    written_at: u64,
) -> ApoCaptureHeartbeat {
    let mut hb = ApoCaptureHeartbeat {
        pid: 4242,
        lock_serial,
        mode: 0,
        applied_generation: generation,
        applied_major: 1,
        applied_minor: 0,
        state,
        sample_rate: 48_000,
        channels: 1,
        echo_cancel: true,
        cap_held: true,
        echo_verdict: EchoVerdict::Removed,
        ref_rate: 48_000,
        ref_channels: 1,
        ref_packets: 6000,
        frames_total: 48_000,
        processed_frames: 24_000,
        written_at,
        budget_left_frames: 4800,
        ..ApoCaptureHeartbeat::default()
    };
    hb.set_reference_id(&speakers().id);
    hb
}

fn latest_microphone(h: &Harness) -> Option<ApoMicrophoneSnapshot> {
    h.messages()
        .into_iter()
        .filter_map(|message| match message {
            AudioToUi::ApoMicrophone(snapshot) => snapshot,
            _ => None,
        })
        .next_back()
}

#[test]
fn capture_path_engages_the_selected_microphone_renews_and_reports_status() {
    let mut h = capture_harness();
    start_capture(&mut h);
    let resolution = h.engine.mode.clone().expect("resolved");
    assert_eq!(resolution.effective, Some(Entry::Apo));
    assert_eq!(MIC_APO, crossfx_core::apo::MicApo::Default);
    assert!(
        h.engine.lanes.input.stream.is_none(),
        "no input lane stream in the capture APO path"
    );
    assert!(h.engine.lanes.input.virtual_device.is_none());
    assert!(h.engine.lanes.input.enabled);
    assert!(!capture_is_cable(&h));
    assert_eq!(h.engine.lanes.input.target, Some(microphone().id.clone()));
    let messages = h.messages();
    assert!(
        !messages.iter().any(|message| matches!(
            message,
            AudioToUi::Error {
                direction: Some(DeviceDirection::Input),
                ..
            }
        )),
        "{messages:?}"
    );
    assert!(messages.iter().any(|message| matches!(
        message,
        AudioToUi::Attached {
            direction: DeviceDirection::Input,
            node_name: Some(id),
        } if *id == microphone().id
    )));
    let writes = take_capture_writes(&mut h);
    assert_eq!(writes.len(), 1, "{writes:?}");
    assert_eq!(writes[0].0, microphone().id);
    let blob = writes[0].1;
    assert!(blob.engaged);
    assert!(blob.echo_cancel);
    assert_eq!(blob.generation, 1);
    assert_eq!(blob.lease_ms, crossfx_core::apo::APO_LEASE_MS);
    assert_eq!(blob.renewed_at, h.fake().filetime);

    // Lease renewal every two seconds; nothing in between.
    h.tick(Duration::from_millis(1_999));
    assert!(h.fake().capture_writes.is_empty());
    h.tick(Duration::from_millis(1));
    let renewal = take_capture_writes(&mut h);
    assert_eq!(renewal.len(), 1, "{renewal:?}");
    assert!(renewal[0].1.engaged);
    assert_eq!(renewal[0].1.generation, 2);
    assert_eq!(renewal[0].0, microphone().id);

    // Status: path apo, endpoint the selected microphone, engaged, raw flag carried.
    h.forget();
    let hb = heartbeat(ApoAckState::Processing, 2, 1, h.fake().filetime);
    h.fake()
        .capture_heartbeats
        .insert(microphone().id.clone(), hb);
    h.tick(apo::APO_HEARTBEAT_POLL);
    let snapshot = latest_microphone(&h).expect("microphone status sent");
    assert_eq!(snapshot.path, "apo");
    assert_eq!(snapshot.endpoint.as_deref(), Some(microphone().id.as_str()));
    assert_eq!(snapshot.raw_supported, Some(false));
    assert!(snapshot.fresh && snapshot.processing);
    assert_eq!(snapshot.heartbeat, Some(hb));
}

#[test]
fn capture_path_reasons_cover_no_cable_vendor_effects_windows_10_and_cable_wins() {
    // Selected microphone not registered -> not_set_up, no stream and no error.
    let mut probe = mic_probe(&microphone().id);
    probe.selected = Some(SelectedMicrophone::Eligible { registered: false });
    probe.registered.clear();
    probe.listed.clear();
    let mut h = capture_harness_with(vec![speakers(), microphone()], AudioMode::Apo, probe);
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id.clone(),
        direction: IN,
    });
    assert!(h.engine.lanes.input.stream.is_none());
    assert!(!h.messages().iter().any(|message| matches!(
        message,
        AudioToUi::Error {
            direction: Some(DeviceDirection::Input),
            ..
        }
    )));
    assert!(h.fake().capture_writes.is_empty());
    let snapshot = h.engine.capture_status_snapshot();
    assert_eq!(snapshot.path, "none");
    assert_eq!(snapshot.state, "not_set_up");
    assert_eq!(snapshot.endpoint.as_deref(), Some(microphone().id.as_str()));
    assert_eq!(snapshot.reason.as_deref(), Some("not_set_up"));
    assert!(!snapshot.load_failed);

    // Vendor effects: the honest reason reaches path and state.
    let mut probe = mic_probe(&microphone().id);
    probe.selected = Some(SelectedMicrophone::Ineligible {
        reason: "vendor_effects",
    });
    let mut h = capture_harness_with(vec![speakers(), microphone()], AudioMode::Apo, probe);
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id.clone(),
        direction: IN,
    });
    let snapshot = h.engine.capture_status_snapshot();
    assert_eq!(snapshot.path, "none");
    assert_eq!(snapshot.state, "vendor_effects");
    assert_eq!(snapshot.reason.as_deref(), Some("vendor_effects"));

    // Windows 10: path none, reason windows_10, no capture write.
    let mut probe = mic_probe(&microphone().id);
    probe.windows_11 = false;
    let mut h = capture_harness_with(vec![speakers(), microphone()], AudioMode::Apo, probe);
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id.clone(),
        direction: IN,
    });
    let snapshot = h.engine.capture_status_snapshot();
    assert_eq!(snapshot.path, "none");
    assert_eq!(snapshot.state, "windows_10");
    assert!(h.fake().capture_writes.is_empty());

    // A virtual cable installed wins over the capture APO: status path cable, no capture write.
    let [cable_in, cable_out] = cable();
    let mut h = capture_harness_with(
        vec![speakers(), microphone(), cable_in, cable_out],
        AudioMode::Apo,
        mic_probe(&microphone().id),
    );
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id.clone(),
        direction: IN,
    });
    assert!(capture_is_cable(&h));
    assert!(capture_is_cable(&h));
    assert!(h.fake().capture_writes.is_empty());
    let snapshot = h.engine.capture_status_snapshot();
    assert_eq!(snapshot.path, "cable");
    assert_eq!(snapshot.state, "disengaged");
}

#[test]
fn capture_disengages_on_power_off_sleep_leave_release_and_exit() {
    let mut h = capture_harness();
    start_capture(&mut h);
    let first = take_capture_writes(&mut h);
    assert!(first.last().is_some_and(|(_, blob)| blob.engaged));
    let mut generation = first.last().map(|(_, blob)| blob.generation).unwrap_or(0);

    // Power off disengages once; no renewal while disengaged.
    h.send(UiToAudio::SetAsDefault {
        direction: IN,
        want: false,
    });
    let off = take_capture_writes(&mut h);
    assert_eq!(off.len(), 1, "{off:?}");
    assert!(!off[0].1.engaged);
    assert!(off[0].1.generation > generation);
    generation = off[0].1.generation;
    h.tick(Duration::from_secs(3));
    assert!(h.fake().capture_writes.is_empty());

    // Power on engages again.
    h.send(UiToAudio::SetAsDefault {
        direction: IN,
        want: true,
    });
    let on = take_capture_writes(&mut h);
    assert_eq!(on.len(), 1, "{on:?}");
    assert!(on[0].1.engaged);
    assert!(on[0].1.generation > generation);

    // Sleep disengages; waking can engage again.
    h.send(UiToAudio::SystemSleeping(true));
    let off = take_capture_writes(&mut h);
    assert!(off.iter().any(|(_, blob)| !blob.engaged), "{off:?}");
    h.send(UiToAudio::SystemSleeping(false));
    let _ = take_capture_writes(&mut h);

    // The remove helper's DisengageApo disengages the capture blob too and suspends it.
    h.send(UiToAudio::DisengageApo);
    let off = take_capture_writes(&mut h);
    assert!(off.iter().any(|(_, blob)| !blob.engaged), "{off:?}");
    assert!(!h.engine.capture_session.engaged);
    h.tick(Duration::from_secs(3));
    assert!(
        h.fake().capture_writes.is_empty(),
        "suspended: nothing re-engages"
    );

    // RefreshApo after the helper re-reads the facts and engages again.
    h.send(UiToAudio::RefreshApo);
    let on = take_capture_writes(&mut h);
    assert!(on.iter().any(|(_, blob)| blob.engaged), "{on:?}");
    assert!(h.engine.capture_session.engaged);

    // Shutting down disengages.
    let _ = take_capture_writes(&mut h);
    h.engine.control(UiToAudio::Shutdown, h.now);
    let off = take_capture_writes(&mut h);
    assert!(off.iter().any(|(_, blob)| !blob.engaged), "{off:?}");
    assert!(!h.engine.capture_session.engaged);
}

#[test]
fn capture_disengages_when_the_original_fxsound_runs() {
    let mut h = capture_harness();
    start_capture(&mut h);
    let _ = take_capture_writes(&mut h);
    h.fake().original = Some("FxSound.exe".to_owned());
    h.tick(Duration::from_secs(2));
    let off = take_capture_writes(&mut h);
    assert!(
        off.iter().any(|(_, blob)| !blob.engaged),
        "the original's start disengages the capture blob: {off:?}"
    );
    assert!(!h.engine.capture_session.engaged);
}

#[test]
fn capture_path_switches_to_cable_and_disengages_on_cable_arrival() {
    let mut h = capture_harness();
    start_capture(&mut h);
    let _ = take_capture_writes(&mut h);
    let [cable_in, cable_out] = cable();
    h.fake().endpoints.push(cable_in);
    h.fake().endpoints.push(cable_out);
    h.send(UiToAudio::RescanDevices);
    h.tick(apo::APO_PROBE_PERIOD);
    assert!(capture_is_cable(&h));
    let off = take_capture_writes(&mut h);
    assert!(
        off.iter()
            .any(|(id, blob)| id == &microphone().id && !blob.engaged),
        "cable arrival disengages the capture blob once: {off:?}"
    );
    assert!(!h.engine.capture_session.engaged);
    assert_eq!(h.engine.capture_status_snapshot().path, "cable");
}

#[test]
fn capture_heartbeat_reference_echo_and_cap_drive_status_and_coalesce_frames() {
    let mut h = capture_harness();
    start_capture(&mut h);
    let _ = take_capture_writes(&mut h);
    let speakers_name = speakers().friendly_name.clone();
    let written = h.fake().filetime;
    let hb = heartbeat(ApoAckState::Processing, 1, 7, written);
    h.fake()
        .capture_heartbeats
        .insert(microphone().id.clone(), hb);
    h.tick(apo::APO_HEARTBEAT_POLL);
    let messages = h.messages();
    assert!(
        messages.iter().any(|message| matches!(
            message,
            AudioToUi::ApoMicrophone(Some(snapshot))
                if snapshot.path == "apo"
                    && snapshot.state == "engaged"
                    && snapshot.fresh
                    && snapshot.processing
                    && snapshot.reference.as_deref() == Some(speakers_name.as_str())
                    && snapshot.echo.as_deref() == Some("removed")
                    && snapshot.cap_held == Some(true)
                    && snapshot.reference_packets == Some(6000)
                    && snapshot.heartbeat == Some(hb)
        )),
        "{messages:?}"
    );

    // Frames-only change is coalesced (not sent at once), then sent after the 1 s gate.
    h.forget();
    let moved = ApoCaptureHeartbeat {
        frames_total: hb.frames_total + 4800,
        processed_frames: hb.processed_frames + 2400,
        ..hb
    };
    h.fake()
        .capture_heartbeats
        .insert(microphone().id.clone(), moved);
    h.tick(apo::APO_HEARTBEAT_POLL);
    assert!(
        !h.messages()
            .iter()
            .any(|message| matches!(message, AudioToUi::ApoMicrophone(_))),
        "frames-only change is coalesced"
    );
    h.tick(Duration::from_millis(900));
    let coalesced = h
        .messages()
        .into_iter()
        .find_map(|message| match message {
            AudioToUi::ApoMicrophone(Some(snapshot)) => Some(snapshot),
            _ => None,
        })
        .expect("coalesced snapshot after 1 s");
    assert_eq!(
        coalesced.heartbeat.map(|hb| hb.frames_total),
        Some(moved.frames_total)
    );

    // Echo verdict, cap and reference changes are meaningful: sent at the next poll.
    h.forget();
    let changed = ApoCaptureHeartbeat {
        echo_verdict: EchoVerdict::Heard,
        cap_held: false,
        ref_packets: 9000,
        written_at: h.fake().filetime,
        ..moved
    };
    h.fake()
        .capture_heartbeats
        .insert(microphone().id.clone(), changed);
    h.tick(apo::APO_HEARTBEAT_POLL);
    let snapshot = h
        .messages()
        .into_iter()
        .find_map(|message| match message {
            AudioToUi::ApoMicrophone(Some(snapshot)) => Some(snapshot),
            _ => None,
        })
        .expect("meaningful change sent at once");
    assert_eq!(snapshot.echo.as_deref(), Some("heard"));
    assert_eq!(snapshot.cap_held, Some(false));
    assert_eq!(snapshot.reference_packets, Some(9000));

    // A reference endpoint change changes the reference name meaningfully.
    h.forget();
    let mut other_ref = changed;
    other_ref.set_reference_id(&microphone().id);
    other_ref.written_at = h.fake().filetime + 10_000;
    h.fake()
        .capture_heartbeats
        .insert(microphone().id.clone(), other_ref);
    h.tick(apo::APO_HEARTBEAT_POLL);
    let snapshot = h
        .messages()
        .into_iter()
        .find_map(|message| match message {
            AudioToUi::ApoMicrophone(Some(snapshot)) => Some(snapshot),
            _ => None,
        })
        .expect("reference change sent at once");
    assert_eq!(
        snapshot.reference.as_deref(),
        Some(microphone().friendly_name.as_str())
    );

    // Stale heartbeat: not fresh, state disengaged; sent at once as a freshness change.
    h.forget();
    h.tick(Duration::from_secs(6));
    let snapshot = h
        .messages()
        .into_iter()
        .find_map(|message| match message {
            AudioToUi::ApoMicrophone(Some(snapshot)) => Some(snapshot),
            _ => None,
        })
        .expect("freshness change sent");
    assert!(!snapshot.fresh);
    assert!(!snapshot.processing);
    assert_eq!(snapshot.state, "disengaged");
    assert!(snapshot.echo.is_none());
}

#[test]
fn capture_terminal_heartbeat_states_are_reported_and_not_watchdog_evidence() {
    let mut h = capture_harness();
    start_capture(&mut h);
    let _ = take_capture_writes(&mut h);
    // An active capture stream (another process) on the non-RAW microphone.
    h.fake().playing.insert(microphone().id.clone(), vec![9001]);
    // Without a usable reference, the effect of 1.2 processed nothing; since 1.3.0 only the echo
    // cancelling is lost, which the count of processed frames tells.
    for (state, code, processed) in [
        (ApoAckState::UnsupportedFormat, "unsupported_format", 0),
        (ApoAckState::OutOfMemory, "out_of_memory", 0),
        (ApoAckState::ReferenceFormat, "reference_format", 0),
        (ApoAckState::ReferenceFormat, "reference_format", 480),
    ] {
        let beat = |written| ApoCaptureHeartbeat {
            processed_frames: processed,
            ..heartbeat(state, 1, 1, written)
        };
        let hb = beat(h.fake().filetime);
        h.fake()
            .capture_heartbeats
            .insert(microphone().id.clone(), hb);
        h.forget();
        // Step through the watchdog interval with fresh heartbeats: never negative.
        for _ in 0..30 {
            h.tick(Duration::from_millis(200));
            let fresh = beat(h.fake().filetime);
            h.fake()
                .capture_heartbeats
                .insert(microphone().id.clone(), fresh);
        }
        assert!(h.fake().capture_removed_clsid.is_empty());
        assert!(!h.engine.capture_load_failed());
        let snapshot = h.engine.capture_status_snapshot();
        assert_eq!(snapshot.state, code);
        assert!(snapshot.fresh);
        assert_eq!(snapshot.processing, processed > 0);
    }
}

fn fresh_graph_without_heartbeat(h: &mut Harness) {
    // Read the idle graph, then start a fresh capture graph (inactive → active) for 6 s with no
    // heartbeat. One fresh graph only counts one negative transition.
    h.fake().playing.remove(&microphone().id);
    for _ in 0..2 {
        h.tick(Duration::from_millis(200));
    }
    h.fake().playing.insert(microphone().id.clone(), vec![9001]);
    for _ in 0..32 {
        h.tick(Duration::from_millis(200));
    }
}

#[test]
fn capture_watchdog_fires_for_non_raw_active_stream_and_path_u_removes_the_clsid() {
    let mut h = capture_harness();
    start_capture(&mut h);
    let _ = take_capture_writes(&mut h);
    // One fresh graph: one negative transition, not yet a verdict.
    fresh_graph_without_heartbeat(&mut h);
    assert!(h.fake().capture_removed_clsid.is_empty());
    assert_eq!(h.fake().capture_shared_probes_asked, 1);
    assert!(!h.engine.capture_load_failed());
    // The second fresh shared graph reaches the negative verdict and path U.
    fresh_graph_without_heartbeat(&mut h);
    assert_eq!(
        h.fake().capture_removed_clsid,
        vec![microphone().id.clone()]
    );
    assert_eq!(h.fake().capture_shared_probes_asked, 2);
    assert!(h.engine.capture_load_failed());
    let snapshot = h.engine.capture_status_snapshot();
    assert_eq!(snapshot.path, "none");
    assert_eq!(snapshot.state, "not_loaded");
    assert_eq!(snapshot.reason.as_deref(), Some("not_loaded"));
    assert!(snapshot.load_failed);
    // The blob is disengaged afterwards and not renewed.
    h.tick(Duration::from_secs(3));
    assert!(!h.engine.capture_session.engaged);
    let off = take_capture_writes(&mut h);
    assert!(
        off.last().is_some_and(|(_, blob)| !blob.engaged),
        "the last write is the disengaged blob: {off:?}"
    );
    h.tick(Duration::from_secs(3));
    assert!(h.fake().capture_writes.is_empty());

    // RAW-capable microphones never count: no path U.
    let mut probe = mic_probe(&microphone().id);
    probe.raw_supported = Some(true);
    let mut h = capture_harness_with(vec![speakers(), microphone()], AudioMode::Apo, probe);
    start_capture(&mut h);
    fresh_graph_without_heartbeat(&mut h);
    fresh_graph_without_heartbeat(&mut h);
    assert!(h.fake().capture_removed_clsid.is_empty());
    assert!(!h.engine.capture_load_failed());
    assert!(h.engine.capture_session.engaged);
    assert_eq!(h.fake().capture_shared_probes_asked, 0);
}

/// The registration reads the same for as long as path U asks for.
fn outlast_the_confirmation(h: &mut Harness) {
    for _ in 0..=apo::BROKEN_CONFIRM.as_secs() {
        h.tick(apo::APO_PROBE_PERIOD);
    }
}

/// The helper puts a new DLL in place, or an antivirus holds it, while CrossFX runs: for a moment
/// the registration reads as broken, and every microphone lost its effect for good.
#[test]
fn a_registration_broken_for_a_moment_leaves_every_microphone_set_up() {
    let healthy = || {
        let mut probe = mic_probe(&microphone().id);
        probe.listed.push(mic2().id);
        probe.registered.push(mic2().id);
        probe
    };
    let endpoints = vec![speakers(), microphone(), mic2()];
    let mut h = capture_harness_with(endpoints, AudioMode::Apo, healthy());
    start_capture(&mut h);
    for _ in 0..3 {
        h.fake().capture_probe.com_ok = false;
        for _ in 1..apo::BROKEN_CONFIRM.as_secs() {
            h.tick(apo::APO_PROBE_PERIOD);
        }
        h.fake().capture_probe.com_ok = true;
        h.tick(apo::APO_PROBE_PERIOD);
    }
    assert!(h.fake().capture_removed_clsid.is_empty());
    assert!(!h.engine.capture_load_failed());
    assert_eq!(h.engine.capture_status_snapshot().path, "apo");
    // The effect failing on one microphone says nothing about the other one's.
    fresh_graph_without_heartbeat(&mut h);
    fresh_graph_without_heartbeat(&mut h);
    assert_eq!(h.fake().capture_removed_clsid, [microphone().id]);
}

/// Two microphones set up, `selected` of them in use.
fn two_microphones(selected: &str) -> capture_apo::CaptureProbe {
    let mut probe = mic_probe(selected);
    probe.listed = vec![microphone().id, mic2().id];
    probe.registered.clone_from(&probe.listed);
    probe
}

fn select(h: &mut Harness, id: &str) {
    h.send(UiToAudio::SelectDevice {
        node_name: id.to_owned(),
        direction: IN,
    });
}

/// Another microphone's keys are damaged: it alone loses the effect, and the one in use works on.
#[test]
fn another_microphones_missing_context_key_leaves_the_one_in_use() {
    let mut probe = two_microphones(&microphone().id);
    probe.registered.pop();
    probe.missing_context = vec![mic2().id];
    let endpoints = vec![speakers(), microphone(), mic2()];
    let mut h = capture_harness_with(endpoints, AudioMode::Apo, probe);
    h.fake().capture_remove_succeeds = true;
    start_capture(&mut h);
    outlast_the_confirmation(&mut h);
    assert_eq!(h.fake().capture_removed_clsid, [mic2().id]);
    assert!(h.engine.capture_session.engaged);
    let snapshot = h.engine.capture_status_snapshot();
    assert_eq!(snapshot.path, "apo");
    assert!(!snapshot.load_failed);
}

/// The verdict on one microphone does not keep the next one, set up as well, from being used.
#[test]
fn a_verdict_on_one_microphone_is_not_the_next_ones() {
    let endpoints = vec![speakers(), microphone(), mic2()];
    let probe = two_microphones(&microphone().id);
    let mut h = capture_harness_with(endpoints, AudioMode::Apo, probe);
    h.fake().capture_remove_succeeds = true;
    start_capture(&mut h);
    fresh_graph_without_heartbeat(&mut h);
    fresh_graph_without_heartbeat(&mut h);
    assert_eq!(h.fake().capture_removed_clsid, [microphone().id]);

    h.fake().capture_probe = mic_probe(&mic2().id);
    select(&mut h, &mic2().id);
    h.tick(apo::APO_PROBE_PERIOD);
    assert_eq!(h.engine.capture_status_snapshot().path, "apo");
    assert!(h.engine.capture_session.engaged);

    // And it is remembered for the first.
    let mut back = mic_probe(&mic2().id);
    back.selected_id = Some(microphone().id);
    back.selected = Some(SelectedMicrophone::Eligible { registered: false });
    h.fake().capture_probe = back;
    select(&mut h, &microphone().id);
    h.tick(apo::APO_PROBE_PERIOD);
    assert_eq!(h.engine.capture_status_snapshot().state, "not_loaded");
    assert_eq!(h.fake().capture_removed_clsid.len(), 1);
}

/// A long fault of one microphone's keys does not lend its time to a moment without the DLL, nor its
/// attempt to a lasting one.
#[test]
fn each_fault_of_the_registration_has_its_own_time() {
    let mut probe = two_microphones(&microphone().id);
    probe.registered.pop();
    probe.missing_context = vec![mic2().id];
    let endpoints = vec![speakers(), microphone(), mic2()];
    let mut h = capture_harness_with(endpoints, AudioMode::Apo, probe);
    h.fake().capture_remove_succeeds = false;
    start_capture(&mut h);
    for _ in 0..apo::BROKEN_CONFIRM.as_secs() - 2 {
        h.tick(apo::APO_PROBE_PERIOD);
    }
    h.fake().capture_probe.com_ok = false;
    for _ in 0..4 {
        h.tick(apo::APO_PROBE_PERIOD);
    }
    h.fake().capture_probe.com_ok = true;
    h.tick(apo::APO_PROBE_PERIOD);
    assert!(h.fake().capture_removed_clsid.is_empty());
    // The removal from the one fails, and then the DLL is gone for good.
    outlast_the_confirmation(&mut h);
    assert_eq!(h.fake().capture_removed_clsid, [mic2().id]);
    h.fake().capture_probe.com_ok = false;
    outlast_the_confirmation(&mut h);
    let removed = h.fake().capture_removed_clsid.clone();
    assert!(removed[1..].contains(&microphone().id), "{removed:?}");
}

#[test]
fn broken_readings_hours_apart_are_not_in_a_row() {
    let mut h = capture_harness();
    start_capture(&mut h);
    h.fake().capture_probe.com_ok = false;
    h.tick(apo::APO_PROBE_PERIOD);
    h.tick(Duration::from_secs(3 * 3600));
    assert!(h.fake().capture_removed_clsid.is_empty());
    outlast_the_confirmation(&mut h);
    assert_eq!(h.fake().capture_removed_clsid, [microphone().id]);
}

/// A microphone set up beside one that is being recorded waits for the restart of Windows' audio
/// service: the effect at work on the other one does not say that it is over.
#[test]
fn another_microphones_heartbeat_does_not_end_a_pending_restart() {
    let mut probe = two_microphones(&mic2().id);
    probe.restart_pending = true;
    let endpoints = vec![speakers(), microphone(), mic2()];
    let mut h = capture_harness_with(endpoints, AudioMode::Apo, probe);
    let beat = |h: &mut Harness, id: String| {
        let written = h.fake().filetime;
        let hb = heartbeat(ApoAckState::Processing, 1, 1, written);
        h.fake().capture_heartbeats.insert(id, hb);
    };
    beat(&mut h, microphone().id);
    start_capture(&mut h);
    select(&mut h, &mic2().id);
    beat(&mut h, microphone().id);
    h.tick(apo::APO_PROBE_PERIOD);
    let state = h.engine.capture_status_snapshot().state;
    assert_eq!(state, "restart_pending");
    assert!(!h.engine.capture_session.engaged);
    beat(&mut h, mic2().id);
    h.tick(apo::APO_PROBE_PERIOD);
    assert_eq!(h.engine.capture_status_snapshot().path, "apo");
}

#[test]
fn broken_capture_registration_runs_path_u_once_in_the_console_session() {
    let mut probe = mic_probe(&microphone().id);
    probe.com_ok = false;
    let mut h = capture_harness_with(vec![speakers(), microphone()], AudioMode::Apo, probe);
    start_capture(&mut h);
    assert!(h.fake().capture_removed_clsid.is_empty());
    outlast_the_confirmation(&mut h);
    assert_eq!(
        h.fake().capture_removed_clsid,
        vec![microphone().id.clone()]
    );
    assert!(h.engine.capture_load_failed());
    let snapshot = h.engine.capture_status_snapshot();
    assert_eq!(snapshot.state, "not_loaded");
    assert!(snapshot.load_failed);

    // Outside the console session nothing is removed.
    let mut probe = mic_probe(&microphone().id);
    probe.com_ok = false;
    let mut h = capture_harness_with(vec![speakers(), microphone()], AudioMode::Apo, probe);
    h.fake().console = false;
    start_capture(&mut h);
    outlast_the_confirmation(&mut h);
    assert!(h.fake().capture_removed_clsid.is_empty());

    // A listed microphone missing its context key is a broken registration: path U removes the
    // CLSID on that microphone; a healthy probe resets the one-attempt flag so a later break is a
    // new episode that removes again.
    let mut probe = mic_probe(&microphone().id);
    probe.registered.clear();
    probe.missing_context = vec![microphone().id.clone()];
    probe.selected = Some(SelectedMicrophone::Eligible { registered: false });
    let mut h = capture_harness_with(vec![speakers(), microphone()], AudioMode::Apo, probe);
    h.fake().capture_remove_succeeds = true;
    start_capture(&mut h);
    outlast_the_confirmation(&mut h);
    assert_eq!(
        h.fake().capture_removed_clsid,
        vec![microphone().id.clone()],
        "missing context key is removed by path U"
    );
    assert!(h.engine.capture_load_failed());
    // The fake removal updates listed/registered/missing_context; deliver a healthy probe and
    // let the periodic probe reset the attempt flag.
    h.fake().capture_probe = mic_probe(&microphone().id);
    h.tick(apo::APO_PROBE_PERIOD);
    assert!(!h.engine.capture_broken_removal_attempted);
    // Break it again (missing context): a second episode removes again.
    h.fake().capture_probe = mic_probe(&microphone().id);
    h.fake().capture_probe.registered.clear();
    h.fake().capture_probe.missing_context = vec![microphone().id.clone()];
    h.fake().capture_probe.selected = Some(SelectedMicrophone::Eligible { registered: false });
    h.engine.capture_load_failed.clear();
    outlast_the_confirmation(&mut h);
    assert_eq!(
        h.fake()
            .capture_removed_clsid
            .iter()
            .filter(|id| *id == &microphone().id)
            .count(),
        2
    );
}

fn start_hold(h: &mut Harness, token: u64) -> crossfx_core::apo::ApoCaptureBlob {
    h.send(UiToAudio::HoldCaptureApo { token, hold: true });
    let writes = take_capture_writes(h);
    assert!(
        writes.iter().any(|(_, blob)| !blob.engaged),
        "hold disengages the blob: {writes:?}"
    );
    writes
        .into_iter()
        .last()
        .map(|(_, blob)| blob)
        .expect("disengage blob")
}

fn hold_outcomes(h: &mut Harness) -> Vec<(u64, CaptureApoHoldOutcome)> {
    h.messages()
        .into_iter()
        .filter_map(|message| match message {
            AudioToUi::CaptureApoHold { token, outcome } => Some((token, outcome)),
            _ => None,
        })
        .collect()
}

#[test]
fn capture_hold_requires_a_new_lock_and_confirms_in_use_or_unconfirmed() {
    let mut h = capture_harness();
    start_capture(&mut h);
    let _ = take_capture_writes(&mut h);
    // The effect is processing with lock 5 before the hold.
    let written = h.fake().filetime;
    h.fake().capture_heartbeats.insert(
        microphone().id.clone(),
        heartbeat(ApoAckState::Processing, 1, 5, written),
    );
    let _off = start_hold(&mut h, 1);
    let outputs = hold_outcomes(&mut h);
    assert_eq!(outputs, vec![(1, CaptureApoHoldOutcome::Pending)]);
    assert!(!h.engine.capture_session.engaged);
    assert!(h.engine.capture_hold.is_some());

    // Old lock still processing at the bound -> MicrophoneInUse; no re-engage during the hold.
    for _ in 0..12 {
        h.tick(Duration::from_millis(200));
    }
    let outputs = hold_outcomes(&mut h);
    assert_eq!(
        outputs.last(),
        Some(&(1, CaptureApoHoldOutcome::MicrophoneInUse))
    );
    assert!(!h.engine.capture_session.engaged);
    h.tick(Duration::from_secs(2));
    assert!(
        h.fake()
            .capture_writes
            .iter()
            .all(|(_, blob)| !blob.engaged)
    );

    // Release re-engages exactly once.
    h.send(UiToAudio::HoldCaptureApo {
        token: 1,
        hold: false,
    });
    let writes = take_capture_writes(&mut h);
    let engaged: Vec<_> = writes.iter().filter(|(_, blob)| blob.engaged).collect();
    assert_eq!(engaged.len(), 1, "{writes:?}");
    assert!(h.engine.capture_session.engaged);
    assert_eq!(
        hold_outcomes(&mut h).last(),
        Some(&(1, CaptureApoHoldOutcome::Released))
    );

    // New lock and non-processing ack confirm the next hold.
    let off = start_hold(&mut h, 2);
    let ack = heartbeat(
        ApoAckState::PassThrough,
        off.generation,
        6,
        h.fake().filetime,
    );
    h.fake()
        .capture_heartbeats
        .insert(microphone().id.clone(), ack);
    h.tick(Duration::from_millis(200));
    assert_eq!(
        hold_outcomes(&mut h)
            .iter()
            .rev()
            .find(|(token, _)| *token == 2),
        Some(&(2, CaptureApoHoldOutcome::Confirmed))
    );
    h.send(UiToAudio::HoldCaptureApo {
        token: 2,
        hold: false,
    });
    let writes = take_capture_writes(&mut h);
    assert_eq!(writes.iter().filter(|(_, blob)| blob.engaged).count(), 1);
    assert!(h.engine.capture_session.engaged);

    // No fresh ack/new lock at all within the bound -> CouldNotConfirm.
    let _ = start_hold(&mut h, 3);
    h.fake().capture_heartbeats.clear();
    for _ in 0..12 {
        h.tick(Duration::from_millis(200));
    }
    assert_eq!(
        hold_outcomes(&mut h)
            .iter()
            .rev()
            .find(|(token, _)| *token == 3),
        Some(&(3, CaptureApoHoldOutcome::CouldNotConfirm))
    );
    // A stale-token release is ignored and the blob stays disengaged.
    h.send(UiToAudio::HoldCaptureApo {
        token: 99,
        hold: false,
    });
    assert!(!h.engine.capture_session.engaged);
    assert!(h.engine.capture_hold.is_some());
    // The right release re-engages exactly once.
    h.send(UiToAudio::HoldCaptureApo {
        token: 3,
        hold: false,
    });
    let writes = take_capture_writes(&mut h);
    assert_eq!(writes.iter().filter(|(_, blob)| blob.engaged).count(), 1);
    assert!(h.engine.capture_session.engaged);
}

#[test]
fn capture_calibration_measurement_uses_a_real_capture_only_stream_in_raw_and_after_hold() {
    // RAW-capable microphone: viewing the meters' KeepInputAwake alone never opens the capture
    // stream; the wizard's CaptureMeasurement(true) opens a capture-only RAW stream, the blob
    // stays engaged, and CaptureMeasurement(false) closes it.
    let mut probe = mic_probe(&microphone().id);
    probe.raw_supported = Some(true);
    let mut h = capture_harness_with(vec![speakers(), microphone()], AudioMode::Apo, probe);
    h.fake().mic_raw = Some(true);
    start_capture(&mut h);
    let _ = take_capture_writes(&mut h);
    h.forget();
    h.send(UiToAudio::KeepInputAwake(true));
    assert!(
        h.engine.lanes.input.stream.is_none(),
        "viewing the microphone meters (KeepInputAwake alone) must not open the capture stream"
    );
    assert!(
        !h.did()
            .iter()
            .any(|did| matches!(did, Did::Started(IN, ..))),
        "no capture stream was started for the meters: {:?}",
        h.did()
    );
    h.send(UiToAudio::CaptureMeasurement(true));
    {
        let stream = h
            .engine
            .lanes
            .input
            .stream
            .as_ref()
            .expect("calibration measurement stream");
        let plan = stream.plan();
        assert!(plan.capture_only);
        assert_eq!(plan.capture, microphone().id);
        assert!(plan.render.is_empty());
        assert_eq!(plan.raw_override, Some(true));
        assert_eq!(stream.opened().raw, Some(true));
    }
    assert!(
        h.did()
            .iter()
            .any(|did| matches!(did, Did::Started(IN, id, render) if id == &microphone().id && render.is_empty())),
        "the real capture-only stream was started: {:?}",
        h.did()
    );
    let writes = take_capture_writes(&mut h);
    assert!(
        writes.iter().all(|(_, blob)| blob.engaged) && h.engine.capture_session.engaged,
        "RAW measurement leaves the capture blob engaged: {writes:?}"
    );
    assert!(
        writes.last().is_none_or(|(_, blob)| !blob.meters),
        "the live meters give way to the measurement: {writes:?}"
    );
    h.send(UiToAudio::CaptureMeasurement(false));
    assert!(h.engine.lanes.input.stream.is_none());
    assert!(
        h.did().iter().any(|did| matches!(did, Did::Stopped(IN, _))),
        "the measurement stream was closed: {:?}",
        h.did()
    );
    h.send(UiToAudio::KeepInputAwake(false));

    // Non-RAW microphone: KeepInputAwake and CaptureMeasurement alone open nothing; the hold
    // disengages the blob, the capture stream opens forced non-RAW, and release closes it and
    // re-engages the blob once.
    let mut probe = mic_probe(&microphone().id);
    probe.raw_supported = Some(false);
    let mut h = capture_harness_with(vec![speakers(), microphone()], AudioMode::Apo, probe);
    h.fake().mic_raw = Some(false);
    start_capture(&mut h);
    let _ = take_capture_writes(&mut h);
    h.forget();
    h.send(UiToAudio::KeepInputAwake(true));
    h.send(UiToAudio::CaptureMeasurement(true));
    assert!(
        h.engine.lanes.input.stream.is_none(),
        "without a hold the non-RAW measurement must not open the microphone"
    );
    h.send(UiToAudio::HoldCaptureApo {
        token: 7,
        hold: true,
    });
    let writes = take_capture_writes(&mut h);
    assert!(writes.iter().any(|(_, blob)| !blob.engaged));
    h.tick(Duration::from_millis(200));
    {
        let stream = h
            .engine
            .lanes
            .input
            .stream
            .as_ref()
            .expect("non-RAW calibration measurement stream");
        let plan = stream.plan();
        assert!(plan.capture_only);
        assert_eq!(plan.capture, microphone().id);
        assert_eq!(plan.raw_override, Some(false));
        assert_eq!(stream.opened().raw, Some(false));
    }
    assert!(!h.engine.capture_session.engaged);
    h.send(UiToAudio::HoldCaptureApo {
        token: 7,
        hold: false,
    });
    assert!(h.engine.lanes.input.stream.is_none());
    let writes = take_capture_writes(&mut h);
    assert_eq!(
        writes.iter().filter(|(_, blob)| blob.engaged).count(),
        1,
        "releasing the hold closes the measurement and re-engages once: {writes:?}"
    );
    assert!(h.engine.capture_session.engaged);
    h.send(UiToAudio::CaptureMeasurement(false));
    h.send(UiToAudio::KeepInputAwake(false));

    // A measurement stream that ends on its own answers CouldNotConfirm and leaves the hold
    // release path intact (exactly one re-engage on release).
    let mut probe = mic_probe(&microphone().id);
    probe.raw_supported = Some(false);
    let mut h = capture_harness_with(vec![speakers(), microphone()], AudioMode::Apo, probe);
    start_capture(&mut h);
    let _ = take_capture_writes(&mut h);
    h.send(UiToAudio::KeepInputAwake(true));
    h.send(UiToAudio::CaptureMeasurement(true));
    let _off = start_hold(&mut h, 11);
    h.tick(Duration::from_millis(200));
    assert!(h.engine.lanes.input.stream.is_some());
    h.engine.on_capture_measurement_ended();
    assert_eq!(
        hold_outcomes(&mut h).last(),
        Some(&(11, CaptureApoHoldOutcome::CouldNotConfirm))
    );
    h.send(UiToAudio::HoldCaptureApo {
        token: 11,
        hold: false,
    });
    let writes = take_capture_writes(&mut h);
    assert_eq!(writes.iter().filter(|(_, blob)| blob.engaged).count(), 1);
    h.send(UiToAudio::CaptureMeasurement(false));
    h.send(UiToAudio::KeepInputAwake(false));
}

/// The wizard's measurement has no echo canceller in its plan. The rule that follows the canceller's
/// far device for the lane's own stream took it for one with the wrong device: it was restarted half
/// a second after it began and at every beat from then on, and the wizard said that the microphone
/// delivered no signal.
#[test]
fn the_calibration_measurement_runs_on_while_echo_cancelling_is_on() {
    for raw in [true, false] {
        let mut probe = mic_probe(&microphone().id);
        probe.raw_supported = Some(raw);
        let mut h = capture_harness_with(vec![speakers(), microphone()], AudioMode::Apo, probe);
        h.fake().mic_raw = Some(raw);
        start_capture(&mut h);
        h.send(UiToAudio::KeepInputAwake(true));
        h.send(UiToAudio::CaptureMeasurement(true));
        if !raw {
            let _ = start_hold(&mut h, 21);
        }
        h.tick(Duration::from_millis(200));
        let measures = |h: &Harness| {
            let stream = h.engine.lanes.input.stream.as_ref();
            stream.is_some_and(|stream| stream.plan().capture_only)
        };
        let moves = |h: &Harness| -> Vec<Did> {
            let moved = |did: &Did| matches!(did, Did::Started(IN, ..) | Did::Stopped(IN, _));
            h.did().into_iter().filter(moved).collect()
        };
        assert!(measures(&h), "the measurement began: raw {raw}");
        assert!(h.engine.echo_cancel && h.engine.echo_plan().is_some());
        h.forget();
        // The wizard's three phases and then some.
        for _ in 0..80 {
            h.tick(Duration::from_millis(200));
        }
        assert_eq!(moves(&h), [], "raw {raw}");
        // Nor does the switch, changed meanwhile, begin it anew.
        h.send(UiToAudio::SetEchoCancel(false));
        h.send(UiToAudio::SetEchoCancel(true));
        h.tick(Duration::from_millis(200));
        assert_eq!(moves(&h), [], "raw {raw}, after the switch");
        assert!(measures(&h), "it still runs: raw {raw}");

        // The PC's sound takes the microphone off the effect: that ends the measurement, once.
        h.send(UiToAudio::SetPcSoundInMic(true));
        for _ in 0..20 {
            h.tick(Duration::from_millis(200));
        }
        assert_eq!(moves(&h).len(), 1, "raw {raw}: {:?}", moves(&h));
        assert!(!measures(&h));
    }
}

#[test]
fn capture_calibration_retry_after_open_failure_opens_again() {
    // RAW: a failed measurement open is cleared by the end of the run and a new request.
    let mut probe = mic_probe(&microphone().id);
    probe.raw_supported = Some(true);
    let mut h = capture_harness_with(vec![speakers(), microphone()], AudioMode::Apo, probe);
    h.fake().mic_raw = Some(true);
    start_capture(&mut h);
    let _ = take_capture_writes(&mut h);
    h.send(UiToAudio::KeepInputAwake(true));
    h.fake().refuse_streams = true;
    h.send(UiToAudio::CaptureMeasurement(true));
    assert!(h.engine.lanes.input.stream.is_none());
    assert!(h.engine.capture_measurement_failed);
    h.fake().refuse_streams = false;
    h.send(UiToAudio::CaptureMeasurement(false));
    assert!(!h.engine.capture_measurement_failed);
    h.send(UiToAudio::CaptureMeasurement(true));
    assert!(
        h.engine
            .lanes
            .input
            .stream
            .as_ref()
            .is_some_and(|stream| stream.plan().capture_only && stream.opened().raw == Some(true)),
        "a retried RAW measurement opens after a previous open failure"
    );
    h.send(UiToAudio::CaptureMeasurement(false));
    h.send(UiToAudio::KeepInputAwake(false));

    // Non-RAW: after an open failure aborted hold 1, a new hold (Retry) resets the failure and
    // opens the capture stream instead of aborting as CouldNotConfirm immediately.
    let mut probe = mic_probe(&microphone().id);
    probe.raw_supported = Some(false);
    let mut h = capture_harness_with(vec![speakers(), microphone()], AudioMode::Apo, probe);
    h.fake().mic_raw = Some(false);
    start_capture(&mut h);
    let _ = take_capture_writes(&mut h);
    h.send(UiToAudio::KeepInputAwake(true));
    h.send(UiToAudio::CaptureMeasurement(true));
    h.fake().refuse_streams = true;
    h.send(UiToAudio::HoldCaptureApo {
        token: 1,
        hold: true,
    });
    h.tick(Duration::from_millis(200));
    assert!(h.engine.lanes.input.stream.is_none());
    assert!(h.engine.capture_measurement_failed);
    assert_eq!(
        hold_outcomes(&mut h).last(),
        Some(&(1, CaptureApoHoldOutcome::Released))
    );
    h.fake().refuse_streams = false;
    h.send(UiToAudio::HoldCaptureApo {
        token: 2,
        hold: true,
    });
    assert!(!h.engine.capture_measurement_failed);
    assert!(
        h.engine.lanes.input.stream.as_ref().is_some_and(
            |stream| stream.plan().capture_only && stream.plan().raw_override == Some(false)
        ),
        "a new hold after a failed open opens the non-RAW measurement stream"
    );
    assert!(
        !hold_outcomes(&mut h)
            .iter()
            .any(|(token, outcome)| *token == 2 && *outcome == CaptureApoHoldOutcome::Released),
        "the retried hold is not aborted as CouldNotConfirm: {:?}",
        hold_outcomes(&mut h)
    );
    h.send(UiToAudio::HoldCaptureApo {
        token: 2,
        hold: false,
    });
    h.send(UiToAudio::CaptureMeasurement(false));
    h.send(UiToAudio::KeepInputAwake(false));
}

#[test]
fn capture_failed_disengage_write_is_retried_until_it_succeeds() {
    let mut h = capture_harness();
    start_capture(&mut h);
    let _ = take_capture_writes(&mut h);
    h.fake().capture_write_error = Some("CAPX busy".to_owned());
    let attempts = h.fake().capture_write_attempts;
    h.send(UiToAudio::SetAsDefault {
        direction: IN,
        want: false,
    });
    assert!(
        take_capture_writes(&mut h).is_empty(),
        "the failed disengaged write is not recorded"
    );
    assert!(h.fake().capture_write_attempts > attempts);
    assert!(!h.engine.capture_session.engaged);
    assert_eq!(h.engine.capture_disengage_retry, vec![microphone().id]);
    // No retry before the 200 ms cadence; a retry while still failing stays queued.
    let attempts = h.fake().capture_write_attempts;
    h.tick(Duration::from_millis(199));
    assert_eq!(h.fake().capture_write_attempts, attempts);
    h.tick(Duration::from_millis(1));
    assert!(h.fake().capture_write_attempts > attempts);
    assert_eq!(h.engine.capture_disengage_retry, vec![microphone().id]);
    assert_eq!(
        hold_outcomes(&mut h),
        Vec::new(),
        "no calibration hold messages for a plain disengage"
    );
    // The error clears: the next retry writes the disengaged blob and empties the queue.
    h.fake().capture_write_error = None;
    h.tick(Duration::from_millis(200));
    let retried = take_capture_writes(&mut h);
    assert!(
        retried
            .iter()
            .any(|(id, blob)| id == &microphone().id && !blob.engaged),
        "the disengaged blob was written on retry: {retried:?}"
    );
    assert!(h.engine.capture_disengage_retry.is_empty());
    assert!(h.engine.capture_disengage_retry_at.is_none());
    let attempts = h.fake().capture_write_attempts;
    h.tick(Duration::from_millis(200));
    assert_eq!(h.fake().capture_write_attempts, attempts);
}

#[test]
fn capture_restart_pending_is_unusable_until_a_positive_heartbeat_and_suppresses_path_u() {
    let mut probe = mic_probe(&microphone().id);
    probe.restart_pending = true;
    probe.com_ok = false;
    let mut h = capture_harness_with(vec![speakers(), microphone()], AudioMode::Apo, probe);
    start_capture(&mut h);
    assert!(
        h.fake().capture_writes.is_empty(),
        "a pending add is not engaged"
    );
    assert!(
        h.fake().capture_removed_clsid.is_empty(),
        "restart_pending suppresses path U even with a broken COM probe"
    );
    assert_eq!(h.fake().capture_shared_probes_asked, 0);
    let snapshot = h.engine.capture_status_snapshot();
    assert_eq!(snapshot.path, "none");
    assert_eq!(snapshot.state, "restart_pending");
    assert!(!snapshot.engaged);

    // A fresh processing heartbeat proves the listed effect already loaded; the next probe
    // clears the pending state, engages the blob and reports path apo.
    let hb = heartbeat(ApoAckState::Processing, 1, 4, h.fake().filetime);
    h.fake()
        .capture_heartbeats
        .insert(microphone().id.clone(), hb);
    // The registration/COM itself is healthy again; only the stale pending flag remained.
    h.fake().capture_probe.com_ok = true;
    h.send(UiToAudio::RefreshApo);
    assert!(
        h.fake().capture_writes.iter().any(|(_, blob)| blob.engaged),
        "positive heartbeat clears the pending flag and engages: {:?}",
        h.fake().capture_writes
    );
    let snapshot = h.engine.capture_status_snapshot();
    assert_eq!(snapshot.path, "apo");
    assert!(snapshot.engaged);
}

#[test]
fn capture_exclusive_or_preengaged_streams_never_trigger_the_load_watchdog() {
    // Exclusive-mode starts (shared probe says Exclusive) and an unavailable shared-mode
    // Initialize-only probe (Unavailable: never a verdict) are never counted.
    for shared in [
        capture_apo::SharedCaptureProbe::Exclusive,
        capture_apo::SharedCaptureProbe::Unavailable,
    ] {
        let mut h = capture_harness();
        h.fake().capture_shared_probe = shared;
        start_capture(&mut h);
        let _ = take_capture_writes(&mut h);
        fresh_graph_without_heartbeat(&mut h);
        fresh_graph_without_heartbeat(&mut h);
        assert!(h.fake().capture_removed_clsid.is_empty(), "{shared:?}");
        assert_eq!(h.fake().capture_shared_probes_asked, 2, "{shared:?}");
        assert!(!h.engine.capture_load_failed(), "{shared:?}");
    }

    // A fresh pass-through heartbeat before any graph is load evidence: no negative verdict
    // even after two fresh graphs without further heartbeats.
    let mut h = capture_harness();
    start_capture(&mut h);
    let _ = take_capture_writes(&mut h);
    let hb = heartbeat(ApoAckState::PassThrough, 1, 4, h.fake().filetime);
    h.fake()
        .capture_heartbeats
        .insert(microphone().id.clone(), hb);
    h.tick(Duration::from_millis(200));
    assert!(h.engine.capture_load_evidence);
    fresh_graph_without_heartbeat(&mut h);
    fresh_graph_without_heartbeat(&mut h);
    assert!(h.fake().capture_removed_clsid.is_empty());
    assert!(!h.engine.capture_load_failed());
}

#[test]
fn capture_hold_accepts_disengaged_and_terminal_acks_and_ignores_a_second_token() {
    let mut h = capture_harness();
    start_capture(&mut h);
    let _ = take_capture_writes(&mut h);
    let off = start_hold(&mut h, 21);
    // A second hold token while the first is active is ignored, as is its release.
    h.send(UiToAudio::HoldCaptureApo {
        token: 22,
        hold: true,
    });
    assert!(
        !hold_outcomes(&mut h)
            .iter()
            .any(|(token, outcome)| *token == 22 && *outcome == CaptureApoHoldOutcome::Pending),
        "a second token must not overwrite the active hold"
    );
    h.send(UiToAudio::HoldCaptureApo {
        token: 22,
        hold: false,
    });
    assert!(
        !hold_outcomes(&mut h).iter().any(|(token, _)| *token == 22),
        "a foreign release is ignored"
    );
    assert!(h.engine.capture_hold.is_some());
    // The real DLL answers Disengaged for a disengaged blob: accepted like PassThrough.
    let ack = heartbeat(
        ApoAckState::Disengaged,
        off.generation,
        9,
        h.fake().filetime,
    );
    h.fake()
        .capture_heartbeats
        .insert(microphone().id.clone(), ack);
    h.tick(Duration::from_millis(200));
    assert_eq!(
        hold_outcomes(&mut h)
            .iter()
            .rev()
            .find(|(token, _)| *token == 21),
        Some(&(21, CaptureApoHoldOutcome::Confirmed))
    );
    h.send(UiToAudio::HoldCaptureApo {
        token: 21,
        hold: false,
    });
    let writes = take_capture_writes(&mut h);
    assert_eq!(writes.iter().filter(|(_, blob)| blob.engaged).count(), 1);

    // A terminal loaded state (out_of_memory / unsupported_format / reference_format) also
    // confirms the disengage: the effect loaded and is not processing.
    let off = start_hold(&mut h, 23);
    let ack = heartbeat(
        ApoAckState::UnsupportedFormat,
        off.generation,
        10,
        h.fake().filetime,
    );
    h.fake()
        .capture_heartbeats
        .insert(microphone().id.clone(), ack);
    h.tick(Duration::from_millis(200));
    assert_eq!(
        hold_outcomes(&mut h)
            .iter()
            .rev()
            .find(|(token, _)| *token == 23),
        Some(&(23, CaptureApoHoldOutcome::Confirmed))
    );
    h.send(UiToAudio::HoldCaptureApo {
        token: 23,
        hold: false,
    });
}

fn mic2() -> Endpoint {
    endpoint(
        "{0.0.1.00000000}.{d9e8f7a6}",
        IN,
        "Второй микрофон (USB Audio)",
        "Микрофон",
        "USB Audio",
    )
}

#[test]
fn capture_microphone_switch_disengages_old_and_engages_new() {
    let second = mic2();
    let mut h = capture_harness_with(
        vec![speakers(), microphone(), second.clone()],
        AudioMode::Apo,
        mic_probe(&microphone().id),
    );
    start_capture(&mut h);
    let first = take_capture_writes(&mut h);
    assert_eq!(
        first.last().map(|(id, _)| id.as_str()),
        Some(microphone().id.as_str())
    );
    assert!(first.last().is_some_and(|(_, blob)| blob.engaged));
    // Switch: the probe now names the second microphone as selected and registered.
    h.fake().capture_probe = mic_probe(&second.id);
    h.fake().capture_probe.selected = Some(SelectedMicrophone::Eligible { registered: true });
    h.send(UiToAudio::SelectDevice {
        node_name: second.id.clone(),
        direction: IN,
    });
    let writes = take_capture_writes(&mut h);
    assert!(
        writes
            .iter()
            .any(|(id, blob)| id == &microphone().id && !blob.engaged),
        "the old microphone is disengaged: {writes:?}"
    );
    assert!(
        writes
            .iter()
            .any(|(id, blob)| id == &second.id && blob.engaged),
        "the new microphone is engaged: {writes:?}"
    );
    let snapshot = h.engine.capture_status_snapshot();
    assert_eq!(snapshot.path, "apo");
    assert_eq!(snapshot.endpoint.as_deref(), Some(second.id.as_str()));
    assert!(h.engine.capture_session.engaged);
    assert_eq!(
        h.engine.capture_session.active_endpoint.as_deref(),
        Some(second.id.as_str())
    );
}

#[test]
fn capture_follows_the_default_microphone_when_no_microphone_was_picked() {
    let second = mic2();
    let mut h = harness_with(
        vec![speakers(), microphone(), second.clone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            audio_mode: AudioMode::Apo,
            input_device: String::new(),
            ..StartOptions::default()
        },
    );
    h.fake().apo_probe = render_probe(&[speakers().id.as_str()]);
    h.fake().capture_probe = mic_probe(&microphone().id);
    h.start();
    // Enable the microphone lane, then forget the explicit pick: with no remembered name the
    // capture path follows the system's default microphone.
    h.send(UiToAudio::SetEchoCancel(true));
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id.clone(),
        direction: IN,
    });
    h.engine.memory.input.user_selected.clear();
    h.tick(apo::APO_PROBE_PERIOD);
    let first = take_capture_writes(&mut h);
    assert!(
        first
            .last()
            .is_some_and(|(id, blob)| id == &microphone().id && blob.engaged),
        "the followed default microphone is engaged: {first:?}"
    );
    assert_eq!(
        h.engine.capture_probe.selected_id.as_deref(),
        Some(microphone().id.as_str())
    );
    // The system default changes to the second microphone (following the default, no pick).
    h.fake().defaults.input = all_roles(&second.id);
    h.fake().capture_probe = mic_probe(&second.id);
    for role in Role::ALL {
        h.event(Event::DefaultChanged {
            direction: IN,
            role,
            id: Some(second.id.clone()),
        });
    }
    h.tick(apo::APO_PROBE_PERIOD);
    let writes = take_capture_writes(&mut h);
    assert!(
        writes
            .iter()
            .any(|(id, blob)| id == &microphone().id && !blob.engaged),
        "the old followed microphone is disengaged: {writes:?}"
    );
    assert!(
        writes
            .iter()
            .any(|(id, blob)| id == &second.id && blob.engaged),
        "the new followed default is engaged: {writes:?}"
    );
    assert_eq!(
        h.engine.capture_status_snapshot().endpoint.as_deref(),
        Some(second.id.as_str())
    );
}

#[test]
fn capture_console_loss_disengages_and_sac_still_runs_broken_path_u() {
    // Leaving the console session disengages the capture blob.
    let mut h = capture_harness();
    start_capture(&mut h);
    let first = take_capture_writes(&mut h);
    assert!(first.last().is_some_and(|(_, blob)| blob.engaged));
    h.fake().console = false;
    h.event(Event::Console);
    let writes = take_capture_writes(&mut h);
    assert!(
        writes
            .iter()
            .any(|(id, blob)| id == &microphone().id && !blob.engaged),
        "console loss disengages the capture blob: {writes:?}"
    );
    assert!(!h.engine.capture_session.engaged);
    assert_ne!(h.engine.capture_status_snapshot().path, "apo");

    // Smart App Control is a broken registration reason: path U still removes our CLSID
    // (as for render; it is not gated on !smart_app_control), and reports smart_app_control.
    let mut probe = mic_probe(&microphone().id);
    probe.smart_app_control = true;
    probe.com_ok = false;
    let mut h = capture_harness_with(vec![speakers(), microphone()], AudioMode::Apo, probe);
    start_capture(&mut h);
    outlast_the_confirmation(&mut h);
    assert_eq!(
        h.fake().capture_removed_clsid,
        vec![microphone().id.clone()],
        "SAC does not disable the broken-registration path U"
    );
    assert!(h.engine.capture_load_failed());
    let snapshot = h.engine.capture_status_snapshot();
    assert_eq!(snapshot.path, "none");
    assert_eq!(snapshot.state, "smart_app_control");

    // A pending add is never removed by path U, even under SAC.
    let mut probe = mic_probe(&microphone().id);
    probe.smart_app_control = true;
    probe.com_ok = false;
    probe.restart_pending = true;
    let mut h = capture_harness_with(vec![speakers(), microphone()], AudioMode::Apo, probe);
    start_capture(&mut h);
    outlast_the_confirmation(&mut h);
    assert!(h.fake().capture_removed_clsid.is_empty());
    assert!(h.fake().capture_writes.is_empty());
    // SAC is the honest public reason while the pending flag still suppresses path U.
    assert_eq!(
        h.engine.capture_status_snapshot().state,
        "smart_app_control"
    );
}

// ---- 1.2.1: input path independent of the output mode and cable plan -------------------------

fn capture_harness_with_input(
    endpoints: Vec<Endpoint>,
    mode: AudioMode,
    input_mode: crossfx_core::AudioInputMode,
    probe: capture_apo::CaptureProbe,
) -> Harness {
    let mut h = harness_with(
        endpoints,
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            audio_mode: mode,
            audio_input_mode: input_mode,
            ..StartOptions::default()
        },
    );
    h.fake().apo_probe = render_probe(&[speakers().id.as_str()]);
    h.fake().capture_probe = probe;
    h
}

fn install_our_driver_scan(h: &mut Harness) {
    use super::super::driver::tests::{our_devnode, setup_install};
    h.fake().scan = super::super::driver::Scan {
        devnodes: vec![our_devnode()],
        install: setup_install(),
    };
}

fn select_microphone(h: &mut Harness) {
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id.clone(),
        direction: IN,
    });
}

#[test]
fn explicit_apo_input_stays_engaged_across_output_apo_cable_and_driver_modes() {
    use super::super::driver::tests::our_fxsound;
    let [cable_in, cable_out] = cable();
    let mut h = capture_harness_with_input(
        vec![speakers(), our_fxsound(), microphone(), cable_in, cable_out],
        AudioMode::Apo,
        crossfx_core::AudioInputMode::Apo,
        mic_probe(&microphone().id),
    );
    install_our_driver_scan(&mut h);
    h.start();
    select_microphone(&mut h);
    let writes = take_capture_writes(&mut h);
    assert!(
        writes
            .last()
            .is_some_and(|(id, blob)| id == &microphone().id && blob.engaged),
        "{writes:?}"
    );
    assert!(h.engine.capture_session.engaged);
    for (mode, expected) in [
        (AudioMode::Cable, Entry::Cable),
        (AudioMode::FxsoundCrossfx, Entry::FxsoundCrossfx),
        (AudioMode::Apo, Entry::Apo),
    ] {
        h.send(UiToAudio::SetAudioMode(mode.clone()));
        h.tick(apo::APO_PROBE_PERIOD);
        let output = h.engine.mode.clone().expect("resolved");
        assert_eq!(output.effective, Some(expected), "{mode:?}");
        assert_eq!(
            h.engine.capture_status_snapshot().path,
            "apo",
            "explicit APO input stays with output {mode:?}"
        );
        assert!(
            h.engine.capture_session.engaged,
            "capture stays engaged with output {mode:?}"
        );
        let writes = take_capture_writes(&mut h);
        assert!(
            !writes.iter().any(|(_, blob)| !blob.engaged),
            "no capture disengage when output changes to {mode:?}: {writes:?}"
        );
        let input = h
            .messages()
            .into_iter()
            .rev()
            .find_map(|message| match message {
                AudioToUi::AudioInput(resolution) => Some(resolution),
                _ => None,
            })
            .expect("input resolution published");
        assert_eq!(input.path, crossfx_core::audio_mode::InputPath::Apo);
        assert_eq!(
            input.effective,
            Some(crossfx_core::audio_mode::InputEntry::Apo)
        );
    }
    // The driver output did not take the microphone lane either.
    assert!(h.engine.lanes.input.stream.is_none());
}

#[test]
fn auto_input_runs_the_cable_and_turns_off_while_the_output_takes_the_only_cable() {
    use super::super::driver::tests::our_fxsound;
    let [cable_in, cable_out] = cable();
    let mut h = capture_harness_with_input(
        vec![
            speakers(),
            our_fxsound(),
            microphone(),
            cable_in,
            cable_out.clone(),
        ],
        AudioMode::Auto,
        crossfx_core::AudioInputMode::Auto,
        mic_probe(&microphone().id),
    );
    install_our_driver_scan(&mut h);
    h.start();
    select_microphone(&mut h);
    // Driver output (non-APO), cable free: auto runs the ordinary cable lane.
    assert_eq!(
        h.engine.mode.as_ref().and_then(|m| m.effective),
        Some(Entry::FxsoundCrossfx)
    );
    assert_eq!(h.engine.capture_status_snapshot().path, "cable");
    assert_eq!(
        h.engine
            .lanes
            .input
            .virtual_device
            .as_ref()
            .and_then(|device| device.capture.clone()),
        Some(cable_out.id.clone())
    );
    // The microphone lane opens once something records from the cable.
    h.record_from(&cable_out.id);
    assert!(
        h.engine.lanes.input.stream.is_some(),
        "input cable stream runs"
    );
    assert!(take_capture_writes(&mut h).is_empty());
    // Output APO frees the cable; auto still chooses the free cable (1.2.0 cable wins).
    h.send(UiToAudio::SetAudioMode(AudioMode::Apo));
    h.tick(apo::APO_PROBE_PERIOD);
    assert_eq!(
        h.engine.mode.as_ref().and_then(|m| m.effective),
        Some(Entry::Apo)
    );
    assert_eq!(h.engine.capture_status_snapshot().path, "cable");
    assert!(h.engine.lanes.input.stream.is_some());
    assert!(take_capture_writes(&mut h).is_empty());
    // Output cable takes the only cable: auto needs a second one and never turns to the APO.
    h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
    h.tick(apo::APO_PROBE_PERIOD);
    assert_eq!(
        h.engine.mode.as_ref().and_then(|m| m.effective),
        Some(Entry::Cable)
    );
    let snapshot = h.engine.capture_status_snapshot();
    assert_eq!(snapshot.path, "none");
    assert_eq!(snapshot.state, "needs_second_cable");
    assert!(h.engine.lanes.input.virtual_device.is_none());
    assert!(!h.engine.capture_session.engaged);
    assert!(
        take_capture_writes(&mut h).is_empty(),
        "auto never engaged the APO"
    );
    // Output back on CrossFX's driver frees the cable: auto runs the cable again.
    h.send(UiToAudio::SetAudioMode(AudioMode::FxsoundCrossfx));
    h.tick(apo::APO_PROBE_PERIOD);
    assert_eq!(
        h.engine.mode.as_ref().and_then(|m| m.effective),
        Some(Entry::FxsoundCrossfx)
    );
    assert_eq!(h.engine.capture_status_snapshot().path, "cable");
    assert_eq!(
        h.engine
            .lanes
            .input
            .virtual_device
            .as_ref()
            .and_then(|device| device.capture.clone()),
        Some(cable_out.id.clone())
    );
    h.record_from(&cable_out.id);
    assert!(h.engine.lanes.input.stream.is_some());
    assert!(take_capture_writes(&mut h).is_empty());
}

#[test]
fn auto_input_uses_capture_apo_only_with_an_apo_output_and_yields_to_the_original() {
    use super::super::driver::tests::our_fxsound;
    let mut h = capture_harness_with_input(
        vec![speakers(), our_fxsound(), microphone()],
        AudioMode::Auto,
        crossfx_core::AudioInputMode::Auto,
        mic_probe(&microphone().id),
    );
    install_our_driver_scan(&mut h);
    h.start();
    select_microphone(&mut h);
    // Driver output with no cable: auto does not choose the capture APO.
    assert_eq!(
        h.engine.mode.as_ref().and_then(|m| m.effective),
        Some(Entry::FxsoundCrossfx)
    );
    let snapshot = h.engine.capture_status_snapshot();
    assert_eq!(snapshot.path, "none");
    assert_eq!(snapshot.state, "no_cable");
    assert!(!h.engine.capture_session.engaged);
    assert!(take_capture_writes(&mut h).is_empty());
    // Output APO: auto now chooses the registered capture APO.
    h.send(UiToAudio::SetAudioMode(AudioMode::Apo));
    h.tick(apo::APO_PROBE_PERIOD);
    assert_eq!(
        h.engine.mode.as_ref().and_then(|m| m.effective),
        Some(Entry::Apo)
    );
    assert_eq!(h.engine.capture_status_snapshot().path, "apo");
    assert!(h.engine.capture_session.engaged);
    let writes = take_capture_writes(&mut h);
    assert!(
        writes
            .iter()
            .any(|(id, blob)| id == &microphone().id && blob.engaged),
        "{writes:?}"
    );
    // The original FxSound running disengages the capture APO and warns with the APO wording.
    h.forget();
    h.fake().original = Some("FxSound.exe".to_owned());
    h.tick(Duration::from_secs(2));
    let writes = take_capture_writes(&mut h);
    assert!(
        writes
            .iter()
            .any(|(id, blob)| id == &microphone().id && !blob.engaged),
        "the original's start disengages the capture APO: {writes:?}"
    );
    assert!(!h.engine.capture_session.engaged);
    assert!(h.messages().iter().any(|message| matches!(
        message,
        AudioToUi::Warning { message, .. }
            if message == crate::APO_ORIGINAL_FXSOUND_RUNNING
    )));
    // When the original stops the capture APO engages again.
    h.fake().original = None;
    h.tick(Duration::from_secs(2));
    assert!(h.engine.capture_session.engaged);
    let _ = take_capture_writes(&mut h);
    // Switching the output off APO takes auto's capture APO away (no cable, non-APO output).
    h.send(UiToAudio::SetAudioMode(AudioMode::FxsoundCrossfx));
    h.tick(apo::APO_PROBE_PERIOD);
    assert_eq!(
        h.engine.mode.as_ref().and_then(|m| m.effective),
        Some(Entry::FxsoundCrossfx)
    );
    assert_eq!(h.engine.capture_status_snapshot().path, "none");
    assert_eq!(h.engine.capture_status_snapshot().state, "no_cable");
    assert!(!h.engine.capture_session.engaged);
    let writes = take_capture_writes(&mut h);
    assert!(
        writes
            .iter()
            .any(|(id, blob)| id == &microphone().id && !blob.engaged),
        "leaving APO output disengages auto's capture APO: {writes:?}"
    );
}

#[test]
fn explicit_apo_input_with_a_non_apo_output_warns_with_the_apo_original_text() {
    use super::super::driver::tests::our_fxsound;
    let mut h = capture_harness_with_input(
        vec![speakers(), our_fxsound(), microphone()],
        AudioMode::FxsoundCrossfx,
        crossfx_core::AudioInputMode::Apo,
        mic_probe(&microphone().id),
    );
    install_our_driver_scan(&mut h);
    h.start();
    select_microphone(&mut h);
    assert_eq!(
        h.engine.mode.as_ref().and_then(|m| m.effective),
        Some(Entry::FxsoundCrossfx)
    );
    assert_eq!(h.engine.capture_status_snapshot().path, "apo");
    assert!(h.engine.capture_session.engaged);
    let _ = take_capture_writes(&mut h);
    h.forget();
    h.fake().original = Some("FxSound.exe".to_owned());
    h.tick(Duration::from_secs(2));
    assert!(!h.engine.capture_session.engaged);
    let messages = h.messages();
    assert!(
        messages.iter().any(|message| matches!(
            message,
            AudioToUi::Warning { message, .. }
                if message == crate::APO_ORIGINAL_FXSOUND_RUNNING
        )),
        "non-APO output + APO input uses the APO wording: {messages:?}"
    );
    assert!(
        !messages.iter().any(|message| matches!(
            message,
            AudioToUi::Warning { message, .. }
                if message == crate::ORIGINAL_FXSOUND_RUNNING
        )),
        "{messages:?}"
    );
}

#[test]
fn explicit_cable_needs_a_free_cable_and_uses_a_second_cable_or_takes_the_freed_one() {
    use super::super::driver::tests::our_fxsound;
    // One cable, footprint on its twin render endpoint: explicit cable cannot use it and never
    // falls back to the capture APO.
    let [cable_in, cable_out] = cable();
    let mut h = capture_harness_with_input(
        vec![
            speakers(),
            our_fxsound(),
            microphone(),
            cable_in,
            cable_16ch(),
            cable_out,
        ],
        AudioMode::Cable,
        crossfx_core::AudioInputMode::Cable,
        mic_probe(&microphone().id),
    );
    install_our_driver_scan(&mut h);
    h.start();
    select_microphone(&mut h);
    assert_eq!(
        h.engine.mode.as_ref().and_then(|m| m.effective),
        Some(Entry::Cable)
    );
    let snapshot = h.engine.capture_status_snapshot();
    assert_eq!(snapshot.path, "none");
    assert_eq!(snapshot.state, "needs_second_cable");
    assert!(h.engine.lanes.input.stream.is_none());
    assert!(!h.engine.capture_session.engaged);
    assert!(
        take_capture_writes(&mut h).is_empty(),
        "explicit cable never takes APO"
    );
    // A second cable is installed: explicit cable runs through the second one, not the output's.
    let [cable2_in, cable2_out] = super::super::endpoints::tests::cable_2();
    h.fake().endpoints.push(cable2_in);
    h.fake().endpoints.push(cable2_out.clone());
    h.send(UiToAudio::RescanDevices);
    h.tick(apo::APO_PROBE_PERIOD);
    assert_eq!(h.engine.capture_status_snapshot().path, "cable");
    let output_capture = h
        .engine
        .lanes
        .output
        .virtual_device
        .as_ref()
        .and_then(|device| device.capture.clone());
    let input_capture = h
        .engine
        .lanes
        .input
        .virtual_device
        .as_ref()
        .and_then(|device| device.capture.clone());
    assert!(
        input_capture.is_some(),
        "the input stands on the second cable"
    );
    assert_eq!(input_capture, Some(cable2_out.id.clone()));
    assert_ne!(
        input_capture, output_capture,
        "output and input use different cables"
    );
    // The microphone lane opens once something records from the second cable.
    h.record_from(&cable2_out.id);
    assert!(h.engine.lanes.input.stream.is_some());
    assert!(
        take_capture_writes(&mut h).is_empty(),
        "still never the APO"
    );
    // A new input choice from the UI message: Auto with the second cable still runs a cable;
    // explicit cable keeps it; setting Apo explicitly with a free cable switches to the APO.
    h.send(UiToAudio::SetAudioInputMode(
        crossfx_core::AudioInputMode::Auto,
    ));
    assert_eq!(h.engine.capture_status_snapshot().path, "cable");
    assert!(take_capture_writes(&mut h).is_empty());
    h.send(UiToAudio::SetAudioInputMode(
        crossfx_core::AudioInputMode::Apo,
    ));
    assert_eq!(h.engine.capture_status_snapshot().path, "apo");
    assert!(h.engine.lanes.input.virtual_device.is_none());
    let writes = take_capture_writes(&mut h);
    assert!(
        writes
            .iter()
            .any(|(id, blob)| id == &microphone().id && blob.engaged),
        "explicit APO wins over a free cable: {writes:?}"
    );
    // Back to explicit cable: the capture APO disengages and the cable lane runs again.
    h.send(UiToAudio::SetAudioInputMode(
        crossfx_core::AudioInputMode::Cable,
    ));
    assert_eq!(h.engine.capture_status_snapshot().path, "cable");
    assert_eq!(
        h.engine
            .lanes
            .input
            .virtual_device
            .as_ref()
            .and_then(|device| device.capture.clone()),
        Some(cable2_out.id.clone())
    );
    h.record_from(&cable2_out.id);
    assert!(h.engine.lanes.input.stream.is_some());
    let writes = take_capture_writes(&mut h);
    assert!(
        writes
            .iter()
            .any(|(id, blob)| id == &microphone().id && !blob.engaged),
        "switching from explicit APO to explicit cable disengages the capture APO: {writes:?}"
    );
}

#[test]
fn side_specific_disengage_leaves_the_other_apo_engaged() {
    let mut h = capture_harness_with_input(
        vec![speakers(), microphone()],
        AudioMode::Apo,
        crossfx_core::AudioInputMode::Apo,
        mic_probe(&microphone().id),
    );
    h.start();
    select_microphone(&mut h);
    assert!(h.engine.apo_session.engaged, "render APO runs");
    assert!(h.engine.capture_session.engaged, "capture APO runs");
    let _ = take_capture_writes(&mut h);
    let _ = std::mem::take(&mut h.fake().apo_writes);
    // Removing the microphone side: capture disengages and stays suspended, render stays on.
    h.send(UiToAudio::DisengageApoInput);
    assert!(!h.engine.capture_session.engaged);
    assert!(h.engine.capture_suspended);
    assert!(
        take_capture_writes(&mut h)
            .iter()
            .any(|(id, blob)| id == &microphone().id && !blob.engaged)
    );
    assert!(h.engine.apo_session.engaged, "render APO is untouched");
    assert!(!h.engine.apo_suspended);
    assert!(
        !h.fake().apo_writes.iter().any(|(_, blob)| !blob.engaged),
        "no render disengage blob: {:?}",
        h.fake().apo_writes
    );
    // RefreshApo after the helper: capture returns; render never left.
    h.send(UiToAudio::RefreshApo);
    assert!(h.engine.capture_session.engaged);
    assert!(h.engine.apo_session.engaged);
    let _ = take_capture_writes(&mut h);
    let _ = std::mem::take(&mut h.fake().apo_writes);
    // Removing the output side: render disengages and stays suspended, capture stays on.
    h.send(UiToAudio::DisengageApoOutput);
    assert!(!h.engine.apo_session.engaged);
    assert!(h.engine.apo_suspended);
    assert!(h.engine.capture_session.engaged, "capture APO is untouched");
    assert!(!h.engine.capture_suspended);
    assert!(take_capture_writes(&mut h).is_empty());
    assert_eq!(
        h.engine.mode.as_ref().and_then(|m| m.effective),
        Some(Entry::Apo)
    );
}

#[test]
fn auto_input_follows_only_effective_or_setting_up_output_apo() {
    use super::super::driver::tests::our_fxsound;
    let mut h = capture_harness_with_input(
        vec![speakers(), our_fxsound(), microphone()],
        AudioMode::Apo,
        crossfx_core::AudioInputMode::Auto,
        mic_probe(&microphone().id),
    );
    install_our_driver_scan(&mut h);
    // Explicit output APO removed by the user: the output falls back to the driver. Auto input
    // must not choose or keep the capture APO without an APO output or a free cable.
    h.fake().apo_probe.facts.registered = false;
    h.fake().apo_probe.facts.registration_present = false;
    h.fake().apo_probe.facts.removed_by_user = true;
    h.fake().apo_probe.registered.clear();
    h.fake().apo_probe.listed.clear();
    h.start();
    select_microphone(&mut h);
    let output = h.engine.mode.clone().expect("resolved");
    assert_eq!(output.effective, Some(Entry::FxsoundCrossfx));
    assert_eq!(
        output.unavailable.map(|u| (u.entry, u.reason)),
        Some((Entry::Apo, crossfx_core::audio_mode::Reason::ApoNotSetUp))
    );
    let snapshot = h.engine.capture_status_snapshot();
    assert_eq!(snapshot.path, "none");
    assert_eq!(snapshot.state, "no_cable");
    assert!(!h.engine.capture_session.engaged);
    assert!(take_capture_writes(&mut h).is_empty());

    // The explicit APO choice while its set-up is still pending counts as an APO output for
    // auto input: the eligible microphone becomes the set-up target (never engaged directly).
    h.fake().apo_probe.facts.removed_by_user = false;
    let mut unregistered = mic_probe(&microphone().id);
    unregistered.selected = Some(SelectedMicrophone::Eligible { registered: false });
    unregistered.listed.clear();
    unregistered.registered.clear();
    h.fake().capture_probe = unregistered;
    h.tick(apo::APO_PROBE_PERIOD);
    let output = h.engine.mode.clone().expect("resolved");
    assert_eq!(
        output.unavailable.map(|u| (u.entry, u.reason)),
        Some((Entry::Apo, crossfx_core::audio_mode::Reason::ApoNotSetUp))
    );
    let snapshot = h.engine.capture_status_snapshot();
    assert_eq!(snapshot.path, "none");
    assert_eq!(snapshot.state, "not_set_up");
    assert!(!h.engine.capture_session.engaged);
    assert!(take_capture_writes(&mut h).is_empty());

    // Chosen APO waiting for its restart counts too (still the set-up target, never engaged).
    h.fake().apo_probe.facts.registered = true;
    h.fake().apo_probe.facts.registration_present = true;
    h.fake().apo_probe.facts.restart_pending = true;
    h.tick(apo::APO_PROBE_PERIOD);
    let output = h.engine.mode.clone().expect("resolved");
    assert_eq!(
        output.unavailable.map(|u| (u.entry, u.reason)),
        Some((Entry::Apo, crossfx_core::audio_mode::Reason::RestartPending))
    );
    let snapshot = h.engine.capture_status_snapshot();
    assert_eq!(snapshot.path, "none");
    assert_eq!(snapshot.state, "not_set_up");
    assert!(!h.engine.capture_session.engaged);
    assert!(take_capture_writes(&mut h).is_empty());

    // An APO output that falls back for another reason (here enhancements off) is not an APO
    // output for auto either, even when the microphone capture APO itself is registered.
    h.fake().apo_probe.facts.restart_pending = false;
    h.fake().apo_probe.facts.enhancements_off = true;
    h.fake().capture_probe = mic_probe(&microphone().id);
    h.tick(apo::APO_PROBE_PERIOD);
    let output = h.engine.mode.clone().expect("resolved");
    assert_eq!(
        output.unavailable.map(|u| (u.entry, u.reason)),
        Some((
            Entry::Apo,
            crossfx_core::audio_mode::Reason::EnhancementsDisabled
        ))
    );
    let snapshot = h.engine.capture_status_snapshot();
    assert_eq!(snapshot.path, "none");
    assert_eq!(snapshot.state, "no_cable");
    assert!(!h.engine.capture_session.engaged);
    assert!(take_capture_writes(&mut h).is_empty());
}

/// An APO machine with VB-CABLE, `inputs` its microphones, whose recording default is `default`
/// and whose settings save `saved` (a cable by its name there, with `is_cable`).
fn cabled_harness(inputs: &[Endpoint], default: &str, saved: &str, is_cable: bool) -> Harness {
    let mut endpoints = vec![speakers()];
    endpoints.extend(inputs.iter().cloned());
    let mut h = harness_with(
        endpoints,
        all_roles(&speakers().id),
        all_roles(default),
        &StartOptions {
            audio_mode: AudioMode::Apo,
            audio_input_mode: crossfx_core::AudioInputMode::Apo,
            input_device: saved.to_owned(),
            input_device_is_cable: is_cable,
            ..StartOptions::default()
        },
    );
    h.fake().apo_probe = render_probe(&[speakers().id.as_str()]);
    h.fake().capture_probe = mic_probe(&microphone().id);
    h
}

fn selected_id(h: &Harness) -> Option<&str> {
    h.engine.capture_probe.selected_id.as_deref()
}

#[test]
fn a_cable_is_never_the_effects_microphone_by_whichever_way_it_is_named() {
    let [_, cable_out] = cable();
    let mic = microphone();
    let inputs = [cable_out.clone(), mic.clone()];

    // Picked in this run.
    let mut h = cabled_harness(&inputs, &mic.id, "", false);
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: cable_out.id.clone(),
        direction: IN,
    });
    assert_eq!(selected_id(&h), Some(mic.id.as_str()), "picked");
    assert_eq!(
        h.engine.lanes.input.target.as_deref(),
        Some(mic.id.as_str())
    );
    let snapshot = h.engine.capture_status_snapshot();
    assert_eq!(snapshot.endpoint.as_deref(), Some(mic.id.as_str()));
    let writes = take_capture_writes(&mut h);
    assert!(
        !writes.is_empty(),
        "the effect works on the real microphone"
    );
    assert!(writes.iter().all(|(id, _)| *id == mic.id), "{writes:?}");

    // Saved by the settings.
    let mut h = cabled_harness(&inputs, &mic.id, &cable_out.id, true);
    h.start();
    assert_eq!(selected_id(&h), Some(mic.id.as_str()), "saved");

    // Windows' default, nothing picked.
    let mut h = cabled_harness(&inputs, &cable_out.id, "", false);
    h.start();
    assert_eq!(selected_id(&h), Some(mic.id.as_str()), "the default");
}

#[test]
fn a_saved_cable_that_was_uninstalled_leaves_the_lanes_microphone_and_an_unplugged_one_none() {
    let mic = microphone();
    let [_, cable_out] = cable();
    let mut h = cabled_harness(std::slice::from_ref(&mic), &mic.id, &cable_out.id, true);
    h.start();
    assert_eq!(selected_id(&h), Some(mic.id.as_str()));
    // Uninstalled under a running CrossFX, with no word of the settings about it.
    let mut h = cabled_harness(
        &[cable_out.clone(), mic.clone()],
        &mic.id,
        &cable_out.id,
        false,
    );
    h.start();
    h.fake()
        .endpoints
        .retain(|endpoint| endpoint.id != cable_out.id);
    h.engine.devices_dirty = true;
    let now = h.now;
    h.engine.settle(now);
    assert_eq!(selected_id(&h), Some(mic.id.as_str()));
    // A microphone the user picked that is not there is waited for, as ever.
    let mut h = cabled_harness(std::slice::from_ref(&mic), &mic.id, &mic2().id, false);
    h.start();
    assert_eq!(selected_id(&h), None);
}

#[test]
fn the_effects_microphone_beside_a_cable_is_the_one_the_lanes_rules_choose() {
    let [_, cable_out] = cable();
    let inputs = [cable_out.clone(), microphone(), mic2()];
    for best in [microphone(), mic2()] {
        // The default, behind a picked cable.
        let mut h = cabled_harness(&inputs, &best.id, &cable_out.id, true);
        h.start();
        assert_eq!(selected_id(&h), Some(best.id.as_str()), "the default");
        // The user's ranking, whatever the default.
        let mut h = cabled_harness(&inputs, &cable_out.id, &cable_out.id, true);
        h.start();
        h.send(UiToAudio::SetDevicePriority {
            direction: IN,
            names: vec![cable_out.id.clone(), best.id.clone()],
            new_devices_first: false,
        });
        h.send(UiToAudio::SelectDevice {
            node_name: cable_out.id.clone(),
            direction: IN,
        });
        assert_eq!(selected_id(&h), Some(best.id.as_str()), "the ranking");
    }
    // An ordinary microphone the user picked stays, whatever the default is.
    let mut h = cabled_harness(&inputs, &cable_out.id, "", false);
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: mic2().id,
        direction: IN,
    });
    assert_eq!(selected_id(&h), Some(mic2().id.as_str()));
}

/// V-B2-1: with VoiceMeeter its output is Windows' default microphone, and no effect can be on it.
#[test]
fn a_mixers_output_is_not_the_effects_microphone_beside_a_real_one() {
    let (mixer, mic) = (mixer_output(), microphone());
    let [_, cable_out] = cable();
    let inputs = [mixer.clone(), cable_out.clone(), mic.clone()];
    for (what, saved, is_cable) in [
        ("the default", "", false),
        ("saved", mixer.id.as_str(), false),
        ("behind a saved cable", cable_out.id.as_str(), true),
    ] {
        let mut h = cabled_harness(&inputs, &mixer.id, saved, is_cable);
        h.start();
        assert_eq!(selected_id(&h), Some(mic.id.as_str()), "{what}");
    }
    let mut h = cabled_harness(&inputs, &mixer.id, "", false);
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: mixer.id.clone(),
        direction: IN,
    });
    assert_eq!(selected_id(&h), Some(mic.id.as_str()), "picked");
    let writes = take_capture_writes(&mut h);
    assert!(!writes.is_empty(), "the effect works on the microphone");
    assert!(writes.iter().all(|(id, _)| *id == mic.id), "{writes:?}");
    // Alone it leaves no microphone, as a cable does.
    let mut h = cabled_harness(std::slice::from_ref(&mixer), &mixer.id, "", false);
    h.start();
    assert_eq!(selected_id(&h), None);
    assert!(take_capture_writes(&mut h).is_empty());
}

/// A program's microphone CrossFX does not know may be the one the user speaks into: it is named,
/// with the reason no effect is on it, and not passed over for another.
#[test]
fn an_unknown_programs_microphone_is_still_named() {
    let software = software_microphone();
    let inputs = [software.clone(), microphone()];
    for saved in ["", software.id.as_str()] {
        let mut h = cabled_harness(&inputs, &software.id, saved, false);
        h.start();
        assert_eq!(selected_id(&h), Some(software.id.as_str()), "{saved:?}");
    }
}

#[test]
fn with_a_cable_as_the_only_input_there_is_no_microphone() {
    let [_, cable_out] = cable();
    let mut h = cabled_harness(
        std::slice::from_ref(&cable_out),
        &cable_out.id,
        &cable_out.id,
        true,
    );
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: cable_out.id.clone(),
        direction: IN,
    });
    assert_eq!(selected_id(&h), None);
    assert_eq!(h.engine.capture_probe.selected, None);
    let snapshot = h.engine.capture_status_snapshot();
    assert_eq!(snapshot.endpoint, None);
    assert_ne!(snapshot.state, "ineligible");
    assert!(take_capture_writes(&mut h).is_empty());
}

#[test]
fn a_microphone_moved_to_the_cable_after_a_sleep_on_the_capture_apo_is_heard() {
    let [cable_in, cable_out] = cable();
    let mut h = capture_harness_with_input(
        vec![speakers(), microphone(), cable_in, cable_out.clone()],
        AudioMode::Apo,
        crossfx_core::AudioInputMode::Apo,
        mic_probe(&microphone().id),
    );
    h.start();
    select_microphone(&mut h);
    assert_eq!(h.engine.capture_status_snapshot().path, "apo");
    h.send(UiToAudio::SystemSleeping(true));
    h.send(UiToAudio::SystemSleeping(false));
    h.tick(Duration::from_secs(60));
    h.send(UiToAudio::SetAudioInputMode(
        crossfx_core::AudioInputMode::Cable,
    ));
    assert_eq!(h.engine.capture_status_snapshot().path, "cable");
    h.record_from(&cable_out.id);
    let muted = h
        .engine
        .lanes
        .input
        .stream
        .as_ref()
        .map(|stream| stream.shared().system_muted());
    assert_eq!(muted, Some(false));
}

/// The object of the RAW mode has a heartbeat of its own: the status speaks of the one at work,
/// and it is evidence that the effect is loaded.
#[test]
fn a_raw_stream_is_seen_beside_and_without_an_ordinary_one() {
    let mut h = capture_harness();
    start_capture(&mut h);
    let raw = |h: &mut Harness, state| {
        let beat = ApoCaptureHeartbeat {
            mode: crossfx_core::apo::APO_CAPTURE_MODE_RAW,
            ..heartbeat(state, 1, 2, h.fake().filetime)
        };
        h.fake()
            .capture_raw_heartbeats
            .insert(microphone().id.clone(), beat);
    };
    raw(&mut h, ApoAckState::Processing);
    h.tick(apo::APO_HEARTBEAT_POLL);
    let snapshot = h.engine.capture_status_snapshot();
    assert!(snapshot.fresh && snapshot.processing);
    assert_eq!(snapshot.heartbeat.map(|hb| hb.mode), Some(3));
    assert!(h.engine.capture_load_evidence);

    // An ordinary stream that is passed through does not hide it; one at work leads.
    for (state, mode) in [(ApoAckState::PassThrough, 3), (ApoAckState::Processing, 0)] {
        let beat = heartbeat(state, 1, 3, h.fake().filetime);
        h.fake()
            .capture_heartbeats
            .insert(microphone().id.clone(), beat);
        raw(&mut h, ApoAckState::Processing);
        h.tick(apo::APO_HEARTBEAT_POLL);
        let snapshot = h.engine.capture_status_snapshot();
        assert!(snapshot.processing);
        assert_eq!(snapshot.heartbeat.map(|hb| hb.mode), Some(mode));
    }
}

/// The wizard may measure only when neither object processes any more, and either of them may be
/// the one its own stream runs through.
#[test]
fn the_wizards_hold_waits_for_both_objects() {
    for (ordinary, raw, expected) in [
        // The wizard's stream is the RAW one, and an ordinary one runs on, no longer processed.
        (
            (ApoAckState::Disengaged, 1),
            (ApoAckState::Disengaged, 9),
            CaptureApoHoldOutcome::Confirmed,
        ),
        // The other way round.
        (
            (ApoAckState::Disengaged, 9),
            (ApoAckState::Disengaged, 2),
            CaptureApoHoldOutcome::Confirmed,
        ),
        // Another program's RAW stream is still processed.
        (
            (ApoAckState::Disengaged, 9),
            (ApoAckState::Processing, 2),
            CaptureApoHoldOutcome::MicrophoneInUse,
        ),
    ] {
        let mut h = capture_harness();
        start_capture(&mut h);
        let beats = |h: &mut Harness, ordinary: (ApoAckState, u32), raw: (ApoAckState, u32)| {
            let now = h.fake().filetime;
            let id = microphone().id.clone();
            let beat = heartbeat(ordinary.0, u32::MAX / 4, ordinary.1, now);
            h.fake().capture_heartbeats.insert(id.clone(), beat);
            let beat = ApoCaptureHeartbeat {
                mode: crossfx_core::apo::APO_CAPTURE_MODE_RAW,
                ..heartbeat(raw.0, u32::MAX / 4, raw.1, now)
            };
            h.fake().capture_raw_heartbeats.insert(id, beat);
        };
        let works = ApoAckState::Processing;
        beats(&mut h, (works, 1), (works, 2));
        h.tick(apo::APO_HEARTBEAT_POLL);
        h.forget();
        h.send(UiToAudio::HoldCaptureApo {
            token: 5,
            hold: true,
        });
        let mut outcome = None;
        for _ in 0..12 {
            beats(&mut h, ordinary, raw);
            h.tick(Duration::from_millis(250));
            outcome = outcome.or(h.messages().into_iter().find_map(|message| match message {
                AudioToUi::CaptureApoHold { token: 5, outcome }
                    if outcome != CaptureApoHoldOutcome::Pending =>
                {
                    Some(outcome)
                }
                _ => None,
            }));
        }
        assert_eq!(outcome, Some(expected), "{ordinary:?} {raw:?}");
    }
}

// ---- the live meters -----------------------------------------------------------------------------

use crate::wasapi::capture_meters::{ListenRefusal, Listening};
use crossfx_core::apo::{ApoCaptureMeters, CaptureAlignment, CaptureMetersState};

/// The control loop's beat in the APO modes.
const BEAT: Duration = Duration::from_millis(33);

fn meters_at(written_at: u64, band: f32) -> ApoCaptureMeters {
    let mut spectrum = [0.0; crossfx_core::NUM_SPECTRUM_BARS];
    spectrum[3] = band;
    ApoCaptureMeters {
        pid: 4242,
        lock_serial: 1,
        written_at,
        echo_cancel: true,
        meters: Meters {
            active: true,
            sample_rate: 48_000,
            noise_floor_db: -61.0,
            spectrum,
            ..Meters::default()
        },
        alignment: CaptureAlignment {
            stamps_used: true,
            packets: 7,
            ..CaptureAlignment::default()
        },
        ..ApoCaptureMeters::default()
    }
}

/// `beats` beats of the loop, with an effect of version `minor` at work that writes meters whose
/// band is `band` whenever the last blob asks for them and `heard` says that somebody records.
fn beats(h: &mut Harness, beats: u32, minor: u16, heard: impl Fn(&Harness) -> bool) {
    for _ in 0..beats {
        h.tick(BEAT);
        if !heard(h) {
            continue;
        }
        let now = h.fake().filetime;
        let beat = ApoCaptureHeartbeat {
            applied_minor: minor,
            ..heartbeat(ApoAckState::Processing, 1, 1, now)
        };
        h.fake()
            .capture_heartbeats
            .insert(microphone().id.clone(), beat);
        let asked = h.engine.capture_session.last_blob.is_some_and(|b| b.meters);
        if asked && minor >= 1 {
            h.fake().capture_meters = Some(meters_at(now, 0.5));
        }
    }
}

fn somebody(_: &Harness) -> bool {
    true
}

fn nobody(_: &Harness) -> bool {
    false
}

/// What CrossFX's own stream makes Windows run the effect for.
fn only_crossfx(h: &Harness) -> bool {
    h.engine.system.capture_listeners.load(Ordering::Relaxed) > 0
}

fn open_now(h: &Harness) -> u64 {
    h.engine.system.capture_listeners.load(Ordering::Relaxed)
}

fn meters_state(h: &Harness) -> CaptureMetersState {
    h.engine.capture_status_snapshot().meters
}

/// `beats` beats of the loop with the effect passing the sound of lock `lock` on as it is, as it
/// does for a program that had the microphone open before the processing was switched on.
fn passed_on(h: &mut Harness, beats: u64, lock: u32, runs: bool) {
    passed_on_after(h, beats, lock, runs, 0);
}

/// [`passed_on`], when the effect has processed `processed` frames of the lock before.
fn passed_on_after(h: &mut Harness, beats: u64, lock: u32, runs: bool, processed: u64) {
    for beat in 0..beats {
        h.tick(BEAT);
        let beat = ApoCaptureHeartbeat {
            applied_minor: 1,
            frames_total: if runs { 1_600 * beat } else { 48_000 },
            processed_frames: processed,
            ..heartbeat(ApoAckState::Disengaged, 1, lock, h.fake().filetime)
        };
        h.fake().capture_heartbeats.insert(microphone().id, beat);
    }
}

/// The owner's `hex` held the microphone from before CrossFX was up: nothing was processed, and
/// nothing said why (K-2).
#[test]
fn a_program_that_held_the_microphone_before_is_said() {
    for page in [true, false] {
        let mut h = page_open();
        if !page {
            h.send(UiToAudio::KeepInputAwake(false));
            h.send(UiToAudio::WatchInputMeters(true));
        }
        passed_on(&mut h, 60, 7, true);
        assert_ne!(meters_state(&h), CaptureMetersState::HeldBefore, "too soon");
        passed_on(&mut h, 60, 7, true);
        assert_eq!(meters_state(&h), CaptureMetersState::HeldBefore);
        assert!(
            h.fake().capture_listened.is_empty(),
            "CrossFX does not hold it as well"
        );
        // The program opens the microphone again.
        beats(&mut h, 20, 1, somebody);
        assert_eq!(meters_state(&h), CaptureMetersState::Live);
        // The program is gone: the page has the microphone opened again, a stream does not.
        h.fake().capture_heartbeats.clear();
        h.fake().capture_meters = None;
        beats(&mut h, 300, 1, nobody);
        assert_eq!(!h.fake().capture_listened.is_empty(), page);
    }
    // One whose processing broke off, CrossFX's word having run out, is no such lock.
    let mut h = page_open();
    passed_on_after(&mut h, 200, 7, true, 24_000);
    assert_ne!(meters_state(&h), CaptureMetersState::HeldBefore);
    // Locks that come and go, or a closed microphone's last word, are none.
    let mut h = page_open();
    for lock in 1..10 {
        passed_on(&mut h, 30, lock, true);
        assert_ne!(meters_state(&h), CaptureMetersState::HeldBefore);
    }
    passed_on(&mut h, 200, 20, false);
    assert_ne!(meters_state(&h), CaptureMetersState::HeldBefore);
}

/// The microphone's page in sight, with the effect engaged.
fn page_open() -> Harness {
    let mut h = capture_harness();
    start_capture(&mut h);
    h.tick(BEAT);
    h.forget();
    let _ = take_capture_writes(&mut h);
    h.send(UiToAudio::KeepInputAwake(true));
    h
}

#[test]
fn live_meters_are_asked_for_at_once_shown_and_no_longer_asked_for() {
    let mut h = page_open();
    let asked = take_capture_writes(&mut h);
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(asked[0].1.engaged && asked[0].1.meters);
    assert_eq!(meters_state(&h), CaptureMetersState::Waiting);

    beats(&mut h, 20, 1, somebody);
    assert_eq!(meters_state(&h), CaptureMetersState::Live);
    assert!(h.fake().capture_listened.is_empty(), "somebody records");
    let shown = *h.meters.get_mut(IN).read();
    assert_eq!(shown.spectrum[3], 0.5, "the spectrum, not the levels alone");
    assert_eq!(shown.noise_floor_db, -61.0);
    let messages = h.messages();
    let status = messages.iter().rev().find_map(|message| match message {
        AudioToUi::Status {
            direction: IN,
            status,
        } => Some(*status),
        _ => None,
    });
    let status = status.expect("the lane's status");
    assert!(status.processing);
    assert_eq!((status.sample_rate, status.channels), (48_000, 1));
    assert_eq!(status.capture_raw, None, "CrossFX captured nothing");
    assert!(messages.contains(&AudioToUi::EchoCancel {
        running: true,
        detail: String::new(),
    }));
    let alignment = h.engine.capture_status_snapshot().alignment;
    assert!(alignment.is_some_and(|alignment| alignment.stamps_used && alignment.packets == 7));

    // The page goes: silence at once, and the effect is told.
    let _ = take_capture_writes(&mut h);
    h.send(UiToAudio::KeepInputAwake(false));
    assert_eq!(h.meters.get_mut(IN).read().spectrum[3], 0.0);
    let told = take_capture_writes(&mut h);
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].1.engaged && !told[0].1.meters);
    h.tick(BEAT);
    assert_eq!(meters_state(&h), CaptureMetersState::Off);
    // The effect works on: only who looks has changed.
    assert!(!h.messages().iter().any(|message| matches!(
        message,
        AudioToUi::Status { direction: IN, status } if !status.processing
    )));
}

/// N4-1: what the lane is said to do is what the effect does, whoever looks at the page.
#[test]
fn the_lanes_status_does_not_depend_on_the_page() {
    let mut h = capture_harness();
    start_capture(&mut h);
    h.tick(BEAT);
    let status = |h: &Harness| {
        let running = h.engine.echo_report(h.now).0;
        (h.engine.lanes.input.last_status.processing, running)
    };
    assert_eq!(status(&h), (false, false), "nobody records");
    h.forget();
    beats(&mut h, 40, 1, somebody);
    assert_eq!(status(&h), (true, true), "the page was never open");
    let messages = h.messages();
    assert!(messages.contains(&AudioToUi::EchoCancel {
        running: true,
        detail: String::new(),
    }));
    h.send(UiToAudio::KeepInputAwake(true));
    beats(&mut h, 40, 1, somebody);
    h.send(UiToAudio::KeepInputAwake(false));
    beats(&mut h, 40, 1, somebody);
    assert_eq!(status(&h), (true, true));
    let messages = h.messages();
    let turns = messages.iter().filter(|message| match message {
        AudioToUi::Status { direction, status } => *direction == IN && !status.processing,
        AudioToUi::EchoCancel { running, .. } => !running,
        _ => false,
    });
    assert_eq!(turns.count(), 0, "neither went and came back");
    // Nobody records any more: the last heartbeat gets old.
    beats(&mut h, 200, 1, nobody);
    assert_eq!(status(&h), (false, false));
}

#[test]
fn old_meters_are_silence_and_the_ordinary_stream_leads_the_raw_one() {
    let mut h = page_open();
    let now = h.fake().filetime;
    h.fake().capture_raw_meters = Some(meters_at(now, 0.25));
    h.tick(BEAT);
    assert_eq!(h.meters.get_mut(IN).read().spectrum[3], 0.25);
    h.fake().capture_meters = Some(meters_at(now, 0.75));
    h.tick(BEAT);
    assert_eq!(h.meters.get_mut(IN).read().spectrum[3], 0.75);
    beats(&mut h, 12, 1, nobody);
    assert_eq!(h.meters.get_mut(IN).read().spectrum[3], 0.75, "not yet old");
    beats(&mut h, 4, 1, nobody);
    assert_eq!(h.meters.get_mut(IN).read().spectrum[3], 0.0);
    assert_eq!(meters_state(&h), CaptureMetersState::Waiting);
}

#[test]
fn the_microphone_is_opened_for_the_meters_only_while_nobody_records() {
    let mut h = page_open();
    beats(&mut h, 20, 1, only_crossfx);
    assert!(h.fake().capture_listened.is_empty(), "not at once");
    beats(&mut h, 10, 1, only_crossfx);
    assert_eq!(h.fake().capture_listened, [microphone().id]);
    assert_eq!(meters_state(&h), CaptureMetersState::Listening);
    assert_eq!(h.meters.get_mut(IN).read().spectrum[3], 0.5);
    beats(&mut h, 300, 1, only_crossfx);
    assert_eq!(h.fake().capture_listened.len(), 1, "once");
    assert!(
        h.engine.lanes.input.stream.is_none(),
        "not a stream of the lane"
    );

    h.send(UiToAudio::KeepInputAwake(false));
    assert_eq!(open_now(&h), 0);
    beats(&mut h, 100, 1, nobody);
    assert_eq!(
        h.fake().capture_listened.len(),
        1,
        "never in the background"
    );
}

/// A `--watch --meters` stream asks for the meters with the page closed, shows what a recording
/// program's effect writes, and never opens the microphone itself.
#[test]
fn a_meters_stream_reads_the_meters_and_never_opens_the_microphone() {
    let mut h = capture_harness();
    start_capture(&mut h);
    h.tick(BEAT);
    beats(&mut h, 20, 1, somebody);
    assert_eq!(
        h.meters.get_mut(IN).read().spectrum[3],
        0.0,
        "nobody asked: the effect at work is not asked either"
    );
    let _ = take_capture_writes(&mut h);

    h.send(UiToAudio::WatchInputMeters(true));
    beats(&mut h, 20, 1, somebody);
    let asked = take_capture_writes(&mut h);
    assert!(asked[0].1.engaged && asked[0].1.meters, "{asked:?}");
    assert_eq!(meters_state(&h), CaptureMetersState::Live);
    assert_eq!(h.meters.get_mut(IN).read().spectrum[3], 0.5);

    // The recording ends: silence, and no stream of CrossFX's however long it lasts.
    beats(&mut h, 600, 1, only_crossfx);
    assert!(h.fake().capture_listened.is_empty());
    assert_eq!(open_now(&h), 0);
    assert!(h.engine.lanes.input.stream.is_none());
    assert_eq!(meters_state(&h), CaptureMetersState::Waiting);
    assert_eq!(h.meters.get_mut(IN).read().spectrum[3], 0.0);

    // The effect of CrossFX 1.2 has none to give, and the status says so.
    beats(&mut h, 20, 0, somebody);
    assert_eq!(meters_state(&h), CaptureMetersState::OldEffect);

    // The stream goes: the effect is told, and the meters are off.
    beats(&mut h, 20, 1, somebody);
    let _ = take_capture_writes(&mut h);
    h.send(UiToAudio::WatchInputMeters(false));
    assert_eq!(h.meters.get_mut(IN).read().spectrum[3], 0.0);
    let told = take_capture_writes(&mut h);
    assert!(told[0].1.engaged && !told[0].1.meters, "{told:?}");
    assert_eq!(meters_state(&h), CaptureMetersState::Off);
}

/// N17-3: a `--watch --meters` stream may stay open for days. It has the meters read at its own
/// pace, never late enough for a reading to grow old, and not at all while nobody records.
#[test]
fn a_meters_stream_alone_reads_the_meters_seldom_and_not_while_nobody_records() {
    let mut h = capture_harness();
    start_capture(&mut h);
    h.send(UiToAudio::WatchInputMeters(true));
    // Nobody records: the last heartbeat grows old (5 s), then nothing is read any more.
    beats(&mut h, 200, 1, nobody);
    h.fake().capture_meters_reads = 0;
    beats(&mut h, 300, 1, nobody);
    assert_eq!(h.fake().capture_meters_reads, 0, "nobody records");
    assert_eq!(meters_state(&h), CaptureMetersState::Waiting);

    // Somebody does: ten seconds of readings, one at most every 200 ms, and no silence between.
    beats(&mut h, 20, 1, somebody);
    h.fake().capture_meters_reads = 0;
    for _ in 0..300 {
        beats(&mut h, 1, 1, somebody);
        assert_eq!(meters_state(&h), CaptureMetersState::Live);
        assert_eq!(h.meters.get_mut(IN).read().spectrum[3], 0.5);
    }
    let reads = h.fake().capture_meters_reads;
    assert!((30..=50).contains(&reads), "{reads} in 9.9 s");

    // The page draws them, at every beat.
    h.send(UiToAudio::KeepInputAwake(true));
    h.fake().capture_meters_reads = 0;
    beats(&mut h, 30, 1, somebody);
    let reads = h.fake().capture_meters_reads;
    assert!(reads >= 30, "{reads} in 30 beats");
    // And asks at every beat with nobody recording too: both objects.
    beats(&mut h, 200, 1, nobody);
    h.fake().capture_meters_reads = 0;
    beats(&mut h, 30, 1, nobody);
    assert_eq!(h.fake().capture_meters_reads, 60);
}

/// The page and a stream need the meters each for itself: the microphone is open for the page
/// alone, the request stays until both are gone.
#[test]
fn the_page_and_a_meters_stream_come_and_go_in_any_order() {
    let mut h = capture_harness();
    start_capture(&mut h);
    h.send(UiToAudio::WatchInputMeters(true));
    beats(&mut h, 100, 1, only_crossfx);
    assert!(h.fake().capture_listened.is_empty(), "no page, no stream");

    // The page has its moment without meters from when it comes, not from before.
    h.send(UiToAudio::KeepInputAwake(true));
    beats(&mut h, 15, 1, only_crossfx);
    assert!(h.fake().capture_listened.is_empty(), "not at once");
    beats(&mut h, 20, 1, only_crossfx);
    assert_eq!(open_now(&h), 1, "for the page");
    assert_eq!(meters_state(&h), CaptureMetersState::Listening);

    let asks = |h: &Harness| h.engine.capture_session.last_blob.is_some_and(|b| b.meters);
    h.send(UiToAudio::KeepInputAwake(false));
    assert_eq!(open_now(&h), 0, "the page took it, the page lets it go");
    beats(&mut h, 100, 1, only_crossfx);
    assert_eq!(h.fake().capture_listened.len(), 1);
    assert!(asks(&h), "the stream still reads");
    beats(&mut h, 10, 1, somebody);
    assert_eq!(meters_state(&h), CaptureMetersState::Live);

    h.send(UiToAudio::KeepInputAwake(true));
    h.send(UiToAudio::WatchInputMeters(false));
    beats(&mut h, 10, 1, somebody);
    assert_eq!(meters_state(&h), CaptureMetersState::Live, "the page's");
    assert!(asks(&h));
    h.send(UiToAudio::KeepInputAwake(false));
    assert!(!asks(&h));
}

/// Everything that takes the page out of sight or the microphone away closes it at once.
#[test]
fn whatever_ends_the_meters_closes_the_microphone() {
    type End = fn(&mut Harness);
    let ends: [(&str, End); 9] = [
        ("the page", |h| h.send(UiToAudio::KeepInputAwake(false))),
        ("sleep", |h| h.send(UiToAudio::SystemSleeping(true))),
        ("the lock screen", |h| h.event(Event::Locked(true))),
        ("another session", |h| {
            h.fake().console = false;
            h.event(Event::Console);
        }),
        ("the calibration's hold", |h| {
            h.send(UiToAudio::HoldCaptureApo {
                token: 9,
                hold: true,
            });
        }),
        ("its measurement", |h| {
            h.send(UiToAudio::CaptureMeasurement(true));
        }),
        ("the effect's removal", |h| h.send(UiToAudio::DisengageApo)),
        ("the power", |h| {
            h.send(UiToAudio::SetAsDefault {
                direction: IN,
                want: false,
            });
        }),
        ("the exit", |h| h.engine.shutdown()),
    ];
    for (what, end) in ends {
        let mut h = page_open();
        beats(&mut h, 40, 1, only_crossfx);
        assert_eq!(open_now(&h), 1, "{what}");
        end(&mut h);
        assert_eq!(open_now(&h), 0, "{what}");
        if what != "the exit" {
            beats(&mut h, 60, 1, nobody);
            assert_eq!(h.fake().capture_listened.len(), 1, "{what}");
        }
    }
}

#[test]
fn the_meters_come_back_when_the_session_is_unlocked() {
    let mut h = page_open();
    beats(&mut h, 40, 1, only_crossfx);
    h.event(Event::Locked(true));
    beats(&mut h, 40, 1, only_crossfx);
    assert_eq!(meters_state(&h), CaptureMetersState::Off);
    h.event(Event::Locked(false));
    beats(&mut h, 40, 1, only_crossfx);
    assert_eq!(meters_state(&h), CaptureMetersState::Listening);
}

#[test]
fn a_refused_microphone_is_said_and_tried_again_every_five_seconds() {
    let mut h = page_open();
    *h.fake().capture_listening.lock().unwrap() = Listening::Refused(ListenRefusal::Denied);
    beats(&mut h, 40, 1, nobody);
    assert_eq!(meters_state(&h), CaptureMetersState::Denied);
    assert_eq!(open_now(&h), 0);
    assert_eq!(h.meters.get_mut(IN).read().spectrum[3], 0.0);
    assert!(!h.engine.lanes.input.last_status.processing);
    // Half a minute: the first and at most one in every five seconds.
    beats(&mut h, 909, 1, nobody);
    let tried = h.fake().capture_listened.len();
    assert!((6..=7).contains(&tried), "{tried}");
    // Nor does opening the page again and again have it tried any sooner.
    for _ in 0..8 {
        h.send(UiToAudio::KeepInputAwake(false));
        h.send(UiToAudio::KeepInputAwake(true));
        beats(&mut h, 25, 1, nobody);
    }
    let again = h.fake().capture_listened.len() - tried;
    assert!(again <= 2, "{again} in 6.6 s");
    // Allowed: heard at the next.
    *h.fake().capture_listening.lock().unwrap() = Listening::Open;
    beats(&mut h, 200, 1, only_crossfx);
    assert_eq!(meters_state(&h), CaptureMetersState::Listening);
}

/// N4-4: CrossFX's own stream is gone, and the meters are of another program's.
#[test]
fn a_microphone_taken_away_while_another_program_records_is_not_said_to_be_open() {
    let mut h = page_open();
    beats(&mut h, 40, 1, only_crossfx);
    assert_eq!(meters_state(&h), CaptureMetersState::Listening);
    // Not open yet, and heard already: that is the other program.
    *h.fake().capture_listening.lock().unwrap() = Listening::Opening;
    beats(&mut h, 3, 1, somebody);
    assert_eq!(meters_state(&h), CaptureMetersState::Live);
    assert_eq!(open_now(&h), 1);
    *h.fake().capture_listening.lock().unwrap() = Listening::Refused(ListenRefusal::InUse);
    beats(&mut h, 3, 1, somebody);
    assert_eq!(meters_state(&h), CaptureMetersState::Live);
    assert_eq!(open_now(&h), 0);
    beats(&mut h, 100, 1, somebody);
    assert_eq!(h.fake().capture_listened.len(), 1, "nor opened again");
}

#[test]
fn the_effect_of_an_earlier_version_is_recognised_and_the_microphone_let_go() {
    let mut h = page_open();
    beats(&mut h, 60, 0, only_crossfx);
    assert_eq!(meters_state(&h), CaptureMetersState::OldEffect);
    assert_eq!(open_now(&h), 0);
    assert!(
        h.engine.lanes.input.last_status.processing,
        "it processes all the same"
    );
    beats(&mut h, 200, 0, nobody);
    assert!(!h.engine.lanes.input.last_status.processing);
    beats(&mut h, 600, 0, only_crossfx);
    assert_eq!(h.fake().capture_listened.len(), 1, "it is believed");
    // Not even for a page opened anew.
    h.send(UiToAudio::KeepInputAwake(false));
    h.send(UiToAudio::KeepInputAwake(true));
    beats(&mut h, 60, 0, only_crossfx);
    assert_eq!(h.fake().capture_listened.len(), 1);
    assert_eq!(meters_state(&h), CaptureMetersState::OldEffect);
    // The new one speaks up.
    beats(&mut h, 20, 1, somebody);
    assert_eq!(meters_state(&h), CaptureMetersState::Live);
}

#[test]
fn a_microphone_without_an_effect_is_not_kept_open() {
    let mut h = page_open();
    beats(&mut h, 220, 1, nobody);
    assert_eq!(meters_state(&h), CaptureMetersState::NoAnswer);
    assert_eq!(open_now(&h), 0);
    beats(&mut h, 600, 1, nobody);
    assert_eq!(h.fake().capture_listened.len(), 1);
}

/// The cable's lane has a stream of its own: nothing is asked of an effect there.
#[test]
fn the_lane_through_a_cable_asks_nothing_of_the_effect() {
    let [cable_in, cable_out] = cable();
    let mut h = capture_harness_with(
        vec![speakers(), microphone(), cable_in, cable_out],
        AudioMode::Apo,
        mic_probe(&microphone().id),
    );
    start_capture(&mut h);
    assert!(capture_is_cable(&h));
    h.send(UiToAudio::KeepInputAwake(true));
    beats(&mut h, 100, 1, nobody);
    assert!(h.fake().capture_listened.is_empty());
    assert_eq!(meters_state(&h), CaptureMetersState::Off);
}

// ---- measurements of a microphone whose RAW streams the effect processes too (1.3) ------------

/// The effect on a microphone that supports RAW; `raw_processed`: its mode list names RAW.
fn raw_capture_harness(raw_processed: bool) -> Harness {
    let mut probe = mic_probe(&microphone().id);
    probe.raw_supported = Some(true);
    probe.raw_processed = raw_processed;
    let mut h = capture_harness_with(
        vec![speakers(), microphone(), mic2()],
        AudioMode::Apo,
        probe,
    );
    h.fake().mic_raw = Some(true);
    start_capture(&mut h);
    assert!(h.engine.capture_session.engaged);
    let _ = take_capture_writes(&mut h);
    h.forget();
    h
}

fn measures(h: &Harness) -> bool {
    h.engine
        .lanes
        .input
        .stream
        .as_ref()
        .is_some_and(|stream| stream.plan().capture_only)
}

/// Whether each capture blob written since the last look was an engaged one.
fn engaged_writes(h: &mut Harness) -> Vec<bool> {
    take_capture_writes(h)
        .iter()
        .map(|(_, blob)| blob.engaged)
        .collect()
}

fn measure_request(generation: u32, mic: &str) -> crossfx_core::calibration::MeasureRequest {
    crossfx_core::calibration::MeasureRequest {
        generation,
        device: speakers().id.clone(),
        port: String::new(),
        mic: mic.to_owned(),
        kind: crossfx_core::calibration::MeasureKind::Bass,
        listening: crossfx_core::calibration::Listening::Speakers,
        step: 0,
    }
}

/// The wizard asks for its stream and gets it, the effect off.
fn wizard_measures(h: &mut Harness) {
    h.send(UiToAudio::CaptureMeasurement(true));
    h.tick(Duration::from_millis(33));
    assert!(measures(h));
    assert_eq!(engaged_writes(h), [false]);
}

#[test]
fn the_wizard_hears_raw_only_with_the_effect_that_processes_it_off() {
    let mut h = raw_capture_harness(true);
    h.send(UiToAudio::CaptureMeasurement(true));
    // The word to the effect first, the stream on the next beat.
    assert_eq!(engaged_writes(&mut h), [false]);
    assert!(!measures(&h));
    h.tick(Duration::from_millis(33));
    assert!(measures(&h));
    let stream = h.engine.lanes.input.stream.as_ref().expect("the stream");
    assert_eq!(stream.plan().raw_override, Some(true));
    assert_eq!(stream.plan().capture, microphone().id);
    // Long enough for a lease to have been renewed.
    for _ in 0..100 {
        h.tick(Duration::from_millis(33));
    }
    assert!(measures(&h));
    assert_eq!(engaged_writes(&mut h), [] as [bool; 0]);
    h.send(UiToAudio::CaptureMeasurement(false));
    assert!(!measures(&h));
    assert_eq!(engaged_writes(&mut h), [true], "back once");
    assert!(h.engine.capture_session.engaged);
}

#[test]
fn the_wizard_hears_nothing_until_the_effect_was_told_to_stop() {
    let mut h = raw_capture_harness(true);
    h.fake().capture_write_error = Some("0x88890004".to_owned());
    h.send(UiToAudio::CaptureMeasurement(true));
    for _ in 0..60 {
        h.tick(Duration::from_millis(33));
        assert!(!measures(&h), "the effect may still process its last blob");
    }
    h.fake().capture_write_error = None;
    for _ in 0..8 {
        h.tick(Duration::from_millis(33));
    }
    assert_eq!(engaged_writes(&mut h), [false]);
    assert!(measures(&h));
    h.send(UiToAudio::CaptureMeasurement(false));
    assert_eq!(engaged_writes(&mut h), [true]);
}

#[test]
fn the_wizard_waits_for_a_running_effect_to_stop_but_not_for_a_dead_one() {
    let mut h = raw_capture_harness(true);
    let id = microphone().id;
    // Another program records RAW: its object is the one the measurement will hear.
    let beat = |h: &mut Harness, state| {
        let mut hb = heartbeat(state, 1, 7, h.fake().filetime);
        hb.mode = crossfx_core::apo::APO_CAPTURE_MODE_RAW;
        h.fake().capture_raw_heartbeats.insert(id.clone(), hb);
    };
    beat(&mut h, ApoAckState::Processing);
    h.send(UiToAudio::CaptureMeasurement(true));
    for _ in 0..5 {
        h.tick(Duration::from_millis(33));
    }
    assert!(!measures(&h));
    beat(&mut h, ApoAckState::Disengaged);
    h.tick(Duration::from_millis(33));
    assert!(measures(&h));
    h.send(UiToAudio::CaptureMeasurement(false));

    // Left behind by an audio engine that is gone, and fresh for five seconds: not waited out.
    beat(&mut h, ApoAckState::Processing);
    h.send(UiToAudio::CaptureMeasurement(true));
    h.tick(Duration::from_millis(500));
    assert!(!measures(&h));
    h.tick(Duration::from_millis(600));
    assert!(measures(&h));
}

#[test]
fn whatever_ends_the_wizards_raw_measurement_brings_the_effect_back() {
    // The stream does not open.
    let mut h = raw_capture_harness(true);
    h.fake().refuse_streams = true;
    h.send(UiToAudio::CaptureMeasurement(true));
    h.tick(Duration::from_millis(33));
    assert!(h.engine.capture_measurement_failed && !measures(&h));
    assert_eq!(engaged_writes(&mut h), [false, true]);
    // The next attempt is a new one.
    h.fake().refuse_streams = false;
    h.send(UiToAudio::CaptureMeasurement(false));
    wizard_measures(&mut h);

    // The stream ends on its own.
    h.engine.stop_lane(IN, crate::wasapi::Stop::Keep);
    h.engine.on_capture_measurement_ended();
    h.tick(Duration::from_millis(33));
    assert_eq!(engaged_writes(&mut h), [true]);

    // Sleep, and the power switch: off for as long as they last, and back after them.
    let mut h = raw_capture_harness(true);
    wizard_measures(&mut h);
    h.send(UiToAudio::SystemSleeping(true));
    assert!(!measures(&h));
    h.send(UiToAudio::CaptureMeasurement(false));
    assert!(!h.engine.capture_session.engaged);
    h.send(UiToAudio::SystemSleeping(false));
    h.tick(Duration::from_millis(33));
    assert!(h.engine.capture_session.engaged);

    let mut h = raw_capture_harness(true);
    wizard_measures(&mut h);
    let power = |want| UiToAudio::SetAsDefault {
        direction: IN,
        want,
    };
    h.send(power(false));
    assert!(!measures(&h));
    h.send(UiToAudio::CaptureMeasurement(false));
    assert!(!h.engine.capture_session.engaged);
    h.send(power(true));
    assert!(h.engine.capture_session.engaged);
}

#[test]
fn another_microphone_ends_the_pause_of_the_measured_one() {
    // The wizard's: the effect goes to the microphone picked now, which gives RAW unprocessed.
    let mut h = raw_capture_harness(true);
    wizard_measures(&mut h);
    let mut other = mic_probe(&mic2().id);
    other.raw_supported = Some(true);
    h.fake().capture_probe = other;
    h.send(UiToAudio::SelectDevice {
        node_name: mic2().id.clone(),
        direction: IN,
    });
    h.engine.devices_dirty = true;
    h.tick(Duration::from_millis(33));
    assert_eq!(
        h.engine.capture_session.active_endpoint,
        Some(mic2().id.clone())
    );

    // The output calibration's.
    let mut h = raw_capture_harness(true);
    h.send(UiToAudio::Measure(measure_request(1, &microphone().id)));
    assert!(h.engine.measure.is_some() && !h.engine.capture_session.engaged);
    h.fake().capture_probe = mic_probe(&mic2().id);
    h.send(UiToAudio::SelectDevice {
        node_name: mic2().id.clone(),
        direction: IN,
    });
    assert_eq!(
        h.engine.capture_session.active_endpoint,
        Some(mic2().id.clone())
    );
}

#[test]
fn a_measured_microphone_that_went_away_comes_back_with_its_effect() {
    let mut h = raw_capture_harness(true);
    let probe = h.fake().capture_probe.clone();
    let list = |h: &mut Harness, endpoints: Vec<Endpoint>, probe: capture_apo::CaptureProbe| {
        h.fake().endpoints = endpoints;
        h.fake().capture_probe = probe;
        h.send(UiToAudio::RescanDevices);
    };
    let gone = capture_apo::CaptureProbe {
        selected: None,
        selected_id: None,
        raw_supported: None,
        raw_processed: false,
        listed: Vec::new(),
        registered: Vec::new(),
        ..probe.clone()
    };
    wizard_measures(&mut h);
    list(&mut h, vec![speakers(), mic2()], gone.clone());
    assert!(!measures(&h) && !h.engine.capture_session.engaged);
    h.send(UiToAudio::CaptureMeasurement(false));
    list(
        &mut h,
        vec![speakers(), microphone(), mic2()],
        probe.clone(),
    );
    assert!(h.engine.capture_session.engaged);

    h.send(UiToAudio::Measure(measure_request(1, &microphone().id)));
    assert!(h.engine.measure.is_some() && !h.engine.capture_session.engaged);
    list(&mut h, vec![speakers(), mic2()], gone);
    h.send(UiToAudio::StopMeasure { generation: 1 });
    list(&mut h, vec![speakers(), microphone(), mic2()], probe);
    assert!(h.engine.capture_session.engaged);
}

#[test]
fn the_output_calibration_opens_the_microphone_with_the_effect_already_off() {
    use crossfx_core::calibration::MeasureFault;
    let mut h = raw_capture_harness(true);
    let id = microphone().id;
    let back = |h: &mut Harness, why: &str| {
        assert!(h.engine.measure.is_none(), "{why}");
        assert!(h.engine.capture_session.engaged, "{why}");
        assert_eq!(engaged_writes(h), [true], "{why}");
        h.fake().measure_workers.clear();
    };

    // Stopped by the window.
    h.send(UiToAudio::Measure(measure_request(1, &id)));
    assert_eq!(h.fake().measure_workers, [(id.clone(), Some(false))]);
    assert_eq!(engaged_writes(&mut h), [false]);
    h.send(UiToAudio::StopMeasure { generation: 1 });
    back(&mut h, "stopped");

    // Followed to its own end: off all the while, for longer than the lease's renewal.
    h.send(UiToAudio::Measure(measure_request(2, &id)));
    assert_eq!(engaged_writes(&mut h), [false]);
    let mut beats = 0;
    while h.engine.measure.is_some() {
        assert!(!h.engine.capture_session.engaged);
        assert!(h.fake().capture_writes.is_empty());
        beats += 1;
        assert!(beats < 1_000, "the measurement never ended");
        h.tick(Duration::from_millis(33));
    }
    assert!(beats > 61, "{beats} beats");
    assert!(h.messages().contains(&AudioToUi::Measurement {
        generation: 2,
        outcome: Err(MeasureFault::Interrupted),
    }));
    back(&mut h, "finished");

    // One in place of another: no word to the effect between the two.
    h.send(UiToAudio::Measure(measure_request(3, &id)));
    h.send(UiToAudio::Measure(measure_request(4, &id)));
    assert_eq!(engaged_writes(&mut h), [false]);
    // Asleep: off as everything is, and back when the system wakes.
    h.send(UiToAudio::SystemSleeping(true));
    assert!(h.engine.measure.is_none() && !h.engine.capture_session.engaged);
    h.send(UiToAudio::SystemSleeping(false));
    h.tick(Duration::from_millis(33));
    back(&mut h, "woken");
}

#[test]
fn the_output_calibration_is_refused_while_the_effect_cannot_be_switched_off() {
    use crossfx_core::calibration::MeasureRefusal;
    let mut h = raw_capture_harness(true);
    h.fake().capture_write_error = Some("0x88890004".to_owned());
    h.send(UiToAudio::Measure(measure_request(1, &microphone().id)));
    assert!(h.messages().contains(&AudioToUi::MeasureRefused {
        generation: 1,
        reason: MeasureRefusal::MicNotRaw,
    }));
    assert!(h.engine.measure.is_none() && !h.engine.measurement_hold);
    assert!(h.fake().measure_workers.is_empty(), "nothing was opened");
    h.fake().capture_write_error = None;
    h.tick(Duration::from_millis(250));
    assert!(h.engine.capture_session.engaged, "the effect goes on");
    h.send(UiToAudio::Measure(measure_request(2, &microphone().id)));
    assert!(h.engine.measure.is_some());
}

/// As in 1.2: a RAW stream passes the effect by, and other programs keep theirs processed.
#[test]
fn a_microphone_whose_list_leaves_raw_out_is_measured_with_the_effect_on() {
    let mut h = raw_capture_harness(false);
    h.send(UiToAudio::CaptureMeasurement(true));
    assert!(measures(&h), "at once");
    for _ in 0..100 {
        h.tick(Duration::from_millis(33));
    }
    h.send(UiToAudio::CaptureMeasurement(false));
    h.send(UiToAudio::Measure(measure_request(1, &microphone().id)));
    assert!(h.engine.measure.is_some());
    h.tick(Duration::from_millis(33));
    assert!(h.engine.capture_session.engaged);
    assert!(!engaged_writes(&mut h).contains(&false));

    // Nor does the measurement of another microphone concern the effect.
    let mut h = raw_capture_harness(true);
    h.send(UiToAudio::Measure(measure_request(1, &mic2().id)));
    assert_eq!(h.fake().measure_workers.len(), 1);
    h.tick(Duration::from_millis(33));
    assert!(h.engine.measure.is_some() && h.engine.capture_session.engaged);
    assert!(!engaged_writes(&mut h).contains(&false));
}

#[test]
fn the_status_says_at_once_whether_the_effect_is_given_raw_too() {
    let mut h = raw_capture_harness(false);
    assert!(!h.engine.capture_status_snapshot().raw_processed);
    let probe = capture_apo::CaptureProbe {
        raw_processed: true,
        ..h.fake().capture_probe.clone()
    };
    h.fake().capture_probe = probe;
    // Nothing else changes, and the status was told just now.
    h.engine.capture_status_at = Some(h.now);
    let _ = h.messages();
    h.engine.reprobe_capture_facts(h.now);
    h.engine.publish_capture_status(h.now, false);
    assert!(latest_microphone(&h).is_some_and(|snapshot| snapshot.raw_processed));

    // Where the effect does not have the microphone, nothing of CrossFX's processes RAW.
    h.fake().capture_probe.selected = Some(SelectedMicrophone::Ineligible {
        reason: "vendor_effects",
    });
    h.engine.reprobe_capture_facts(h.now);
    h.engine.publish_capture_status(h.now, false);
    assert!(latest_microphone(&h).is_some_and(|snapshot| !snapshot.raw_processed));
}

#[test]
fn the_status_tells_what_stands_in_the_way_on_every_microphone() {
    use crossfx_core::microphone_fit::{MicrophoneFit, MicrophoneObstacle};
    let mut h = capture_harness();
    start_capture(&mut h);
    h.engine.capture_status_at = Some(h.now);
    let _ = h.messages();
    let all = vec![
        MicrophoneFit {
            endpoint: microphone().id,
            name: microphone().friendly_name,
            obstacle: None,
        },
        MicrophoneFit {
            endpoint: "other".to_owned(),
            name: "Other".to_owned(),
            obstacle: Some(MicrophoneObstacle::VendorEffects),
        },
    ];
    h.fake().capture_probe.microphones.clone_from(&all);
    h.engine.reprobe_capture_facts(h.now);
    h.engine.publish_capture_status(h.now, false);
    assert_eq!(
        latest_microphone(&h).map(|told| told.microphones),
        Some(all)
    );
}

// ---- the devices' effects beside the APOs ------------------------------------------------------

/// What the application was last told of the devices' effects.
fn effects_told(h: &Harness) -> crossfx_core::enhancers::DeviceEffects {
    h.messages()
        .into_iter()
        .filter_map(|message| match message {
            AudioToUi::DeviceEffects(effects) => Some(effects),
            _ => None,
        })
        .next_back()
        .expect("told of the effects")
}

#[test]
fn in_apo_mode_the_devices_the_effects_are_on_have_their_makers_effects_looked_at() {
    use crossfx_core::enhancers::{
        EffectFacts, FindingId, Kind, MicrophoneFacts, OutputFacts, Processing, Spatial,
        VoiceClarity, findings,
    };
    let mut h = capture_harness();
    // A microphone some programs may open RAW.
    h.fake().capture_probe.raw_supported = Some(true);
    start_capture(&mut h);
    h.tick(Duration::from_secs(2));
    assert_eq!(h.fake().effects_wanted.len(), 1, "read once it is engaged");
    h.fake().effects_answer = Waited::Done(EffectFacts {
        outputs: vec![OutputFacts {
            id: speakers().id,
            label: "Speakers".to_owned(),
            // Spatial sound at the only device there is: nothing is twice.
            spatial: Some(Spatial::On(None)),
            kinds: Some(vec![Kind::Equalizer]),
            ..OutputFacts::default()
        }],
        microphones: vec![MicrophoneFacts {
            id: microphone().id,
            label: "Microphone".to_owned(),
            voice_clarity: Some(VoiceClarity::Enabled),
            ..MicrophoneFacts::default()
        }],
    });
    h.tick(Duration::from_millis(200));
    let on = Processing {
        power: true,
        noise_reduction: true,
    };
    let found = |told: &crossfx_core::enhancers::DeviceEffects| {
        findings(told, on)
            .into_iter()
            .map(|finding| (finding.id, finding.device))
            .collect::<Vec<_>>()
    };
    let lanes = effects_told(&h).lanes;
    assert!(lanes.output_runs && lanes.input_runs, "{lanes:?}");
    assert_eq!(lanes.role(&speakers().id), "real");
    assert_eq!(lanes.role(&microphone().id), "chosen");
    assert_eq!((lanes.virtual_output.clone(), lanes.cable), (None, None));
    // Nobody records: whether the effect gets the microphone with Windows' processing is not
    // known, and nothing is said of it.
    assert_eq!(lanes.raw, None);
    let maker = (FindingId::DeviceEffects, speakers().id);
    h.send(UiToAudio::ReadDeviceEffects(1));
    // An ordinary recording has Voice Clarity on it, a RAW one has not.
    for (mode, raw) in [(0, false), (crossfx_core::apo::APO_CAPTURE_MODE_RAW, true)] {
        h.forget();
        let mut hb = heartbeat(ApoAckState::Processing, 2, 1, h.fake().filetime);
        hb.mode = mode;
        h.fake().capture_heartbeats.insert(microphone().id, hb);
        h.tick(apo::APO_HEARTBEAT_POLL);
        // Told on the beat after the heartbeat was read.
        h.tick(Duration::from_millis(200));
        let told = effects_told(&h);
        assert_eq!(told.lanes.raw, Some(raw));
        let twice = (FindingId::VoiceTwice, microphone().id);
        let expected = if raw {
            vec![maker.clone()]
        } else {
            vec![twice, maker.clone()]
        };
        assert_eq!(found(&told), expected, "{mode}");
    }
    // The power off: the devices are named still, and nothing runs there.
    h.forget();
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: false,
    });
    let lanes = effects_told(&h).lanes;
    assert!(!lanes.output_runs);
    assert_eq!(lanes.real, Some(speakers().id));
}
