//! The Windows 11 APO mode in the engine (design rev 4 R4-D37..R4-D42; technical review
//! corrections TECH-9/10/11, SEC-1): engagement on the real target, lease renewal, heartbeat and
//! meters status, the load watchdog and path U, target switching, the handover wait when leaving
//! APO for a lane, and disengagement on power off, detach, sleep, exit, console loss and the
//! original FxSound.

use super::*;
use crate::wasapi::apo;
use crate::wasapi::endpoints::{FarChoice, FarRule};
use crossfx_core::apo::{
    APO_EVENT_RESET_SPECTRUM, APO_LEASE_MS, ApoAckState, ApoControlBlob, ApoHeartbeat, ApoMeters,
    ApoStatusSnapshot,
};

fn usable_probe(registered: &[&str]) -> apo::ApoProbe {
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
            enhancements_off: false,
            effect_pack: false,
            removed_by_user: false,
            restart_pending: false,
            load_failed: false,
            default_on: true,
        },
        registered: registered.iter().map(|id| (*id).to_owned()).collect(),
        listed: registered.iter().map(|id| (*id).to_owned()).collect(),
    }
}

/// An engine on the machine `endpoints` with `mode` chosen, the APO registered on `registered`,
/// output defaults `output_defaults` and microphone defaults.
fn apo_harness(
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

fn heartbeat(state: ApoAckState, generation: u32, written_at: u64) -> ApoHeartbeat {
    ApoHeartbeat {
        pid: 1234,
        lock_serial: 1,
        mode: 0,
        applied_generation: generation,
        applied_major: 1,
        applied_minor: 0,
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
        written_at: h.fake().filetime + 10_000_000,
        ..hb
    };
    h.fake()
        .apo_heartbeats
        .insert(speakers().id.clone(), future);
    h.tick(apo::APO_HEARTBEAT_POLL);
    let messages = h.messages();
    assert!(
        messages.iter().any(|message| matches!(
            message,
            AudioToUi::ApoStatus(status) if !status.fresh && !status.processing
        )),
        "{messages:?}"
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

    // The original FxSound starting disengages (its check is armed in APO mode); quitting
    // engages again.
    let mut h = simple_apo(AudioMode::Apo, &[speakers().id.as_str()]);
    h.start();
    let _ = std::mem::take(&mut h.fake().apo_writes);
    h.fake().original = Some(r"C:\Program Files\FxSound LLC\FxSound\FxSound.exe".to_owned());
    h.tick(ORIGINAL_EVERY);
    let off = std::mem::take(&mut h.fake().apo_writes);
    assert_eq!(off.len(), 1);
    assert!(!off[0].1.engaged);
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
    h.tick(Duration::ZERO); // starts the watchdog timer
    h.tick(apo::APO_LOAD_TIMEOUT);
    assert_eq!(h.fake().apo_removed_clsid, [speakers().id.clone()]);
    assert!(h.engine.apo_load_failed);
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
    assert!(!h.engine.apo_load_failed);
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
    h.tick(Duration::ZERO);
    h.tick(apo::APO_LOAD_TIMEOUT);
    assert!(h.engine.apo_load_failed);
    assert!(!h.engine.apo_session.engaged);
    // RefreshApo clears the verdict; the fake still reports the removed registration.
    h.send(UiToAudio::RefreshApo);
    assert!(!h.engine.apo_load_failed);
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
