//! T-U14 and T-U15 in every lane mode (the driver design §4.7, F12): while the original FxSound
//! runs the output lane neither claims a default nor processes, on the driver CrossFX installed
//! (entry 3) and on a cable (entry 2) as on the original's own driver (entry 4, `tests.rs`); one
//! that starts while the lane holds the default is left it, with nothing handed back.

use super::super::driver::tests::{our_devnode, our_fxsound, setup_install};
use super::*;

const ORIGINAL: &str = "FxSound.exe (process 12364)";

/// The speakers, the virtual device `virtual_device` the mode stands on, a cable when the mode is
/// the cable's, and the microphone; every playback role on the speakers.
fn machine(mode: AudioMode) -> (Harness, String) {
    let [cable_in, cable_out] = cable();
    let (endpoints, stands_on) = match mode {
        AudioMode::Cable => (
            vec![
                speakers(),
                fxsound(),
                cable_in.clone(),
                cable_out,
                microphone(),
            ],
            cable_in.id,
        ),
        _ => (
            vec![speakers(), our_fxsound(), microphone()],
            our_fxsound().id,
        ),
    };
    let mut h = harness_with(
        endpoints,
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions {
            audio_mode: mode,
            ..StartOptions::default()
        },
    );
    h.fake().scan = driver::Scan {
        devnodes: vec![our_devnode()],
        install: setup_install(),
    };
    (h, stands_on)
}

const MODES: [AudioMode; 2] = [AudioMode::FxsoundCrossfx, AudioMode::Cable];

#[test]
fn while_the_original_runs_no_lane_mode_claims_a_default_or_processes() {
    for mode in MODES {
        let (mut h, _) = machine(mode.clone());
        h.fake().original = Some(ORIGINAL.to_owned());
        h.start();
        h.tick(ORIGINAL_EVERY);
        assert_eq!(h.did(), [], "{mode}: neither a default nor a stream");
        assert!(
            h.messages().contains(&AudioToUi::Warning {
                direction: Some(OUT),
                message: crossfx_core::i18n::tr(ORIGINAL_FXSOUND_RUNNING),
            }),
            "{mode}"
        );
        // It quits: the lane takes over on its own virtual device.
        h.fake().original = None;
        h.tick(ORIGINAL_EVERY);
        assert!(
            matches!(h.did().first(), Some(Did::Started(OUT, ..))),
            "{mode}: {:?}",
            h.did()
        );
    }
}

#[test]
fn the_original_starting_in_any_lane_mode_is_left_the_default_without_a_fight() {
    for mode in MODES {
        let (mut h, stands_on) = machine(mode.clone());
        h.start();
        assert_eq!(
            h.did().first(),
            Some(&Did::Started(OUT, stands_on.clone(), speakers().id)),
            "{mode}"
        );
        h.forget();
        h.fake().original = Some(ORIGINAL.to_owned());
        // Its capture of its driver shows at once, as a session there.
        let driver = match mode {
            AudioMode::Cable => fxsound().id,
            _ => our_fxsound().id,
        };
        h.event(Event::Session(driver));
        assert_eq!(
            h.did(),
            [Did::Stopped(OUT, Duration::ZERO)],
            "{mode}: stopped, and no default written"
        );
        h.forget();
        h.engine.shutdown();
        assert_eq!(
            h.did(),
            [],
            "{mode}: nothing handed back at the exit either"
        );
    }
}
