//! The crash guard's repair against the fake system (the driver design §4.8, D14): T-U17. The
//! guard's decisions — whether to repair at all, whether to restart — are the application's pure
//! function (T-U16, T-U31); here is what its one repair does to the defaults. Nothing touches the
//! machine.

use super::super::driver::tests::{
    our_devnode, our_fxsound, setup_install, their_devnode, their_fxsound,
};
use super::*;

/// The guard's engine: no lane attached, the power as the settings left it is of no account.
fn guard_options() -> StartOptions {
    StartOptions {
        output_enabled: false,
        want_default: false,
        ..StartOptions::default()
    }
}

fn remembered(output: &str, input: &str) -> PerDirection<String> {
    PerDirection {
        output: output.to_owned(),
        input: input.to_owned(),
    }
}

#[test]
fn a_killed_run_s_default_on_the_fxsound_device_goes_back_to_the_remembered_device_at_once() {
    let mut h = harness_recorded(
        vec![speakers(), headphones(), fxsound(), microphone()],
        all_roles(&fxsound().id),
        all_roles(&microphone().id),
        &guard_options(),
        PerDirection {
            output: Some(fxsound().id),
            input: None,
        },
    );
    assert_eq!(
        h.engine
            .repair_once(h.now, remembered(&headphones().id, "")),
        RepairRun::Went
    );
    assert_eq!(
        h.did(),
        every_role(OUT, &headphones().id),
        "every role, at once, to the device the settings remember"
    );
    assert_eq!(h.defaults(OUT), all_roles(&headphones().id));
    assert_eq!(h.fake().record.output, None, "struck from the record");
    assert!(
        !h.did().iter().any(|did| matches!(did, Did::Started(..))),
        "no stream"
    );
}

#[test]
fn the_driver_crossfx_installed_is_given_back_too_and_with_nothing_remembered_to_a_real_device() {
    let mut h = harness_recorded(
        vec![speakers(), our_fxsound(), microphone()],
        playback_on(&our_fxsound().id, &speakers().id),
        all_roles(&microphone().id),
        &guard_options(),
        PerDirection {
            output: Some(our_fxsound().id),
            input: None,
        },
    );
    h.fake().scan = driver::Scan {
        devnodes: vec![our_devnode()],
        install: setup_install(),
    };
    h.engine.repair_once(h.now, remembered("", ""));
    assert_eq!(h.did(), claimed(OUT, &speakers().id));
    assert_eq!(h.defaults(OUT), all_roles(&speakers().id));
}

/// The record's premise (the driver design §4.8 as rev 2 §4.8, review pb1): a default on an
/// FxSound endpoint is given back only where CrossFX's record says it was CrossFX's. Another
/// program on FxSound LLC's driver (the SONVECT case) keeps its defaults.
#[test]
fn another_program_s_default_on_an_fxsound_device_is_never_taken_for_a_killed_run_s() {
    for endpoints in [
        vec![speakers(), headphones(), fxsound(), microphone()],
        vec![speakers(), headphones(), their_fxsound(), microphone()],
    ] {
        let on = endpoints[2].id.clone();
        let mut h = harness_with(
            endpoints,
            all_roles(&on),
            all_roles(&microphone().id),
            &guard_options(),
        );
        h.fake().scan = driver::Scan {
            devnodes: vec![their_devnode()],
            install: driver::InstallFacts::default(),
        };
        h.engine
            .repair_once(h.now, remembered(&headphones().id, ""));
        assert_eq!(h.did(), [], "{on}: no record names it");
        assert_eq!(h.defaults(OUT), all_roles(&on));
    }
}

/// "Same device, new GUID" (§4.3, AGENTS.md §6; review pb1): the record names the endpoint of the
/// driver CrossFX installed under an id that is gone; its devnode, found by its parent, record and
/// tag, has the endpoint under a new id, and that one's defaults go back. Not while the original
/// FxSound is installed (K8).
#[test]
fn the_driver_crossfx_installed_under_a_new_endpoint_id_is_still_the_record_s() {
    let gone = "{0.0.0.00000000}.{c0ffee99}".to_owned();
    for original_installed in [false, true] {
        let mut h = harness_recorded(
            vec![speakers(), our_fxsound(), microphone()],
            all_roles(&our_fxsound().id),
            all_roles(&microphone().id),
            &guard_options(),
            PerDirection {
                output: Some(gone.clone()),
                input: None,
            },
        );
        h.fake().scan = driver::Scan {
            devnodes: vec![our_devnode()],
            install: driver::InstallFacts {
                original_installed,
                ..setup_install()
            },
        };
        h.engine.repair_once(h.now, remembered("", ""));
        if original_installed {
            assert_eq!(
                h.did(),
                [],
                "the original's device and defaults are its own"
            );
        } else {
            assert_eq!(h.did(), every_role(OUT, &speakers().id));
            assert_eq!(h.fake().record.output, None, "struck from the record");
        }
    }
    // A devnode at the record's instance id that is not CrossFX's by its tag (another program's,
    // created later at a freed id, review pb4) is not the record's device.
    a_freed_instance_id_is_not_the_record_s(gone);
}

/// The record names the driver CrossFX installed under an id that is gone, the same device holds
/// the defaults under its new id, and no real playback device is there to give them back to
/// (review R1): nothing is written, and the record names the endpoint under its new id — never
/// struck — so the next start, with a real device back, gives the defaults back.
#[test]
fn a_new_endpoint_id_with_nowhere_to_give_back_to_stays_in_the_record() {
    let gone = "{0.0.0.00000000}.{c0ffee99}".to_owned();
    let mut h = harness_recorded(
        vec![our_fxsound(), microphone()],
        all_roles(&our_fxsound().id),
        all_roles(&microphone().id),
        &guard_options(),
        PerDirection {
            output: Some(gone),
            input: None,
        },
    );
    h.fake().scan = driver::Scan {
        devnodes: vec![our_devnode()],
        install: setup_install(),
    };
    h.engine.repair_once(h.now, remembered("", ""));
    assert_eq!(h.did(), [], "no real device: nothing written");
    assert_eq!(h.defaults(OUT), all_roles(&our_fxsound().id));
    assert_eq!(
        h.fake().record.output,
        Some(our_fxsound().id),
        "the record follows the device to its new id"
    );
    // The next start, the speakers plugged in again.
    h.fake().endpoints.insert(0, speakers());
    let mut next = harness_after(&mut h, &guard_options());
    next.fake().scan = driver::Scan {
        devnodes: vec![our_devnode()],
        install: setup_install(),
    };
    next.engine.repair_once(next.now, remembered("", ""));
    assert_eq!(next.did(), every_role(OUT, &speakers().id));
    assert_eq!(next.fake().record.output, None, "struck once given back");
}

/// The record names an endpoint that is gone (or one that holds no role), the original FxSound is
/// installed and not running, and Windows falls back onto its device with no real playback device
/// left (review N1): the default is this run's `seen_left`, not the record's, so with nowhere to
/// give it back to it stays where Windows put it, and the record is struck: never re-pointed to
/// an endpoint it never named. The next start (the guard's repair here) then leaves the original's
/// device and defaults alone (K8).
#[test]
fn a_record_is_never_re_pointed_to_an_fxsound_endpoint_it_did_not_name() {
    let gone = "{0.0.0.00000000}.{c0ffee99}".to_owned();
    let [cable_in, cable_out] = cable();
    for recorded in [gone, cable_in.id.clone()] {
        let mut h = harness_recorded(
            vec![
                headphones(),
                fxsound(),
                cable_in.clone(),
                cable_out.clone(),
                microphone(),
            ],
            all_roles(&headphones().id),
            all_roles(&microphone().id),
            &StartOptions {
                want_default: false,
                ..StartOptions::default()
            },
            PerDirection {
                output: Some(recorded.clone()),
                input: None,
            },
        );
        h.fake().scan.install.original_installed = true;
        h.start();
        // The headphones go, and Windows falls back onto FxSound's device: nothing that plays is
        // left but the cable, which the user never chose.
        h.fake()
            .endpoints
            .retain(|endpoint| endpoint.id != headphones().id);
        h.fake().defaults.output = all_roles(&fxsound().id);
        let to = fxsound().id;
        h.burst(
            std::iter::once(Event::Devices).chain(Role::ALL.into_iter().map(|role| {
                Event::DefaultChanged {
                    direction: OUT,
                    role,
                    id: Some(to.clone()),
                }
            })),
        );
        for _ in 0..=(REPAIR_PATIENCE.as_millis() / SUPERVISOR_PERIOD.as_millis()) {
            h.tick(SUPERVISOR_PERIOD);
        }
        assert_eq!(
            h.defaults(OUT),
            all_roles(&fxsound().id),
            "{recorded}: nowhere to give it back to: {:?}",
            h.did()
        );
        assert_ne!(
            h.fake().record.output,
            Some(fxsound().id),
            "{recorded}: the record never names an endpoint it did not name"
        );
        // The next start: the headphones back, the original still installed and not running.
        h.fake().endpoints.insert(0, headphones());
        let mut next = harness_after(&mut h, &guard_options());
        next.fake().scan.install.original_installed = true;
        next.engine.repair_once(next.now, remembered("", ""));
        assert_eq!(
            next.did(),
            [],
            "{recorded}: the original's device and defaults are its own"
        );
        assert_eq!(next.defaults(OUT), all_roles(&fxsound().id));
    }
}

fn a_freed_instance_id_is_not_the_record_s(gone: String) {
    let mut h = harness_recorded(
        vec![speakers(), our_fxsound(), microphone()],
        all_roles(&our_fxsound().id),
        all_roles(&microphone().id),
        &guard_options(),
        PerDirection {
            output: Some(gone),
            input: None,
        },
    );
    let mut retagged = our_devnode();
    retagged.devnode.tag = crossfx_core::fxvad::TagRead::Absent;
    retagged.devnode.first_install_date = retagged.devnode.first_install_date.map(|time| time + 1);
    h.fake().scan = driver::Scan {
        devnodes: vec![retagged],
        install: setup_install(),
    };
    h.engine.repair_once(h.now, remembered("", ""));
    assert_eq!(h.did(), []);
}

#[test]
fn a_killed_microphone_lane_s_cable_default_goes_back_and_a_cable_it_never_held_stays() {
    let [cable_in, cable_out] = cable();
    let endpoints = vec![
        speakers(),
        fxsound(),
        microphone(),
        cable_in.clone(),
        cable_out.clone(),
    ];
    let mut h = harness_recorded(
        endpoints.clone(),
        all_roles(&speakers().id),
        all_roles(&cable_out.id),
        &guard_options(),
        PerDirection {
            output: None,
            input: Some(cable_out.id.clone()),
        },
    );
    h.engine
        .repair_once(h.now, remembered("", &microphone().id));
    assert_eq!(h.defaults(IN), all_roles(&microphone().id));
    assert!(
        !h.did()
            .iter()
            .any(|did| matches!(did, Did::SetDefault(OUT, ..))),
        "the speakers' defaults were never CrossFX's"
    );

    // The record names no claim: the user's own "CABLE Output" is left where they put it.
    let mut h = harness_with(
        endpoints,
        all_roles(&speakers().id),
        all_roles(&cable_out.id),
        &guard_options(),
    );
    h.engine.repair_once(h.now, remembered("", ""));
    assert_eq!(h.did(), []);
}

#[test]
fn nothing_is_given_back_while_the_original_runs_or_when_the_endpoints_cannot_be_read() {
    let record = PerDirection {
        output: Some(fxsound().id),
        input: None,
    };
    let mut h = harness_recorded(
        vec![speakers(), fxsound(), microphone()],
        all_roles(&fxsound().id),
        all_roles(&microphone().id),
        &guard_options(),
        record.clone(),
    );
    h.fake().original = Some("FxSound.exe (process 12364)".to_owned());
    assert_eq!(
        h.engine.repair_once(h.now, remembered(&speakers().id, "")),
        RepairRun::OriginalRuns,
        "and the guard's log says it was the original, not that defaults were given back"
    );
    assert_eq!(h.did(), [], "the original's default is its own");

    let mut h = harness_recorded(
        vec![speakers(), fxsound(), microphone()],
        all_roles(&fxsound().id),
        all_roles(&microphone().id),
        &guard_options(),
        record,
    );
    h.fake().service_gone = true;
    assert_eq!(
        h.engine.repair_once(h.now, remembered(&speakers().id, "")),
        RepairRun::EndpointsUnreadable
    );
    assert_eq!(h.did(), []);
}
