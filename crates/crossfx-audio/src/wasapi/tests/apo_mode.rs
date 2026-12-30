//! The Windows 11 APO mode in the engine (design rev 4 R4-D37..R4-D42; technical review
//! corrections TECH-9/10/11, SEC-1): engagement on the real target, lease renewal, heartbeat and
//! meters status, the load watchdog and path U, target switching, the handover wait when leaving
//! APO for a lane, and disengagement on power off, detach, sleep, exit, console loss and the
//! original FxSound.

use super::*;
use crate::APO_ORIGINAL_FXSOUND_RUNNING;
use crate::wasapi::apo;
use crate::wasapi::endpoints::{FarChoice, FarRule};
use crossfx_core::apo::{
    APO_EVENT_RESET_SPECTRUM, APO_LEASE_MS, ApoAckState, ApoControlBlob, ApoHeartbeat, ApoMeters,
    ApoStatusSnapshot,
};

pub(super) fn usable_probe(registered: &[&str]) -> apo::ApoProbe {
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

/// An engine on the machine `endpoints` with `mode` chosen, the APO registered on `registered`,
/// output defaults `output_defaults` and microphone defaults.
pub(super) fn apo_harness(
    endpoints: Vec<Endpoint>,
    output_defaults: Defaults,
    input_defaults: Defaults,
    mode: AudioMode,
    registered: &[&str],
) -> Harness {
    let mut h = harness_with(
        endpoints,
        output_defaults,
        input_defaults,
        &StartOptions {
            audio_mode: mode,
            ..StartOptions::default()
        },
    );
    h.fake().apo_probe = usable_probe(registered);
    h
}

fn simple_apo(mode: AudioMode, registered: &[&str]) -> Harness {
    apo_harness(
        vec![speakers(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        mode,
        registered,
    )
}

fn take_writes(h: &mut Harness) -> Vec<(String, ApoControlBlob)> {
    std::mem::take(&mut h.fake().apo_writes)
}

pub(super) fn heartbeat(state: ApoAckState, generation: u32, written_at: u64) -> ApoHeartbeat {
    ApoHeartbeat {
        pid: 1234,
        lock_serial: 1,
        mode: 0,
        applied_generation: generation,
        applied_major: 1,
        applied_minor: 0,
        known_minor: 0,
        channel_mask: 0,
        state,
        sample_rate: 48_000,
        channels: 2,
        frames_total: 96_000,
        processed_frames: 48_000,
        written_at,
        budget_left_frames: 100,
    }
}

#[test]
fn apo_mode_engages_the_real_target_with_no_output_lane_and_no_error() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    let resolution = h.engine.mode.clone().expect("resolved");
    assert_eq!(resolution.effective, Some(Entry::Apo));
    assert!(
        h.engine.lanes.output.stream.is_none(),
        "no virtual lane in APO mode"
    );
    assert!(h.engine.lanes.output.virtual_device.is_none());
    assert_eq!(
        h.engine.lanes.output.target,
        Some(speakers().id.clone()),
        "the lane's target is the real endpoint for the far end (TECH-10)"
    );
    assert!(
        !h.did()
            .iter()
            .any(|did| matches!(did, Did::Started(OUT, ..))),
        "no output stream is started: {:?}",
        h.did()
    );
    let messages = h.messages();
    assert!(
        !messages.iter().any(|message| matches!(
            message,
            AudioToUi::Error {
                direction: Some(DeviceDirection::Output),
                ..
            }
        )),
        "{messages:?}"
    );
    assert!(messages.iter().any(|message| matches!(
        message,
        AudioToUi::Attached {
            direction: DeviceDirection::Output,
            node_name: Some(id),
        } if *id == speakers().id
    )));
    assert!(messages.iter().any(|message| matches!(
        message,
        AudioToUi::ApoStatus(status) if status.engaged
            && status.target.as_deref() == Some(speakers().id.as_str())
    )));
    let writes = take_writes(&mut h);
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].0, speakers().id);
    let blob = writes[0].1;
    assert!(blob.engaged);
    assert_eq!(blob.generation, 1);
    assert_eq!(blob.lease_ms, APO_LEASE_MS);
    assert_eq!(blob.renewed_at, h.fake().filetime);
    assert_eq!(
        h.defaults(OUT),
        all_roles(&speakers().id),
        "APO mode claims no virtual default; the real device keeps its roles"
    );
}

#[test]
fn apo_mode_renews_the_lease_every_two_seconds_and_writes_changes_and_events() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    assert_eq!(take_writes(&mut h).len(), 1);
    h.tick(Duration::from_millis(1_000));
    assert!(h.fake().apo_writes.is_empty());
    h.tick(Duration::from_millis(999));
    assert!(h.fake().apo_writes.is_empty());
    h.tick(Duration::from_millis(1));
    let renewal = take_writes(&mut h);
    assert_eq!(renewal.len(), 1);
    assert!(renewal[0].1.engaged);
    assert_eq!(renewal[0].1.generation, 2, "renewal bumps the generation");
    assert_eq!(renewal[0].0, speakers().id);

    // A parameter change is written (throttled to 33 ms since the last write).
    h.params.write(DspParams {
        master_gain_db: 3.0,
        ..DspParams::default()
    });
    h.tick(Duration::from_millis(33));
    let changed = take_writes(&mut h);
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].1.params.master_gain_db, 3.0);
    assert_eq!(changed[0].1.generation, 3);

    // An event is written immediately, even inside the throttle window.
    h.dsp_events
        .output
        .send(DspEvent::ResetSpectrum)
        .expect("the event queue has room");
    h.tick(Duration::from_millis(1));
    let evented = take_writes(&mut h);
    assert_eq!(evented.len(), 1);
    assert_eq!(evented[0].1.events[APO_EVENT_RESET_SPECTRUM], 1);
    assert_eq!(evented[0].1.generation, 4);

    // Nothing changed: no write until the next renewal.
    h.tick(Duration::from_millis(1));
    assert!(h.fake().apo_writes.is_empty());
}

#[test]
fn params_power_off_disengages_and_mute_is_still_in_the_written_params() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    assert_eq!(take_writes(&mut h).len(), 1);

    h.params.write(DspParams {
        power: false,
        ..DspParams::default()
    });
    h.tick(Duration::from_millis(33));
    let off = take_writes(&mut h);
    assert_eq!(off.len(), 1);
    assert!(
        !off[0].1.engaged,
        "TECH-4: power off disengages instead of engaged + power=false"
    );
    assert_eq!(off[0].1.generation, 2);
    assert!(
        h.engine.mode.as_ref().and_then(|mode| mode.effective) == Some(Entry::Apo),
        "the mode stays APO, only the effect is disengaged"
    );
    h.tick(Duration::from_secs(2));
    assert!(
        h.fake().apo_writes.is_empty(),
        "a disengaged session renews nothing"
    );

    h.params.write(DspParams {
        mute: true,
        ..DspParams::default()
    });
    h.tick(Duration::from_millis(33));
    let on = take_writes(&mut h);
    assert_eq!(on.len(), 1);
    assert!(on[0].1.engaged);
    assert!(on[0].1.params.mute, "the mute bit still travels in params");
}

#[test]
fn heartbeat_and_meters_drive_the_apo_status_output_status_and_visualizer() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    let _ = take_writes(&mut h);
    let _ = h.messages();
    let written_at = h.fake().filetime;
    let hb = heartbeat(ApoAckState::Processing, 1, written_at);
    h.fake().apo_heartbeats.insert(speakers().id.clone(), hb);
    h.fake().apo_meters.insert(
        speakers().id.clone(),
        ApoMeters {
            frames_processed: 48_000,
            written_at,
            sample_rate: 48_000,
            active: true,
            peak_left: 0.75,
            peak_right: 0.5,
            spectrum: [0.5; 10],
        },
    );
    h.tick(apo::APO_HEARTBEAT_POLL);
    let messages = h.messages();
    assert!(
        messages.iter().any(|message| matches!(
            message,
            AudioToUi::ApoStatus(status)
                if status == &ApoStatusSnapshot {
                    heartbeat: Some(hb),
                    fresh: true,
                    processing: true,
                    engaged: true,
                    target: Some(speakers().id.clone()),
                    load_failed: false,
                    applied_change_generation: 1,
                }
        )),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|message| matches!(
            message,
            AudioToUi::Status { direction: DeviceDirection::Output, status }
                if status.processing && status.sample_rate == 48_000
                    && status.channels == 2 && status.processed_secs == 1
        )),
        "{messages:?}"
    );
    let meters = *h.meters.output.read();
    assert_eq!(meters.peak_left, 0.75);
    assert_eq!(meters.peak_right, 0.5);
    assert_eq!(meters.processed_samples, 48_000);
    assert!(meters.active);

    // A stale (older than 5 s) or future heartbeat is not fresh and not processing.
    let stale = ApoHeartbeat {
        written_at: h.fake().filetime.saturating_sub(6 * 10_000_000),
        ..hb
    };
    h.fake().apo_heartbeats.insert(speakers().id.clone(), stale);
    h.tick(apo::APO_HEARTBEAT_POLL);
    let _ = h.messages();
    let future = ApoHeartbeat {
        written_at: h.fake().filetime + 20_000_000,
        ..hb
    };
    h.fake()
        .apo_heartbeats
        .insert(speakers().id.clone(), future);
    h.tick(apo::APO_HEARTBEAT_POLL);
    assert!(
        !h.messages()
            .iter()
            .any(|message| matches!(message, AudioToUi::ApoStatus(_))),
        "a changed stale/future written_at is coalesced, not sent at once"
    );
    h.tick(Duration::from_millis(800));
    let messages = h.messages();
    assert!(
        messages.iter().any(|message| matches!(
            message,
            AudioToUi::ApoStatus(status)
                if !status.fresh
                    && !status.processing
                    && status
                        .heartbeat
                        .is_some_and(|hb| hb.written_at == future.written_at)
        )),
        "the coalesced snapshot carries the new stale/future stamp: {messages:?}"
    );
}

#[test]
fn target_is_the_main_default_then_the_user_pick_then_the_first_registered() {
    // Main default on an unregistered endpoint, user picked a registered one: that becomes the
    // target and Windows Console+Multimedia are set to it (TECH-9).
    let [headphones] = [headphones()];
    let mut h = apo_harness(
        vec![speakers(), headphones.clone(), microphone()],
        all_roles(&headphones.id),
        all_roles(&microphone().id),
        AudioMode::Apo,
        &[speakers().id.as_str()],
    );
    h.engine.memory.get_mut(OUT).user_selected = speakers().id.clone();
    h.start();
    assert_eq!(h.engine.lanes.output.target, Some(speakers().id.clone()));
    let did = h.did();
    assert!(
        did.contains(&Did::SetDefault(OUT, speakers().id.clone(), Role::Console)),
        "{did:?}"
    );
    assert!(
        did.contains(&Did::SetDefault(
            OUT,
            speakers().id.clone(),
            Role::Multimedia
        )),
        "{did:?}"
    );
    assert_eq!(
        h.defaults(OUT).get(Role::Console),
        Some(speakers().id.as_str())
    );
    assert_eq!(
        h.defaults(OUT).get(Role::Multimedia),
        Some(speakers().id.as_str())
    );
    let writes = take_writes(&mut h);
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].0, speakers().id);

    // Main default registered wins over the user pick: one target only.
    let mut h = apo_harness(
        vec![speakers(), headphones.clone(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        AudioMode::Apo,
        &[speakers().id.as_str(), headphones.id.as_str()],
    );
    h.engine.memory.get_mut(OUT).user_selected = headphones.id.clone();
    h.start();
    assert_eq!(h.engine.lanes.output.target, Some(speakers().id.clone()));
    let writes = take_writes(&mut h);
    assert_eq!(
        writes
            .iter()
            .map(|(id, blob)| (id.as_str(), blob.engaged))
            .collect::<Vec<_>>(),
        [
            (headphones.id.as_str(), false),
            (speakers().id.as_str(), true)
        ],
        "the other registered endpoint gets engaged=false before the target engages"
    );

    // No default registered: the first registered eligible endpoint is targeted.
    let mut h = apo_harness(
        vec![speakers(), headphones.clone(), microphone()],
        all_roles(&headphones.id),
        all_roles(&microphone().id),
        AudioMode::Apo,
        &[speakers().id.as_str()],
    );
    h.start();
    assert_eq!(h.engine.lanes.output.target, Some(speakers().id.clone()));
    let writes = take_writes(&mut h);
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].0, speakers().id);
}

#[test]
fn picking_real_and_virtual_devices_in_apo_mode_and_a_default_change_switch_one_target() {
    let headphones = headphones();
    let [cable_in, cable_out] = cable();
    let mut h = apo_harness(
        vec![
            speakers(),
            headphones.clone(),
            microphone(),
            cable_in.clone(),
            cable_out,
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        AudioMode::Apo,
        &[speakers().id.as_str(), headphones.id.as_str()],
    );
    h.start();
    assert_eq!(
        std::mem::take(&mut h.fake().apo_writes)
            .into_iter()
            .map(|(id, blob)| (id, blob.engaged))
            .collect::<Vec<_>>(),
        [
            (headphones.id.clone(), false),
            (speakers().id.clone(), true)
        ]
    );
    h.forget();

    // Selecting a registered real output while APO is effective: new target, Windows defaults
    // Console+Multimedia moved, old target disengaged before the new one engages.
    h.send(UiToAudio::SelectDevice {
        node_name: headphones.id.clone(),
        direction: OUT,
    });
    let did = h.did();
    assert!(did.contains(&Did::SetDefault(OUT, headphones.id.clone(), Role::Console)));
    assert!(did.contains(&Did::SetDefault(
        OUT,
        headphones.id.clone(),
        Role::Multimedia
    )));
    let writes: Vec<(String, ApoControlBlob)> = std::mem::take(&mut h.fake().apo_writes);
    assert_eq!(writes.len(), 2, "{writes:?}");
    assert_eq!(writes[0].0, speakers().id);
    assert!(!writes[0].1.engaged);
    assert_eq!(writes[1].0, headphones.id);
    assert!(writes[1].1.engaged);
    assert_eq!(
        writes[1].1.generation,
        writes[0].1.generation + 1,
        "one target engages; the old one disengaged first"
    );
    assert_eq!(h.engine.lanes.output.target, Some(headphones.id.clone()));

    // Selecting a virtual cable while APO is effective does nothing.
    h.forget();
    h.send(UiToAudio::SelectDevice {
        node_name: cable_in.id.clone(),
        direction: OUT,
    });
    assert!(h.fake().apo_writes.is_empty());
    assert_eq!(h.engine.lanes.output.target, Some(headphones.id.clone()));
    assert_eq!(
        h.engine.memory.get(OUT).user_selected,
        headphones.id,
        "the ignored pick is not remembered"
    );

    // A Windows default change to another registered endpoint switches the target.
    h.send(UiToAudio::SelectDevice {
        node_name: speakers().id.clone(),
        direction: OUT,
    });
    let _ = std::mem::take(&mut h.fake().apo_writes);
    h.forget();
    h.event(Event::DefaultChanged {
        direction: OUT,
        role: Role::Multimedia,
        id: Some(headphones.id.clone()),
    });
    let writes: Vec<(String, ApoControlBlob)> = std::mem::take(&mut h.fake().apo_writes);
    assert_eq!(writes.len(), 2, "{writes:?}");
    assert_eq!(writes[0].0, speakers().id);
    assert!(!writes[0].1.engaged);
    assert_eq!(writes[1].0, headphones.id);
    assert!(writes[1].1.engaged);
    assert_eq!(h.engine.lanes.output.target, Some(headphones.id.clone()));
}

#[test]
fn leaving_apo_for_a_lane_waits_for_the_disengage_ack_or_two_seconds_before_the_stream() {
    let [cable_in, cable_out] = cable();
    let mut h = apo_harness(
        vec![speakers(), microphone(), cable_in.clone(), cable_out],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        AudioMode::Apo,
        &[speakers().id.as_str()],
    );
    h.start();
    assert!(h.engine.lanes.output.stream.is_none());
    let _ = std::mem::take(&mut h.fake().apo_writes);
    h.forget();

    h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
    assert_eq!(
        h.engine.mode.as_ref().and_then(|mode| mode.effective),
        Some(Entry::Cable)
    );
    let writes: Vec<(String, ApoControlBlob)> = std::mem::take(&mut h.fake().apo_writes);
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].0, speakers().id);
    assert!(!writes[0].1.engaged, "the old target is disengaged");
    let disengage_generation = writes[0].1.generation;
    assert!(
        h.engine.lanes.output.stream.is_none(),
        "no lane stream starts before the effect acknowledges the disengage"
    );
    assert!(
        !h.did()
            .iter()
            .any(|did| matches!(did, Did::Started(OUT, ..))),
        "{:?}",
        h.did()
    );
    assert!(h.engine.apo_disengage_pending.is_some());

    // A fresh heartbeat with applied_generation >= disengage generation and state != Processing
    // acknowledges it; the lane starts at once.
    let now_ft = h.fake().filetime;
    h.fake().apo_heartbeats.insert(
        speakers().id.clone(),
        heartbeat(ApoAckState::Disengaged, disengage_generation, now_ft),
    );
    h.tick(apo::APO_HEARTBEAT_POLL);
    assert!(h.engine.apo_disengage_pending.is_none());
    assert!(
        h.did()
            .iter()
            .any(|did| matches!(did, Did::Started(OUT, capture, _) if *capture == cable_in.id)),
        "{:?}",
        h.did()
    );
}

#[test]
fn leaving_apo_for_a_lane_starts_it_after_the_bounded_wait_without_an_ack() {
    let [cable_in, cable_out] = cable();
    let mut h = apo_harness(
        vec![speakers(), microphone(), cable_in.clone(), cable_out],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        AudioMode::Apo,
        &[speakers().id.as_str()],
    );
    h.start();
    let _ = h.messages();
    h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
    assert!(h.engine.lanes.output.stream.is_none());
    h.tick(Duration::from_millis(1_999));
    assert!(h.engine.lanes.output.stream.is_none());
    h.tick(Duration::from_millis(1));
    assert!(h.engine.apo_disengage_pending.is_none());
    assert!(
        h.did()
            .iter()
            .any(|did| matches!(did, Did::Started(OUT, capture, _) if *capture == cable_in.id)),
        "the bounded wait is over: the lane starts with a warning: {:?}",
        h.did()
    );
}

#[test]
fn leaving_apo_with_a_processing_heartbeat_is_not_acknowledged() {
    let [cable_in, cable_out] = cable();
    let mut h = apo_harness(
        vec![speakers(), microphone(), cable_in, cable_out],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        AudioMode::Apo,
        &[speakers().id.as_str()],
    );
    h.start();
    h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
    let generation = h.fake().apo_writes.last().expect("disengage").1.generation;
    let now_ft = h.fake().filetime;
    h.fake().apo_heartbeats.insert(
        speakers().id.clone(),
        heartbeat(ApoAckState::Processing, generation, now_ft),
    );
    h.tick(apo::APO_HEARTBEAT_POLL);
    assert!(
        h.engine.lanes.output.stream.is_none(),
        "a Processing heartbeat does not acknowledge the disengage"
    );
    assert!(h.engine.apo_disengage_pending.is_some());
}

#[test]
fn the_input_lane_still_takes_a_cable_and_the_far_end_is_the_real_output() {
    let [cable_in, cable_out] = cable();
    let mut h = apo_harness(
        vec![
            speakers(),
            microphone(),
            cable_in.clone(),
            cable_out.clone(),
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        AudioMode::Apo,
        &[speakers().id.as_str()],
    );
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    assert_eq!(
        h.engine
            .lanes
            .input
            .virtual_device
            .as_ref()
            .map(|device| (device.render.as_str(), device.capture.as_deref())),
        Some((cable_in.id.as_str(), Some(cable_out.id.as_str()))),
        "the input lane takes the free cable in APO mode"
    );
    h.send(UiToAudio::KeepInputAwake(true));
    assert!(
        h.did()
            .iter()
            .any(|did| matches!(did, Did::Started(IN, cap, render) if *cap == microphone().id && *render == cable_in.id)),
        "the microphone lane plays into the cable in APO mode: {:?}",
        h.did()
    );
    assert_eq!(
        h.engine.far.choice,
        FarChoice::Device {
            id: speakers().id.clone(),
            rule: FarRule::OutputLane,
        },
        "the far end is the real endpoint APO mode stands on"
    );
    assert!(h.engine.lanes.output.stream.is_none());
    let messages = h.messages();
    assert!(
        !messages.iter().any(|message| matches!(
            message,
            AudioToUi::Error {
                direction: Some(DeviceDirection::Output),
                ..
            }
        )),
        "{messages:?}"
    );
    assert!(
        !messages.iter().any(|message| matches!(
            message,
            AudioToUi::Error { message, .. } if message.contains("virtual")
        )),
        "{messages:?}"
    );
}

#[test]
fn switching_from_a_lane_mode_to_apo_stops_the_lane_and_hands_the_default_back_first() {
    let [cable_in, cable_out] = cable();
    let mut h = apo_harness(
        vec![speakers(), microphone(), cable_in.clone(), cable_out],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        AudioMode::Cable,
        &[speakers().id.as_str()],
    );
    h.start();
    assert!(
        h.engine.lanes.output.stream.is_some(),
        "the cable lane runs first"
    );
    assert_eq!(
        h.defaults(OUT).get(Role::Multimedia),
        Some(cable_in.id.as_str())
    );
    let _ = take_writes(&mut h);
    h.forget();
    h.send(UiToAudio::SetAudioMode(AudioMode::Apo));
    assert!(h.engine.lanes.output.stream.is_none());
    assert!(h.engine.lanes.output.virtual_device.is_none());
    assert_eq!(h.engine.lanes.output.target, Some(speakers().id.clone()));
    assert_eq!(
        h.defaults(OUT).get(Role::Console),
        Some(speakers().id.as_str()),
        "the cable claim was handed back before APO engaged"
    );
    assert_eq!(
        h.defaults(OUT).get(Role::Multimedia),
        Some(speakers().id.as_str())
    );
    let writes = take_writes(&mut h);
    assert!(
        writes
            .iter()
            .any(|(id, blob)| *id == speakers().id && blob.engaged),
        "{writes:?}"
    );
    assert!(
        h.did()
            .iter()
            .any(|did| matches!(did, Did::Stopped(OUT, _))),
        "the cable lane stopped: {:?}",
        h.did()
    );
}

#[test]
fn power_off_detach_sleep_shutdown_and_the_original_fxsound_disengage_at_once() {
    // Power off and on.
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    let _ = std::mem::take(&mut h.fake().apo_writes);
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: false,
    });
    let off = std::mem::take(&mut h.fake().apo_writes);
    assert_eq!(off.len(), 1);
    assert!(!off[0].1.engaged);
    h.tick(Duration::from_secs(2));
    assert!(h.fake().apo_writes.is_empty(), "power off does not renew");
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: true,
    });
    let on = std::mem::take(&mut h.fake().apo_writes);
    assert_eq!(on.len(), 1);
    assert!(on[0].1.engaged);

    // Detach the output lane.
    h.send(UiToAudio::DetachLane(OUT));
    let off = std::mem::take(&mut h.fake().apo_writes);
    assert_eq!(off.len(), 1);
    assert!(!off[0].1.engaged);

    // Sleep disengages; the wake engages again on the settle.
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    let _ = std::mem::take(&mut h.fake().apo_writes);
    h.send(UiToAudio::SystemSleeping(true));
    let off = std::mem::take(&mut h.fake().apo_writes);
    assert_eq!(off.len(), 1);
    assert!(!off[0].1.engaged);
    h.send(UiToAudio::SystemSleeping(false));
    let on = std::mem::take(&mut h.fake().apo_writes);
    assert_eq!(on.len(), 1);
    assert!(on[0].1.engaged);

    // Shutdown writes the disengaged blob from the control thread before the loop ends.
    h.engine.control(UiToAudio::Shutdown, h.now);
    let off = std::mem::take(&mut h.fake().apo_writes);
    assert_eq!(off.len(), 1);
    assert!(!off[0].1.engaged);

    // The original FxSound starting disengages (its check is armed in APO mode) and shows A1
    // instead of the lane's virtual-device warning; quitting engages again.
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    let _ = std::mem::take(&mut h.fake().apo_writes);
    let _ = h.messages();
    h.fake().original = Some(r"C:\Program Files\FxSound LLC\FxSound\FxSound.exe".to_owned());
    h.tick(ORIGINAL_EVERY);
    let off = std::mem::take(&mut h.fake().apo_writes);
    assert_eq!(off.len(), 1);
    assert!(!off[0].1.engaged);
    let messages = h.messages();
    let warnings: Vec<&str> = messages
        .iter()
        .filter_map(|message| match message {
            AudioToUi::Warning {
                direction: Some(DeviceDirection::Output),
                message,
            } => Some(message.as_str()),
            _ => None,
        })
        .collect();
    let expected_a1 = crossfx_core::i18n::tr(APO_ORIGINAL_FXSOUND_RUNNING);
    assert_eq!(
        warnings,
        [expected_a1.as_str()],
        "APO mode sends notice A1, never the lane's ORIGINAL_FXSOUND_RUNNING text"
    );
    h.fake().original = None;
    h.tick(ORIGINAL_EVERY);
    let on = std::mem::take(&mut h.fake().apo_writes);
    assert_eq!(on.len(), 1);
    assert!(on[0].1.engaged);
}

#[test]
fn console_loss_disengages_and_the_return_engages_again() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    let _ = std::mem::take(&mut h.fake().apo_writes);
    h.fake().console = false;
    h.event(Event::Console);
    let off = std::mem::take(&mut h.fake().apo_writes);
    assert_eq!(off.len(), 1);
    assert!(!off[0].1.engaged);
    let resolution = h.engine.mode.clone().expect("resolved");
    assert_eq!(
        resolution.status(Entry::Apo).reason,
        Some(Reason::OtherSession)
    );
    assert_ne!(resolution.effective, Some(Entry::Apo));

    h.fake().console = true;
    h.event(Event::Console);
    let on = std::mem::take(&mut h.fake().apo_writes);
    assert_eq!(on.len(), 1, "back in the console session APO engages again");
    assert!(on[0].1.engaged);
}

#[test]
fn negative_load_verdict_runs_path_u_falls_back_and_shows_not_loaded() {
    let headphones = headphones();
    let [cable_in, cable_out] = cable();
    let mut h = apo_harness(
        vec![speakers(), headphones, microphone(), cable_in, cable_out],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        AudioMode::Apo,
        &[speakers().id.as_str()],
    );
    h.start();
    let _ = std::mem::take(&mut h.fake().apo_writes);
    h.forget();
    h.fake().playing.insert(speakers().id.clone(), vec![42]);
    h.tick(apo::APO_HEARTBEAT_POLL); // the throttled playing check sees playback and starts the timer
    h.tick(apo::APO_LOAD_TIMEOUT); // the shared probe opens the endpoint
    assert!(h.fake().apo_removed_clsid.is_empty());
    h.tick(apo::APO_HEARTBEAT_POLL); // and still no heartbeat, with the playback going on
    assert_eq!(h.fake().apo_removed_clsid, [speakers().id.clone()]);
    assert!(h.engine.apo_load_failed());
    let writes: Vec<(String, ApoControlBlob)> = std::mem::take(&mut h.fake().apo_writes);
    assert!(
        writes
            .iter()
            .any(|(id, blob)| *id == speakers().id && !blob.engaged),
        "the failed engagement is disengaged: {writes:?}"
    );
    let resolution = h.engine.mode.clone().expect("resolved");
    assert_eq!(
        resolution.status(Entry::Apo).reason,
        Some(Reason::ApoNotLoaded),
        "load_failed holds this run, even after path U removed the listing"
    );
    assert_eq!(
        resolution.unavailable,
        Some(Unavailable {
            entry: Entry::Apo,
            reason: Reason::ApoNotLoaded,
        })
    );
    assert_ne!(resolution.effective, Some(Entry::Apo));
    assert!(
        resolution.effective.is_some(),
        "falls back to a lane: {resolution:?}"
    );
    assert!(h.engine.apo_disengage_pending.is_some());
    // A lane starts only after the disengage acknowledgement.
    let pending_generation = h
        .fake()
        .apo_writes
        .last()
        .map_or(0, |(_, blob)| blob.generation);
    let _ = pending_generation;
    assert!(
        h.engine.lanes.output.stream.is_none(),
        "waiting for the disengage acknowledgement before the lane starts"
    );
    let now_ft = h.fake().filetime;
    let generation = h
        .engine
        .apo_disengage_pending
        .as_ref()
        .expect("pending")
        .generation;
    h.fake().apo_heartbeats.insert(
        speakers().id.clone(),
        heartbeat(ApoAckState::Disengaged, generation, now_ft),
    );
    h.tick(apo::APO_HEARTBEAT_POLL);
    assert!(h.engine.apo_disengage_pending.is_none());
    assert!(
        h.did()
            .iter()
            .any(|did| matches!(did, Did::Started(OUT, ..))),
        "the fallback lane starts after the ack: {:?}",
        h.did()
    );
}

#[test]
fn fresh_processing_heartbeat_while_playing_prevents_the_negative_verdict() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    let _ = std::mem::take(&mut h.fake().apo_writes);
    h.fake().playing.insert(speakers().id.clone(), vec![42]);
    let now_ft = h.fake().filetime;
    h.fake().apo_heartbeats.insert(
        speakers().id.clone(),
        heartbeat(ApoAckState::Processing, 1, now_ft),
    );
    h.tick(Duration::from_secs(4));
    assert!(h.fake().apo_removed_clsid.is_empty());
    assert!(!h.engine.apo_load_failed());
    assert!(h.engine.apo_session.engaged);
    // A fresh heartbeat from the new clock keeps it healthy past another period.
    let now_ft = h.fake().filetime;
    h.fake().apo_heartbeats.insert(
        speakers().id.clone(),
        heartbeat(ApoAckState::Processing, 1, now_ft),
    );
    h.tick(Duration::from_secs(4));
    assert!(h.fake().apo_removed_clsid.is_empty());
    assert!(h.engine.apo_session.engaged);
}

#[test]
fn disengage_apo_suspends_until_refresh_apo() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    assert!(h.engine.apo_session.engaged);
    let _ = std::mem::take(&mut h.fake().apo_writes);
    h.send(UiToAudio::DisengageApo);
    let writes = std::mem::take(&mut h.fake().apo_writes);
    assert!(
        writes
            .iter()
            .any(|(id, blob)| *id == speakers().id && !blob.engaged),
        "DisengageApo writes a disengaged blob at once: {writes:?}"
    );
    assert!(!h.engine.apo_session.engaged);
    assert!(h.engine.apo_suspended);
    assert_eq!(
        h.engine.mode.as_ref().and_then(|m| m.effective),
        Some(Entry::Apo)
    );
    // While the remove helper runs, neither the 33 ms beat nor a resolution change re-engages.
    h.tick(Duration::from_millis(500));
    assert!(!h.engine.apo_session.engaged);
    assert!(
        h.fake().apo_writes.iter().all(|(_, blob)| !blob.engaged),
        "no engaged write while suspended: {:?}",
        h.fake().apo_writes
    );
    // RefreshApo after the helper finished clears the suspension and resolves again.
    let _ = std::mem::take(&mut h.fake().apo_writes);
    h.send(UiToAudio::RefreshApo);
    assert!(!h.engine.apo_suspended);
    assert!(
        h.fake()
            .apo_writes
            .iter()
            .any(|(id, blob)| *id == speakers().id && blob.engaged),
        "engages again after RefreshApo: {:?}",
        h.fake().apo_writes
    );
}

#[test]
fn refresh_apo_clears_the_load_verdict_and_reengages_when_usable_again() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    h.fake().playing.insert(speakers().id.clone(), vec![42]);
    h.tick(apo::APO_HEARTBEAT_POLL);
    h.tick(apo::APO_LOAD_TIMEOUT);
    h.tick(apo::APO_HEARTBEAT_POLL);
    assert!(h.engine.apo_load_failed());
    assert!(!h.engine.apo_session.engaged);
    // RefreshApo clears the verdict; the fake still reports the removed registration.
    h.send(UiToAudio::RefreshApo);
    assert!(!h.engine.apo_load_failed());
    let resolution = h.engine.mode.clone().expect("resolved");
    assert_eq!(
        resolution.status(Entry::Apo).reason,
        Some(Reason::ApoNotSetUp)
    );
    // The helper registered again: RefreshApo resolves to APO and engages.
    h.fake().apo_probe = usable_probe(&[speakers().id.as_str()]);
    h.fake().playing.clear();
    let _ = std::mem::take(&mut h.fake().apo_writes);
    h.send(UiToAudio::RefreshApo);
    let resolution = h.engine.mode.clone().expect("resolved");
    assert_eq!(resolution.effective, Some(Entry::Apo));
    assert_eq!(resolution.status(Entry::Apo).reason, None);
    let writes = std::mem::take(&mut h.fake().apo_writes);
    assert!(
        writes
            .iter()
            .any(|(id, blob)| *id == speakers().id && blob.engaged),
        "engages again after RefreshApo: {writes:?}"
    );
}

#[test]
fn broken_registration_probe_runs_path_u_without_playback_then_shows_not_loaded_and_not_set_up() {
    let [cable_in, cable_out] = cable();
    let mut h = apo_harness(
        vec![speakers(), microphone(), cable_in, cable_out],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        AudioMode::Apo,
        &[speakers().id.as_str()],
    );
    // A fresh probe shows the registration broken (e.g. the DLL replaced by a wrong-arch PE,
    // the COM class or context key missing, or Smart App Control enforcing): our CLSID stays
    // listed while the COM/DLL check fails. No playback is needed for path U.
    h.fake().apo_probe.facts.registered = false;
    h.fake().apo_probe.facts.registration_present = true;
    h.fake().apo_probe.com_ok = false;
    h.start();
    assert!(
        h.fake().apo_removed_clsid.is_empty(),
        "it may be a moment's"
    );
    outlast_the_confirmation(&mut h);
    assert_eq!(
        h.fake().apo_removed_clsid,
        [speakers().id.clone()],
        "path U removes our CLSID from the listed endpoint once it stays so"
    );
    assert!(h.engine.apo_load_failed());
    let resolution = h.engine.mode.clone().expect("resolved");
    assert_eq!(
        resolution.status(Entry::Apo).reason,
        Some(Reason::ApoNotLoaded),
        "the verdict holds while refresh has not cleared it"
    );
    assert_ne!(resolution.effective, Some(Entry::Apo));
    // RefreshApo clears the verdict; nothing lists our CLSID any more: not_set_up.
    h.send(UiToAudio::RefreshApo);
    assert!(!h.engine.apo_load_failed());
    let resolution = h.engine.mode.clone().expect("resolved");
    assert_eq!(
        resolution.status(Entry::Apo).reason,
        Some(Reason::ApoNotSetUp)
    );
}

#[test]
fn broken_probe_removal_is_always_reported_as_not_loaded_even_for_wrong_pe_and_sac() {
    // Wrong PE / missing context / missing COM all reach the engine as COM/DLL unhealthy or
    // context missing with the endpoint still listed: path U runs and the reason is not_loaded.
    for mutate in [
        (|probe: &mut apo::ApoProbe| {
            probe.facts.registered = false;
            probe.com_ok = false;
        }) as fn(&mut apo::ApoProbe),
        |probe: &mut apo::ApoProbe| {
            probe.facts.registered = true;
            let listed = probe.listed.clone();
            probe.missing_context = listed;
        },
    ] {
        let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
        mutate(&mut h.fake().apo_probe);
        h.start();
        outlast_the_confirmation(&mut h);
        assert_eq!(h.fake().apo_removed_clsid, [speakers().id.clone()]);
        assert!(h.engine.apo_load_failed());
        let resolution = h.engine.mode.clone().expect("resolved");
        assert_eq!(
            resolution.status(Entry::Apo).reason,
            Some(Reason::ApoNotLoaded),
            "{resolution:?}"
        );
    }
    // Smart App Control enforcing with the CLSID listed removes it too; the reason stays
    // SmartAppControl (higher priority than the negative load verdict).
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.fake().apo_probe.facts.smart_app_control = true;
    h.start();
    assert_eq!(
        mode_and_reason(&h),
        (None, Some(Reason::SmartAppControl)),
        "the mode is left at once"
    );
    outlast_the_confirmation(&mut h);
    assert_eq!(h.fake().apo_removed_clsid, [speakers().id.clone()]);
    let resolution = h.engine.mode.clone().expect("resolved");
    assert_eq!(
        resolution.status(Entry::Apo).reason,
        Some(Reason::SmartAppControl)
    );
}

#[test]
fn pending_restart_never_removes_and_broken_removal_is_not_retried_every_second() {
    // D32: a registration waiting for its restart stays untouched even if the probe looks
    // broken; the resolver reads RestartPending before the load verdict.
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.fake().apo_probe.facts.registered = false;
    h.fake().apo_probe.facts.restart_pending = true;
    h.fake().apo_probe.facts.registration_present = true;
    h.fake().apo_probe.com_ok = false;
    h.start();
    outlast_the_confirmation(&mut h);
    assert!(h.fake().apo_removed_clsid.is_empty());
    let resolution = h.engine.mode.clone().expect("resolved");
    assert_eq!(
        resolution.status(Entry::Apo).reason,
        Some(Reason::RestartPending)
    );
    // A failed path U attempt is not retried on every 1 s probe; RefreshApo allows one new
    // attempt, and after a successful removal + RefreshApo the reason becomes not_set_up.
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.fake().apo_probe.facts.registered = false;
    h.fake().apo_probe.facts.registration_present = true;
    h.fake().apo_probe.com_ok = false;
    h.fake().apo_remove_succeeds = false;
    h.start();
    outlast_the_confirmation(&mut h);
    assert_eq!(h.fake().apo_removed_clsid.len(), 1);
    for _ in 0..3 {
        h.tick(apo::APO_PROBE_PERIOD + Duration::from_millis(1));
    }
    assert_eq!(
        h.fake().apo_removed_clsid.len(),
        1,
        "a failed removal is attempted once per episode, not every probe"
    );
    assert!(h.engine.apo_load_failed());
    h.fake().apo_remove_succeeds = true;
    h.send(UiToAudio::RefreshApo);
    assert_eq!(
        h.fake().apo_removed_clsid.len(),
        1,
        "what was just repaired has its own time"
    );
    outlast_the_confirmation(&mut h);
    assert_eq!(h.fake().apo_removed_clsid.len(), 2);
    assert_eq!(
        h.engine
            .mode
            .as_ref()
            .and_then(|mode| mode.status(Entry::Apo).reason),
        Some(Reason::ApoNotLoaded)
    );
    h.send(UiToAudio::RefreshApo);
    assert_eq!(
        h.engine
            .mode
            .as_ref()
            .and_then(|mode| mode.status(Entry::Apo).reason),
        Some(Reason::ApoNotSetUp)
    );
}

#[test]
fn unsupported_format_and_out_of_memory_heartbeats_are_not_negative_load_evidence() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    let _ = take_writes(&mut h);
    h.fake().playing.insert(speakers().id.clone(), vec![42]);
    // Fresh unsupported_format, then stale (dead watcher): still loaded, no path U.
    let now_ft = h.fake().filetime;
    h.fake().apo_heartbeats.insert(
        speakers().id.clone(),
        heartbeat(ApoAckState::UnsupportedFormat, 1, now_ft),
    );
    h.tick(Duration::from_secs(1));
    assert!(h.fake().apo_removed_clsid.is_empty());
    assert!(h.engine.apo_session.engaged);
    h.tick(Duration::from_secs(10));
    assert!(
        h.fake().apo_removed_clsid.is_empty(),
        "a stale terminal heartbeat is still proof the effect loaded"
    );
    assert!(h.engine.apo_session.engaged);
    // Out of memory: fresh and stale, likewise not negative evidence.
    let now_ft = h.fake().filetime;
    h.fake().apo_heartbeats.insert(
        speakers().id.clone(),
        heartbeat(ApoAckState::OutOfMemory, 1, now_ft),
    );
    h.tick(Duration::from_secs(1));
    assert!(h.fake().apo_removed_clsid.is_empty());
    h.tick(Duration::from_secs(10));
    assert!(h.fake().apo_removed_clsid.is_empty());
    assert!(h.engine.apo_session.engaged);
}

/// Ticks of the watchdog's poll for `by`, as the control thread runs, never one jump.
fn run_for(h: &mut Harness, by: Duration) {
    let end = h.now + by;
    while h.now < end {
        h.tick(apo::APO_HEARTBEAT_POLL);
    }
}

fn show(h: &mut Harness, state: ApoAckState) {
    let now_ft = h.fake().filetime;
    h.fake()
        .apo_heartbeats
        .insert(speakers().id, heartbeat(state, 1, now_ft));
}

#[test]
fn an_effect_seen_loaded_is_never_unregistered_by_playback_that_bypasses_it() {
    // An exclusive player takes the device after the effect processed, or showed itself loaded in
    // any other state: the session plays on, the last heartbeat goes stale.
    for state in [
        ApoAckState::Processing,
        ApoAckState::PassThrough,
        ApoAckState::Disengaged,
    ] {
        let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
        h.start();
        show(&mut h, state);
        h.tick(apo::APO_HEARTBEAT_POLL);
        show(&mut h, ApoAckState::PassThrough);
        h.fake().playing.insert(speakers().id, vec![42]);
        run_for(&mut h, Duration::from_secs(60));
        assert!(h.fake().apo_removed_clsid.is_empty(), "{state:?}");
        assert!(!h.engine.apo_load_failed());
        assert!(h.engine.apo_session.engaged);
        assert_eq!(h.fake().render_shared_probes_asked, 0);
    }
}

#[test]
fn an_endpoint_held_exclusively_from_the_start_gives_no_load_verdict() {
    for answer in [
        capture_apo::SharedCaptureProbe::Exclusive,
        capture_apo::SharedCaptureProbe::Unavailable,
    ] {
        let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
        h.fake().render_shared_probe = answer;
        h.start();
        h.fake().playing.insert(speakers().id, vec![42]);
        run_for(&mut h, Duration::from_secs(60));
        assert!(h.fake().apo_removed_clsid.is_empty(), "{answer:?}");
        assert!(!h.engine.apo_load_failed());
        assert!(h.engine.apo_session.engaged);
        let asked = h.fake().render_shared_probes_asked;
        assert!((2..=12).contains(&asked), "once a timeout: {asked}");
        // Shared playback the effect is still missing from is a verdict again.
        h.fake().render_shared_probe = capture_apo::SharedCaptureProbe::Shared;
        run_for(&mut h, Duration::from_secs(6));
        assert_eq!(h.fake().apo_removed_clsid, [speakers().id]);
    }
}

#[test]
fn the_shared_probe_can_show_the_effect_loaded_or_the_playback_over() {
    // The probe's own shared graph loads the effect, which writes its heartbeat.
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    h.fake().playing.insert(speakers().id, vec![42]);
    h.tick(apo::APO_HEARTBEAT_POLL);
    h.tick(apo::APO_LOAD_TIMEOUT);
    assert_eq!(h.fake().render_shared_probes_asked, 1);
    show(&mut h, ApoAckState::PassThrough);
    run_for(&mut h, Duration::from_secs(30));
    assert!(h.fake().apo_removed_clsid.is_empty());

    // The exclusive stream ended just before the probe, which therefore opened.
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    h.fake().playing.insert(speakers().id, vec![42]);
    h.tick(apo::APO_HEARTBEAT_POLL);
    h.tick(apo::APO_LOAD_TIMEOUT);
    assert_eq!(h.fake().render_shared_probes_asked, 1);
    h.fake().playing.clear();
    run_for(&mut h, Duration::from_secs(30));
    assert!(h.fake().apo_removed_clsid.is_empty());
}

#[test]
fn load_evidence_is_forgotten_on_refresh_a_service_restart_and_a_new_registration() {
    let refresh: fn(&mut Harness) = |h| h.send(UiToAudio::RefreshApo);
    let restart: fn(&mut Harness) = |h| h.fake().service_pid = Some(901);
    let register: fn(&mut Harness) = |h| {
        let listed = std::mem::take(&mut h.fake().apo_probe.listed);
        h.tick(apo::APO_PROBE_PERIOD);
        h.fake().apo_probe.listed = listed;
    };
    for (what, forget) in [
        ("refresh", refresh),
        ("restart", restart),
        ("register", register),
    ] {
        let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
        h.start();
        show(&mut h, ApoAckState::PassThrough);
        h.tick(apo::APO_HEARTBEAT_POLL);
        assert_eq!(h.engine.apo_load_evidence.len(), 1);
        // Past the old heartbeat's freshness for a registration that merely came back.
        h.tick(Duration::from_secs(6));
        assert_eq!(
            h.engine.apo_load_evidence.len(),
            1,
            "it outlives the heartbeat"
        );
        forget(&mut h);
        h.tick(apo::APO_PROBE_PERIOD);
        assert!(h.engine.apo_load_evidence.is_empty(), "{what}");
        h.fake().playing.insert(speakers().id, vec![42]);
        run_for(&mut h, Duration::from_secs(6));
        assert_eq!(h.fake().apo_removed_clsid, [speakers().id], "{what}");
    }

    // A heartbeat still fresh, but written before the refresh, is the old effect's.
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    show(&mut h, ApoAckState::PassThrough);
    h.tick(apo::APO_HEARTBEAT_POLL);
    h.send(UiToAudio::RefreshApo);
    h.tick(apo::APO_HEARTBEAT_POLL);
    assert!(h.engine.apo_heartbeat_fresh);
    assert!(h.engine.apo_load_evidence.is_empty());
}

#[test]
fn watchdog_skips_com_while_processing_and_throttles_the_playing_check() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    let _ = take_writes(&mut h);
    h.fake().sessions_asked = 0;
    for _ in 0..3 {
        let now_ft = h.fake().filetime;
        h.fake().apo_heartbeats.insert(
            speakers().id.clone(),
            heartbeat(ApoAckState::Processing, 1, now_ft),
        );
        h.tick(Duration::from_secs(1));
    }
    assert_eq!(
        h.fake().sessions_asked,
        0,
        "a healthy Processing heartbeat must return before any COM session enumeration"
    );
    // No heartbeat while playing: the playing check runs at most every 200 ms, one session
    // enumeration each time.
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    h.fake().sessions_asked = 0;
    h.fake().playing.insert(speakers().id.clone(), vec![42]);
    h.tick(apo::APO_HEARTBEAT_POLL);
    let first = h.fake().sessions_asked;
    assert_eq!(first, 1);
    for _ in 0..5 {
        h.tick(Duration::from_millis(33));
    }
    assert_eq!(
        h.fake().sessions_asked,
        1,
        "33 ms beats do not enumerate sessions faster than the 200 ms watchdog poll"
    );
    h.tick(Duration::from_millis(200));
    assert_eq!(h.fake().sessions_asked, 2);
}

#[test]
fn apo_status_publish_coalesces_frames_and_sends_meaningful_changes_at_once() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    let _ = take_writes(&mut h);
    let _ = h.messages();
    let mut hb = heartbeat(ApoAckState::Processing, 1, h.fake().filetime);
    h.fake().apo_heartbeats.insert(speakers().id.clone(), hb);
    h.tick(apo::APO_HEARTBEAT_POLL);
    let statuses = |h: &Harness| -> usize {
        h.messages()
            .into_iter()
            .filter(|message| matches!(message, AudioToUi::ApoStatus(_)))
            .count()
    };
    // The processing transition is meaningful: one status right away.
    assert_eq!(statuses(&mut h), 1);
    // Frames-only / written_at / renewal changes over the next 800 ms are coalesced.
    for _ in 0..4 {
        hb.frames_total += 960;
        hb.processed_frames += 960;
        hb.applied_generation += 1;
        hb.written_at = h.fake().filetime;
        h.fake().apo_heartbeats.insert(speakers().id.clone(), hb);
        h.tick(apo::APO_HEARTBEAT_POLL);
    }
    assert_eq!(
        statuses(&mut h),
        0,
        "frames-only changes wait for the 1 s gate"
    );
    hb.frames_total += 960;
    hb.written_at = h.fake().filetime;
    h.fake().apo_heartbeats.insert(speakers().id.clone(), hb);
    h.tick(apo::APO_HEARTBEAT_POLL); // now 1 s after the last emission
    assert_eq!(statuses(&mut h), 1);
    // Another frames-only change inside the next second sends nothing...
    hb.frames_total += 960;
    hb.written_at = h.fake().filetime;
    h.fake().apo_heartbeats.insert(speakers().id.clone(), hb);
    h.tick(apo::APO_HEARTBEAT_POLL);
    assert_eq!(statuses(&mut h), 0);
    // ...but force bypasses the gate when something really changed.
    let _ = h.messages();
    hb.frames_total += 960;
    hb.written_at = h.fake().filetime;
    h.fake().apo_heartbeats.insert(speakers().id.clone(), hb);
    h.tick(apo::APO_HEARTBEAT_POLL);
    assert_eq!(statuses(&mut h), 0, "still inside the 1 s gate");
    let now = h.now;
    h.engine.publish_apo_status(now, true);
    assert!(
        h.messages()
            .iter()
            .any(|message| matches!(message, AudioToUi::ApoStatus(_)))
    );
}

#[test]
fn zero_or_stale_apo_meters_are_ignored_and_silenced_once() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    let _ = take_writes(&mut h);
    let processing = heartbeat(ApoAckState::Processing, 1, h.fake().filetime);
    h.fake()
        .apo_heartbeats
        .insert(speakers().id.clone(), processing);
    // Zero timestamp meters are not fresh: nothing reaches the visualizer.
    h.fake().apo_meters.insert(
        speakers().id.clone(),
        ApoMeters {
            frames_processed: 48_000,
            written_at: 0,
            sample_rate: 48_000,
            active: true,
            peak_left: 0.9,
            peak_right: 0.8,
            spectrum: [0.5; 10],
        },
    );
    h.tick(apo::APO_HEARTBEAT_POLL);
    assert_eq!(h.meters.output.read().peak_left, 0.0);
    // Fresh meters are shown...
    let now_ft = h.fake().filetime;
    h.fake().apo_meters.insert(
        speakers().id.clone(),
        ApoMeters {
            frames_processed: 48_000,
            written_at: now_ft,
            sample_rate: 48_000,
            active: true,
            peak_left: 0.75,
            peak_right: 0.5,
            spectrum: [0.5; 10],
        },
    );
    h.tick(apo::APO_METER_POLL);
    assert_eq!(h.meters.output.read().peak_left, 0.75);
    // ...and stale meters zero the synthetic meters once, so the visualizer falls silent.
    let stale_at = h.fake().filetime.saturating_sub(6 * 10_000_000);
    h.fake().apo_meters.insert(
        speakers().id.clone(),
        ApoMeters {
            written_at: stale_at,
            peak_left: 0.75,
            peak_right: 0.5,
            active: true,
            ..ApoMeters::default()
        },
    );
    let now_ft = h.fake().filetime;
    h.fake().apo_heartbeats.insert(
        speakers().id.clone(),
        heartbeat(ApoAckState::Processing, 1, now_ft),
    );
    h.tick(apo::APO_METER_POLL);
    let meters = *h.meters.output.read();
    assert_eq!((meters.peak_left, meters.peak_right), (0.0, 0.0));
    assert!(!meters.active);
    // A stopped effect (non-processing heartbeat) silences fresh meters too.
    let now_ft = h.fake().filetime;
    h.fake().apo_meters.insert(
        speakers().id.clone(),
        ApoMeters {
            frames_processed: 48_000,
            written_at: now_ft,
            sample_rate: 48_000,
            active: true,
            peak_left: 0.75,
            peak_right: 0.5,
            spectrum: [0.5; 10],
        },
    );
    h.tick(apo::APO_METER_POLL);
    assert_eq!(h.meters.output.read().peak_left, 0.75);
    let stale_ft = h.fake().filetime.saturating_sub(6 * 10_000_000);
    h.fake().apo_heartbeats.insert(
        speakers().id.clone(),
        heartbeat(ApoAckState::PassThrough, 1, stale_ft),
    );
    h.tick(apo::APO_HEARTBEAT_POLL);
    let meters = *h.meters.output.read();
    assert_eq!(meters.peak_left, 0.0);
    assert!(!meters.active);
}

#[test]
fn capx_write_failure_is_retried_after_200_ms_and_clears_the_error() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.fake().apo_write_error = Some("access denied".to_owned());
    h.start();
    assert!(
        !h.engine.apo_session.engaged,
        "no engaged claim after failed write"
    );
    assert_eq!(
        h.engine.apo_session.last_write_error.as_deref(),
        Some("access denied")
    );
    assert_eq!(
        h.engine.apo_write_warn_count, 1,
        "a failed write is logged once, not per beat"
    );
    assert!(
        h.engine.mode.as_ref().and_then(|mode| mode.effective) == Some(Entry::Apo),
        "the mode stays APO while the write is retried"
    );
    let attempts = h.fake().apo_write_attempts;
    assert!(attempts >= 1);
    h.tick(Duration::from_millis(100));
    assert_eq!(
        h.fake().apo_write_attempts,
        attempts,
        "retry is throttled to 200 ms"
    );
    h.tick(Duration::from_millis(100));
    assert_eq!(h.fake().apo_write_attempts, attempts + 1);
    assert_eq!(
        h.engine.apo_session.last_write_error.as_deref(),
        Some("access denied")
    );
    assert_eq!(
        h.engine.apo_write_warn_count, 1,
        "the same error on every retry beat is not logged again"
    );
    for beat in 0..3 {
        h.tick(Duration::from_millis(200));
        assert_eq!(
            h.engine.apo_write_warn_count, 1,
            "retry beat {beat} must not log the unchanged error again"
        );
    }
    h.fake().apo_write_error = None;
    h.tick(Duration::from_millis(200));
    assert!(
        h.engine.apo_session.engaged,
        "retry engages once writes succeed"
    );
    assert_eq!(h.engine.apo_session.last_write_error, None);
    assert!(
        take_writes(&mut h)
            .iter()
            .any(|(id, blob)| *id == speakers().id && blob.engaged)
    );
    // A renewal write failure is logged once, retried after 200 ms and cleared on success.
    h.fake().apo_write_error = Some("renewal failed".to_owned());
    h.tick(Duration::from_millis(2000 + 1));
    assert_eq!(
        h.engine.apo_session.last_write_error.as_deref(),
        Some("renewal failed")
    );
    assert_eq!(h.engine.apo_write_warn_count, 2);
    let failed_attempts = h.fake().apo_write_attempts;
    h.tick(Duration::from_millis(100));
    assert_eq!(h.fake().apo_write_attempts, failed_attempts);
    h.tick(Duration::from_millis(100));
    assert_eq!(h.fake().apo_write_attempts, failed_attempts + 1);
    assert_eq!(
        h.engine.apo_write_warn_count, 2,
        "the renewal retry with the same error stays unlogged"
    );
    h.fake().apo_write_error = None;
    h.tick(Duration::from_millis(200));
    assert_eq!(h.engine.apo_session.last_write_error, None);
    assert!(h.engine.apo_session.engaged);
    // After a success the same error string is a new episode and is logged again.
    h.fake().apo_write_error = Some("renewal failed".to_owned());
    h.tick(Duration::from_millis(2001));
    assert_eq!(
        h.engine.apo_session.last_write_error.as_deref(),
        Some("renewal failed")
    );
    assert_eq!(
        h.engine.apo_write_warn_count, 3,
        "a success reset the log-once state"
    );
}

#[test]
fn mixed_healthy_disabled_or_pack_listing_and_runnable_unlisted_endpoint_is_not_usable_nor_removed()
{
    let mut h = apo_harness(
        vec![speakers(), headphones(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        AudioMode::Apo,
        &[],
    );
    // Endpoint A is disabled (or under an effect pack) and lists our CLSID with its context
    // key; endpoint B is runnable but does not list our CLSID. COM/DLL are healthy: neither
    // path U nor a target may follow from A's residue.
    let mut probe = usable_probe(&[]);
    probe.facts.eligible_endpoints = 2;
    probe.facts.registration_present = true;
    probe.listed = vec![speakers().id.clone()];
    h.fake().apo_probe = probe;
    h.start();
    assert!(
        h.fake().apo_removed_clsid.is_empty(),
        "a healthy disabled/effect-pack listing is not broken registration: no path U"
    );
    assert!(
        h.fake().apo_writes.is_empty(),
        "no target is engaged when only the unlisted runnable endpoint exists"
    );
    assert_eq!(h.engine.lanes.output.target, None);
    assert!(
        !h.engine.apo_load_failed(),
        "a healthy disabled/pack listing is not negative load evidence"
    );
    let resolution = h.engine.mode.clone().expect("resolved");
    assert_eq!(
        resolution.status(Entry::Apo).reason,
        Some(Reason::ApoNotSetUp),
        "the mode is not falsely usable"
    );
    assert_ne!(resolution.effective, Some(Entry::Apo));
    assert!(!resolution.facts.apo.registered);
    assert!(
        resolution.facts.apo.registration_present,
        "the residue keeps Remove APO available"
    );
    // Periodic re-probing still leaves the healthy disabled/pack endpoint untouched.
    h.tick(apo::APO_PROBE_PERIOD + Duration::from_millis(1));
    assert!(h.fake().apo_removed_clsid.is_empty());
    assert_eq!(h.engine.lanes.output.target, None);
    assert!(!h.engine.apo_load_failed());
}

#[test]
fn watchdog_does_not_repeat_the_session_check_on_the_same_instant() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.fake().playing.insert(speakers().id.clone(), vec![42]);
    h.fake().sessions_asked = 0;
    h.start();
    assert_eq!(
        h.fake().sessions_asked,
        1,
        "the start beat enumerates sessions once"
    );
    h.fake().sessions_asked = 0;
    let now = h.now;
    // Elapsed zero must use the cached playing answer, not repeat the COM enumeration.
    h.engine.sync_apo(now);
    assert_eq!(h.fake().sessions_asked, 0);
    h.engine.sync_apo(now + Duration::from_millis(199));
    assert_eq!(h.fake().sessions_asked, 0);
    h.engine.sync_apo(now + Duration::from_millis(200));
    assert_eq!(h.fake().sessions_asked, 1);
}

#[test]
fn changed_stale_or_future_stamps_are_coalesced_and_the_snapshot_catches_up() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    let _ = take_writes(&mut h);
    let _ = h.messages();
    let statuses = |h: &mut Harness| -> Vec<ApoStatusSnapshot> {
        h.messages()
            .into_iter()
            .filter_map(|message| match message {
                AudioToUi::ApoStatus(status) => Some(status),
                _ => None,
            })
            .collect()
    };
    let mut hb = heartbeat(
        ApoAckState::PassThrough,
        1,
        h.fake().filetime.saturating_sub(6 * 10_000_000),
    );
    h.fake().apo_heartbeats.insert(speakers().id.clone(), hb);
    h.tick(apo::APO_HEARTBEAT_POLL);
    assert_eq!(
        statuses(&mut h).len(),
        1,
        "the first stale heartbeat is a meaningful snapshot change"
    );
    // A changed stamp on a stale heartbeat is not itself meaningful: the snapshot field moves,
    // but the wire stays quiet inside the 1 s gate.
    hb.written_at = h.fake().filetime.saturating_sub(10 * 10_000_000);
    h.fake().apo_heartbeats.insert(speakers().id.clone(), hb);
    h.tick(apo::APO_HEARTBEAT_POLL);
    assert_eq!(statuses(&mut h).len(), 0, "changed stale stamp coalesced");
    assert_eq!(
        h.engine
            .apo_last_heartbeat
            .map(|heartbeat| heartbeat.written_at),
        Some(hb.written_at),
        "the snapshot field tracks the new stale stamp"
    );
    // The same holds for a changed future stamp.
    hb.written_at = h.fake().filetime + 20_000_000;
    h.fake().apo_heartbeats.insert(speakers().id.clone(), hb);
    h.tick(apo::APO_HEARTBEAT_POLL);
    assert_eq!(statuses(&mut h).len(), 0, "changed future stamp coalesced");
    assert_eq!(
        h.engine
            .apo_last_heartbeat
            .map(|heartbeat| heartbeat.written_at),
        Some(hb.written_at),
        "the snapshot field tracks the new future stamp"
    );
    // Once the 1 s gate is due, the coalesced snapshot carries the updated stamp.
    h.tick(Duration::from_millis(600));
    let messages = statuses(&mut h);
    assert_eq!(messages.len(), 1);
    let status = messages.into_iter().next().expect("one status");
    assert!(!status.fresh && !status.processing);
    assert_eq!(
        status.heartbeat.map(|heartbeat| heartbeat.written_at),
        Some(hb.written_at)
    );
}

#[test]
fn applied_change_generation_advances_on_parameter_change_but_not_on_lease_renewal() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    let _ = take_writes(&mut h);
    let _ = h.messages();
    let mut hb = heartbeat(ApoAckState::Processing, 1, h.fake().filetime);
    h.fake().apo_heartbeats.insert(speakers().id.clone(), hb);
    h.tick(apo::APO_HEARTBEAT_POLL);
    assert_eq!(h.engine.apo_last_change_generation, 1);
    assert_eq!(h.engine.apo_applied_change_generation, 1);
    assert_eq!(h.engine.apo_status_snapshot().applied_change_generation, 1);
    // The 2 s lease renewal bumps the wire generation, but it is not an applied change.
    h.tick(Duration::from_millis(1_800));
    let renewal = take_writes(&mut h);
    assert_eq!(renewal.len(), 1);
    assert_eq!(renewal[0].1.generation, 2);
    assert_eq!(h.engine.apo_last_change_generation, 1);
    hb.applied_generation = 2;
    hb.written_at = h.fake().filetime;
    h.fake().apo_heartbeats.insert(speakers().id.clone(), hb);
    h.tick(apo::APO_HEARTBEAT_POLL);
    assert_eq!(
        h.engine.apo_applied_change_generation, 1,
        "acknowledging a renewal does not advance the applied change generation"
    );
    assert_eq!(h.engine.apo_status_snapshot().applied_change_generation, 1);
    // A real parameter change advances the change generation once written, and the heartbeat
    // advances the applied one only when it acknowledges that generation.
    h.params.write(DspParams {
        master_gain_db: 3.0,
        ..DspParams::default()
    });
    h.tick(Duration::from_millis(33));
    let changed = take_writes(&mut h);
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].1.generation, 3);
    assert_eq!(changed[0].1.params.master_gain_db, 3.0);
    assert_eq!(h.engine.apo_last_change_generation, 3);
    assert_eq!(
        h.engine.apo_applied_change_generation, 1,
        "not acknowledged yet"
    );
    hb.applied_generation = 3;
    hb.written_at = h.fake().filetime;
    h.fake().apo_heartbeats.insert(speakers().id.clone(), hb);
    h.tick(apo::APO_HEARTBEAT_POLL);
    assert_eq!(h.engine.apo_applied_change_generation, 3);
    assert_eq!(h.engine.apo_status_snapshot().applied_change_generation, 3);
}

fn output_muted(h: &Harness) -> Option<bool> {
    h.engine
        .lanes
        .output
        .stream
        .as_ref()
        .map(|stream| stream.shared().system_muted())
}

fn apo_beside_a_cable() -> Harness {
    let [cable_in, cable_out] = cable();
    apo_harness(
        vec![speakers(), microphone(), cable_in, cable_out],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        AudioMode::Apo,
        &[speakers().id.as_str()],
    )
}

#[test]
fn a_lane_that_follows_apo_mode_after_a_sleep_is_heard() {
    let mut h = apo_beside_a_cable();
    h.start();
    h.send(UiToAudio::SystemSleeping(true));
    h.send(UiToAudio::SystemSleeping(false));
    h.tick(Duration::from_secs(3600));
    h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
    h.tick(apo::APO_DISENGAGE_WAIT);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(output_muted(&h), Some(false));
}

#[test]
fn a_mode_changed_in_the_sleep_is_silent_until_the_wake() {
    let mut h = apo_beside_a_cable();
    h.start();
    h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
    h.tick(apo::APO_DISENGAGE_WAIT);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(output_muted(&h), Some(false));

    h.send(UiToAudio::SystemSleeping(true));
    h.send(UiToAudio::SetAudioMode(AudioMode::Apo));
    assert!(h.engine.lanes.output.stream.is_none());
    assert!(
        h.engine.lanes.output.system_mute,
        "asleep, the rules of APO mode leave the lane silent"
    );
    h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
    h.send(UiToAudio::SystemSleeping(false));
    h.tick(WAKE_MUTE);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(output_muted(&h), Some(false));
}

#[test]
fn a_pick_apo_mode_cannot_take_is_answered_with_the_device_it_stays_on() {
    let headphones = headphones();
    let mut h = apo_harness(
        vec![speakers(), headphones.clone(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        AudioMode::Apo,
        &[speakers().id.as_str()],
    );
    h.start();
    let attached = |h: &Harness| -> Vec<Option<String>> {
        h.messages()
            .into_iter()
            .filter_map(|message| match message {
                AudioToUi::Attached {
                    direction: DeviceDirection::Output,
                    node_name,
                } => Some(node_name),
                _ => None,
            })
            .collect()
    };
    let pick = |h: &mut Harness| {
        h.send(UiToAudio::SelectDevice {
            node_name: headphones.id.clone(),
            direction: OUT,
        });
    };
    let _ = attached(&h);
    pick(&mut h);
    assert_eq!(attached(&h), [Some(speakers().id)]);
    pick(&mut h);
    assert_eq!(
        attached(&h),
        [Some(speakers().id)],
        "every pick is answered"
    );
    assert!(h.engine.apo_session.engaged);
    assert_ne!(h.engine.memory.get(OUT).user_selected, headphones.id);

    // With the lane off the pick switches it on, on the device the effect is set up on.
    h.send(UiToAudio::DetachLane(OUT));
    assert_eq!(attached(&h), [None]);
    assert!(!h.engine.apo_session.engaged);
    pick(&mut h);
    assert_eq!(attached(&h), [Some(speakers().id)]);
    assert!(h.engine.lanes.output.enabled);
    assert!(h.engine.apo_session.engaged);
}

#[test]
fn a_default_the_user_moves_off_the_effect_s_device_stays_there_with_a_ranking_too() {
    let headphones = headphones();
    let to_headphones = |h: &mut Harness| {
        for role in [Role::Console, Role::Multimedia] {
            h.fake()
                .defaults
                .output
                .set(role, Some(headphones.id.clone()));
        }
        for role in [Role::Console, Role::Multimedia] {
            h.event(Event::DefaultChanged {
                direction: OUT,
                role,
                id: Some(headphones.id.clone()),
            });
        }
    };
    let ranked = |endpoints: Vec<Endpoint>| {
        let mut h = apo_harness(
            endpoints,
            all_roles(&speakers().id),
            all_roles(&microphone().id),
            AudioMode::Apo,
            &[speakers().id.as_str()],
        );
        h.start();
        h.send(UiToAudio::SetDevicePriority {
            direction: OUT,
            names: vec![speakers().id, headphones.id.clone()],
            new_devices_first: false,
        });
        h.send(UiToAudio::SelectDevice {
            node_name: speakers().id,
            direction: OUT,
        });
        h.forget();
        h
    };
    let moved = |h: &Harness| {
        h.did()
            .into_iter()
            .filter(|did| matches!(did, Did::SetDefault(..)))
            .collect::<Vec<_>>()
    };

    let mut h = ranked(vec![speakers(), headphones.clone(), microphone()]);
    to_headphones(&mut h);
    for _ in 0..20 {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert_eq!(moved(&h), [], "the user's own move is left alone");

    // A headset just connected, which Windows makes the default before it can be listed.
    let mut h = ranked(vec![speakers(), microphone()]);
    to_headphones(&mut h);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(moved(&h), [], "not decided yet");
    h.fake().endpoints.push(headphones.clone());
    for _ in 0..20 {
        h.tick(SUPERVISOR_PERIOD);
    }
    assert_eq!(moved(&h), []);
}

fn engaged_writes(h: &mut Harness) -> Vec<(String, bool)> {
    take_writes(h)
        .into_iter()
        .map(|(id, blob)| (id, blob.engaged))
        .collect()
}

#[test]
fn a_failed_disengaged_write_is_retried_until_the_lease_is_up() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    let _ = take_writes(&mut h);
    h.fake().apo_write_error = Some("CAPX busy".to_owned());
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: false,
    });
    assert!(!h.engine.apo_session.engaged);
    let attempts = h.fake().apo_write_attempts;
    h.tick(Duration::from_millis(199));
    assert_eq!(h.fake().apo_write_attempts, attempts);
    h.tick(Duration::from_millis(1));
    assert_eq!(h.fake().apo_write_attempts, attempts + 1);
    h.fake().apo_write_error = None;
    h.tick(Duration::from_millis(200));
    assert_eq!(engaged_writes(&mut h), [(speakers().id, false)]);
    h.tick(Duration::from_millis(200));
    assert_eq!(engaged_writes(&mut h), [], "written once");

    // Nothing to stop once the effect's own lease has run out.
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: true,
    });
    h.fake().apo_write_error = Some("gone".to_owned());
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: false,
    });
    h.tick(Duration::from_millis(u64::from(APO_LEASE_MS)));
    assert!(h.engine.apo_disengage_retry.is_none());
    // And an engagement in between is never undone by an old retry.
    h.fake().apo_write_error = None;
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: true,
    });
    h.fake().apo_write_error = Some("CAPX busy".to_owned());
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: false,
    });
    h.fake().apo_write_error = None;
    let _ = take_writes(&mut h);
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: true,
    });
    h.tick(Duration::from_millis(400));
    assert_eq!(engaged_writes(&mut h).last(), Some(&(speakers().id, true)));
    assert!(h.engine.apo_session.engaged);
}

#[test]
fn a_lane_waits_out_the_lease_of_an_effect_it_could_not_disengage() {
    // Never written: the lane starts once the effect has stopped by itself.
    let mut h = apo_beside_a_cable();
    h.start();
    h.fake().apo_write_error = Some("CAPX busy".to_owned());
    h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
    let lease = Duration::from_millis(u64::from(APO_LEASE_MS));
    h.tick(lease - Duration::from_millis(1));
    assert!(h.engine.lanes.output.stream.is_none());
    h.tick(Duration::from_millis(1));
    assert!(h.engine.lanes.output.stream.is_some());

    // Written on a retry: the ordinary bounded wait from there.
    let mut h = apo_beside_a_cable();
    h.start();
    h.fake().apo_write_error = Some("CAPX busy".to_owned());
    h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
    h.tick(apo::APO_DISENGAGE_WAIT);
    assert!(h.engine.lanes.output.stream.is_none());
    h.fake().apo_write_error = None;
    h.tick(Duration::from_millis(200));
    h.tick(apo::APO_DISENGAGE_WAIT - Duration::from_millis(1));
    assert!(h.engine.lanes.output.stream.is_none());
    h.tick(Duration::from_millis(1));
    assert!(h.engine.lanes.output.stream.is_some());

    // The effect's device is unplugged: nothing plays there, and nothing waits for its lease.
    let headphones = headphones();
    let [cable_in, cable_out] = cable();
    let mut h = apo_harness(
        vec![
            speakers(),
            headphones.clone(),
            microphone(),
            cable_in,
            cable_out,
        ],
        all_roles(&headphones.id),
        all_roles(&microphone().id),
        AudioMode::Apo,
        &[headphones.id.as_str()],
    );
    h.start();
    assert!(h.engine.apo_session.engaged);
    h.fake().apo_write_error = Some("no such device".to_owned());
    h.fake()
        .endpoints
        .retain(|endpoint| endpoint.id != headphones.id);
    *h.fake().defaults.get_mut(OUT) = all_roles(&speakers().id);
    h.fake().apo_probe = usable_probe(&[]);
    h.send(UiToAudio::RescanDevices);
    assert!(h.engine.apo_disengage_pending.is_some());
    h.tick(apo::APO_DISENGAGE_WAIT);
    assert!(h.engine.apo_disengage_pending.is_none());
}

#[test]
fn another_endpoints_answer_does_not_end_the_wait_for_the_effect_that_still_runs() {
    let headphones = headphones();
    let [cable_in, cable_out] = cable();
    let mut h = apo_harness(
        vec![
            speakers(),
            headphones.clone(),
            microphone(),
            cable_in,
            cable_out,
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        AudioMode::Apo,
        &[speakers().id.as_str(), headphones.id.as_str()],
    );
    h.start();
    assert_eq!(
        h.engine.apo_session.active_endpoint.as_deref(),
        Some(speakers().id.as_str())
    );
    h.fake().apo_write_error = Some("CAPX busy".to_owned());
    h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
    // The headphones got the blob and their effect answers; the speakers' has not heard of it.
    let generation = h.engine.apo_session.generation;
    let answer = |h: &mut Harness, id: &str, state, generation| {
        let now_ft = h.fake().filetime;
        h.fake()
            .apo_heartbeats
            .insert(id.to_owned(), heartbeat(state, generation, now_ft));
    };
    answer(&mut h, &headphones.id, ApoAckState::Disengaged, generation);
    h.tick(Duration::from_millis(100));
    assert!(h.engine.lanes.output.stream.is_none());
    assert!(h.engine.apo_disengage_pending.is_some());

    // Written on a retry, and answered.
    h.fake().apo_write_error = None;
    h.tick(Duration::from_millis(200));
    answer(&mut h, &speakers().id, ApoAckState::Disengaged, generation);
    h.tick(Duration::from_millis(10));
    assert!(h.engine.lanes.output.stream.is_some());
}

#[test]
fn the_original_fxsound_keeps_the_default_it_claims_while_it_runs() {
    let mut h = apo_harness(
        vec![speakers(), fxsound(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        AudioMode::Apo,
        &[speakers().id.as_str()],
    );
    h.start();
    h.send(UiToAudio::SelectDevice {
        node_name: speakers().id,
        direction: OUT,
    });
    assert!(h.engine.apo_session.engaged);
    h.forget();
    h.fake().original = Some("FxSound.exe (process 12364)".to_owned());
    for role in [Role::Console, Role::Multimedia] {
        h.fake().defaults.output.set(role, Some(fxsound().id));
        h.event(Event::DefaultChanged {
            direction: OUT,
            role,
            id: Some(fxsound().id),
        });
    }
    assert!(h.engine.original.is_some());
    for _ in 0..30 {
        h.tick(SUPERVISOR_PERIOD);
    }
    let moved = |h: &Harness| {
        h.did()
            .into_iter()
            .filter(|did| matches!(did, Did::SetDefault(..)))
            .count()
    };
    assert_eq!(moved(&h), 0, "{:?}", h.did());
    assert!(!h.engine.apo_session.engaged);

    // Quit without giving it back: the device the user picked has the sound again.
    h.fake().original = None;
    h.tick(ORIGINAL_EVERY);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(
        h.defaults(OUT).get(Role::Multimedia),
        Some(speakers().id.as_str())
    );
    assert!(h.engine.apo_session.engaged);
}

// ---- the calibration, the soft stop and the test sound (1.3.0) ------------------------------

/// A heartbeat of the 1.3.0 effect, written now.
fn new_effect(h: &mut Harness, state: ApoAckState) -> ApoHeartbeat {
    let now = h.fake().filetime;
    ApoHeartbeat {
        known_minor: crossfx_core::apo::APO_BLOB_MINOR_V1_2,
        channel_mask: 0x3F,
        channels: 6,
        ..heartbeat(state, 1, now)
    }
}

fn effect_says(h: &mut Harness, heartbeat: ApoHeartbeat) {
    h.fake()
        .apo_heartbeats
        .insert(speakers().id.clone(), heartbeat);
}

fn calibrated() -> crossfx_core::calibration::OutputCalibration {
    let mut entry = crossfx_core::calibration::OutputCalibration::new(&speakers().id, "");
    entry.speakers_on = true;
    entry.swap_front = true;
    entry
}

fn sound(generation: u32, device: &str) -> crossfx_core::calibration::ProbeRequest {
    use crossfx_core::calibration::{Listening, ProbeRequest, ProbeSound};
    ProbeRequest {
        generation,
        device: device.to_owned(),
        port: String::new(),
        sound: ProbeSound::Channel(1),
        listening: Listening::Speakers,
        step: 2,
    }
}

/// The power switch as the app sends it: the parameters and the word on the default.
fn power(h: &mut Harness, on: bool, params_first: bool) {
    let params = DspParams {
        power: on,
        ..DspParams::default()
    };
    if params_first {
        h.params.write(params);
        h.tick(Duration::from_millis(33));
    }
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: on,
    });
    if !params_first {
        h.params.write(params);
        h.tick(Duration::from_millis(33));
    }
}

fn effect_answers(h: &mut Harness, arm: crossfx_core::apo::ApoProbeArm, phase: ProbePhase) {
    let written_at = h.fake().filetime;
    h.fake().apo_probes.insert(
        speakers().id.clone(),
        crossfx_core::apo::ApoProbeStatus {
            pid: 1234,
            lock_serial: 1,
            id: arm.id,
            generation: arm.generation,
            phase,
            slider_limits: false,
            written_at,
        },
    );
}

use crossfx_core::calibration::{MeasureRefusal, ProbePhase, ProbeRefusal};

#[test]
fn the_effect_gets_the_calibration_and_the_soft_stop_with_the_blob() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    let first = take_writes(&mut h).pop().expect("engaged").1;
    assert!(first.stages.soft_stop, "the power is on");
    assert!(h.messages().contains(&AudioToUi::CalibrationPlace(Some((
        speakers().id.clone(),
        String::new()
    )))));

    h.tick(Duration::from_millis(40));
    take_writes(&mut h);
    h.send(UiToAudio::SetOutputCalibrations(vec![calibrated()]));
    h.tick(Duration::from_millis(40));
    let writes = take_writes(&mut h);
    let blob = writes.last().expect("a changed calibration is written").1;
    assert!(
        blob.stages
            .calibration
            .speakers
            .is_some_and(|part| part.swap_front)
    );
    assert_eq!(blob.minor, crossfx_core::apo::APO_BLOB_MINOR_V1_2);

    // What it runs at comes from the effect, and the status says what it plays.
    let heartbeat = new_effect(&mut h, ApoAckState::Processing);
    effect_says(&mut h, heartbeat);
    h.tick(Duration::from_millis(250));
    h.tick(Duration::from_millis(250));
    let playing = h.engine.lanes.output.last_status.calibration;
    assert!(playing.speakers);
    assert_eq!(playing.entry, Some(0));
    assert_eq!(playing.layout.positions().iter().flatten().count(), 6);
    assert_eq!(
        playing.layout,
        crossfx_core::calibration::Layout::of_mask(0x3F, 6),
        "the effect and the engine read a mask alike"
    );
}

#[test]
fn an_older_effect_is_told_apart_and_its_status_claims_no_calibration() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    h.send(UiToAudio::SetOutputCalibrations(vec![calibrated()]));
    let now = h.fake().filetime;
    effect_says(&mut h, heartbeat(ApoAckState::Processing, 1, now));
    h.tick(Duration::from_millis(250));
    h.tick(Duration::from_millis(250));
    assert!(!h.engine.lanes.output.last_status.calibration.speakers);

    let _ = h.messages();
    h.send(UiToAudio::PlayProbe(sound(7, &speakers().id)));
    let now = h.fake().filetime;
    effect_says(&mut h, heartbeat(ApoAckState::Processing, 1, now));
    h.tick(Duration::from_millis(33));
    h.tick(Duration::from_millis(33));
    assert!(h.messages().contains(&AudioToUi::ProbeRefused {
        generation: 7,
        reason: ProbeRefusal::EffectOutdated,
    }));
    assert!(h.engine.probe_silence.is_none());
    assert!(
        take_writes(&mut h)
            .iter()
            .all(|(_, blob)| blob.stages.probe.is_none())
    );
    h.send(UiToAudio::Measure(
        crossfx_core::calibration::MeasureRequest {
            generation: 8,
            device: speakers().id.clone(),
            port: String::new(),
            mic: microphone().id.clone(),
            kind: crossfx_core::calibration::MeasureKind::Bass,
            listening: crossfx_core::calibration::Listening::Speakers,
            step: 0,
        },
    ));
    assert!(h.messages().contains(&AudioToUi::MeasureRefused {
        generation: 8,
        reason: MeasureRefusal::EffectOutdated,
    }));
    assert!(h.engine.measure.is_none());
}

/// A sweep of the tuning by ear from 1 to 16 kHz: longer than any other test sound.
fn sweep(generation: u32, device: &str) -> crossfx_core::calibration::ProbeRequest {
    use crossfx_core::calibration::{ProbeSound, SweepSound};
    crossfx_core::calibration::ProbeRequest {
        sound: ProbeSound::Sweep(SweepSound {
            low: SweepSound::step(1_000.0),
            high: SweepSound::step(16_000.0),
            falls: false,
            noise: false,
            round: false,
        }),
        ..sound(generation, device)
    }
}

/// An effect of 1.3.0 to 1.3.4 plays everything but the tuning by ear: the status says that none
/// plays, and a sweep, which it cannot read, is refused. This version's is given both.
#[test]
fn an_effect_without_the_tuning_is_refused_a_sweep_and_claims_no_tuning() {
    for (known, plays) in [
        (crossfx_core::apo::APO_BLOB_MINOR_V1_2, false),
        (crossfx_core::apo::APO_BLOB_MINOR_V1_3, true),
    ] {
        let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
        h.start();
        let mut entry = calibrated();
        entry.tone_on = true;
        entry.tone_filters = vec!["PK 1000 -3 1".to_owned()];
        h.send(UiToAudio::SetOutputCalibrations(vec![entry]));
        let says = |h: &mut Harness| {
            let heartbeat = ApoHeartbeat {
                known_minor: known,
                ..new_effect(h, ApoAckState::Processing)
            };
            effect_says(h, heartbeat);
        };
        says(&mut h);
        h.tick(Duration::from_millis(250));
        h.tick(Duration::from_millis(1_000));
        let playing = h.engine.lanes.output.last_status.calibration;
        assert!(playing.speakers, "the rest of the calibration plays");
        assert_eq!(playing.tuning, plays, "{known}");

        let _ = h.messages();
        take_writes(&mut h);
        h.send(UiToAudio::PlayProbe(sweep(7, &speakers().id)));
        says(&mut h);
        h.tick(Duration::from_millis(33));
        h.tick(Duration::from_millis(33));
        let asked = take_writes(&mut h)
            .iter()
            .find_map(|(_, blob)| blob.stages.probe);
        let refused = h.messages().contains(&AudioToUi::ProbeRefused {
            generation: 7,
            reason: ProbeRefusal::EffectOutdated,
        });
        assert_eq!(
            (refused, asked.map(|arm| arm.sound)),
            (!plays, plays.then(|| sweep(7, "").sound)),
            "{known}"
        );
        assert_eq!(h.engine.probe_silence.is_some(), plays);
        // Any other sound is played by both.
        h.send(UiToAudio::PlayProbe(sound(8, &speakers().id)));
        says(&mut h);
        h.tick(Duration::from_millis(33));
        h.tick(Duration::from_millis(33));
        let arm = take_writes(&mut h)
            .iter()
            .find_map(|(_, blob)| blob.stages.probe.filter(|arm| arm.generation == 8));
        assert!(arm.is_some(), "{known}");
    }
}

/// The silence under a sweep outlasts it, and the effect is waited for as long; the other sounds
/// keep theirs.
#[test]
fn the_silence_under_a_sweep_and_the_wait_for_it_last_as_long_as_it_takes() {
    let request = sweep(1, &speakers().id);
    let longest = test_sound::silence_longest(request.sound);
    assert_eq!(
        longest - test_sound::SILENCE_LONGEST,
        Duration::from_secs_f64(
            crossfx_dsp::probe::longest_seconds(request.sound)
                - crossfx_dsp::probe::LONGEST_SECONDS
        )
    );
    assert!(longest > Duration::from_secs(24), "four octaves, 6 s each");
    for request in [request, sound(1, &speakers().id)] {
        let longest = test_sound::silence_longest(request.sound);
        let ordinary = longest == test_sound::SILENCE_LONGEST;
        let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
        h.start();
        let says = |h: &mut Harness| {
            let heartbeat = ApoHeartbeat {
                known_minor: crossfx_core::apo::APO_BLOB_MINOR_V1_3,
                ..new_effect(h, ApoAckState::Processing)
            };
            effect_says(h, heartbeat);
        };
        h.send(UiToAudio::PlayProbe(request));
        says(&mut h);
        h.tick(Duration::from_millis(33));
        h.tick(Duration::from_millis(33));
        let arm = take_writes(&mut h)
            .pop()
            .and_then(|(_, blob)| blob.stages.probe)
            .expect("asked for");
        effect_answers(&mut h, arm, ProbePhase::Playing);
        h.tick(Duration::from_millis(33));
        // Still playing, over its silence, when an ordinary sound is long given up.
        h.tick(test_sound::SILENCE_LONGEST + Duration::from_millis(100));
        let over = |h: &Harness| {
            let dropped = h.engine.probe_status.load().phase == ProbePhase::Dropped;
            (dropped, h.engine.probe_silence.is_none())
        };
        assert_eq!(over(&h), (ordinary, ordinary));
        if ordinary {
            continue;
        }
        h.tick(longest - test_sound::SILENCE_LONGEST - Duration::from_millis(400));
        assert_eq!(over(&h), (false, false));
        h.tick(Duration::from_millis(400));
        assert_eq!(over(&h), (true, true));
    }
}

#[test]
fn an_effect_that_passes_the_sound_through_and_the_original_fxsound_claim_no_calibration() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    h.send(UiToAudio::SetOutputCalibrations(vec![calibrated()]));
    let heartbeat = new_effect(&mut h, ApoAckState::Processing);
    effect_says(&mut h, heartbeat);
    h.tick(Duration::from_millis(250));
    h.tick(Duration::from_millis(250));
    assert!(h.engine.lanes.output.last_status.calibration.speakers);
    let claims_nothing = |h: &Harness| {
        let playing = h.engine.lanes.output.last_status.calibration;
        assert_eq!(playing.entry, Some(0), "it is saved all the same");
        assert_eq!(playing.layout.len(), 6, "and the window lists the channels");
        !playing.speakers && !playing.profile && !playing.timing && !playing.room
    };

    // A format outside the effect's scope, long after its last word on it too.
    let heartbeat = new_effect(&mut h, ApoAckState::UnsupportedFormat);
    effect_says(&mut h, heartbeat);
    h.tick(Duration::from_millis(1_000));
    h.tick(Duration::from_millis(250));
    assert!(claims_nothing(&h));
    h.tick(Duration::from_secs(20));
    assert!(claims_nothing(&h));
    let heartbeat = new_effect(&mut h, ApoAckState::Processing);
    effect_says(&mut h, heartbeat);
    h.tick(Duration::from_millis(1_000));
    h.tick(Duration::from_millis(250));
    assert!(!claims_nothing(&h), "set up anew in a format it plays");

    h.fake().original = Some("FxSound.exe (process 12364)".to_owned());
    h.tick(ORIGINAL_EVERY);
    h.tick(Duration::from_millis(250));
    assert!(claims_nothing(&h));
    h.fake().original = None;
    h.tick(ORIGINAL_EVERY);
    h.tick(Duration::from_millis(250));
    assert!(!claims_nothing(&h));
}

#[test]
fn started_with_the_power_off_the_channels_are_known_all_the_same() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.fake()
        .shared_formats
        .insert(speakers().id.clone(), (48_000, 6, 0x3F));
    h.engine.lanes.output.want_default = false;
    h.params.write(DspParams {
        power: false,
        ..DspParams::default()
    });
    h.start();
    h.tick(Duration::from_millis(250));
    assert!(!h.engine.apo_session.engaged);
    assert!(h.messages().contains(&AudioToUi::CalibrationPlace(Some((
        speakers().id.clone(),
        String::new()
    )))));
    assert_eq!(
        h.engine.lanes.output.last_status.calibration.layout,
        crossfx_core::calibration::Layout::of_mask(0x3F, 6)
    );
}

#[test]
fn the_power_off_disengages_a_calibrated_device_too_and_the_power_on_brings_it_back() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    h.send(UiToAudio::SetOutputCalibrations(vec![calibrated()]));
    let heartbeat = new_effect(&mut h, ApoAckState::Processing);
    effect_says(&mut h, heartbeat);
    h.tick(Duration::from_millis(250));
    let on = take_writes(&mut h).pop().expect("engaged").1;
    assert!(on.engaged && on.stages.calibration.speakers.is_some());

    // The parameters and the word on the default, as the power switch sends them, in either order.
    for params_first in [true, false] {
        power(&mut h, false, params_first);
        let off = take_writes(&mut h);
        assert!(!off.is_empty() && off.iter().all(|(_, blob)| !blob.engaged));
        for _ in 0..4 {
            let heartbeat = new_effect(&mut h, ApoAckState::Disengaged);
            effect_says(&mut h, heartbeat);
            h.tick(Duration::from_millis(1_000));
        }
        assert!(!h.engine.apo_session.engaged);
        assert!(take_writes(&mut h).is_empty(), "and nothing renews it");

        power(&mut h, true, params_first);
        let on = take_writes(&mut h).pop().expect("engaged again").1;
        assert!(on.engaged && on.stages.calibration.speakers.is_some());
    }
}

#[test]
fn a_test_sound_is_asked_of_the_effect_once_it_answers_and_leaves_the_blob_when_over() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    let heartbeat = new_effect(&mut h, ApoAckState::Processing);
    effect_says(&mut h, heartbeat);
    h.tick(Duration::from_millis(250));
    h.tick(Duration::from_millis(1_000));
    let _ = h.messages();
    take_writes(&mut h);

    // Another device than the effect's.
    h.send(UiToAudio::PlayProbe(sound(1, &headphones().id)));
    assert!(h.messages().contains(&AudioToUi::ProbeRefused {
        generation: 1,
        reason: ProbeRefusal::Elsewhere,
    }));
    assert!(h.fake().silences.is_empty());

    h.send(UiToAudio::PlayProbe(sound(2, &speakers().id)));
    assert_eq!(h.fake().silences, [speakers().id], "into the real device");
    h.tick(Duration::from_millis(33));
    assert!(
        take_writes(&mut h)
            .iter()
            .all(|(_, blob)| blob.stages.probe.is_none()),
        "the effect has not answered since the silence started"
    );
    assert_eq!(h.engine.probe_status.load().phase, ProbePhase::Waiting);

    let heartbeat = new_effect(&mut h, ApoAckState::Processing);
    effect_says(&mut h, heartbeat);
    h.tick(Duration::from_millis(33));
    h.tick(Duration::from_millis(33));
    let blob = take_writes(&mut h).pop().expect("the request is written").1;
    let arm = blob.stages.probe.expect("asked for");
    assert_eq!((arm.generation, arm.step), (2, 2));
    assert!(arm.may_start(h.fake().filetime, 0));

    // Another id's word is not this one's.
    effect_answers(
        &mut h,
        crossfx_core::apo::ApoProbeArm {
            id: arm.id - 1,
            ..arm
        },
        ProbePhase::Ended,
    );
    h.tick(Duration::from_millis(33));
    assert_eq!(h.engine.probe_status.load().phase, ProbePhase::Waiting);
    effect_answers(&mut h, arm, ProbePhase::Playing);
    h.tick(Duration::from_millis(33));
    assert_eq!(h.engine.probe_status.load().phase, ProbePhase::Playing);
    assert_eq!(
        h.engine.apo_session.stages.probe.map(|arm| arm.id),
        Some(arm.id)
    );
    effect_answers(&mut h, arm, ProbePhase::Ended);
    h.tick(Duration::from_millis(33));
    assert_eq!(h.engine.probe_status.load().phase, ProbePhase::Ended);
    let last = take_writes(&mut h).pop().expect("written at once").1;
    assert!(last.engaged && last.stages.probe.is_none());

    // The next one, and a stop: it leaves the blob at once, under a new identity.
    h.send(UiToAudio::PlayProbe(sound(3, &speakers().id)));
    h.tick(Duration::from_millis(33));
    let next = take_writes(&mut h)
        .pop()
        .and_then(|(_, blob)| blob.stages.probe)
        .expect("the effect is known to run");
    assert!(next.id > arm.id);
    assert_eq!(h.fake().silences.len(), 1, "one stream of silence");
    h.send(UiToAudio::StopProbe);
    let stopped = take_writes(&mut h).pop().expect("written at once").1;
    assert!(stopped.stages.probe.is_none());
    assert_eq!(h.engine.probe_status.load().phase, ProbePhase::Ended);
    h.tick(Duration::from_millis(1_100));
    assert!(h.engine.probe_silence.is_none());
}

#[test]
fn a_test_sound_on_another_device_or_after_one_not_played_opens_its_own_silence() {
    let mut h = apo_harness(
        vec![speakers(), headphones(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        AudioMode::Apo,
        &[speakers().id.as_str(), headphones().id.as_str()],
    );
    h.start();
    h.send(UiToAudio::PlayProbe(sound(1, &speakers().id)));
    let heartbeat = new_effect(&mut h, ApoAckState::Processing);
    effect_says(&mut h, heartbeat);
    h.tick(Duration::from_millis(33));
    h.tick(Duration::from_millis(33));
    let arm = take_writes(&mut h)
        .pop()
        .and_then(|(_, blob)| blob.stages.probe)
        .expect("asked for");
    effect_answers(&mut h, arm, ProbePhase::Ended);
    h.tick(Duration::from_millis(33));
    assert!(
        h.engine.probe_silence.is_some(),
        "the silence outlasts the sound"
    );

    // The default moves, and the next sound is for the other device, while that silence runs.
    h.fake().defaults.output = all_roles(&headphones().id);
    h.event(Event::DefaultChanged {
        direction: OUT,
        role: Role::Multimedia,
        id: Some(headphones().id),
    });
    h.tick(Duration::from_millis(100));
    h.send(UiToAudio::PlayProbe(sound(2, &headphones().id)));
    assert_eq!(h.fake().silences, [speakers().id, headphones().id]);

    // Nobody answers there: the silence goes with the sound, and the next one opens its own.
    for _ in 0..31 {
        h.tick(Duration::from_millis(100));
    }
    assert_eq!(h.engine.probe_status.load().phase, ProbePhase::Dropped);
    assert!(h.engine.probe_silence.is_none());
    h.send(UiToAudio::PlayProbe(sound(3, &headphones().id)));
    assert_eq!(h.fake().silences.len(), 3);
}

#[test]
fn a_test_sound_the_effect_dropped_takes_its_silence_with_it() {
    // Windows set the device up anew under the sound (its format changed): the stream of silence
    // may have died with it.
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    h.send(UiToAudio::PlayProbe(sound(1, &speakers().id)));
    let heartbeat = new_effect(&mut h, ApoAckState::Processing);
    effect_says(&mut h, heartbeat);
    h.tick(Duration::from_millis(33));
    h.tick(Duration::from_millis(33));
    let arm = take_writes(&mut h)
        .pop()
        .and_then(|(_, blob)| blob.stages.probe)
        .expect("asked for");
    effect_answers(&mut h, arm, ProbePhase::Dropped);
    h.tick(Duration::from_millis(33));
    assert!(h.engine.probe_silence.is_none());
    h.send(UiToAudio::PlayProbe(sound(2, &speakers().id)));
    assert_eq!(h.fake().silences, [speakers().id, speakers().id]);
}

#[test]
fn a_test_sound_nobody_plays_is_given_up_and_a_lost_target_drops_it() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    // No effect answers at all.
    h.send(UiToAudio::PlayProbe(sound(1, &speakers().id)));
    for _ in 0..31 {
        h.tick(Duration::from_millis(100));
    }
    assert_eq!(h.engine.probe_status.load().phase, ProbePhase::Dropped);
    // One that takes the request and says nothing.
    h.send(UiToAudio::PlayProbe(sound(2, &speakers().id)));
    h.tick(Duration::from_millis(33));
    let heartbeat = new_effect(&mut h, ApoAckState::Processing);
    effect_says(&mut h, heartbeat);
    h.tick(Duration::from_millis(33));
    h.tick(Duration::from_millis(33));
    assert!(h.engine.apo_session.stages.probe.is_some());
    for _ in 0..36 {
        h.tick(Duration::from_millis(100));
    }
    assert_eq!(h.engine.probe_status.load().phase, ProbePhase::Dropped);
    assert!(h.engine.apo_session.stages.probe.is_none());
    // The effect is told to stop altogether.
    h.send(UiToAudio::PlayProbe(sound(3, &speakers().id)));
    h.send(UiToAudio::DisengageApo);
    let report = h.engine.probe_status.load();
    assert_eq!((report.generation, report.phase), (3, ProbePhase::Dropped));
    h.send(UiToAudio::PlayProbe(sound(4, &speakers().id)));
    assert!(h.messages().contains(&AudioToUi::ProbeRefused {
        generation: 4,
        reason: ProbeRefusal::Elsewhere,
    }));
}

#[test]
fn a_test_sound_is_refused_with_the_power_off_and_silence_is_never_started_for_it() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    power(&mut h, false, true);
    let _ = h.messages();
    take_writes(&mut h);
    h.send(UiToAudio::PlayProbe(sound(1, &speakers().id)));
    assert!(h.messages().contains(&AudioToUi::ProbeRefused {
        generation: 1,
        reason: ProbeRefusal::Elsewhere,
    }));
    h.tick(Duration::from_millis(33));
    assert!(h.fake().silences.is_empty());
    assert!(!h.engine.apo_session.engaged && take_writes(&mut h).is_empty());
}

#[test]
fn a_test_sound_carries_the_devices_volume() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    h.send(UiToAudio::PlayProbe(sound(1, &speakers().id)));
    let heartbeat = new_effect(&mut h, ApoAckState::Processing);
    effect_says(&mut h, heartbeat);
    h.tick(Duration::from_millis(33));
    h.tick(Duration::from_millis(33));
    let blob = take_writes(&mut h).pop().expect("the request is written").1;
    let arm = blob.stages.probe.expect("asked for");
    let volume = h
        .fake()
        .endpoint_level(&speakers().id)
        .map_or(0.0, |level| level.loudest().min(0.0));
    assert_eq!(arm.volume_db, volume);
}

#[test]
fn identities_never_repeat_and_a_clock_set_back_starts_over() {
    let mut link = apo_stages::StagesLink::default();
    let now = 134_000_000_000_000_000;
    let first = link.next_id(now);
    assert_eq!(first, now);
    assert_eq!(link.next_id(now), now + 1);
    assert_eq!(link.next_id(now - 5), now + 2);
    let hour = 36_000_000_000;
    assert_eq!(link.next_id(now - hour), now - hour);
}

/// An armed measurement on a microphone that hears silence, as [`super::super::measure`] starts one.
fn measuring(h: &mut Harness, generation: u32) {
    use crossfx_core::calibration::{Listening, MeasureKind, MeasureRequest};
    let worker = crate::measure_session::Worker::spawn(|stop, ring, ready| {
        ring.configure(48_000.0);
        for _ in 0..48_000 {
            ring.push(0.0);
        }
        let _ = ready.send(Ok(()));
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    let request = MeasureRequest {
        generation,
        device: speakers().id.clone(),
        port: String::new(),
        mic: microphone().id.clone(),
        kind: MeasureKind::Bass,
        listening: Listening::Speakers,
        step: 0,
    };
    h.engine.measure = Some(crate::measure_session::Measurement::start(
        request, worker, h.now,
    ));
    h.engine.measurement_hold = true;
    // The worker answers on a thread of its own.
    for _ in 0..2_000 {
        h.tick(Duration::from_millis(1));
        if !h.fake().silences.is_empty() {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("the measurement never asked for its signal");
}

#[test]
fn a_measurement_is_played_by_the_effect_and_ends_with_its_device() {
    use crossfx_core::calibration::{MeasureFault, MeasureKind, ProbeSound};
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    measuring(&mut h, 5);
    assert_eq!(h.fake().silences, [speakers().id]);
    let heartbeat = new_effect(&mut h, ApoAckState::Processing);
    effect_says(&mut h, heartbeat);
    h.tick(Duration::from_millis(33));
    h.tick(Duration::from_millis(33));
    let arm = take_writes(&mut h)
        .pop()
        .and_then(|(_, blob)| blob.stages.probe)
        .expect("the signal is asked of the effect");
    assert_eq!(arm.sound, ProbeSound::Measure(MeasureKind::Bass));
    effect_answers(&mut h, arm, ProbePhase::Playing);
    h.tick(Duration::from_millis(33));
    h.tick(Duration::from_millis(33));
    assert!(h.engine.measure.is_some(), "it follows the effect's word");
    let _ = h.messages();
    h.send(UiToAudio::DisengageApo);
    h.tick(Duration::from_millis(33));
    assert!(h.messages().contains(&AudioToUi::Measurement {
        generation: 5,
        outcome: Err(MeasureFault::Interrupted),
    }));
    assert!(h.engine.measure.is_none() && !h.engine.measurement_hold);
    assert!(h.engine.apo_session.stages.probe.is_none());
}

#[test]
fn a_measurement_an_older_effect_cannot_play_says_so() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    measuring(&mut h, 6);
    let now = h.fake().filetime;
    effect_says(&mut h, heartbeat(ApoAckState::Processing, 1, now));
    h.tick(Duration::from_millis(33));
    h.tick(Duration::from_millis(33));
    assert!(h.messages().contains(&AudioToUi::MeasureRefused {
        generation: 6,
        reason: MeasureRefusal::EffectOutdated,
    }));
    assert!(h.engine.measure.is_none() && h.engine.probe_silence.is_none());
}

// ---- presets by application in APO mode (R2, 1.3) ------------------------------------------------

fn app(binary: &str) -> crossfx_core::AppKey {
    crossfx_core::AppKey {
        binary: binary.to_owned(),
        name: String::new(),
        flatpak: String::new(),
    }
}

fn gaming_rule(binary: &str) -> UiToAudio {
    use crossfx_core::messages::{AppRoute, RouteParams};
    UiToAudio::SetAppRoutes(vec![AppRoute {
        direction: DeviceDirection::Output,
        app: app(binary),
        preset: "Gaming".to_owned(),
        params: RouteParams::Output(DspParams::default()),
        chain: String::new(),
    }])
}

/// A session that plays, without a meter: active counts as heard.
fn playing_session(pid: u32) -> crate::wasapi::SessionSound {
    crate::wasapi::SessionSound {
        pid,
        active: true,
        meter: None,
    }
}

/// Every word on who is in force, by program name.
fn told_in_force(h: &mut Harness) -> Vec<Option<String>> {
    h.messages()
        .into_iter()
        .filter_map(|message| match message {
            AudioToUi::AppInForce(app) => Some(app.map(|app| app.binary)),
            _ => None,
        })
        .collect()
}

/// The effect's heartbeat on `endpoint`, fresh from now.
fn beat(h: &mut Harness, endpoint: &str, state: ApoAckState) {
    let now = h.fake().filetime;
    h.fake()
        .apo_heartbeats
        .insert(endpoint.to_owned(), heartbeat(state, 1, now));
}

/// Ticks of 200 ms, the heartbeat on `endpoint` renewed as the effect does while it is locked.
fn run_beating(h: &mut Harness, endpoint: &str, state: ApoAckState, ticks: u32) {
    for _ in 0..ticks {
        beat(h, endpoint, state);
        h.tick(Duration::from_millis(200));
    }
}

/// APO mode on the speakers with a rule for game.exe, which plays there and is processed.
fn game_in_force(mut h: Harness) -> Harness {
    let target = speakers().id;
    h.start();
    h.fake().names.insert(100, "game.exe".to_owned());
    h.fake()
        .app_sessions
        .insert(target.clone(), vec![playing_session(100)]);
    h.send(gaming_rule("game.exe"));
    run_beating(&mut h, &target, ApoAckState::Processing, 3);
    assert_eq!(told_in_force(&mut h), vec![Some("game.exe".to_owned())]);
    h
}

#[test]
fn apo_mode_watches_the_real_target_and_puts_a_processed_application_in_force() {
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    h.tick(Duration::from_millis(200));
    assert_eq!(h.fake().watched_apps, Some(speakers().id));

    let mut h = game_in_force(simple_apo(AudioMode::Apo, &[speakers().id.as_str()]));
    // A stream that stops gives way as in the lane modes: 10 s of quiet.
    h.fake().app_sessions.clear();
    run_beating(&mut h, &speakers().id, ApoAckState::Processing, 45);
    assert!(told_in_force(&mut h).is_empty(), "still within 10 s");
    run_beating(&mut h, &speakers().id, ApoAckState::Processing, 10);
    assert_eq!(told_in_force(&mut h), vec![None]);
}

#[test]
fn apo_mode_ignores_an_application_the_effect_does_not_hear_but_lists_it() {
    let target = speakers().id;
    let mut h = simple_apo(AudioMode::Apo, &[target.as_str()]);
    h.start();
    h.forget();
    h.fake().names.insert(100, "game.exe".to_owned());
    h.fake()
        .app_sessions
        .insert(target.clone(), vec![playing_session(100)]);
    h.fake().playback_meters_asked = 0;
    h.send(gaming_rule("game.exe"));
    // Exclusive or RAW sound only: the effect is loaded and reports that it processes nothing.
    run_beating(&mut h, &target, ApoAckState::UnsupportedFormat, 10);
    let messages = h.messages();
    assert!(
        !messages
            .iter()
            .any(|message| matches!(message, AudioToUi::AppInForce(_))),
        "{messages:?}"
    );
    assert!(
        messages.iter().any(|message| matches!(
            message,
            AudioToUi::AppStreams(list) if list.iter().any(|s| s.app.binary == "game.exe")
        )),
        "it plays, and the Applications list says so: {messages:?}"
    );
    assert_eq!(h.fake().playback_meters_asked, 0, "no meter is of use");
    // The effect starts to hear it: now the rule is in force.
    run_beating(&mut h, &target, ApoAckState::Processing, 3);
    assert_eq!(told_in_force(&mut h), vec![Some("game.exe".to_owned())]);
    // A short loss of processing (a format change) keeps it; a long one gives way.
    run_beating(&mut h, &target, ApoAckState::UnsupportedFormat, 5);
    run_beating(&mut h, &target, ApoAckState::Processing, 2);
    assert!(told_in_force(&mut h).is_empty());
    run_beating(&mut h, &target, ApoAckState::UnsupportedFormat, 55);
    assert_eq!(told_in_force(&mut h), vec![None]);
}

#[test]
fn another_crossfx_process_on_the_real_device_is_no_application() {
    let target = speakers().id;
    let mut h = simple_apo(AudioMode::Apo, &[target.as_str()]);
    h.start();
    h.forget();
    let own = std::env::current_exe()
        .ok()
        .and_then(|path| Some(path.file_name()?.to_string_lossy().into_owned()))
        .expect("the test has a program name");
    h.fake().names.insert(100, own);
    h.fake()
        .app_sessions
        .insert(target.clone(), vec![playing_session(100)]);
    run_beating(&mut h, &target, ApoAckState::Processing, 3);
    assert!(
        !h.messages()
            .iter()
            .any(|message| matches!(message, AudioToUi::AppStreams(_)))
    );
}

#[test]
fn a_new_apo_target_moves_the_watch_and_keeps_the_choice() {
    let mut h = game_in_force(apo_harness(
        vec![speakers(), headphones(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        AudioMode::Apo,
        &[speakers().id.as_str(), headphones().id.as_str()],
    ));
    h.send(UiToAudio::SelectDevice {
        direction: DeviceDirection::Output,
        node_name: headphones().id,
    });
    // The game's stream follows the default a moment later.
    run_beating(&mut h, &headphones().id, ApoAckState::Disengaged, 5);
    assert_eq!(h.fake().watched_apps, Some(headphones().id));
    h.fake().app_sessions.clear();
    h.fake()
        .app_sessions
        .insert(headphones().id, vec![playing_session(100)]);
    run_beating(&mut h, &headphones().id, ApoAckState::Processing, 60);
    assert!(
        told_in_force(&mut h).is_empty(),
        "neither the move nor the time after it changed the preset"
    );
}

#[test]
fn power_off_removal_and_detach_end_the_apo_choice_and_sleep_freezes_it() {
    let make = || game_in_force(simple_apo(AudioMode::Apo, &[speakers().id.as_str()]));

    let mut h = make();
    h.send(UiToAudio::SetAsDefault {
        direction: DeviceDirection::Output,
        want: false,
    });
    h.tick(Duration::from_millis(200));
    assert_eq!(told_in_force(&mut h), vec![None], "power off");
    assert_eq!(h.fake().watched_apps, None);

    let mut h = make();
    h.send(UiToAudio::DisengageApo);
    h.tick(Duration::from_millis(200));
    assert_eq!(
        told_in_force(&mut h),
        vec![None],
        "the APO is being removed"
    );
    assert_eq!(h.fake().watched_apps, None);

    let mut h = make();
    h.send(UiToAudio::DetachLane(DeviceDirection::Output));
    assert_eq!(told_in_force(&mut h), vec![None], "detached");

    let mut h = make();
    h.send(UiToAudio::SystemSleeping(true));
    h.tick(Duration::from_secs(20));
    assert!(told_in_force(&mut h).is_empty(), "asleep: frozen");
    h.send(UiToAudio::SystemSleeping(false));
    run_beating(&mut h, &speakers().id, ApoAckState::Processing, 20);
    assert!(told_in_force(&mut h).is_empty(), "awake: the same choice");
}

#[test]
fn an_apo_that_does_not_engage_holds_the_choice_for_three_seconds_then_nobody() {
    let mut h = game_in_force(simple_apo(AudioMode::Apo, &[speakers().id.as_str()]));
    let now = h.now;
    h.engine.disengage_apo(now, "a test");
    // Nothing engages it again in this test: the writer is not run.
    h.engine
        .update_app_presets(now + Duration::from_millis(200));
    h.engine
        .update_app_presets(now + Duration::from_millis(3_100));
    assert!(told_in_force(&mut h).is_empty(), "held");
    h.engine
        .update_app_presets(now + Duration::from_millis(3_200));
    assert_eq!(told_in_force(&mut h), vec![None]);
    // Engaged again: observed afresh, on the same device.
    run_beating(&mut h, &speakers().id, ApoAckState::Processing, 4);
    assert_eq!(told_in_force(&mut h), vec![Some("game.exe".to_owned())]);
    assert_eq!(h.fake().watched_apps, Some(speakers().id));
}

#[test]
fn leaving_apo_mode_and_coming_back_moves_the_watch() {
    let mut h = game_in_force(apo_harness(
        vec![speakers(), microphone(), fxsound()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        AudioMode::Apo,
        &[speakers().id.as_str()],
    ));
    // The effect acknowledges the disengaged blob, so the lane may start at once.
    h.send(UiToAudio::SetAudioMode(AudioMode::FxsoundOther));
    let now = h.fake().filetime;
    h.fake().apo_heartbeats.insert(
        speakers().id,
        heartbeat(ApoAckState::Disengaged, u32::MAX, now),
    );
    for _ in 0..15 {
        h.tick(Duration::from_millis(200));
    }
    assert_eq!(told_in_force(&mut h), vec![None]);
    assert_eq!(h.fake().watched_apps, Some(fxsound().id));

    h.send(UiToAudio::SetAudioMode(AudioMode::Apo));
    run_beating(&mut h, &speakers().id, ApoAckState::Processing, 5);
    assert_eq!(h.fake().watched_apps, Some(speakers().id));
    assert_eq!(told_in_force(&mut h), vec![Some("game.exe".to_owned())]);
}

// ---- a registration that reads as broken --------------------------------------------------------

/// The DLL cannot be read: the helper is putting a new one there, or an antivirus looks at it.
pub(super) fn dll_gone(h: &mut Harness, gone: bool) {
    let probe = &mut h.fake().apo_probe;
    probe.com_ok = !gone;
    probe.facts.registered = !gone && !probe.registered.is_empty();
}

/// The speakers and the headphones set up, a cable beside them, and music playing to the speakers
/// through the effect.
fn two_outputs() -> Harness {
    let [cable_in, cable_out] = cable();
    let mut h = apo_harness(
        vec![speakers(), headphones(), microphone(), cable_in, cable_out],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        AudioMode::Apo,
        &[speakers().id.as_str(), headphones().id.as_str()],
    );
    h.fake().playing.insert(speakers().id, vec![42]);
    h
}

/// `seconds` readings of the facts, the effect processing on the speakers meanwhile if `heard`.
fn readings(h: &mut Harness, seconds: u64, heard: bool) {
    for _ in 0..seconds {
        if heard {
            show(h, ApoAckState::Processing);
        }
        h.tick(apo::APO_PROBE_PERIOD);
    }
}

pub(super) fn mode_and_reason(h: &Harness) -> (Option<Entry>, Option<Reason>) {
    let mode = h.engine.mode.as_ref().expect("resolved");
    (mode.effective, mode.status(Entry::Apo).reason)
}

/// What the user would notice: another mode, a notice, another default device.
fn noticed(h: &Harness) -> Vec<String> {
    let told = h.messages().into_iter().filter(|message| {
        matches!(
            message,
            AudioToUi::AudioMode(_) | AudioToUi::Error { .. } | AudioToUi::Warning { .. }
        )
    });
    let did = h.did().into_iter();
    let did = did.filter(|did| matches!(did, Did::SetDefault(..) | Did::Started(OUT, ..)));
    told.map(|told| format!("{told:?}"))
        .chain(did.map(|did| format!("{did:?}")))
        .collect()
}

/// The registration reads the same for as long as path U asks for.
fn outlast_the_confirmation(h: &mut Harness) {
    readings(h, apo::BROKEN_CONFIRM.as_secs() + 1, false);
}

fn removed(h: &mut Harness) -> Vec<String> {
    h.fake().apo_removed_clsid.clone()
}

/// The context key of the output `id` cannot be read.
fn context_gone(h: &mut Harness, id: &str) {
    let probe = &mut h.fake().apo_probe;
    probe.missing_context = vec![id.to_owned()];
    probe.registered.retain(|set_up| set_up != id);
    probe.facts.registered = !probe.registered.is_empty();
}

/// The registration reads as broken for a moment, again and again: a single reading took the
/// effect off every output for good, and moved the sound to a cable.
#[test]
fn a_registration_broken_for_a_moment_changes_nothing() {
    let faults: [fn(&mut Harness); 2] =
        [|h| dll_gone(h, true), |h| context_gone(h, &speakers().id)];
    for fault in faults {
        for (seconds, heard) in [
            (1, true),
            (apo::BROKEN_CONFIRM.as_secs() - 1, true),
            (4, false),
        ] {
            let mut h = two_outputs();
            if !heard {
                h.fake().playing.clear();
            }
            let healthy = h.fake().apo_probe.clone();
            h.start();
            readings(&mut h, 3, heard);
            h.forget();
            for _ in 0..3 {
                fault(&mut h);
                readings(&mut h, seconds, heard);
                h.fake().apo_probe = healthy.clone();
                readings(&mut h, 1, heard);
            }
            assert_eq!(removed(&mut h), Vec::<String>::new());
            assert_eq!(noticed(&h), Vec::<String>::new());
            assert_eq!(mode_and_reason(&h), (Some(Entry::Apo), None));
            assert!(h.engine.apo_session.engaged);
            assert_eq!(h.engine.lanes.output.target, Some(speakers().id));
        }
    }
}

/// An antivirus looks at the DLL as Windows starts, or as a set-up has just put it there.
#[test]
fn a_moment_without_the_dll_at_the_start_or_after_a_set_up_changes_nothing() {
    let mut h = two_outputs();
    h.fake().playing.clear();
    dll_gone(&mut h, true);
    h.start();
    assert_eq!(mode_and_reason(&h), (Some(Entry::Apo), None));
    dll_gone(&mut h, false);
    readings(&mut h, 2, false);
    h.forget();
    h.send(UiToAudio::DisengageApo);
    dll_gone(&mut h, true);
    readings(&mut h, 5, false);
    h.send(UiToAudio::RefreshApo);
    readings(&mut h, 2, false);
    dll_gone(&mut h, false);
    readings(&mut h, 2, false);
    assert_eq!(noticed(&h), Vec::<String>::new());
    assert_eq!(removed(&mut h), Vec::<String>::new());
    assert!(h.engine.apo_session.engaged);

    // Set up for the first time, in place of the cable.
    let mut h = two_outputs();
    h.fake().playing.clear();
    let set_up = std::mem::replace(&mut h.fake().apo_probe, usable_probe(&[]));
    h.fake().apo_probe.facts.eligible_endpoints = 2;
    h.fake().apo_probe.com_ok = false;
    h.start();
    assert_eq!(
        mode_and_reason(&h),
        (Some(Entry::Cable), Some(Reason::ApoNotSetUp))
    );
    h.fake().apo_probe = set_up;
    dll_gone(&mut h, true);
    h.send(UiToAudio::RefreshApo);
    readings(&mut h, 2, false);
    assert_eq!(mode_and_reason(&h), (Some(Entry::Apo), None));
    dll_gone(&mut h, false);
    readings(&mut h, 60, false);
    assert_eq!(mode_and_reason(&h), (Some(Entry::Apo), None));
    assert_eq!(removed(&mut h), Vec::<String>::new());
}

/// The fault is no moment's: the effect is taken off, the sound goes to the cable, and the window
/// says why, once.
#[test]
fn a_registration_that_stays_broken_goes_and_the_cable_takes_over() {
    let mut h = two_outputs();
    h.start();
    readings(&mut h, 3, true);
    dll_gone(&mut h, true);
    readings(&mut h, apo::BROKEN_CONFIRM.as_secs(), true);
    assert_eq!(removed(&mut h), Vec::<String>::new());
    readings(&mut h, 1, true);
    let taken = [speakers().id, headphones().id];
    assert_eq!(removed(&mut h).len(), 2);
    assert!(taken.iter().all(|id| removed(&mut h).contains(id)));
    readings(&mut h, 60, false);
    assert_eq!(
        mode_and_reason(&h),
        (Some(Entry::Cable), Some(Reason::ApoNotLoaded))
    );
    assert!(!h.engine.apo_session.engaged, "never processed twice");
    assert_eq!(h.engine.lanes.output.target, Some(speakers().id));
    assert_eq!(removed(&mut h).len(), 2);
    let told = h.messages().into_iter();
    let told = told.filter(|told| matches!(told, AudioToUi::AudioMode(_)));
    assert_eq!(told.count(), 2, "at the start, and as the mode was left");
}

/// Music goes past the effect while its DLL is not to be read: it is not let go on so, and the
/// registration has its time all the same.
#[test]
fn sound_that_goes_past_a_broken_effect_leaves_the_mode_at_once() {
    let mut h = two_outputs();
    h.start();
    readings(&mut h, 3, true);
    dll_gone(&mut h, true);
    readings(&mut h, 8, false);
    assert_eq!(
        mode_and_reason(&h),
        (Some(Entry::Cable), Some(Reason::ApoNotLoaded))
    );
    for _ in 0..8 {
        readings(&mut h, 1, false);
        assert_eq!(mode_and_reason(&h).0, Some(Entry::Cable), "it stays there");
    }
    assert_eq!(removed(&mut h), Vec::<String>::new());
    dll_gone(&mut h, false);
    readings(&mut h, 3, true);
    assert_eq!(mode_and_reason(&h), (Some(Entry::Apo), None));
    assert_eq!(removed(&mut h), Vec::<String>::new());
}

#[test]
fn broken_readings_hours_apart_are_not_in_a_row() {
    let mut h = two_outputs();
    h.fake().playing.clear();
    h.start();
    dll_gone(&mut h, true);
    h.tick(apo::APO_PROBE_PERIOD);
    h.tick(Duration::from_secs(3 * 3600));
    assert_eq!(removed(&mut h), Vec::<String>::new());
    outlast_the_confirmation(&mut h);
    assert_eq!(removed(&mut h).len(), 2);
}

/// The keys of the headphones are damaged: they alone lose the effect, and the speakers in use play
/// on through it.
#[test]
fn another_outputs_fault_leaves_the_one_in_use() {
    for removable in [true, false] {
        let mut h = two_outputs();
        h.fake().apo_remove_succeeds = removable;
        h.start();
        readings(&mut h, 3, true);
        h.forget();
        context_gone(&mut h, &headphones().id);
        readings(&mut h, 60, true);
        assert_eq!(removed(&mut h), [headphones().id]);
        assert_eq!(noticed(&h), Vec::<String>::new());
        assert_eq!(mode_and_reason(&h), (Some(Entry::Apo), None));
        assert!(h.engine.apo_session.engaged);
        assert!(!h.engine.apo_status_snapshot().load_failed);
    }
}

/// The only output the effect was set up on fails while Windows' default is another: the window
/// says that Windows did not load it, not that it is still to be set up.
#[test]
fn a_verdict_on_the_only_output_set_up_is_said_wherever_the_sound_goes() {
    for removable in [true, false] {
        let mut h = apo_harness(
            vec![speakers(), headphones(), microphone()],
            all_roles(&headphones().id),
            all_roles(&microphone().id),
            AudioMode::Apo,
            &[speakers().id.as_str()],
        );
        h.fake().apo_remove_succeeds = removable;
        h.fake().playing.insert(speakers().id, vec![42]);
        h.start();
        readings(&mut h, 20, false);
        assert_eq!(mode_and_reason(&h), (None, Some(Reason::ApoNotLoaded)));
        assert_eq!(removed(&mut h), [speakers().id]);
    }
}

/// A long fault of one output's keys does not lend its time to a moment without the DLL, nor its
/// attempt to a lasting one. And no other output takes the place of one with a fault.
#[test]
fn each_fault_of_the_registration_has_its_own_time() {
    let mut h = two_outputs();
    h.fake().apo_remove_succeeds = false;
    h.start();
    context_gone(&mut h, &headphones().id);
    readings(&mut h, apo::BROKEN_CONFIRM.as_secs() - 2, true);
    dll_gone(&mut h, true);
    readings(&mut h, 4, true);
    dll_gone(&mut h, false);
    readings(&mut h, 1, true);
    assert_eq!(removed(&mut h), Vec::<String>::new());
    readings(&mut h, apo::BROKEN_CONFIRM.as_secs() + 1, true);
    assert_eq!(removed(&mut h), [headphones().id]);
    dll_gone(&mut h, true);
    readings(&mut h, apo::BROKEN_CONFIRM.as_secs() + 1, true);
    assert!(removed(&mut h)[1..].contains(&speakers().id));

    // At the start already, with nothing known from before.
    let mut h = two_outputs();
    context_gone(&mut h, &speakers().id);
    h.start();
    readings(&mut h, 3, false);
    assert_eq!(
        mode_and_reason(&h),
        (Some(Entry::Cable), Some(Reason::ApoNotLoaded))
    );
    assert_eq!(h.engine.lanes.output.target, Some(speakers().id));
    assert_eq!(removed(&mut h), Vec::<String>::new());
}

/// Windows did not load the effect on the speakers: they are played through the cable, the
/// headphones keep their effect, and the sound does not go to them by itself.
#[test]
fn a_verdict_on_one_output_is_not_the_next_ones() {
    for removable in [true, false] {
        let mut h = two_outputs();
        h.fake().apo_remove_succeeds = removable;
        h.start();
        readings(&mut h, 8, false);
        assert_eq!(removed(&mut h), [speakers().id]);
        for _ in 0..20 {
            readings(&mut h, 1, false);
            assert_eq!(
                mode_and_reason(&h),
                (Some(Entry::Cable), Some(Reason::ApoNotLoaded))
            );
        }
        assert_eq!(h.engine.lanes.output.target, Some(speakers().id));
        assert!(h.engine.lanes.output.stream.is_some());
        assert!(!h.engine.apo_session.engaged);

        h.fake().playing.clear();
        h.send(UiToAudio::SelectDevice {
            node_name: headphones().id,
            direction: OUT,
        });
        readings(&mut h, 20, false);
        assert_eq!(mode_and_reason(&h), (Some(Entry::Apo), None));
        assert!(h.engine.apo_session.engaged);
        assert_eq!(h.engine.lanes.output.target, Some(headphones().id));
        let default = h.defaults(OUT);
        assert_eq!(
            default.get(Role::Multimedia),
            Some(headphones().id.as_str())
        );
        assert_eq!(removed(&mut h), [speakers().id]);

        // Windows' default put back on the speakers: the verdict on them still stands.
        h.fake().defaults.output = all_roles(&speakers().id);
        for role in Role::ALL {
            h.event(Event::DefaultChanged {
                direction: OUT,
                role,
                id: Some(speakers().id),
            });
        }
        readings(&mut h, 10, false);
        assert_eq!(
            mode_and_reason(&h),
            (Some(Entry::Cable), Some(Reason::ApoNotLoaded))
        );
        assert_eq!(h.engine.lanes.output.target, Some(speakers().id));
        assert!(!h.engine.apo_session.engaged);

        // The verdict cleared: what path U took off is still off, and no other output's effect
        // makes up for it.
        h.send(UiToAudio::RefreshApo);
        readings(&mut h, 10, false);
        let now = if removable {
            (Some(Entry::Cable), Some(Reason::ApoNotSetUp))
        } else {
            (Some(Entry::Apo), None)
        };
        assert_eq!(mode_and_reason(&h), now);
        assert_eq!(h.engine.lanes.output.target, Some(speakers().id));
    }
}

/// With no cable to fall back to, the sound of an output the effect failed on is not processed, and
/// the window says so; the other output, picked there, is.
#[test]
fn an_output_picked_after_a_verdict_is_processed_without_a_cable() {
    let mut h = apo_harness(
        vec![speakers(), headphones(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        AudioMode::Apo,
        &[speakers().id.as_str(), headphones().id.as_str()],
    );
    h.fake().playing.insert(speakers().id, vec![42]);
    h.start();
    readings(&mut h, 20, false);
    assert_eq!(removed(&mut h), [speakers().id]);
    assert_eq!(mode_and_reason(&h), (None, Some(Reason::ApoNotLoaded)));
    assert_eq!(
        h.defaults(OUT).get(Role::Multimedia),
        Some(speakers().id.as_str())
    );
    h.forget();
    h.send(UiToAudio::SelectDevice {
        node_name: headphones().id,
        direction: OUT,
    });
    readings(&mut h, 20, false);
    assert_eq!(mode_and_reason(&h), (Some(Entry::Apo), None));
    assert!(h.engine.apo_session.engaged);
    assert_eq!(h.engine.lanes.output.target, Some(headphones().id));
    assert!(
        !h.messages()
            .iter()
            .any(|told| matches!(told, AudioToUi::Error { .. }))
    );
}

/// The effect has gone from the speakers alone, and CrossFX starts anew: it does not run it on the
/// headphones while the speakers play past it without a word.
#[test]
fn an_effect_gone_from_the_output_in_use_is_not_run_on_another_instead() {
    for restore in [false, true] {
        let mut h = two_outputs();
        let healthy = h.fake().apo_probe.clone();
        let probe = &mut h.fake().apo_probe;
        probe.listed.retain(|id| *id != speakers().id);
        probe.registered.retain(|id| *id != speakers().id);
        probe.dropped = vec![speakers().id];
        h.start();
        readings(&mut h, 5, false);
        assert_eq!(
            mode_and_reason(&h),
            (Some(Entry::Cable), Some(Reason::ApoNotSetUp))
        );
        assert_eq!(h.engine.lanes.output.target, Some(speakers().id));
        if restore {
            h.fake().apo_probe = healthy;
            h.send(UiToAudio::RefreshApo);
            readings(&mut h, 3, true);
            assert_eq!(mode_and_reason(&h), (Some(Entry::Apo), None));
            assert_eq!(h.engine.lanes.output.target, Some(speakers().id));
        }
    }
}
