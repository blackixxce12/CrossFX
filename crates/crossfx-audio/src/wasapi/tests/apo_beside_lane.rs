//! The output lane and APO mode taking turns: the mode is judged by the output the user hears, so
//! that neither its coming nor its going may move the sound to another one by itself — the ranking
//! in force, as it is in the settings by default.

use super::apo_mode::{apo_harness, dll_gone, heartbeat, mode_and_reason};
use super::*;
use crossfx_core::apo::ApoAckState;

const CABLE: Option<Entry> = Some(Entry::Cable);
const APO: Option<Entry> = Some(Entry::Apo);
const MINUTES: u64 = 4 * 60;

/// A third output, on which the effect was never set up unless a test says so.
fn monitor() -> Endpoint {
    endpoint(
        "{0.0.0.00000000}.{5c1e0f77}",
        OUT,
        "DELL U2720Q (HD Audio)",
        "DELL U2720Q",
        "HD Audio",
    )
}

fn pick(h: &mut Harness, output: &Endpoint) {
    h.send(UiToAudio::SelectDevice {
        node_name: output.id.clone(),
        direction: OUT,
    });
}

/// The default device goes to `output`, by the user's hand or Windows'.
fn default_to(h: &mut Harness, output: &Endpoint) {
    for role in Role::PLAYBACK {
        h.fake().defaults.output.set(role, Some(output.id.clone()));
    }
    h.burst(Role::PLAYBACK.map(|role| Event::DefaultChanged {
        direction: OUT,
        role,
        id: Some(output.id.clone()),
    }));
}

fn plug_in(h: &mut Harness, output: &Endpoint, set_up: bool) {
    let fake = h.fake();
    fake.endpoints.push(output.clone());
    if set_up {
        let probe = &mut fake.apo_probe;
        probe.listed.push(output.id.clone());
        probe.registered.push(output.id.clone());
        probe.facts.registered = probe.com_ok;
    }
    h.event(Event::Devices);
}

/// `output` goes, and Windows moves the sound to `next`.
fn unplug(h: &mut Harness, output: &Endpoint, next: &Endpoint) {
    let fake = h.fake();
    fake.endpoints.retain(|endpoint| endpoint.id != output.id);
    fake.apo_probe.listed.retain(|id| *id != output.id);
    fake.apo_probe.registered.retain(|id| *id != output.id);
    default_to(h, next);
}

/// `outputs`, the effect set up on `set_up` of them, beside `virtuals`; the default on the first,
/// and the ranking `ranked`.
fn machine(
    outputs: &[&Endpoint],
    virtuals: Vec<Endpoint>,
    set_up: &[&Endpoint],
    ranked: &[&Endpoint],
) -> Harness {
    let mut endpoints: Vec<Endpoint> = outputs.iter().map(|output| (*output).clone()).collect();
    endpoints.push(microphone());
    endpoints.extend(virtuals);
    let set_up: Vec<&str> = set_up.iter().map(|output| output.id.as_str()).collect();
    let mut h = apo_harness(
        endpoints,
        all_roles(&outputs[0].id),
        all_roles(&microphone().id),
        AudioMode::Auto,
        &set_up,
    );
    h.engine.preference.get_mut(OUT).ranking =
        ranked.iter().map(|output| output.id.clone()).collect();
    h
}

/// The output the sound is heard on.
fn heard(h: &mut Harness) -> String {
    let default = h.defaults(OUT);
    let default = default.get(Role::Multimedia).expect("a default").to_owned();
    let lane = &h.engine.lanes.output;
    match lane.virtual_device.as_ref() {
        Some(device) if device.render == default => lane.target.clone().expect("a target"),
        _ => default,
    }
}

/// Music plays for `seconds`, wherever the default device takes it; Windows runs the effect on
/// `works` alone. Every output the music is heard on, in turn, and every mode.
fn listen(h: &mut Harness, seconds: u64, works: &[&Endpoint]) -> (Vec<String>, Vec<Option<Entry>>) {
    let mut outputs = Vec::new();
    let mut modes = Vec::new();
    for _ in 0..seconds {
        for _ in 0..5 {
            let on = heard(h);
            let engaged = h.engine.apo_session.active_endpoint.clone();
            let now = h.fake().filetime;
            let fake = h.fake();
            fake.playing = HashMap::from([(on.clone(), vec![42])]);
            if engaged.as_ref() == Some(&on) && works.iter().any(|output| output.id == on) {
                let beat = heartbeat(ApoAckState::Processing, 1, now);
                fake.apo_heartbeats.insert(on, beat);
            }
            h.tick(Duration::from_millis(200));
        }
        outputs.push(heard(h));
        modes.push(mode_and_reason(h).0);
    }
    outputs.dedup();
    modes.dedup();
    (outputs, modes)
}

fn is_processed(h: &mut Harness) -> bool {
    let on = heard(h);
    let mode = mode_and_reason(h).0;
    if mode == APO {
        h.engine.apo_session.active_endpoint.as_ref() == Some(&on)
    } else {
        h.engine.lanes.output.stream.is_some() && h.defaults(OUT).get(Role::Multimedia) != Some(&on)
    }
}

/// Windows does not load the effect on the speakers the user listens to, with other outputs ranked
/// above them: the mode ends once, and the sound stays there, whoever chose them.
#[test]
fn a_verdict_leaves_the_sound_on_its_output_whatever_is_ranked_above() {
    let (s, x) = (&speakers(), &headphones());
    for virtuals in [cable().to_vec(), vec![fxsound()]] {
        for picked in [None, Some(false), Some(true)] {
            let mut h = machine(&[s, x], virtuals.clone(), &[s, x], &[x, s]);
            // `auto` takes the driver before the APO.
            h.send(UiToAudio::SetAudioMode(AudioMode::Apo));
            h.start();
            match picked {
                None => {}
                Some(false) => pick(&mut h, s),
                Some(true) => {
                    default_to(&mut h, x);
                    default_to(&mut h, s);
                }
            }
            assert_eq!(mode_and_reason(&h).0, APO);
            let (outputs, modes) = listen(&mut h, MINUTES, &[x]);
            assert_eq!(outputs, [s.id.as_str()], "{picked:?}");
            assert_eq!(modes.len(), 2, "{picked:?} {modes:?}");
            assert_ne!(modes[1], APO);
            assert!(is_processed(&mut h));
        }
    }
}

/// The user leaves APO mode for the cable themselves: the same.
#[test]
fn a_mode_the_user_leaves_leaves_the_sound_where_it_is() {
    let (s, x) = (&speakers(), &headphones());
    let mut h = machine(&[s, x], cable().to_vec(), &[s, x], &[x, s]);
    h.start();
    pick(&mut h, s);
    listen(&mut h, 3, &[s, x]);
    h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
    assert_eq!(listen(&mut h, 20, &[]), (vec![s.id.clone()], vec![CABLE]));
    h.send(UiToAudio::SetAudioMode(AudioMode::Apo));
    assert_eq!(listen(&mut h, 20, &[s, x]), (vec![s.id.clone()], vec![APO]));
    // The mode's own hand-back was for that once.
    h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
    pick(&mut h, x);
    assert_eq!(listen(&mut h, 20, &[]).0.last(), Some(&x.id));
    h.send(UiToAudio::DetachLane(OUT));
    assert_eq!(heard(&mut h), x.id);
}

/// The lane has been on the cable before APO mode, and what is ranked above the speakers comes, or
/// comes back, in the mode: it took no sound then, and takes none as the mode ends.
#[test]
fn an_output_that_came_in_the_mode_does_not_take_the_sound_as_it_ends() {
    let (s, x) = (&speakers(), &headphones());
    for (was_on, picked) in [(false, true), (true, true), (true, false)] {
        let mut h = machine(&[s, x], cable().to_vec(), &[s, x], &[x, s]);
        h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
        h.start();
        pick(&mut h, if was_on { x } else { s });
        listen(&mut h, 3, &[]);
        unplug(&mut h, x, s);
        listen(&mut h, 10, &[]);
        h.send(UiToAudio::SetAudioMode(AudioMode::Apo));
        assert_eq!(listen(&mut h, 10, &[s]), (vec![s.id.clone()], vec![APO]));
        if picked {
            pick(&mut h, s);
        }
        plug_in(&mut h, x, true);
        assert_eq!(listen(&mut h, 10, &[s]), (vec![s.id.clone()], vec![APO]));
        h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
        let left = listen(&mut h, 60, &[]);
        assert_eq!(left, (vec![s.id.clone()], vec![CABLE]), "{was_on} {picked}");
    }
}

/// The lane was on the headphones when they went. A pick made in APO mode is the later word, as it
/// is in any other: coming back, they do not take the sound from it.
#[test]
fn a_pick_in_the_mode_calls_off_the_return_of_the_output_that_went_before_it() {
    let (s, x) = (&speakers(), &headphones());
    for picked in [false, true] {
        let mut h = machine(&[s, x], cable().to_vec(), &[s, x], &[s, x]);
        h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
        h.start();
        pick(&mut h, x);
        listen(&mut h, 3, &[]);
        unplug(&mut h, x, s);
        listen(&mut h, 10, &[]);
        h.send(UiToAudio::SetAudioMode(AudioMode::Apo));
        listen(&mut h, 5, &[s]);
        if picked {
            pick(&mut h, s);
        }
        h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
        listen(&mut h, 10, &[]);
        plug_in(&mut h, x, true);
        listen(&mut h, 10, &[]);
        assert_eq!(heard(&mut h), if picked { s } else { x }.id);
    }
}

/// The ranking comes in force in APO mode, where it decides nothing: nor does it as the mode ends.
#[test]
fn a_ranking_that_came_in_force_in_the_mode_does_not_move_the_sound_as_it_ends() {
    let (s, x) = (&speakers(), &headphones());
    let mut h = machine(&[s, x], cable().to_vec(), &[s, x], &[]);
    h.start();
    listen(&mut h, 3, &[s]);
    h.send(UiToAudio::SetDevicePriority {
        direction: OUT,
        names: vec![x.id.clone(), s.id.clone()],
        new_devices_first: false,
    });
    h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
    assert_eq!(listen(&mut h, 20, &[]), (vec![s.id.clone()], vec![CABLE]));
}

/// The user moved the sound to an output without the effect, in Windows' settings, and then leaves
/// APO mode: the lane plays there.
#[test]
fn an_output_without_the_effect_picked_in_windows_keeps_the_sound_as_the_mode_ends() {
    let (s, x, m) = (&speakers(), &headphones(), &monitor());
    let mut h = machine(&[s, x, m], cable().to_vec(), &[s, x], &[x, s, m]);
    h.start();
    default_to(&mut h, m);
    assert_eq!(listen(&mut h, 5, &[s]), (vec![m.id.clone()], vec![APO]));
    assert!(!h.engine.preference.get(OUT).fresh_pick, "done with");
    h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
    assert_eq!(listen(&mut h, 20, &[]), (vec![m.id.clone()], vec![CABLE]));
}

/// The lane's output goes, and with it the reason for the lane: the default goes to one that is
/// there.
#[test]
fn a_default_is_never_given_back_to_an_output_that_went() {
    let (s, x) = (&speakers(), &headphones());
    let mut h = machine(&[s, x], cable().to_vec(), &[x], &[s, x]);
    h.fake().apo_probe.dropped = vec![s.id.clone()];
    h.start();
    pick(&mut h, s);
    assert_eq!(listen(&mut h, 5, &[x]).1, [CABLE]);
    let fake = h.fake();
    fake.endpoints.retain(|endpoint| endpoint.id != s.id);
    fake.apo_probe.dropped.clear();
    h.event(Event::Devices);
    assert_eq!(listen(&mut h, 20, &[x]).0, [x.id.as_str()]);
    assert_eq!(mode_and_reason(&h).0, APO);
}

/// The ranking of microphones leaves their default with Windows in APO mode as ever: only the
/// output's rules are the mode's.
#[test]
fn the_mode_of_the_output_says_nothing_of_a_microphone_picked_in_windows() {
    let s = &speakers();
    let other = endpoint(
        "{0.0.1.00000000}.{77aa0011}",
        IN,
        "Microphone (USB)",
        "Microphone",
        "USB",
    );
    let mut h = machine(&[s], cable().to_vec(), &[s], &[s]);
    h.fake().endpoints.push(other.clone());
    h.engine.preference.get_mut(IN).ranking = vec![microphone().id, other.id.clone()];
    h.start();
    h.send(UiToAudio::SetAudioInputMode(
        crossfx_core::AudioInputMode::Cable,
    ));
    h.send(UiToAudio::SelectDevice {
        node_name: microphone().id,
        direction: IN,
    });
    assert_eq!(mode_and_reason(&h).0, APO);
    h.fake().defaults.input = all_roles(&other.id);
    h.burst(Role::ALL.map(|role| Event::DefaultChanged {
        direction: IN,
        role,
        id: Some(other.id.clone()),
    }));
    listen(&mut h, 5, &[s]);
    assert_eq!(h.engine.memory.get(IN).user_selected, microphone().id);
}

/// The headphones, ranked above the speakers the effect failed on, are plugged in: the sound goes
/// to them and is processed there, once, though the speakers are the user's pick. And back.
#[test]
fn a_better_ranked_output_plugged_in_after_a_verdict_takes_the_sound_once() {
    let (s, x) = (&speakers(), &headphones());
    let mut h = machine(&[s], cable().to_vec(), &[s], &[x, s]);
    h.start();
    pick(&mut h, s);
    let (outputs, modes) = listen(&mut h, 20, &[]);
    assert_eq!((outputs, modes), (vec![s.id.clone()], vec![APO, CABLE]));
    h.fake().apo_probe.dropped = vec![s.id.clone()];

    plug_in(&mut h, x, true);
    let (outputs, modes) = listen(&mut h, MINUTES, &[x]);
    assert_eq!(outputs, [x.id.as_str()]);
    assert_eq!(modes.last(), Some(&APO));
    assert!(modes.len() <= 2, "{modes:?}");
    assert!(is_processed(&mut h));

    unplug(&mut h, x, s);
    let (outputs, modes) = listen(&mut h, MINUTES, &[x]);
    assert_eq!(outputs, [s.id.as_str()]);
    assert_eq!(modes, [CABLE]);
    assert!(is_processed(&mut h));
}

/// The lane's output has no effect at all, and the user's pick is one the effect failed on: the
/// default does not go back to it.
#[test]
fn an_output_without_the_effect_ranked_first_does_not_go_back_and_forth_with_a_failed_one() {
    let (s, x, m) = (&speakers(), &headphones(), &monitor());
    let mut h = machine(&[s, x], cable().to_vec(), &[s, x], &[m, s, x]);
    h.start();
    pick(&mut h, s);
    let (_, modes) = listen(&mut h, 20, &[]);
    assert_eq!(modes, [APO, CABLE]);
    plug_in(&mut h, m, false);
    let (outputs, modes) = listen(&mut h, MINUTES, &[x]);
    assert_eq!(outputs, [m.id.as_str()]);
    assert_eq!(modes, [CABLE]);
    assert!(is_processed(&mut h));
}

/// APO mode chosen while the lane plays to an output without the effect: the user's pick, which has
/// it, is what the mode was chosen for. Also with the effect gone from a third.
#[test]
fn entering_the_mode_goes_to_the_picked_output_where_only_that_has_the_effect() {
    let (s, x, m) = (&speakers(), &headphones(), &monitor());
    for gone in [false, true] {
        let mut h = machine(&[s, x], cable().to_vec(), &[s], &[m, s, x]);
        if gone {
            h.fake().apo_probe.dropped = vec![x.id.clone()];
        }
        h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
        h.start();
        pick(&mut h, s);
        plug_in(&mut h, m, false);
        assert_eq!(listen(&mut h, 5, &[]).0, [m.id.as_str()]);
        h.send(UiToAudio::SetAudioMode(AudioMode::Apo));
        let (outputs, modes) = listen(&mut h, 60, &[s]);
        assert_eq!((outputs, modes), (vec![s.id.clone()], vec![APO]), "{gone}");
        assert!(is_processed(&mut h), "{gone}");
    }
}

/// After a verdict on the speakers, the user picks an output on which the effect was never set up,
/// the headphones having one that works: the lane goes there and stays, for APO mode would leave the
/// sound there unprocessed. From the lane on the speakers and from APO mode on the headphones; in
/// CrossFX's list, and in Windows' settings where Windows' word counts.
#[test]
fn an_output_without_the_effect_picked_after_a_verdict_is_processed() {
    let (s, x, m) = (&speakers(), &headphones(), &monitor());
    for ranked in [&[][..], &[x, s, m]] {
        for (from_apo, in_windows) in [(false, false), (true, false), (true, true)] {
            let case = format!("{ranked:?}, from APO {from_apo}, Windows {in_windows}");
            let mut h = machine(&[s, x, m], cable().to_vec(), &[s, x], ranked);
            h.start();
            pick(&mut h, s);
            assert_eq!(listen(&mut h, 20, &[x]).1, [APO, CABLE], "{case}");
            if from_apo {
                pick(&mut h, x);
                assert_eq!(listen(&mut h, 20, &[x]).1.last(), Some(&APO), "{case}");
            }
            h.forget();
            if in_windows {
                default_to(&mut h, m);
            } else {
                pick(&mut h, m);
            }
            // It ends the mode, so it is kept for the next start.
            let kept = AudioToUi::DesktopPick {
                direction: OUT,
                node_name: m.id.clone(),
                in_apo_mode: true,
            };
            assert_eq!(h.messages().contains(&kept), in_windows, "{case}");
            let (outputs, modes) = listen(&mut h, MINUTES, &[x]);
            assert_eq!(outputs, [m.id.as_str()], "{case}");
            assert_eq!(modes, [CABLE], "{case}");
            assert!(is_processed(&mut h), "{case}");
            // The headphones have the effect, and are what the mode is for.
            pick(&mut h, x);
            listen(&mut h, 5, &[x]);
            let (outputs, modes) = listen(&mut h, MINUTES, &[x]);
            assert_eq!((outputs, modes), (vec![x.id.clone()], vec![APO]), "{case}");
        }
    }
}

/// The start after that, with the output saved: the same, however late the app names it.
#[test]
fn an_output_without_the_effect_is_processed_at_a_start_after_a_verdict() {
    let (s, x, m) = (&speakers(), &headphones(), &monitor());
    for ranked in [&[][..], &[x, s, m]] {
        for seconds in [0, 5] {
            let case = format!("{ranked:?}, named after {seconds} s");
            let mut h = machine(&[m, s, x], cable().to_vec(), &[x], ranked);
            h.fake().apo_probe.dropped = vec![s.id.clone()];
            h.start();
            listen(&mut h, seconds, &[x]);
            pick(&mut h, m);
            let (outputs, modes) = listen(&mut h, MINUTES, &[x]);
            assert_eq!(outputs, [m.id.as_str()], "{case}");
            assert_eq!(modes, [CABLE], "{case}");
            assert!(is_processed(&mut h), "{case}");
        }
    }
}

/// A cable is no output to hear anything on, and nor is FxSound's driver or an output that has just
/// gone: picked in APO mode after a verdict, they are not taken, and the mode goes on.
#[test]
fn what_is_no_output_to_hear_is_not_taken_in_the_mode_after_a_verdict() {
    let (s, x) = (&speakers(), &headphones());
    let mut virtuals = cable().to_vec();
    virtuals.push(fxsound());
    let mut h = machine(&[x, s], virtuals, &[x], &[x, s]);
    h.fake().apo_probe.dropped = vec![s.id.clone()];
    h.send(UiToAudio::SetAudioMode(AudioMode::Apo));
    h.start();
    pick(&mut h, x);
    assert_eq!(listen(&mut h, 20, &[x]).1, [APO]);
    for other in [&cable()[0], &fxsound(), &monitor()] {
        h.forget();
        pick(&mut h, other);
        let moved = |did: &Did| matches!(did, Did::SetDefault(..));
        assert!(!h.did().iter().any(moved), "{other:?}");
        assert_eq!(listen(&mut h, 60, &[x]), (vec![x.id.clone()], vec![APO]));
        assert_eq!(h.engine.memory.get(OUT).user_selected, x.id);
    }
}

/// CrossFX starts in APO mode with the default, and the saved device, on an output without the
/// effect. The user leaves the mode for the cable: the sound stays there.
#[test]
fn a_mode_left_by_hand_leaves_the_sound_on_an_output_it_never_ran_on() {
    let (s, x, m) = (&speakers(), &headphones(), &monitor());
    for saved in [false, true] {
        let mut h = machine(&[m, s, x], cable().to_vec(), &[s, x], &[x, s, m]);
        h.start();
        if saved {
            pick(&mut h, m);
        }
        assert_eq!(listen(&mut h, 5, &[s, x]).0, [m.id.as_str()]);
        assert_eq!(mode_and_reason(&h).0, APO);
        h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
        let left = listen(&mut h, 60, &[]);
        assert_eq!(left, (vec![m.id.clone()], vec![CABLE]), "{saved}");
        assert!(is_processed(&mut h));
    }
}

/// The picked speakers are pulled out while the effect runs on them, and Windows puts the sound on
/// an output the effect has gone from: no choice of the user's, so the ranking decides, once.
#[test]
fn where_windows_moved_the_sound_as_the_output_went_the_ranking_decides() {
    let (s, x, m) = (&speakers(), &headphones(), &monitor());
    let mut h = machine(&[s, x, m], cable().to_vec(), &[s, m], &[s, m, x]);
    h.fake().apo_probe.dropped = vec![x.id.clone()];
    h.start();
    pick(&mut h, s);
    assert_eq!(listen(&mut h, 5, &[s, m]).1, [APO]);
    unplug(&mut h, s, x);
    listen(&mut h, 5, &[s, m]);
    let (outputs, modes) = listen(&mut h, MINUTES, &[s, m]);
    assert_eq!((outputs, modes), (vec![m.id.clone()], vec![APO]));
    assert_eq!(h.engine.memory.get(OUT).user_selected, s.id);

    // Windows put it on one where the effect fails: it stays there, and the pick is not forgotten.
    let mut h = machine(&[s, x, m], cable().to_vec(), &[s, x], &[s, m, x]);
    h.start();
    pick(&mut h, s);
    listen(&mut h, 5, &[s]);
    unplug(&mut h, s, x);
    let (outputs, modes) = listen(&mut h, MINUTES, &[s]);
    assert_eq!((outputs, modes), (vec![x.id.clone()], vec![APO, CABLE]));
    assert_eq!(h.engine.memory.get(OUT).user_selected, s.id);
}

/// CrossFX starts with the effect gone from the speakers, which the settings may name: one choice
/// of the lane's rules, as at any start on a cable, and no more.
#[test]
fn a_start_with_the_effect_gone_from_the_default_output_settles_at_once() {
    let (s, x) = (&speakers(), &headphones());
    for saved in [false, true] {
        let mut h = machine(&[s, x], cable().to_vec(), &[x], &[x, s]);
        h.fake().apo_probe.dropped = vec![s.id.clone()];
        h.start();
        if saved {
            pick(&mut h, s);
        }
        listen(&mut h, 5, &[x]);
        let (outputs, modes) = listen(&mut h, MINUTES, &[x]);
        let (on, mode) = if saved { (s, CABLE) } else { (x, APO) };
        assert_eq!((outputs, modes), (vec![on.id.clone()], vec![mode]));
        assert!(is_processed(&mut h));
    }
}

/// A sleep, a restart of the audio service, the power switched off and on: none moves the sound of
/// an output the effect failed on.
#[test]
fn a_sleep_the_audio_service_and_the_power_leave_the_sound_where_it_is_after_a_verdict() {
    let (s, x) = (&speakers(), &headphones());
    let mut h = machine(&[s, x], cable().to_vec(), &[s, x], &[x, s]);
    h.start();
    pick(&mut h, s);
    assert_eq!(listen(&mut h, 20, &[x]).1, [APO, CABLE]);
    let same = |h: &mut Harness, after: &str| {
        listen(h, 5, &[x]);
        let (outputs, modes) = listen(h, MINUTES, &[x]);
        assert_eq!(outputs, [s.id.as_str()], "{after}");
        assert_eq!(modes, [CABLE], "{after}");
        assert!(is_processed(h), "{after}");
    };
    h.send(UiToAudio::SystemSleeping(true));
    h.tick(Duration::from_secs(3 * 3600));
    h.send(UiToAudio::SystemSleeping(false));
    same(&mut h, "a sleep");
    h.fake().service_gone = true;
    h.event(Event::Devices);
    h.tick(Duration::from_secs(1));
    h.fake().service_gone = false;
    h.event(Event::Devices);
    same(&mut h, "the audio service");
    let want = |want| UiToAudio::SetAsDefault {
        direction: OUT,
        want,
    };
    h.send(want(false));
    assert_eq!(listen(&mut h, 60, &[x]).0, [s.id.as_str()]);
    h.send(want(true));
    same(&mut h, "the power");
}

/// Back to the speakers the effect failed on, or has gone from, while APO mode runs on the
/// headphones: from CrossFX's list and from Windows' settings, with a cable and without.
#[test]
fn an_output_the_effect_failed_on_can_be_picked_again() {
    let (s, x) = (&speakers(), &headphones());
    for with_cable in [true, false] {
        for in_windows in [false, true] {
            // Taken off by this run, not to be taken off, or by a run before.
            for (gone, removable) in [(false, true), (false, false), (true, true)] {
                let case = format!(
                    "cable {with_cable}, Windows {in_windows}, gone {gone}, removable {removable}"
                );
                let virtuals = if with_cable {
                    cable().to_vec()
                } else {
                    Vec::new()
                };
                let mut h = machine(&[s, x], virtuals, &[s, x], &[x, s]);
                h.fake().apo_remove_succeeds = removable;
                h.start();
                pick(&mut h, s);
                listen(&mut h, 20, &[x]);
                assert_eq!(removed(&mut h), [s.id.as_str()], "{case}");
                h.forget();
                pick(&mut h, s);
                let defaults = |did: &Did| matches!(did, Did::SetDefault(..));
                assert!(!h.did().iter().any(defaults), "{case}: there already");
                if gone {
                    // As after a restart of CrossFX: no verdict of this run, and no effect there.
                    h.send(UiToAudio::RefreshApo);
                }
                pick(&mut h, x);
                assert_eq!(listen(&mut h, 20, &[x]).1.last(), Some(&APO), "{case}");
                assert_eq!(heard(&mut h), x.id, "{case}");
                h.forget();
                if in_windows {
                    default_to(&mut h, s);
                } else {
                    pick(&mut h, s);
                }
                let told = h.messages();
                assert!(
                    !told.contains(&AudioToUi::Attached {
                        direction: OUT,
                        node_name: Some(x.id.clone()),
                    }),
                    "{case}: {told:?}"
                );
                // Kept for the next start though there is a ranking, and the mode has ended.
                let kept = AudioToUi::DesktopPick {
                    direction: OUT,
                    node_name: s.id.clone(),
                    in_apo_mode: true,
                };
                assert_eq!(told.contains(&kept), in_windows, "{case}: {told:?}");
                let (outputs, modes) = listen(&mut h, MINUTES, &[x]);
                assert_eq!(outputs, [s.id.as_str()], "{case}");
                let left = if with_cable { CABLE } else { None };
                assert_eq!(modes, [left], "{case}");
                assert_eq!(h.engine.memory.get(OUT).user_selected, s.id, "{case}");
                assert_eq!(is_processed(&mut h), with_cable, "{case}");
            }
        }
    }
}

/// With no cable the sound stays unprocessed on the speakers the effect failed on. The headphones
/// picked in Windows' settings begin APO mode again, and are kept for the next start.
#[test]
fn a_pick_in_windows_that_begins_the_mode_is_kept() {
    let (s, x) = (&speakers(), &headphones());
    let mut h = machine(&[s, x], Vec::new(), &[s, x], &[s, x]);
    h.start();
    pick(&mut h, s);
    assert_eq!(listen(&mut h, 20, &[x]).1, [APO, None]);
    h.forget();
    default_to(&mut h, x);
    assert!(h.messages().contains(&AudioToUi::DesktopPick {
        direction: OUT,
        node_name: x.id.clone(),
        in_apo_mode: true,
    }));
    assert_eq!(listen(&mut h, 20, &[x]), (vec![x.id.clone()], vec![APO]));
}

/// The next start after Windows' default went to another output in APO mode, nothing having failed.
/// A pick of the headphones, which have the effect, is kept. A monitor without it that woke, and got
/// the sound from Windows itself, is not: the start is on the output the user chose, and processed.
#[test]
fn an_output_the_mode_passes_by_is_not_kept_for_the_next_start() {
    let (s, x, m) = (&speakers(), &headphones(), &monitor());
    for ranked in [[s, x, m], [m, x, s]] {
        for (went_to, starts_on) in [(x, x), (m, s)] {
            let case = format!("{} first, to {}", ranked[0].id, went_to.id);
            let mut h = machine(&[s, x], cable().to_vec(), &[s, x], &ranked);
            h.start();
            pick(&mut h, s);
            listen(&mut h, 5, &[s, x]);
            h.forget();
            plug_in(&mut h, m, false);
            default_to(&mut h, went_to);
            assert_eq!(listen(&mut h, 20, &[s, x]).1, [APO], "{case}");
            // With a ranking the app keeps what the engine says was picked in APO mode.
            let kept = h.messages().into_iter().rev().find_map(|told| match told {
                AudioToUi::DesktopPick {
                    direction: OUT,
                    node_name,
                    in_apo_mode: true,
                } => Some(node_name),
                _ => None,
            });
            let saved = kept.unwrap_or_else(|| s.id.clone());
            let options = StartOptions {
                audio_mode: AudioMode::Auto,
                output_device: saved.clone(),
                output_priority: DevicePriority {
                    names: ranked.iter().map(|output| output.id.clone()).collect(),
                    new_devices_first: false,
                },
                ..StartOptions::default()
            };
            h.engine.shutdown();
            let mut next = harness_after(&mut h, &options);
            next.fake().apo_probe = h.fake().apo_probe.clone();
            next.start();
            listen(&mut next, 1, &[s, x]);
            next.send(UiToAudio::SelectDevice {
                node_name: saved,
                direction: OUT,
            });
            let told = listen(&mut next, 60, &[s, x]);
            assert_eq!(told, (vec![starts_on.id.clone()], vec![APO]), "{case}");
            assert!(is_processed(&mut next), "{case}");
        }
    }
}

/// Without a ranking the user's pick is the stronger word: the speakers, picked before they went,
/// are back when the effect fails on the headphones, and the sound goes to them, once.
#[test]
fn without_a_ranking_a_verdict_sends_the_sound_to_the_pick_that_is_back() {
    let (s, x) = (&speakers(), &headphones());
    for ranked in [&[][..], &[x, s]] {
        let mut h = machine(&[s, x], cable().to_vec(), &[s, x], ranked);
        h.start();
        pick(&mut h, s);
        listen(&mut h, 5, &[s]);
        unplug(&mut h, s, x);
        plug_in(&mut h, s, true);
        let (outputs, _) = listen(&mut h, MINUTES, &[s]);
        let to = if ranked.is_empty() {
            vec![x.id.clone(), s.id.clone()]
        } else {
            vec![x.id.clone()]
        };
        assert_eq!(outputs, to);
        assert!(is_processed(&mut h));
    }
}

/// Calls are on an output of their own, and stay there through a verdict, both hand-overs and the
/// lane's end.
#[test]
fn the_output_of_calls_stays_where_it_is_as_the_mode_and_the_lane_take_turns() {
    let (s, x, m) = (&speakers(), &headphones(), &monitor());
    let mut h = machine(&[s, x, m], cable().to_vec(), &[s, x], &[x, s, m]);
    let calls = Role::Communications;
    h.fake().defaults.output.set(calls, Some(m.id.clone()));
    h.start();
    for (to, mode) in [(s, CABLE), (x, APO), (s, CABLE)] {
        pick(&mut h, to);
        assert_eq!(listen(&mut h, 20, &[x]).1.last(), Some(&mode));
        assert_eq!(heard(&mut h), to.id);
        assert_eq!(h.defaults(OUT).get(calls), Some(m.id.as_str()));
    }
    h.send(UiToAudio::DetachLane(OUT));
    assert_eq!(h.defaults(OUT), playback_on(&s.id, &m.id));
    assert_eq!(h.fake().record.get(OUT), &None);
}

/// The lane is off: the mode follows the default device, and moves nothing.
#[test]
fn with_the_lane_off_the_mode_follows_the_default_and_moves_nothing() {
    let (s, x, m) = (&speakers(), &headphones(), &monitor());
    let mut h = machine(&[s, x, m], cable().to_vec(), &[x], &[x, s, m]);
    h.fake().apo_probe.dropped = vec![s.id.clone()];
    h.start();
    h.send(UiToAudio::DetachLane(OUT));
    for (to, mode) in [(s, CABLE), (x, APO), (m, CABLE), (x, APO), (s, CABLE)] {
        default_to(&mut h, to);
        listen(&mut h, 2, &[x]);
        let told = listen(&mut h, 60, &[x]);
        assert_eq!(told, (vec![to.id.clone()], vec![mode]));
    }
}

/// CrossFX starts with the default on the headphones, where the effect works, and the settings name
/// the speakers it has gone from: the saved device is the user's word, with a cable or without.
#[test]
fn a_saved_output_the_effect_has_gone_from_takes_the_sound_at_the_start_once() {
    let (s, x) = (&speakers(), &headphones());
    for (virtuals, mode) in [(cable().to_vec(), CABLE), (Vec::new(), None)] {
        let mut h = machine(&[x, s], virtuals, &[x], &[x, s]);
        h.fake().apo_probe.dropped = vec![s.id.clone()];
        h.start();
        assert_eq!(listen(&mut h, 2, &[x]), (vec![x.id.clone()], vec![APO]));
        pick(&mut h, s);
        let told = listen(&mut h, MINUTES, &[x]);
        assert_eq!(told, (vec![s.id.clone()], vec![mode]));
    }
}

/// A pick in Windows' settings while the lane waits for the effect to let go: the lane, which has
/// no claim yet, goes there.
#[test]
fn a_pick_in_windows_during_the_hand_over_is_followed() {
    let (s, x, m) = (&speakers(), &headphones(), &monitor());
    let mut h = machine(&[s, x, m], cable().to_vec(), &[s], &[x, m, s]);
    h.start();
    pick(&mut h, s);
    listen(&mut h, 3, &[s]);
    h.send(UiToAudio::SetAudioMode(AudioMode::Cable));
    assert!(h.engine.apo_disengage_pending.is_some());
    default_to(&mut h, m);
    assert_eq!(listen(&mut h, 20, &[]), (vec![m.id.clone()], vec![CABLE]));
}

/// The music starts at the very moment the DLL cannot be read: the effect has said that it runs,
/// though the engine has yet to read it.
#[test]
fn music_that_starts_as_the_dll_cannot_be_read_does_not_end_the_mode() {
    let s = &speakers();
    let mut h = machine(&[s], cable().to_vec(), &[s], &[s]);
    h.start();
    listen(&mut h, 3, &[s]);
    h.fake().playing.clear();
    for _ in 0..20 {
        h.tick(Duration::from_secs(1));
    }
    assert!(!h.engine.apo_heartbeat_fresh);
    h.now += Duration::from_millis(900);
    let ticks = Duration::from_millis(900).as_nanos() / 100;
    let fake = h.fake();
    fake.filetime += u64::try_from(ticks).expect("a moment");
    fake.playing.insert(s.id.clone(), vec![42]);
    let beat = heartbeat(ApoAckState::Processing, 1, fake.filetime);
    fake.apo_heartbeats.insert(s.id.clone(), beat);
    dll_gone(&mut h, true);
    h.forget();
    h.event(Event::Devices);
    assert_eq!(mode_and_reason(&h).0, APO);
    dll_gone(&mut h, false);
    assert_eq!(listen(&mut h, 20, &[s]).1, [APO]);
}

/// The DLL is gone for good, and the headphones, set up long ago, are plugged in: that is no first
/// moment's fault, and the mode is not tried on them.
#[test]
fn an_output_plugged_in_after_the_dll_went_for_good_does_not_start_the_mode() {
    let (s, x) = (&speakers(), &headphones());
    for restarted in [false, true] {
        let mut h = machine(&[s], cable().to_vec(), &[s], &[s, x]);
        if restarted {
            h.fake().apo_probe = super::apo_mode::usable_probe(&[]);
        }
        dll_gone(&mut h, true);
        h.start();
        listen(&mut h, 40, &[]);
        assert_eq!(mode_and_reason(&h).0, CABLE);
        h.forget();
        // Windows gives it the default at once.
        for role in Role::PLAYBACK {
            h.fake().defaults.output.set(role, Some(x.id.clone()));
        }
        plug_in(&mut h, x, true);
        assert_eq!(listen(&mut h, 60, &[]).1, [CABLE], "{restarted}");
        let tried =
            |told: &AudioToUi| matches!(told, AudioToUi::AudioMode(mode) if mode.effective == APO);
        assert!(!h.messages().iter().any(tried), "{restarted}");
    }
}

fn removed(h: &mut Harness) -> Vec<String> {
    h.fake().apo_removed_clsid.clone()
}
