//! 18.3's level rule against the fake system (the driver design §4.13, D29): T-U30. The fake's
//! volumes are numbers in a map and its levels file a value in memory: nothing here reads or
//! writes a volume of the machine.

use super::super::driver::tests::{our_devnode, our_fxsound, setup_install};
use super::*;

const ORIGINAL: &str = "FxSound.exe (process 12364)";

/// The machine of [`harness`] — the speakers and an FxSound endpoint of a driver CrossFX did not
/// install (entry 4) — with the FxSound endpoint at `fxsound`, the speakers at `real`, and `left`
/// kept as CrossFX's last level on entry 4.
fn levels_at(at: f32, real: f32, left: Option<f32>, options: &StartOptions) -> Harness {
    let mut h = harness_with(
        vec![speakers(), fxsound(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        options,
    );
    set_levels(&mut h, &fxsound().id, at, real);
    let levels = level::Levels {
        other: left.map(kept),
        ..level::Levels::default()
    };
    // As the file was read at the start: a harness's engine is made before its fake can be told.
    h.fake().levels = levels.clone();
    h.engine.levels = levels;
    h
}

fn set_levels(h: &mut Harness, fxsound: &str, at: f32, real: f32) {
    h.fake().scalars.insert(fxsound.to_owned(), at);
    h.fake().scalars.insert(speakers().id, real);
}

fn kept(scalar: f32) -> level::Left {
    level::Left {
        scalar,
        name: fxsound().friendly_name,
    }
}

fn other_left(h: &mut Harness) -> Option<f32> {
    h.fake().levels.other.as_ref().map(|left| left.scalar)
}

fn writes(h: &mut Harness) -> Vec<(String, f32)> {
    h.fake().scalar_writes.clone()
}

fn power(h: &mut Harness, want: bool) {
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want,
    });
}

#[test]
fn the_original_s_mirror_is_set_to_100_percent_once_and_the_real_device_never() {
    // No level kept (as after CrossFX 1.0), and one kept that differs.
    for left in [None, Some(1.0), Some(0.7)] {
        let mut h = levels_at(0.4, 0.4, left, &StartOptions::default());
        h.start();
        assert_eq!(
            h.did().first(),
            Some(&Did::Started(OUT, fxsound().id, speakers().id))
        );
        assert_eq!(writes(&mut h), [(fxsound().id, 1.0)], "{left:?}");
        assert_eq!(other_left(&mut h), Some(1.0), "kept as CrossFX's own");
        // A rebuild of the lane on the same endpoint: the level is CrossFX's own now.
        power(&mut h, false);
        power(&mut h, true);
        assert_eq!(writes(&mut h).len(), 1, "once: {:?}", writes(&mut h));
        assert!(
            writes(&mut h).iter().all(|(id, _)| *id != speakers().id),
            "the real device's volume is never written"
        );
    }
}

#[test]
fn the_rounded_mirror_still_counts_and_levels_apart_are_the_user_s() {
    let mut h = levels_at(0.31, 0.33, None, &StartOptions::default());
    h.start();
    assert_eq!(
        writes(&mut h),
        [(fxsound().id, 1.0)],
        "#655's two-step drift"
    );

    for (at, real) in [(0.8, 0.4), (0.4, 0.8), (0.30, 0.33)] {
        let mut h = levels_at(at, real, None, &StartOptions::default());
        h.start();
        assert_eq!(
            h.did().first(),
            Some(&Did::Started(OUT, fxsound().id, speakers().id))
        );
        assert_eq!(
            writes(&mut h),
            [],
            "{at} against {real}: the user's own level"
        );
    }
}

#[test]
fn the_level_crossfx_left_is_the_user_s_own_even_where_it_equals_the_real_one() {
    let mut h = levels_at(0.4, 0.4, Some(0.4), &StartOptions::default());
    h.start();
    assert_eq!(writes(&mut h), []);
    // Within a step of what was left is the same level.
    let mut h = levels_at(0.41, 0.4, Some(0.4), &StartOptions::default());
    h.start();
    assert_eq!(writes(&mut h), []);
}

#[test]
fn nothing_is_written_when_a_level_cannot_be_read() {
    for unreadable in [fxsound().id, speakers().id] {
        let mut h = levels_at(0.4, 0.4, None, &StartOptions::default());
        h.fake().scalars.remove(&unreadable);
        h.start();
        assert_eq!(writes(&mut h), [], "{unreadable}");
    }
}

#[test]
fn the_cable_mode_never_writes_a_volume() {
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
        &StartOptions {
            audio_mode: AudioMode::Cable,
            ..StartOptions::default()
        },
    );
    set_levels(&mut h, &fxsound().id, 0.4, 0.4);
    h.fake().scalars.insert(cable_in.id.clone(), 0.4);
    h.start();
    assert_eq!(
        h.did().first(),
        Some(&Did::Started(OUT, cable_in.id, speakers().id))
    );
    h.engine.shutdown();
    assert_eq!(writes(&mut h), []);
    assert_eq!(h.fake().levels_kept, 0, "no level kept for a cable either");
}

#[test]
fn nothing_is_written_while_the_original_runs_or_once_it_has_started_before_the_write() {
    // It runs at the start: the lane stands aside, and the rule writes nothing.
    let mut h = levels_at(0.4, 0.4, None, &StartOptions::default());
    h.fake().original = Some(ORIGINAL.to_owned());
    h.start();
    assert_eq!(h.did(), []);
    assert_eq!(writes(&mut h), []);

    // It starts between the beat's last look and the write: the look just before the write finds
    // it.
    let mut h = levels_at(
        0.4,
        0.4,
        None,
        &StartOptions {
            want_default: false,
            ..StartOptions::default()
        },
    );
    h.start();
    h.forget();
    h.fake().original = Some(ORIGINAL.to_owned());
    let scans = h.fake().scans;
    power(&mut h, true);
    assert!(
        h.fake().scans > scans,
        "looked for again just before the write"
    );
    assert_eq!(writes(&mut h), []);
    assert_eq!(h.fake().levels_kept, 0);
}

#[test]
fn the_level_is_kept_when_the_lane_stops_by_a_hand_back_a_mode_change_or_a_quit() {
    // The power off: a hand-back. The user had turned the FxSound device down meanwhile.
    let mut h = levels_at(0.4, 0.4, None, &StartOptions::default());
    h.start();
    h.fake().scalars.insert(fxsound().id, 0.55);
    power(&mut h, false);
    assert_eq!(other_left(&mut h), Some(0.55));
    // The next start keeps that level: CrossFX's own, though it is not the real device's.
    h.fake().scalars.insert(speakers().id, 0.55);
    power(&mut h, true);
    assert_eq!(writes(&mut h), [(fxsound().id, 1.0)], "only the first one");

    // A mode change to the cable.
    let [cable_in, cable_out] = cable();
    let mut h = harness_with(
        vec![speakers(), fxsound(), cable_in, cable_out, microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    set_levels(&mut h, &fxsound().id, 0.6, 0.2);
    h.start();
    assert_eq!(writes(&mut h), [], "levels apart");
    h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
    assert_eq!(
        other_left(&mut h),
        Some(0.6),
        "kept for entry 4, the mode the lane left"
    );
    assert!(h.fake().levels.crossfx.is_none());

    // A quit.
    let mut h = levels_at(0.7, 0.2, None, &StartOptions::default());
    h.start();
    h.engine.shutdown();
    assert_eq!(other_left(&mut h), Some(0.7));
    assert_eq!(writes(&mut h), []);
}

#[test]
fn after_standing_aside_for_the_original_its_mirror_is_corrected_again_at_the_next_hand_over() {
    let mut h = levels_at(0.4, 0.4, None, &StartOptions::default());
    h.start();
    assert_eq!(other_left(&mut h), Some(1.0));
    // The original starts, and at its re-init mirrors the real device onto its endpoint.
    h.fake().original = Some(ORIGINAL.to_owned());
    set_levels(&mut h, &fxsound().id, 0.3, 0.3);
    h.event(Event::Session(fxsound().id));
    assert!(h.did().contains(&Did::Stopped(OUT, Duration::ZERO)));
    assert_eq!(
        other_left(&mut h),
        Some(1.0),
        "the mirror is never kept as CrossFX's"
    );
    // It quits: the lane takes over, and the mirror is set to 100 % again.
    h.fake().original = None;
    h.tick(ORIGINAL_EVERY);
    assert_eq!(writes(&mut h), [(fxsound().id, 1.0), (fxsound().id, 1.0)]);
}

#[test]
fn a_quit_with_the_original_just_started_keeps_nothing() {
    // The beat has not seen it yet; the look just before the record does.
    let mut h = levels_at(0.4, 0.4, None, &StartOptions::default());
    h.start();
    let kept_before = h.fake().levels_kept;
    h.fake().scalars.insert(fxsound().id, 0.3);
    h.fake().original = Some(ORIGINAL.to_owned());
    h.engine.shutdown();
    assert_eq!(h.fake().levels_kept, kept_before);
    assert_eq!(other_left(&mut h), Some(1.0));
}

#[test]
fn the_level_belongs_to_the_entry_and_follows_its_endpoint_under_a_new_id() {
    // FxSound re-created its endpoint with a new GUID: the level left on entry 4 is the new
    // endpoint's, found by the classifier, never by the old ID.
    let renewed = Endpoint {
        id: "{0.0.0.00000000}.{9444587a-6d9a-48ab-8b9a-7fe4c67d0647}".to_owned(),
        ..fxsound()
    };
    let mut h = harness_with(
        vec![speakers(), renewed.clone(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    set_levels(&mut h, &renewed.id, 1.0, 0.4);
    h.engine.levels.other = Some(kept(1.0));
    h.start();
    assert_eq!(
        h.did().first(),
        Some(&Did::Started(OUT, renewed.id.clone(), speakers().id))
    );
    assert_eq!(
        writes(&mut h),
        [],
        "CrossFX's own 100 %, on the device's new endpoint"
    );
    // The original mirrored onto the new endpoint since: corrected there.
    let mut h = harness_with(
        vec![speakers(), renewed.clone(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    set_levels(&mut h, &renewed.id, 0.4, 0.4);
    h.engine.levels.other = Some(kept(1.0));
    h.start();
    assert_eq!(writes(&mut h), [(renewed.id, 1.0)]);
}

#[test]
fn the_driver_crossfx_installed_keeps_its_own_level() {
    let mut h = harness_with(
        vec![speakers(), our_fxsound(), microphone()],
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    h.fake().scan = driver::Scan {
        devnodes: vec![our_devnode()],
        install: setup_install(),
    };
    set_levels(&mut h, &our_fxsound().id, 0.25, 0.25);
    // Entry 4's level says nothing about entry 3's endpoint.
    h.engine.levels.other = Some(kept(0.25));
    h.start();
    assert_eq!(
        h.did().first(),
        Some(&Did::Started(OUT, our_fxsound().id, speakers().id))
    );
    assert_eq!(writes(&mut h), [(our_fxsound().id, 1.0)]);
    assert_eq!(
        h.fake().levels.crossfx.as_ref().map(|left| left.scalar),
        Some(1.0)
    );
    assert_eq!(other_left(&mut h), Some(0.25), "entry 4's level untouched");
}

/// A stream that ends by itself — an endpoint re-initialised, a Bluetooth reconnect, sleep and wake
/// — is a stop as 18.3 counts them (the driver design §4.13 step 6; review pb3, pc1): the level the
/// user's volume keys set on the FxSound endpoint while CrossFX processed is kept as CrossFX's
/// own, and the restart on the same device writes nothing.
#[test]
fn a_stream_that_ends_by_itself_keeps_the_user_s_level_and_the_restart_writes_nothing() {
    let mut h = levels_at(0.4, 0.4, None, &StartOptions::default());
    h.start();
    assert_eq!(writes(&mut h), [(fxsound().id, 1.0)], "the hand-over");
    // The user lowers the FxSound device to the real device's level with the volume keys.
    h.fake().scalars.insert(fxsound().id, 0.4);
    h.forget();
    end_output_stream(&mut h, Outcome::DeviceGone);
    h.tick(SUPERVISOR_PERIOD);
    assert_eq!(
        h.did().first(),
        Some(&Did::Started(OUT, fxsound().id, speakers().id)),
        "the lane starts again on the same device"
    );
    assert_eq!(other_left(&mut h), Some(0.4), "kept as CrossFX's own");
    assert_eq!(
        writes(&mut h),
        [(fxsound().id, 1.0)],
        "no second write: the user's level is not the original's mirror"
    );
}
