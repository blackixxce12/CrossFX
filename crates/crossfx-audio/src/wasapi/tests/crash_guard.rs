//! The crash guard's repair against the fake system (the driver design §4.8, D14): T-U17. The
//! guard's decisions — whether to repair at all, whether to restart — are the application's pure
//! function (T-U16, T-U31); here is what its one repair does to the defaults. Nothing touches the
//! machine.

use super::super::driver::tests::{our_devnode, our_fxsound, setup_install};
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
    h.engine
        .repair_once(h.now, remembered(&headphones().id, ""));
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
    h.engine.repair_once(h.now, remembered(&speakers().id, ""));
    assert_eq!(h.did(), [], "the original's default is its own");

    let mut h = harness_recorded(
        vec![speakers(), fxsound(), microphone()],
        all_roles(&fxsound().id),
        all_roles(&microphone().id),
        &guard_options(),
        record,
    );
    h.fake().service_gone = true;
    h.engine.repair_once(h.now, remembered(&speakers().id, ""));
    assert_eq!(h.did(), []);
}
