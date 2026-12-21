//! The FxSound driver's first defaults and the coexistence rules against the fake system (the
//! driver design §4.5 and §4.7): T-U6's arrival rows, T-U32's one-shot rows, T-U23 (the console
//! rule and the hand-over mutex, its squatting cases included), the fight guard and T-U24 (the
//! probable-processor hint, and the stand-aside for a processor only on the user's word, 1.1.5).
//! Nothing here touches the machine: no default is written, no mutex made, no session read.

use crossfx_core::fxvad::{DefaultsBefore, DefaultsRestore, Record};
use crossfx_core::messages::AsideEnd;

use super::super::driver::tests::{
    OURS, RECORD_ID, our_devnode, our_fxsound, our_record, setup_install, their_devnode,
    their_fxsound,
};
use super::*;

// ---- fixtures ---------------------------------------------------------------------------------

/// `DefaultsBefore` with every role on `id`, or none.
fn before_all(id: Option<&str>) -> DefaultsBefore {
    let id = id.map(str::to_owned);
    DefaultsBefore {
        console: id.clone(),
        multimedia: id.clone(),
        communications: id,
    }
}

/// CrossFX's record with `DefaultsRestore = pending`, `DefaultsBefore` every role on `before` and
/// `DefaultsUser` `user`.
fn pending(before: Option<&str>, user: Option<&str>) -> Record {
    Record {
        defaults_before: before_all(before),
        defaults_restore: Some(DefaultsRestore::Pending),
        defaults_user: user.map(str::to_owned),
        ..our_record()
    }
}

/// The first start after the restart that installed CrossFX's driver: the speakers, the
/// headphones, the driver's endpoint — every playback role on it, as #701 measured — and the
/// microphone, with `record` and the devnode scanned.
fn after_the_restart(options: &StartOptions, record: Record) -> Harness {
    let mut h = harness_with(
        vec![speakers(), headphones(), our_fxsound(), microphone()],
        all_roles(&our_fxsound().id),
        all_roles(&microphone().id),
        options,
    );
    h.fake().scan = driver::Scan {
        devnodes: vec![our_devnode()],
        install: driver::InstallFacts {
            record: Some(record),
            ..setup_install()
        },
    };
    h
}

fn mode(mode: AudioMode) -> StartOptions {
    StartOptions {
        audio_mode: mode,
        ..StartOptions::default()
    }
}

fn power_off() -> StartOptions {
    StartOptions {
        want_default: false,
        ..StartOptions::default()
    }
}

/// The playback defaults' writes the engine made, in order.
fn writes(h: &Harness) -> Vec<(String, Role)> {
    h.did()
        .into_iter()
        .filter_map(|did| match did {
            Did::SetDefault(OUT, id, role) => Some((id, role)),
            _ => None,
        })
        .collect()
}

fn output_stream(h: &Harness) -> Option<(String, String)> {
    h.engine
        .lanes
        .output
        .stream
        .as_ref()
        .map(|stream| (stream.plan().capture.clone(), stream.plan().render.clone()))
}

fn errors(messages: &[AudioToUi]) -> Vec<String> {
    messages
        .iter()
        .filter_map(|message| match message {
            AudioToUi::Error { message, .. } => Some(message.clone()),
            _ => None,
        })
        .collect()
}

/// `id` arrives, and Windows makes it the default in every playback role at once.
fn arrives_with_every_role(h: &mut Harness, id: &Endpoint) {
    h.fake().endpoints.push(id.clone());
    h.fake().defaults.output = all_roles(&id.id);
    let mut events = vec![Event::Devices];
    events.extend(Role::ALL.into_iter().map(|role| Event::DefaultChanged {
        direction: OUT,
        role,
        id: Some(id.id.clone()),
    }));
    h.burst(events);
    h.tick(SUPERVISOR_PERIOD);
}

// ---- the start-time one-shot (§4.5 rule 1; T-U32's engine rows) -------------------------------

/// The first start after the exit-30 boot, the power on and `auto` on CrossFX's own driver: the
/// lane stands on the record's endpoint and claims console and multimedia, so the one-shot puts
/// back communications only — to `DefaultsBefore`'s device — and writes the done-mark.
#[test]
fn the_one_shot_puts_calls_back_and_leaves_the_playback_roles_to_the_lane_on_the_endpoint() {
    let mut h = after_the_restart(
        &StartOptions::default(),
        pending(Some(&headphones().id), Some(OWNER_SID)),
    );
    h.start();
    assert_eq!(
        writes(&h).first(),
        Some(&(headphones().id, Role::Communications)),
        "communications first, before the lane's claim: {:?}",
        h.did()
    );
    assert_eq!(
        h.defaults(OUT),
        playback_on(&our_fxsound().id, &headphones().id)
    );
    assert_eq!(
        output_stream(&h).map(|(capture, _)| capture),
        Some(our_fxsound().id)
    );
    assert_eq!(h.fake().done.as_deref(), Some(RECORD_ID));
    // The lane hands its two roles back to the real device on stop; communications stays.
    h.engine.shutdown();
    let after = h.defaults(OUT);
    for role in Role::ALL {
        assert_ne!(after.get(role), Some(our_fxsound().id.as_str()), "{role:?}");
    }
}

/// A later start finds the done-mark naming the record: nothing is touched.
#[test]
fn a_later_start_with_the_done_mark_touches_nothing() {
    let mut h = after_the_restart(&power_off(), pending(Some(&speakers().id), Some(OWNER_SID)));
    h.fake().done = Some(RECORD_ID.to_owned());
    h.start();
    assert_eq!(writes(&h), [], "no role moved by the one-shot");
    assert_eq!(h.engine.one_shot, first_defaults::OneShot::Closed);
}

/// The power off at the first start, the effective mode a driver mode on the record's endpoint:
/// all three roles go back (the sound plays straight to the speakers, as the power off promises),
/// and the power turned on later claims console and multimedia from the speakers as usual.
#[test]
fn with_the_power_off_every_role_on_the_endpoint_goes_back_and_the_power_on_claims_two() {
    let mut h = after_the_restart(&power_off(), pending(Some(&speakers().id), Some(OWNER_SID)));
    h.start();
    assert_eq!(
        writes(&h),
        every_role(OUT, &speakers().id)
            .into_iter()
            .map(|did| match did {
                Did::SetDefault(_, id, role) => (id, role),
                _ => unreachable!(),
            })
            .collect::<Vec<_>>()
    );
    assert_eq!(h.fake().done.as_deref(), Some(RECORD_ID));
    h.forget();
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: true,
    });
    assert_eq!(
        h.defaults(OUT),
        playback_on(&our_fxsound().id, &speakers().id),
        "the lane claims console and multimedia; communications stays on the speakers"
    );
    h.engine.shutdown();
    assert_eq!(
        h.defaults(OUT),
        all_roles(&speakers().id),
        "and hands them back"
    );
}

/// The cable mode: the lane does not stand on the endpoint, so every role on it goes back — and
/// the cable's claim then takes the playback roles from the speakers, never from the FxSound
/// endpoint, so its hand-back returns them to the speakers.
#[test]
fn in_the_cable_mode_every_role_goes_back_before_the_cable_claims_two() {
    let [cable_in, cable_out] = cable();
    let mut h = after_the_restart(
        &mode(AudioMode::Cable),
        pending(Some(&speakers().id), Some(OWNER_SID)),
    );
    h.fake()
        .endpoints
        .extend([cable_in.clone(), cable_out.clone()]);
    h.start();
    let did = writes(&h);
    assert_eq!(
        did[..3],
        [
            (speakers().id, Role::Console),
            (speakers().id, Role::Multimedia),
            (speakers().id, Role::Communications)
        ]
    );
    assert_eq!(h.defaults(OUT), playback_on(&cable_in.id, &speakers().id));
    h.engine.shutdown();
    assert_eq!(h.defaults(OUT), all_roles(&speakers().id));
}

/// A driver mode whose target is another FxSound endpoint: no lane stands on the record's, and
/// every role on it goes back.
#[test]
fn a_driver_mode_on_another_fxsound_endpoint_has_every_role_put_back() {
    let mut h = after_the_restart(
        &mode(AudioMode::FxsoundOther),
        pending(Some(&speakers().id), Some(OWNER_SID)),
    );
    h.fake().endpoints.push(their_fxsound());
    h.fake().scan.devnodes.push(their_devnode());
    h.start();
    assert_eq!(
        writes(&h)[..3],
        [
            (speakers().id, Role::Console),
            (speakers().id, Role::Multimedia),
            (speakers().id, Role::Communications)
        ]
    );
    assert_eq!(
        output_stream(&h).map(|(capture, _)| capture),
        Some(their_fxsound().id)
    );
}

/// A start that does not see the endpoint yet writes nothing; its arrival in this run evaluates
/// the one-shot again.
#[test]
fn a_start_before_the_endpoint_writes_nothing_and_its_arrival_acts() {
    let mut h = after_the_restart(&power_off(), pending(Some(&speakers().id), Some(OWNER_SID)));
    h.fake()
        .endpoints
        .retain(|endpoint| endpoint.id != our_fxsound().id);
    h.fake().defaults.output = all_roles(&speakers().id);
    h.start();
    assert_eq!(writes(&h), []);
    assert_eq!(
        h.fake().done,
        None,
        "nothing written: the next start looks again"
    );
    arrives_with_every_role(&mut h, &our_fxsound());
    assert_eq!(h.defaults(OUT), all_roles(&speakers().id));
    assert_eq!(h.fake().done.as_deref(), Some(RECORD_ID));
}

/// An `.msi` install: the record says `pending` always, though its session-0 restore put every
/// role back. The one-shot finds no role on the endpoint and only writes the done-mark.
#[test]
fn a_pending_record_with_no_role_left_on_the_endpoint_only_writes_the_done_mark() {
    let mut h = after_the_restart(&power_off(), pending(Some(&speakers().id), Some(OWNER_SID)));
    h.fake().defaults.output = all_roles(&speakers().id);
    h.start();
    assert_eq!(writes(&h), []);
    assert_eq!(h.fake().done.as_deref(), Some(RECORD_ID));
}

/// A wait for the hand-over ends when the endpoint goes meanwhile: the lane is not held up.
#[test]
fn a_wait_for_the_hand_over_ends_with_the_endpoint() {
    let mut h = after_the_restart(&StartOptions::default(), pending(None, None));
    h.fake().lock = FakeLock::Busy;
    h.start();
    assert!(matches!(
        h.engine.one_shot,
        first_defaults::OneShot::Waiting(_)
    ));
    h.fake()
        .endpoints
        .retain(|endpoint| endpoint.id != our_fxsound().id);
    h.event(Event::Devices);
    assert_eq!(h.engine.one_shot, first_defaults::OneShot::Open);
    assert_eq!(h.fake().done, None);
}

/// A role the user moved meanwhile no longer sits on the endpoint, and is left where they put it.
#[test]
fn a_role_the_user_moved_meanwhile_is_left_alone() {
    let mut h = after_the_restart(&power_off(), pending(Some(&speakers().id), Some(OWNER_SID)));
    h.fake()
        .defaults
        .output
        .set(Role::Communications, Some(headphones().id));
    h.start();
    assert_eq!(
        writes(&h),
        [
            (speakers().id, Role::Console),
            (speakers().id, Role::Multimedia)
        ]
    );
    assert_eq!(
        h.defaults(OUT).get(Role::Communications),
        Some(headphones().id.as_str())
    );
}

/// `DefaultsBefore` none (a role kept at install) or its device gone: the fallback target — the
/// one-shot's own `choose_device` call on the real devices only, whatever the lane does — never
/// the FxSound endpoint, never a cable. With nothing but FxSound endpoints and cables the role is
/// kept and the done-mark written all the same.
#[test]
fn without_the_old_device_the_fallback_target_is_a_real_device_or_the_role_is_kept() {
    let [cable_in, cable_out] = cable();
    for before in [None, Some("{0.0.0.00000000}.{gone}")] {
        let mut h = after_the_restart(&mode(AudioMode::Cable), pending(before, Some(OWNER_SID)));
        h.fake()
            .endpoints
            .extend([cable_in.clone(), cable_out.clone()]);
        // The memory remembers the FxSound endpoint and a cable: neither is a candidate.
        h.engine.memory.output.user_selected = our_fxsound().id;
        h.engine.memory.output.most_recent_default = cable_in.id.clone();
        h.start();
        let did = writes(&h);
        for (id, role) in &did[..3] {
            assert!(
                [speakers().id, headphones().id].contains(id),
                "{before:?} {role:?}: {id}"
            );
        }
        assert_eq!(h.fake().done.as_deref(), Some(RECORD_ID));
    }
    let mut h = harness_with(
        vec![our_fxsound(), cable_in.clone(), cable_out, microphone()],
        all_roles(&our_fxsound().id),
        all_roles(&microphone().id),
        &power_off(),
    );
    h.fake().scan = driver::Scan {
        devnodes: vec![our_devnode()],
        install: driver::InstallFacts {
            record: Some(pending(None, Some(OWNER_SID))),
            ..setup_install()
        },
    };
    h.start();
    assert_eq!(writes(&h), [], "role_kept_on_fxvad: nowhere to put them");
    assert_eq!(h.fake().done.as_deref(), Some(RECORD_ID));
}

/// An engine of another account does nothing and writes nothing; the `DefaultsUser` account's
/// later start still acts.
#[test]
fn another_account_s_engine_does_nothing_and_the_installing_account_s_still_acts() {
    let mut h = after_the_restart(&power_off(), pending(Some(&speakers().id), Some(OWNER_SID)));
    h.fake().user_sid = Some(OTHER_SID.to_owned());
    h.start();
    assert_eq!(writes(&h), []);
    assert_eq!(h.fake().done, None);
    let mut next = harness_after(&mut h, &power_off());
    next.fake().scan = h.fake().scan.clone();
    next.start();
    assert_eq!(next.defaults(OUT), all_roles(&speakers().id));
    assert_eq!(next.fake().done.as_deref(), Some(RECORD_ID));
}

/// The original FxSound installed, or running: nothing is put back, nothing written (K8).
#[test]
fn with_the_original_installed_or_running_the_one_shot_does_nothing() {
    for running in [false, true] {
        let mut h = after_the_restart(
            &StartOptions::default(),
            pending(Some(&speakers().id), Some(OWNER_SID)),
        );
        if running {
            h.fake().original = Some("FxSound.exe (process 7)".to_owned());
        } else {
            h.fake().scan.install.original_installed = true;
        }
        h.start();
        assert_ne!(
            h.defaults(OUT).get(Role::Communications),
            Some(speakers().id.as_str()),
            "running {running}"
        );
        assert_eq!(h.fake().done, None, "running {running}");
    }
}

/// A record whose `DefaultsUser` is none (no account could be named at install): only the console
/// session's engine acts, with the fallback target only; another session's does nothing.
#[test]
fn without_a_defaults_user_only_the_console_session_acts_with_the_fallback_only() {
    let mut h = after_the_restart(&power_off(), pending(Some(&headphones().id), None));
    h.fake().console = false;
    h.start();
    assert_eq!(writes(&h), []);
    assert_eq!(h.fake().done, None);
    // The user switches to this session: it is the console's now.
    h.fake().console = true;
    h.event(Event::Console);
    let did = writes(&h);
    assert_eq!(did.len(), 3, "{did:?}");
    assert!(
        did.iter().all(|(id, _)| *id == speakers().id),
        "the fallback target, never DefaultsBefore's device: {did:?}"
    );
    assert_eq!(h.fake().done.as_deref(), Some(RECORD_ID));
}

/// With no `DefaultsUser`, the one-shot waits for the previous console session's lane to let go of
/// the record's endpoint — at most 2 s, then it acts anyway (logged); a mutex that cannot be
/// opened has it act at once. Meanwhile the lane claims nothing.
#[test]
fn without_a_defaults_user_the_one_shot_waits_for_the_hand_over_at_most_two_seconds() {
    let mut h = after_the_restart(&StartOptions::default(), pending(None, None));
    h.fake().lock = FakeLock::Busy;
    h.start();
    assert_eq!(writes(&h), [], "waiting: {:?}", h.did());
    assert_eq!(output_stream(&h), None, "the lane waits too");
    h.tick(Duration::from_secs(1));
    assert_eq!(writes(&h), []);
    // The previous session's lane has let go.
    h.fake().lock = FakeLock::Free;
    h.tick(Duration::from_millis(200));
    assert_eq!(
        writes(&h).first(),
        Some(&(speakers().id, Role::Communications))
    );
    assert_eq!(h.fake().done.as_deref(), Some(RECORD_ID));

    for lock in [FakeLock::Busy, FakeLock::Denied] {
        let mut h = after_the_restart(&power_off(), pending(None, None));
        h.fake().lock = lock;
        h.start();
        if lock == FakeLock::Busy {
            h.tick(Duration::from_millis(1900));
            assert_eq!(writes(&h), [], "still within the wait");
            h.tick(Duration::from_millis(200));
        }
        assert_eq!(writes(&h).len(), 3, "{lock:?}: {:?}", h.did());
        assert_eq!(h.fake().done.as_deref(), Some(RECORD_ID));
    }
}

/// `DefaultsBefore` seeds the default from before CrossFX when the settings remember none — in
/// the `DefaultsUser` account only.
#[test]
fn defaults_before_seeds_the_remembered_default_in_the_installing_account_only() {
    for (user, seeded) in [(OWNER_SID, true), (OTHER_SID, false)] {
        let record = Record {
            defaults_before: before_all(Some(&headphones().id)),
            defaults_restore: Some(DefaultsRestore::Done),
            defaults_user: Some(user.to_owned()),
            ..our_record()
        };
        let mut h = after_the_restart(&StartOptions::default(), record);
        h.start();
        // The app's first word: its settings remember no default.
        h.send(UiToAudio::RescanDevices);
        h.tick(SUPERVISOR_PERIOD);
        let target = h.engine.lanes.output.target.clone();
        assert_eq!(
            target.as_deref() == Some(headphones().id.as_str()),
            seeded,
            "{user}: {target:?}"
        );
    }
}

// ---- the arrival rule (§4.5 rule 2; T-U6's rows) ----------------------------------------------

/// The cable mode, and an FxSound endpoint installed while CrossFX runs gets every role from
/// Windows: no pick of the user's — the playback roles back on the cable the lane holds, calls
/// back on the device they were on.
#[test]
fn in_the_cable_mode_an_fxsound_endpoint_s_first_defaults_go_back() {
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![speakers(), cable_in.clone(), cable_out, microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &mode(AudioMode::Cable),
    );
    h.start();
    h.tick(REPAIR_PATIENCE);
    assert_eq!(h.defaults(OUT), playback_on(&cable_in.id, &speakers().id));
    h.forget();
    arrives_with_every_role(&mut h, &their_fxsound());
    assert_eq!(h.defaults(OUT), playback_on(&cable_in.id, &speakers().id));
    assert!(
        !h.messages()
            .iter()
            .any(|message| matches!(message, AudioToUi::DesktopPick { .. })),
        "no pick of the user's"
    );
    let claim = h
        .engine
        .lanes
        .output
        .claim
        .as_ref()
        .expect("the claim stands");
    assert!(!claim.has_yielded(Role::Console) && !claim.has_yielded(Role::Multimedia));
}

/// A driver mode: the record's endpoint arrives (the driver installed while CrossFX runs), and the
/// lane on it adopts console and multimedia; communications goes back to `DefaultsBefore`'s device.
#[test]
fn the_record_s_endpoint_arriving_has_its_playback_roles_adopted_and_calls_put_back() {
    let mut h = harness_with(
        vec![speakers(), headphones(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.fake().scan = driver::Scan {
        devnodes: vec![our_devnode()],
        install: driver::InstallFacts {
            record: Some(Record {
                defaults_before: before_all(Some(&headphones().id)),
                ..our_record()
            }),
            ..setup_install()
        },
    };
    h.start();
    assert_eq!(output_stream(&h), None, "no virtual device yet");
    arrives_with_every_role(&mut h, &our_fxsound());
    assert_eq!(
        output_stream(&h).map(|(capture, _)| capture),
        Some(our_fxsound().id)
    );
    assert_eq!(
        h.defaults(OUT),
        playback_on(&our_fxsound().id, &headphones().id),
        "communications to DefaultsBefore's device; the lane holds the other two"
    );
}

/// The original FxSound installed, or running: an FxSound endpoint's first defaults are left as
/// Windows set them (K8), as CrossFX 1.0 left them.
#[test]
fn with_the_original_installed_or_running_an_fxsound_endpoint_s_defaults_are_untouched() {
    let [cable_in, cable_out] = cable();
    for running in [false, true] {
        let mut h = harness_with(
            vec![
                speakers(),
                cable_in.clone(),
                cable_out.clone(),
                microphone(),
            ],
            all_roles(&speakers().id),
            all_roles(&microphone().id),
            &mode(AudioMode::Cable),
        );
        if running {
            h.fake().original = Some("FxSound.exe (process 7)".to_owned());
        } else {
            h.fake().scan.install.original_installed = true;
        }
        h.start();
        h.tick(REPAIR_PATIENCE);
        h.forget();
        arrives_with_every_role(&mut h, &their_fxsound());
        assert_eq!(
            h.defaults(OUT).get(Role::Communications),
            Some(their_fxsound().id.as_str()),
            "running {running}: {:?}",
            h.did()
        );
    }
}

/// A communications default the user sets on an FxSound endpoint that has been there all along
/// is theirs, and never moved.
#[test]
fn calls_the_user_sends_to_an_fxsound_endpoint_later_stay_there() {
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            their_fxsound(),
            cable_in.clone(),
            cable_out,
            microphone(),
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &mode(AudioMode::Cable),
    );
    h.start();
    h.tick(PICK_WAIT + REPAIR_PATIENCE);
    h.forget();
    h.fake()
        .defaults
        .output
        .set(Role::Communications, Some(their_fxsound().id));
    h.event(Event::DefaultChanged {
        direction: OUT,
        role: Role::Communications,
        id: Some(their_fxsound().id),
    });
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(writes(&h), []);
    assert_eq!(
        h.defaults(OUT).get(Role::Communications),
        Some(their_fxsound().id.as_str())
    );
}

// ---- the console rule and the hand-over mutex (§4.7; T-U23) -----------------------------------

/// Outside the console session the lanes stand aside: nothing claimed, nothing played, notice N9
/// once, and the FxSound entries read `other_session`.
#[test]
fn outside_the_console_session_the_lanes_stand_aside_and_say_why() {
    let mut h = harness();
    h.fake().console = false;
    h.start();
    assert_eq!(h.did(), [], "nothing claimed, nothing started");
    let messages = h.messages();
    assert_eq!(
        errors(&messages),
        [AudioError::SteppedAsideForAnotherSession.to_string()]
    );
    let resolution = h.engine.mode.clone().expect("resolved");
    assert_eq!(
        resolution.status(Entry::FxsoundOther).reason,
        Some(Reason::OtherSession)
    );
    assert!(
        h.fake().locks.lock().unwrap().is_empty(),
        "the mutex is not even asked for, though it is free"
    );
}

/// The console moving to another session: the lane hands its default back and stops; the console
/// coming back: it takes the mutex and the device again.
#[test]
fn the_lane_hands_over_on_a_console_change_and_takes_over_again() {
    let mut h = harness();
    h.start();
    assert!(output_stream(&h).is_some());
    assert_eq!(
        h.fake().locks.lock().unwrap().clone(),
        [LockDid::Taken(fxsound().id)]
    );
    h.forget();
    h.fake().console = false;
    h.event(Event::Console);
    assert_eq!(output_stream(&h), None);
    assert_eq!(h.defaults(OUT), all_roles(&speakers().id), "handed back");
    assert_eq!(
        h.fake().locks.lock().unwrap().last(),
        Some(&LockDid::Released(fxsound().id))
    );
    assert!(errors(&h.messages()).contains(&AudioError::SteppedAsideForAnotherSession.to_string()));
    h.fake().console = true;
    h.event(Event::Console);
    assert_eq!(output_stream(&h), Some((fxsound().id, speakers().id)));
    assert_eq!(h.defaults(OUT), playback_on(&fxsound().id, &speakers().id));
}

/// Squatting: the mutex pre-created by another account and held, or with a DACL that denies this
/// user — the console session's lane renders within 2 s all the same, never "stopped".
#[test]
fn a_squatted_mutex_delays_the_console_lane_at_most_two_seconds() {
    let mut h = harness();
    h.fake().lock = FakeLock::Busy;
    h.start();
    assert_eq!(output_stream(&h), None, "waiting for the hand-over");
    assert!(
        errors(&h.messages()).is_empty(),
        "no stand-aside is reported"
    );
    h.tick(Duration::from_secs(1));
    assert_eq!(output_stream(&h), None);
    h.tick(Duration::from_millis(1100));
    assert_eq!(
        output_stream(&h),
        Some((fxsound().id, speakers().id)),
        "lane_mutex_untrusted: rendering anyway"
    );

    let mut h = harness();
    h.fake().lock = FakeLock::Denied;
    h.start();
    assert_eq!(
        output_stream(&h),
        Some((fxsound().id, speakers().id)),
        "ERROR_ACCESS_DENIED: at once"
    );
}

/// The mutex is let go of whenever the lane lets go of its device: the power off.
#[test]
fn the_mutex_is_released_with_the_device() {
    let mut h = harness();
    h.start();
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: false,
    });
    assert_eq!(
        h.fake().locks.lock().unwrap().clone(),
        [
            LockDid::Taken(fxsound().id),
            LockDid::Released(fxsound().id)
        ]
    );
}

/// The mutex's name: one per virtual endpoint, the same whatever the id's case, in `Global\`.
#[test]
fn the_hand_over_mutex_is_named_by_the_endpoint() {
    let name = coexist::lane_mutex_name(&fxsound().id);
    assert!(name.starts_with(r"Global\CrossFX.Lane."), "{name}");
    assert_eq!(name.len(), r"Global\CrossFX.Lane.".len() + 16);
    assert_eq!(name, coexist::lane_mutex_name(&fxsound().id.to_uppercase()));
    assert_ne!(name, coexist::lane_mutex_name(&speakers().id));
}

// ---- the fight guard and the probable-processor hint (§4.7; T-U24) ----------------------------

/// Another program sets the default back to the device the lane plays to each time CrossFX takes
/// it: the third time within 10 s the lane stands aside, the default left where that program put
/// it, with notice N8 — until the user's next word.
#[test]
fn three_moves_off_the_driver_within_ten_seconds_have_the_lane_stand_aside() {
    let mut h = harness();
    h.start();
    h.tick(REPAIR_PATIENCE);
    h.forget();
    for _ in 0..3 {
        h.fake().defaults.output = all_roles(&speakers().id);
        h.burst(playback_default_changed(&speakers().id));
        h.tick(Duration::from_secs(1));
    }
    assert_eq!(output_stream(&h), None, "{:?}", h.did());
    assert_eq!(
        h.defaults(OUT).get(Role::Console),
        Some(speakers().id.as_str()),
        "left where the other program put it"
    );
    assert!(errors(&h.messages()).contains(&AudioError::SteppedAsideForAnotherProgram.to_string()));
    // "Try again".
    h.send(UiToAudio::Restart);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(output_stream(&h), Some((fxsound().id, speakers().id)));
}

/// Two such moves, then a pause longer than the window, then one more: no fight. Nor in the cable
/// mode, where CrossFX follows the user as before.
#[test]
fn moves_spread_out_or_in_the_cable_mode_are_no_fight() {
    let mut h = harness();
    h.start();
    h.tick(REPAIR_PATIENCE);
    for wait in [1, 11, 1] {
        h.fake().defaults.output = all_roles(&speakers().id);
        h.burst(playback_default_changed(&speakers().id));
        h.tick(Duration::from_secs(wait));
    }
    assert!(output_stream(&h).is_some());
    assert_eq!(h.engine.lanes.output.aside, None);

    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![speakers(), cable_in.clone(), cable_out, microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &mode(AudioMode::Cable),
    );
    h.start();
    h.tick(REPAIR_PATIENCE);
    for _ in 0..4 {
        h.fake().defaults.output = all_roles(&speakers().id);
        h.burst(playback_default_changed(&speakers().id));
        h.tick(Duration::from_secs(1));
    }
    assert_eq!(output_stream(&h), Some((cable_in.id, speakers().id)));
}

/// A program playing both to the FxSound device and to the real device is a probable processor:
/// asked about once per name, and nothing done on it alone. The user's "Step aside" stands the lane
/// aside for it, with N8 naming it — and the stand-aside outlasts its pauses and a stream it opens
/// anew, for as long as it runs (1.1.5: d4-1 can no longer happen).
#[test]
fn a_probable_processor_is_stood_aside_for_only_on_the_user_s_word_and_while_it_runs() {
    let mut h = harness();
    h.start();
    h.fake().playing.insert(fxsound().id, vec![42, 7]);
    h.fake().playing.insert(speakers().id, vec![42]);
    h.fake().names.insert(42, "Sonar.exe".to_owned());
    h.fake().names.insert(7, "chrome.exe".to_owned());
    h.forget();
    let device = fxsound_name(&h);
    h.event(Event::Session(fxsound().id));
    h.event(Event::Session(fxsound().id));
    beats(&mut h, 14);
    let hints: Vec<AudioToUi> = h
        .messages()
        .into_iter()
        .filter(|message| matches!(message, AudioToUi::ProbableProcessor { .. }))
        .collect();
    assert_eq!(
        hints,
        [AudioToUi::ProbableProcessor {
            name: "Sonar.exe".to_owned(),
            device: device.clone(),
        }],
        "once, and only for the one on both devices"
    );
    beats(&mut h, 60);
    assert_eq!(
        processor_news(&h),
        Vec::<String>::new(),
        "it goes on, and nothing is new"
    );
    assert!(output_stream(&h).is_some(), "the hint alone moves nothing");
    h.send(UiToAudio::StepAsideFor("sonar.EXE".to_owned()));
    assert_eq!(output_stream(&h), None);
    let messages = h.messages();
    let at = messages
        .iter()
        .position(|message| {
            matches!(message, AudioToUi::Error { message, .. }
                if *message == AudioError::SteppedAsideForProcessor.to_string())
        })
        .expect("N8 of a processor");
    assert_eq!(
        messages[at - 1],
        AudioToUi::TroubleDevices {
            direction: OUT,
            device: Some(device),
            given_back_to: None,
            program: Some("sonar.EXE".to_owned()),
        },
        "N8 names the program and the FxSound device"
    );
    // Its pause: nobody plays at all, for long.
    h.fake().playing.clear();
    beats(&mut h, 120);
    assert_eq!(output_stream(&h), None, "a pause ends nothing");
    // It resumes, and opens its streams anew a beat apart: nothing is heard twice meanwhile.
    h.fake().playing.insert(fxsound().id, vec![7]);
    h.event(Event::Session(fxsound().id));
    h.tick(Duration::from_millis(400));
    h.fake().playing.insert(speakers().id, vec![42]);
    beats(&mut h, 30);
    assert_eq!(output_stream(&h), None);
    assert!(
        matches!(
            h.engine.lanes.output.aside,
            Some(coexist::Aside::Processor(_))
        ),
        "still aside"
    );
    assert!(aside_ends(&h).is_empty());
}

/// A known processor — one the user let process the sound before, kept in the settings — is asked
/// about at its first look, and never stood aside for without the user's word (1.1.5).
#[test]
fn a_known_processor_is_asked_about_at_once_and_not_stood_aside_for() {
    let mut h = harness_with(
        vec![speakers(), fxsound(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            known_processors: vec!["SONAR.exe".to_owned()],
            ..StartOptions::default()
        },
    );
    h.start();
    assert!(output_stream(&h).is_some());
    h.forget();
    plays_to_both(&mut h, true);
    assert_eq!(processor_news(&h), ["+Sonar.exe"], "at the first look");
    beats(&mut h, 60);
    assert_eq!(processor_news(&h), Vec::<String>::new(), "once");
    assert_eq!(output_stream(&h), Some((fxsound().id, speakers().id)));
    assert_eq!(h.engine.lanes.output.aside, None);
    assert!(
        !errors(&h.messages()).contains(&AudioError::SteppedAsideForProcessor.to_string()),
        "no N8 without the user's word"
    );
}

/// The program stood aside for closes: CrossFX processes again and says so, and the program, back,
/// is asked about afresh, at once — the count of the run begun anew.
#[test]
fn a_stand_aside_ends_when_its_program_closes_and_the_program_back_is_asked_about_again() {
    let mut h = harness();
    h.start();
    plays_to_both(&mut h, true);
    beats(&mut h, 12);
    h.send(UiToAudio::StepAsideFor("Sonar.exe".to_owned()));
    assert_eq!(output_stream(&h), None);
    h.forget();
    // It closes, but the process list cannot be read (WTS enumeration fails): nothing ends on it.
    h.fake().processes_unknown = true;
    h.fake().names.clear();
    h.fake().playing.clear();
    beats(&mut h, 10);
    assert_eq!(output_stream(&h), None);
    h.fake().processes_unknown = false;
    beats(&mut h, 3);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(
        aside_ends(&h),
        [AudioToUi::StepAsideEnded {
            name: "Sonar.exe".to_owned(),
            device: fxsound_name(&h),
            why: AsideEnd::Closed,
        }]
    );
    assert_eq!(output_stream(&h), Some((fxsound().id, speakers().id)));
    // Twice more in this run, at once each time: it is known now.
    for _ in 0..2 {
        h.forget();
        plays_to_both(&mut h, true);
        assert_eq!(processor_news(&h), ["+Sonar.exe"]);
        h.send(UiToAudio::StepAsideFor("Sonar.exe".to_owned()));
        assert_eq!(output_stream(&h), None);
        h.fake().names.clear();
        h.fake().playing.clear();
        beats(&mut h, 3);
        h.tick(SUPERVISOR_PERIOD);
        assert_eq!(output_stream(&h), Some((fxsound().id, speakers().id)));
    }
}

/// Rule 5 (the owner's answer of 2026-12-16): the program runs, but plays nothing to the real
/// device while others play to the FxSound device — after four seconds of it CrossFX processes
/// again by itself and says so; and asks again once the program plays to both once more.
#[test]
fn a_program_that_processes_nothing_for_four_seconds_ends_the_stand_aside() {
    let mut h = harness();
    h.start();
    plays_to_both(&mut h, true);
    beats(&mut h, 12);
    h.send(UiToAudio::StepAsideFor("Sonar.exe".to_owned()));
    assert_eq!(output_stream(&h), None);
    h.forget();
    // A browser plays to the FxSound device; the program puts nothing on the speakers.
    h.fake().names.insert(7, "chrome.exe".to_owned());
    h.fake().playing.insert(fxsound().id, vec![7]);
    h.fake().playing.insert(speakers().id, Vec::new());
    h.event(Event::Session(fxsound().id));
    beats(&mut h, 3);
    assert_eq!(output_stream(&h), None, "under four seconds");
    // It comes back in time: the count starts over.
    h.fake().playing.insert(speakers().id, vec![42]);
    beats(&mut h, 2);
    h.fake().playing.insert(speakers().id, Vec::new());
    beats(&mut h, 3);
    assert_eq!(output_stream(&h), None, "under four seconds again");
    assert!(aside_ends(&h).is_empty());
    beats(&mut h, 3);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(
        aside_ends(&h),
        [AudioToUi::StepAsideEnded {
            name: "Sonar.exe".to_owned(),
            device: fxsound_name(&h),
            why: AsideEnd::NotProcessing,
        }]
    );
    assert_eq!(output_stream(&h), Some((fxsound().id, speakers().id)));
    beats(&mut h, 30);
    assert_eq!(output_stream(&h), Some((fxsound().id, speakers().id)));
    assert_eq!(
        processor_news(&h),
        Vec::<String>::new(),
        "it plays to one only"
    );
    // It processes again: asked at once, never stood aside for by itself.
    h.fake().playing.insert(fxsound().id, vec![7, 42]);
    h.fake().playing.insert(speakers().id, vec![42]);
    beats(&mut h, 2);
    assert_eq!(processor_news(&h), ["+Sonar.exe"]);
    assert_eq!(h.engine.lanes.output.aside, None);
}

/// "Process in CrossFX again": the lane processes at once, and the program is not asked about while
/// it runs — however it plays —; closed and started again, it is asked about at once.
#[test]
fn process_again_ends_the_stand_aside_and_mutes_the_question_until_the_program_closes() {
    let mut h = harness();
    h.start();
    plays_to_both(&mut h, true);
    beats(&mut h, 12);
    h.send(UiToAudio::StepAsideFor("Sonar.exe".to_owned()));
    assert_eq!(output_stream(&h), None);
    h.forget();
    h.send(UiToAudio::ProcessAgain);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(output_stream(&h), Some((fxsound().id, speakers().id)));
    assert!(
        aside_ends(&h).is_empty(),
        "the user's own word: nothing to say"
    );
    beats(&mut h, 60);
    plays_to_both(&mut h, false);
    beats(&mut h, 6);
    plays_to_both(&mut h, true);
    beats(&mut h, 60);
    assert_eq!(
        processor_news(&h),
        Vec::<String>::new(),
        "not while it runs"
    );
    // It closes, and starts again.
    h.fake().names.clear();
    h.fake().playing.clear();
    beats(&mut h, 3);
    plays_to_both(&mut h, true);
    beats(&mut h, 2);
    assert_eq!(processor_news(&h), ["+Sonar.exe"]);
    assert!(output_stream(&h).is_some());
    // Nor does the button do anything without a stand-aside of its own.
    h.send(UiToAudio::ProcessAgain);
    assert!(output_stream(&h).is_some());
}

/// "Process in CrossFX again" is not the fight guard's button, nor "Try again" the processor's
/// (review y-8): each leaves the other's stand-aside as it is.
#[test]
fn process_again_and_try_again_end_only_their_own_stand_aside() {
    let mut h = harness();
    h.start();
    h.tick(REPAIR_PATIENCE);
    for _ in 0..3 {
        h.fake().defaults.output = all_roles(&speakers().id);
        h.burst(playback_default_changed(&speakers().id));
        h.tick(Duration::from_secs(1));
    }
    assert_eq!(h.engine.lanes.output.aside, Some(coexist::Aside::Fight));
    h.send(UiToAudio::ProcessAgain);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(h.engine.lanes.output.aside, Some(coexist::Aside::Fight));
    assert_eq!(output_stream(&h), None, "still aside for the fight");

    let mut h = harness();
    h.start();
    plays_to_both(&mut h, true);
    beats(&mut h, 12);
    h.send(UiToAudio::StepAsideFor("Sonar.exe".to_owned()));
    assert_eq!(output_stream(&h), None);
    h.send(UiToAudio::Restart);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(
        h.engine.lanes.output.aside,
        Some(coexist::Aside::Processor("Sonar.exe".to_owned()))
    );
    assert_eq!(output_stream(&h), None, "still aside for the program");
}

/// Rule 5 counts sound, not sessions (review y-1): a program that holds its stream on the FxSound
/// device open in silence — a game's menu, a voice chat — is nobody playing, and the stand-aside
/// holds; once it can be heard, four seconds end it.
#[test]
fn a_silent_session_on_the_fxsound_device_does_not_end_the_stand_aside() {
    let mut h = harness();
    h.start();
    plays_to_both(&mut h, true);
    beats(&mut h, 12);
    h.send(UiToAudio::StepAsideFor("Sonar.exe".to_owned()));
    assert_eq!(output_stream(&h), None);
    h.forget();
    // A game holds an active session on the FxSound device and plays nothing; the program puts
    // nothing on the speakers.
    h.fake().names.insert(9, "game.exe".to_owned());
    h.fake().peaks.insert(9, 0.0);
    h.fake().playing.insert(fxsound().id, vec![9]);
    h.fake().playing.insert(speakers().id, Vec::new());
    h.event(Event::Session(fxsound().id));
    beats(&mut h, 30);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(output_stream(&h), None, "silence ends nothing");
    assert!(aside_ends(&h).is_empty());
    // Below -60 dB is silence too.
    h.fake().peaks.insert(9, 0.000_5);
    beats(&mut h, 10);
    assert!(aside_ends(&h).is_empty());
    // It can be heard now.
    h.fake().peaks.insert(9, 0.2);
    beats(&mut h, 3);
    assert!(aside_ends(&h).is_empty(), "under four seconds");
    beats(&mut h, 3);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(
        aside_ends(&h),
        [AudioToUi::StepAsideEnded {
            name: "Sonar.exe".to_owned(),
            device: fxsound_name(&h),
            why: AsideEnd::NotProcessing,
        }]
    );
    assert_eq!(output_stream(&h), Some((fxsound().id, speakers().id)));
}

/// The output lane switched off stands aside for nobody, and whether the program has closed is
/// looked at all the same (review y-2): closed and started again meanwhile, it is asked about once
/// the lane is on again, never stood aside for in silence — with no N8 for it.
#[test]
fn a_program_started_again_while_the_lane_was_off_is_asked_about_not_stood_aside_for() {
    let mut h = harness();
    h.start();
    plays_to_both(&mut h, true);
    beats(&mut h, 12);
    h.send(UiToAudio::StepAsideFor("Sonar.exe".to_owned()));
    assert_eq!(output_stream(&h), None);
    h.send(UiToAudio::DetachLane(OUT));
    beats(&mut h, 3);
    assert_eq!(h.engine.lanes.output.aside, None, "off: aside for nobody");
    // Closed, and started again.
    h.fake().names.clear();
    h.fake().playing.clear();
    beats(&mut h, 3);
    plays_to_both(&mut h, true);
    beats(&mut h, 3);
    h.forget();
    h.send(UiToAudio::SelectDevice {
        node_name: speakers().id,
        direction: OUT,
    });
    beats(&mut h, 3);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(output_stream(&h), Some((fxsound().id, speakers().id)));
    assert_eq!(
        processor_news(&h),
        ["+Sonar.exe"],
        "asked, at once: it is known"
    );
    assert!(
        !errors(&h.messages()).contains(&AudioError::SteppedAsideForProcessor.to_string()),
        "no N8"
    );
    assert!(
        aside_ends(&h).is_empty(),
        "nothing to say: the lane was off"
    );
}

/// The program closes while there is no real device to play to: the stand-aside, which held
/// meanwhile, ends without a word, and the device back, CrossFX processes (review y-2).
#[test]
fn a_program_that_closes_while_there_is_no_device_ends_the_stand_aside_without_a_word() {
    let mut h = harness();
    h.start();
    plays_to_both(&mut h, true);
    beats(&mut h, 12);
    h.send(UiToAudio::StepAsideFor("Sonar.exe".to_owned()));
    assert_eq!(output_stream(&h), None);
    let machine = h.fake().endpoints.clone();
    h.fake()
        .endpoints
        .retain(|endpoint| endpoint.id != speakers().id);
    h.event(Event::Devices);
    beats(&mut h, 3);
    assert_eq!(
        h.engine.lanes.output.aside,
        Some(coexist::Aside::Processor("Sonar.exe".to_owned())),
        "no device: the program runs, and the stand-aside holds"
    );
    h.fake().names.clear();
    h.fake().playing.clear();
    beats(&mut h, 3);
    assert_eq!(h.engine.lanes.output.aside, None, "closed: it ends");
    h.forget();
    h.fake().endpoints = machine;
    h.event(Event::Devices);
    beats(&mut h, 3);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(output_stream(&h), Some((fxsound().id, speakers().id)));
    assert!(aside_ends(&h).is_empty());
}

/// The only real device goes and comes back while the program stood aside for runs: the
/// stand-aside holds through it (the owner's answer of 2026-12-16: for as long as the program
/// runs), N8 is said again, and the program is not asked about anew (review round 2, R1).
#[test]
fn a_stand_aside_holds_while_the_device_is_away_and_back() {
    let mut h = harness();
    h.start();
    plays_to_both(&mut h, true);
    beats(&mut h, 12);
    h.send(UiToAudio::StepAsideFor("Sonar.exe".to_owned()));
    assert_eq!(output_stream(&h), None);
    let machine = h.fake().endpoints.clone();
    h.fake()
        .endpoints
        .retain(|endpoint| endpoint.id != speakers().id);
    h.event(Event::Devices);
    beats(&mut h, 30);
    h.forget();
    h.fake().endpoints = machine;
    h.event(Event::Devices);
    beats(&mut h, 6);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(output_stream(&h), None, "still aside: {:?}", h.did());
    assert_eq!(
        h.engine.lanes.output.aside,
        Some(coexist::Aside::Processor("Sonar.exe".to_owned()))
    );
    assert!(
        errors(&h.messages()).contains(&AudioError::SteppedAsideForProcessor.to_string()),
        "N8 again"
    );
    assert_eq!(processor_news(&h), Vec::<String>::new(), "no N10");
    assert!(aside_ends(&h).is_empty());
}

/// "Process in CrossFX again" also drops a word to step aside for another program kept for later
/// (review round 2, R2): the user wants CrossFX to process, and it does.
#[test]
fn process_again_drops_a_kept_word_for_another_program() {
    let mut h = harness();
    h.start();
    plays_to_both(&mut h, true);
    h.fake().playing.insert(fxsound().id, vec![42, 43]);
    h.fake().playing.insert(speakers().id, vec![42, 43]);
    h.fake().names.insert(43, "Krisp.exe".to_owned());
    beats(&mut h, 12);
    h.send(UiToAudio::StepAsideFor("Sonar.exe".to_owned()));
    assert_eq!(output_stream(&h), None);
    h.send(UiToAudio::StepAsideFor("Krisp.exe".to_owned()));
    h.send(UiToAudio::ProcessAgain);
    beats(&mut h, 6);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(h.engine.lanes.output.aside, None);
    assert_eq!(output_stream(&h), Some((fxsound().id, speakers().id)));
}

/// A stand-aside that ends with the FxSound device it was for lets the program be asked about
/// again, even one named twice in the run already (review y-3).
#[test]
fn a_stand_aside_that_ends_with_its_device_lets_the_program_be_asked_about_again() {
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![
            speakers(),
            fxsound(),
            cable_in.clone(),
            cable_out,
            microphone(),
        ],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    h.forget();
    // Named twice: the run's count is used up.
    plays_to_both(&mut h, true);
    beats(&mut h, 12);
    plays_to_both(&mut h, false);
    beats(&mut h, 6);
    plays_to_both(&mut h, true);
    beats(&mut h, 12);
    assert_eq!(
        processor_news(&h),
        ["+Sonar.exe", "-Sonar.exe", "+Sonar.exe"]
    );
    h.send(UiToAudio::StepAsideFor("Sonar.exe".to_owned()));
    assert_eq!(output_stream(&h), None);
    h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(output_stream(&h), Some((cable_in.id, speakers().id)));
    h.forget();
    h.send(UiToAudio::SetAudioMode(AudioMode::Auto));
    h.tick(SUPERVISOR_PERIOD);
    beats(&mut h, 3);
    assert_eq!(output_stream(&h), Some((fxsound().id, speakers().id)));
    assert_eq!(processor_news(&h), ["+Sonar.exe"], "asked once more");
}

/// "Step aside" while the lane stands aside already — the fight guard's — is kept, not lost
/// (review y-5): once "Try again" ends the fight guard's stand-aside, the lane stands aside for
/// the program, which still runs, without asking again. One that closed meanwhile is dropped.
#[test]
fn a_word_to_step_aside_over_the_fight_guard_s_is_kept_until_it_can_be_acted_on() {
    let mut h = harness();
    h.start();
    h.tick(REPAIR_PATIENCE);
    plays_to_both(&mut h, true);
    for _ in 0..3 {
        h.fake().defaults.output = all_roles(&speakers().id);
        h.burst(playback_default_changed(&speakers().id));
        h.tick(Duration::from_secs(1));
    }
    assert_eq!(h.engine.lanes.output.aside, Some(coexist::Aside::Fight));
    h.send(UiToAudio::StepAsideFor("Sonar.exe".to_owned()));
    assert_eq!(h.engine.lanes.output.aside, Some(coexist::Aside::Fight));
    h.forget();
    h.send(UiToAudio::Restart);
    beats(&mut h, 3);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(
        h.engine.lanes.output.aside,
        Some(coexist::Aside::Processor("Sonar.exe".to_owned()))
    );
    assert_eq!(output_stream(&h), None);
    assert_eq!(processor_news(&h), Vec::<String>::new(), "not asked again");

    // Again, but the program closes before the fight guard's stand-aside ends.
    let mut h = harness();
    h.start();
    h.tick(REPAIR_PATIENCE);
    plays_to_both(&mut h, true);
    for _ in 0..3 {
        h.fake().defaults.output = all_roles(&speakers().id);
        h.burst(playback_default_changed(&speakers().id));
        h.tick(Duration::from_secs(1));
    }
    h.send(UiToAudio::StepAsideFor("Sonar.exe".to_owned()));
    h.fake().names.clear();
    h.fake().playing.clear();
    beats(&mut h, 3);
    h.send(UiToAudio::Restart);
    beats(&mut h, 3);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(h.engine.lanes.output.aside, None);
    assert_eq!(output_stream(&h), Some((fxsound().id, speakers().id)));
}

/// Only this session's processes count as running (review y-4): another user's of the same name —
/// fast user switching — does not; one whose session is unknown does, as does every one when this
/// process's own session cannot.
#[test]
fn only_this_session_s_processes_count_as_running() {
    let names = [
        "Sonar.exe".to_owned(),
        "Wave Link.exe".to_owned(),
        "Krisp.exe".to_owned(),
    ];
    let processes = [
        ("sonar.EXE", Some(2_u32)),
        ("wave link.EXE", Some(1)),
        ("Krisp.exe", None),
        ("other.exe", Some(1)),
    ];
    let found = super::super::running_among(&names, processes.iter().copied(), Some(1));
    assert_eq!(
        found,
        ["Wave Link.exe", "Krisp.exe"],
        "another session's Sonar does not count; this session's Wave Link and an \
         unknown-session Krisp do"
    );
    let found = super::super::running_among(&names, processes.iter().copied(), None);
    assert_eq!(
        found, names,
        "this process's own session unknown: every one counts (fail closed)"
    );
}

/// Another session's process of the stand-aside's name keeps nothing up — this user's program
/// closed — while one whose session cannot be read counts as running (review y-4).
#[test]
fn another_sessions_process_does_not_keep_a_stand_aside_and_an_unknown_session_does() {
    let mut h = harness();
    h.start();
    plays_to_both(&mut h, true);
    beats(&mut h, 12);
    h.send(UiToAudio::StepAsideFor("Sonar.exe".to_owned()));
    assert_eq!(output_stream(&h), None);
    // This session's program closes; another session's Sonar.exe still runs.
    h.fake().sessions.insert(42, Some(2));
    h.fake().playing.clear();
    beats(&mut h, 3);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(
        aside_ends(&h),
        [AudioToUi::StepAsideEnded {
            name: "Sonar.exe".to_owned(),
            device: fxsound_name(&h),
            why: AsideEnd::Closed,
        }]
    );
    assert_eq!(output_stream(&h), Some((fxsound().id, speakers().id)));

    // The matching process's session unknown: it counts as running, and nothing ends on it.
    let mut h = harness();
    h.start();
    plays_to_both(&mut h, true);
    beats(&mut h, 12);
    h.send(UiToAudio::StepAsideFor("Sonar.exe".to_owned()));
    assert_eq!(output_stream(&h), None);
    h.fake().sessions.insert(42, None);
    h.fake().playing.clear();
    beats(&mut h, 10);
    assert_eq!(output_stream(&h), None, "unknown session counts as running");
    assert!(
        aside_ends(&h).is_empty(),
        "nothing ends on what is not known"
    );
}

/// The user's word for a program that has closed meanwhile does nothing.
#[test]
fn step_aside_for_a_program_closed_meanwhile_does_nothing() {
    let mut h = harness();
    h.start();
    plays_to_both(&mut h, true);
    beats(&mut h, 12);
    h.fake().names.clear();
    h.fake().playing.clear();
    h.send(UiToAudio::StepAsideFor("Sonar.exe".to_owned()));
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(output_stream(&h), Some((fxsound().id, speakers().id)));
    assert_eq!(h.engine.lanes.output.aside, None);
}

/// `seconds` of the engine's beat.
fn beats(h: &mut Harness, seconds: u64) {
    for _ in 0..seconds {
        h.tick(Duration::from_secs(1));
    }
}

/// What the application was told of probable processors: `+name`, `-name`.
fn processor_news(h: &Harness) -> Vec<String> {
    h.messages()
        .into_iter()
        .filter_map(|message| match message {
            AudioToUi::ProbableProcessor { name, .. } => Some(format!("+{name}")),
            AudioToUi::ProcessorGone { name } => Some(format!("-{name}")),
            _ => None,
        })
        .collect()
}

/// How the stand-asides for a program ended, as the application was told.
fn aside_ends(h: &Harness) -> Vec<AudioToUi> {
    h.messages()
        .into_iter()
        .filter(|message| matches!(message, AudioToUi::StepAsideEnded { .. }))
        .collect()
}

/// The FxSound device's name, as the lane knows it.
fn fxsound_name(h: &Harness) -> String {
    h.engine
        .lanes
        .output
        .virtual_device
        .as_ref()
        .map(|device| device.name.clone())
        .expect("on the FxSound device")
}

/// One program starts or stops playing both to the FxSound device and to the speakers.
fn plays_to_both(h: &mut Harness, plays: bool) {
    let pids = if plays { vec![42] } else { Vec::new() };
    h.fake().playing.insert(fxsound().id, pids.clone());
    h.fake().playing.insert(speakers().id, pids);
    h.fake().names.insert(42, "Sonar.exe".to_owned());
    h.event(Event::Session(fxsound().id));
}

/// A program is named only once it has played to both devices for ten seconds (finding o1): not for
/// a sound of a moment, nor for nine seconds, however many sessions it opens meanwhile.
#[test]
fn a_program_that_plays_to_both_devices_for_a_moment_is_not_named() {
    let mut h = harness();
    h.start();
    h.forget();
    plays_to_both(&mut h, true);
    h.tick(Duration::from_millis(200));
    plays_to_both(&mut h, false);
    beats(&mut h, 30);
    assert_eq!(processor_news(&h), Vec::<String>::new(), "0.2 s");

    plays_to_both(&mut h, true);
    beats(&mut h, 9);
    for _ in 0..5 {
        h.event(Event::Session(fxsound().id));
    }
    plays_to_both(&mut h, false);
    beats(&mut h, 30);
    assert_eq!(processor_news(&h), Vec::<String>::new(), "9 s");
    // Nothing is left over from before: the count begins anew.
    plays_to_both(&mut h, true);
    beats(&mut h, 9);
    assert_eq!(processor_news(&h), Vec::<String>::new());
    beats(&mut h, 3);
    assert_eq!(processor_news(&h), ["+Sonar.exe"], "12 s");
}

/// Its end is said, and it is named once more when it comes back, and not a third time. A stream it
/// opens anew is no end.
#[test]
fn a_named_program_that_ends_is_said_to_be_gone_and_named_once_more() {
    let mut h = harness();
    h.start();
    h.forget();
    plays_to_both(&mut h, true);
    beats(&mut h, 12);
    assert_eq!(processor_news(&h), ["+Sonar.exe"]);
    plays_to_both(&mut h, false);
    h.tick(Duration::from_millis(400));
    plays_to_both(&mut h, true);
    beats(&mut h, 30);
    assert_eq!(
        processor_news(&h),
        Vec::<String>::new(),
        "missing for a moment"
    );
    plays_to_both(&mut h, false);
    beats(&mut h, 6);
    assert_eq!(processor_news(&h), ["-Sonar.exe"]);
    plays_to_both(&mut h, true);
    beats(&mut h, 12);
    assert_eq!(processor_news(&h), ["+Sonar.exe"]);
    // It plays to one of them only.
    h.fake().playing.insert(speakers().id, Vec::new());
    beats(&mut h, 6);
    assert_eq!(processor_news(&h), ["-Sonar.exe"]);
    plays_to_both(&mut h, true);
    beats(&mut h, 60);
    assert_eq!(processor_news(&h), Vec::<String>::new(), "twice in a run");
}

/// With the power off, or the lane on a cable, nobody processes the sound in CrossFX's stead.
#[test]
fn a_named_program_is_gone_once_the_lane_leaves_the_fxsound_device() {
    let mut h = harness();
    h.start();
    h.forget();
    plays_to_both(&mut h, true);
    beats(&mut h, 12);
    assert_eq!(processor_news(&h), ["+Sonar.exe"]);
    h.send(UiToAudio::DetachLane(OUT));
    beats(&mut h, 3);
    assert_eq!(processor_news(&h), ["-Sonar.exe"]);
}

/// The record's devnode in these fixtures, for the readers of `OURS`.
#[test]
fn the_fixtures_record_names_crossfx_s_devnode() {
    assert_eq!(our_record().keys.device_instance_id, OURS);
}

/// A stand-aside for another program is for the FxSound device it was decided on (review pb2): the
/// user's «Виртуальный кабель» after "Step aside for Sonar.exe", or `auto` leaving the driver for
/// the cable, has the cable lane process, with no N8.
#[test]
fn a_stand_aside_for_another_program_ends_on_the_cable() {
    let [cable_in, cable_out] = cable();
    let machine = vec![
        speakers(),
        fxsound(),
        cable_in.clone(),
        cable_out,
        microphone(),
    ];
    // The processor's stand-aside, then the user's choice of the cable.
    let mut h = harness_with(
        machine.clone(),
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    h.fake().playing.insert(fxsound().id, vec![42]);
    h.fake().playing.insert(speakers().id, vec![42]);
    h.fake().names.insert(42, "Sonar.exe".to_owned());
    h.send(UiToAudio::StepAsideFor("Sonar.exe".to_owned()));
    assert_eq!(output_stream(&h), None);
    h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(
        output_stream(&h),
        Some((cable_in.id.clone(), speakers().id)),
        "{:?}",
        h.did()
    );
    assert_eq!(h.engine.lanes.output.aside, None);
    h.forget();
    h.tick(ORIGINAL_EVERY);
    h.tick(SUPERVISOR_PERIOD);
    assert!(
        !errors(&h.messages()).contains(&AudioError::SteppedAsideForProcessor.to_string()),
        "no N8 on the cable"
    );

    // The fight guard's stand-aside, then the FxSound device going: `auto` moves to the cable.
    let mut h = harness_with(
        machine,
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.start();
    h.tick(REPAIR_PATIENCE);
    for _ in 0..3 {
        h.fake().defaults.output = all_roles(&speakers().id);
        h.burst(playback_default_changed(&speakers().id));
        h.tick(Duration::from_secs(1));
    }
    assert_eq!(h.engine.lanes.output.aside, Some(coexist::Aside::Fight));
    h.fake()
        .endpoints
        .retain(|endpoint| endpoint.id != fxsound().id);
    h.event(Event::Devices);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(output_stream(&h), Some((cable_in.id, speakers().id)));
    assert_eq!(h.engine.lanes.output.aside, None);
}

/// Without the session watch (its window or registration failed), the console rule is read on the
/// 2 s beat instead (review pc7): a fast user switch still has this session's lanes stand aside.
#[test]
fn without_the_session_watch_the_console_rule_is_read_on_the_beat() {
    let mut h = harness();
    h.fake().console_unwatched = true;
    h.start();
    assert!(output_stream(&h).is_some());
    // The switch, heard by no window.
    h.fake().console = false;
    h.tick(ORIGINAL_EVERY);
    assert_eq!(output_stream(&h), None);
    assert!(errors(&h.messages()).contains(&AudioError::SteppedAsideForAnotherSession.to_string()));
    h.fake().console = true;
    h.tick(ORIGINAL_EVERY);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(output_stream(&h), Some((fxsound().id, speakers().id)));

    // With the watch, the beat reads nothing: only `Event::Console` does.
    let mut h = harness();
    h.start();
    h.fake().console = false;
    h.tick(ORIGINAL_EVERY);
    assert!(output_stream(&h).is_some());
}

/// Outside the console session the resolution carries the fact, so that A9 decides nothing there
/// (review pa3).
#[test]
fn outside_the_console_session_the_resolution_decides_no_a9() {
    let mut h = harness();
    h.fake().console = false;
    h.start();
    let resolution = h.engine.mode.clone().expect("resolved");
    assert!(resolution.facts.outside_console);
    assert_eq!(
        crossfx_core::audio_mode::a9(&resolution, &resolution.facts),
        crossfx_core::audio_mode::A9::Undecided
    );
    let mut h = harness();
    h.start();
    assert!(
        !h.engine
            .mode
            .clone()
            .expect("resolved")
            .facts
            .outside_console
    );
}

/// The record's endpoint is found by provenance, not by the instance id alone (review pb4): a
/// devnode another program created later at the record's freed instance id — no tag of CrossFX's,
/// another first-install time — is not the record's, and the one-shot leaves its roles alone.
#[test]
fn a_devnode_at_the_record_s_freed_instance_id_is_not_the_record_s() {
    let mut h = after_the_restart(&power_off(), pending(Some(&speakers().id), Some(OWNER_SID)));
    let mut later = our_devnode();
    later.devnode.tag = crossfx_core::fxvad::TagRead::Absent;
    later.devnode.first_install_date = later.devnode.first_install_date.map(|time| time + 1);
    h.fake().scan.devnodes = vec![later];
    h.start();
    assert_eq!(writes(&h), [], "{:?}", h.did());
    assert_eq!(
        h.fake().done,
        None,
        "not done: no endpoint of the record's is there"
    );
    assert_eq!(h.engine.record_endpoint(), None);
}

/// N9 names the device the other session's CrossFX uses, where the lane has its virtual device
/// (rev 2 §4.9; the owner's decision of 2026-12-06), just before its error.
#[test]
fn outside_the_console_session_the_stand_aside_names_what_it_has() {
    let mut h = harness();
    h.fake().console = false;
    h.start();
    let messages = h.messages();
    let at = messages
        .iter()
        .position(|message| {
            matches!(message, AudioToUi::Error { message, .. }
                if *message == AudioError::SteppedAsideForAnotherSession.to_string())
        })
        .expect("N9's error");
    assert!(
        at > 0
            && matches!(
                &messages[at - 1],
                AudioToUi::TroubleDevices {
                    given_back_to: None,
                    ..
                }
            ),
        "{messages:?}"
    );
    assert!(
        matches!(&messages[at - 1], AudioToUi::TroubleDevices { device: Some(name), .. }
            if *name == fxsound().friendly_name),
        "N9 names the FxSound device the lane would stand on: {:?}",
        messages[at - 1]
    );
}
