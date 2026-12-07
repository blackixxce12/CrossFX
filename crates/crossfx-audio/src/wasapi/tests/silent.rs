//! The silent real device and the devices' effects against the fake system: its volumes and its
//! answers are values in memory, and nothing here reads or writes a volume of the machine.

use crossfx_core::enhancers::OutputFacts;
use crossfx_core::silent_output::{Silence, Why};

use super::*;

const BEAT: Duration = Duration::from_millis(200);

/// [`harness`] with the levels Windows shows: the speakers muted and at 0 %, as the original
/// FxSound may leave them, the headphones and the FxSound device up.
fn after_the_original(endpoints: Vec<Endpoint>) -> Harness {
    let mut h = harness_with(
        endpoints,
        all_roles(&speakers().id),
        all_roles(&microphone().id),
        &StartOptions::default(),
    );
    show(&mut h, &speakers().id, true, 0);
    show(&mut h, &headphones().id, false, 40);
    show(&mut h, &fxsound().id, false, 100);
    h
}

fn show(h: &mut Harness, id: &str, muted: bool, percent: u8) {
    let shown = Arc::clone(&h.fake().shown);
    let mut shown = shown.lock().expect("the levels");
    shown.insert(id.to_owned(), Levels { muted, percent });
}

/// `seconds` of the engine's beats while the lane writes samples as loud as `peak`.
fn play(h: &mut Harness, seconds: u32, peak: f32) {
    for _ in 0..seconds * 5 {
        if let Some(stream) = h.engine.lanes.output.stream.as_ref() {
            stream.shared().heard(&[0.0, -peak]);
        }
        h.tick(BEAT);
    }
}

/// What the GUI was told of the real device since the last call, in order.
fn told(h: &Harness) -> Vec<Option<RealOutput>> {
    h.messages()
        .into_iter()
        .filter_map(|message| match message {
            AudioToUi::RealOutput(output) => Some(output),
            _ => None,
        })
        .collect()
}

fn last_silence(h: &Harness) -> Option<Silence> {
    told(h).pop().flatten().and_then(|output| output.silence)
}

fn watched(h: &mut Harness) -> Vec<String> {
    h.fake().real_watched.lock().expect("the watches").clone()
}

#[test]
fn the_owner_s_case_is_told_and_no_volume_is_written() {
    let mut h = after_the_original(vec![speakers(), fxsound(), microphone()]);
    h.start();
    let first = told(&h).pop().flatten().expect("the real device");
    assert_eq!(first.device, speakers().id);
    assert_eq!(first.label, speakers().label());
    assert_eq!(first.silence, None);
    assert_eq!(first.levels.map(|levels| levels.percent), Some(0));
    assert_eq!(watched(&mut h), [speakers().id]);
    play(&mut h, 10, 0.3);
    let silence = |why| Some(Silence { why, found: true });
    assert_eq!(last_silence(&h), silence(Why::Muted));
    // Unmuted in Windows, and still at 0 %.
    show(&mut h, &speakers().id, false, 0);
    h.event(Event::RealVolume);
    assert_eq!(last_silence(&h), silence(Why::Zero));
    // The slider up: heard, and nothing more to tell.
    show(&mut h, &speakers().id, false, 30);
    h.event(Event::RealVolume);
    let heard = told(&h).pop().flatten().expect("the real device");
    assert!(heard.audible && heard.silence.is_none());
    assert!(h.fake().scalar_writes.is_empty());
    play(&mut h, 20, 0.3);
    assert!(told(&h).is_empty(), "only changes are told");
}

#[test]
fn nothing_played_or_the_fxsound_device_muted_is_no_silence() {
    let mut h = after_the_original(vec![speakers(), fxsound(), microphone()]);
    h.start();
    play(&mut h, 30, 0.0005);
    assert_eq!(last_silence(&h), None);
    show(&mut h, &fxsound().id, true, 100);
    h.event(Event::Volume(OUT));
    play(&mut h, 30, 0.3);
    assert_eq!(last_silence(&h), None);
    show(&mut h, &fxsound().id, false, 100);
    h.event(Event::Volume(OUT));
    play(&mut h, 5, 0.3);
    assert!(last_silence(&h).is_some());
}

#[test]
fn a_device_without_a_volume_control_is_unknown() {
    let mut h = harness();
    show(&mut h, &fxsound().id, false, 100);
    h.start();
    play(&mut h, 30, 0.3);
    let told = told(&h);
    assert_eq!(told.len(), 1, "{told:?}");
    let output = told[0].as_ref().expect("the real device");
    assert_eq!(
        (output.levels, output.silence, output.audible),
        (None, None, false)
    );
}

#[test]
fn the_watch_goes_with_the_lane_and_to_the_device_it_moves_to() {
    let mut h = after_the_original(vec![speakers(), headphones(), fxsound(), microphone()]);
    h.start();
    play(&mut h, 10, 0.3);
    assert!(last_silence(&h).is_some());
    h.send(UiToAudio::SelectDevice {
        node_name: headphones().id,
        direction: OUT,
    });
    let moved = told(&h).pop().flatten().expect("the headphones");
    assert_eq!((moved.device, moved.silence), (headphones().id, None));
    assert_eq!(watched(&mut h), [headphones().id], "one at a time");
    // Muted while the lane plays there: somebody's own act.
    play(&mut h, 8, 0.3);
    show(&mut h, &headphones().id, true, 40);
    h.event(Event::RealVolume);
    play(&mut h, 4, 0.3);
    assert_eq!(
        last_silence(&h),
        Some(Silence {
            why: Why::Muted,
            found: false
        })
    );
    // The stream starts anew on them: still somebody's, and no find of the lane's.
    for want in [false, true] {
        h.send(UiToAudio::SetAsDefault {
            direction: OUT,
            want,
        });
    }
    assert_eq!(watched(&mut h), [headphones().id]);
    play(&mut h, 10, 0.3);
    assert_eq!(
        last_silence(&h),
        Some(Silence {
            why: Why::Muted,
            found: false
        })
    );
    // The headphones pulled: the lane is back on the silent speakers, judged afresh.
    h.fake().endpoints = vec![speakers(), fxsound(), microphone()];
    h.event(Event::Devices);
    let back = told(&h).pop().flatten().expect("the speakers");
    assert_eq!((back.device, back.silence), (speakers().id, None));
    // The power off: no stream, nothing watched.
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: false,
    });
    assert_eq!(told(&h).pop(), Some(None));
    assert!(watched(&mut h).is_empty());
}

#[test]
fn the_cable_mode_is_watched_too() {
    let [input, output] = cable();
    let mut h = after_the_original(vec![speakers(), input.clone(), output, microphone()]);
    show(&mut h, &input.id, false, 100);
    h.start();
    assert_eq!(
        h.did().first(),
        Some(&Did::Started(OUT, input.id, speakers().id))
    );
    play(&mut h, 10, 0.3);
    assert!(last_silence(&h).is_some());
}

// ---- the devices' effects -----------------------------------------------------------------------

fn reads(h: &mut Harness) -> usize {
    h.fake().effects_wanted.len()
}

fn effects_told(h: &Harness) -> Option<crossfx_core::enhancers::DeviceEffects> {
    h.messages()
        .into_iter()
        .filter_map(|message| match message {
            AudioToUi::DeviceEffects(effects) => Some(effects),
            _ => None,
        })
        .next_back()
}

fn facts(label: &str) -> EffectFacts {
    EffectFacts {
        outputs: vec![OutputFacts {
            label: label.to_owned(),
            ..OutputFacts::default()
        }],
        ..EffectFacts::default()
    }
}

#[test]
fn the_effects_are_read_once_after_a_start_and_once_after_a_burst_of_changes() {
    let mut h = harness();
    h.start();
    h.tick(Duration::from_millis(1800));
    assert_eq!(reads(&mut h), 0);
    h.tick(BEAT);
    assert_eq!(reads(&mut h), 1);
    let every = enhancers::Wanted::all(&h.engine.endpoints);
    assert_eq!(h.fake().effects_wanted[0], every);
    h.fake().effects_answer = Waited::Done(facts("read"));
    h.tick(BEAT);
    let told = effects_told(&h).expect("the effects");
    assert_eq!(told.facts, Some(facts("read")));
    assert!(told.lanes.output_runs && !told.lanes.input_runs);
    assert_eq!(told.lanes.real, Some(speakers().id));
    assert_eq!(told.lanes.virtual_output, Some(fxsound().id));
    assert!(told.lanes.virtual_channels.is_some());
    for _ in 0..50 {
        h.tick(BEAT);
    }
    assert_eq!(reads(&mut h), 1, "no polling");
    assert_eq!(effects_told(&h), None, "only changes are told");
    for endpoints in [
        vec![speakers(), headphones(), fxsound(), microphone()],
        vec![speakers(), fxsound(), microphone()],
        vec![speakers(), headphones(), fxsound(), microphone()],
    ] {
        h.fake().endpoints = endpoints;
        h.event(Event::Devices);
        h.tick(Duration::from_secs(1));
    }
    assert_eq!(reads(&mut h), 1);
    h.tick(Duration::from_secs(1));
    h.tick(Duration::from_secs(3));
    assert_eq!(reads(&mut h), 2);
    // The power off: the devices are still named, and the lane does not run.
    h.send(UiToAudio::SetAsDefault {
        direction: OUT,
        want: false,
    });
    let lanes = effects_told(&h).expect("the lanes").lanes;
    assert!(!lanes.output_runs, "{lanes:?}");
    assert_eq!(lanes.real, Some(headphones().id), "plugged in last");
}

#[test]
fn the_dialog_s_reads_are_five_seconds_apart_and_never_two_at_once() {
    let mut h = harness();
    h.start();
    h.tick(Duration::from_secs(2));
    h.fake().effects_answer = Waited::Done(facts("first"));
    h.tick(BEAT);
    assert_eq!(effects_told(&h).map(|told| told.answers), Some(0));
    for request in 1..=3 {
        h.send(UiToAudio::ReadDeviceEffects(request));
        h.tick(Duration::from_secs(1));
    }
    assert_eq!(reads(&mut h), 1, "asked for too soon");
    h.tick(Duration::from_secs(2));
    assert_eq!(reads(&mut h), 2, "and made once it may be");
    // The same facts, told again for whoever asked; a request made since is not answered by them.
    h.send(UiToAudio::ReadDeviceEffects(4));
    h.fake().effects_answer = Waited::Done(facts("first"));
    h.tick(BEAT);
    assert_eq!(effects_told(&h).map(|told| told.answers), Some(3));
    h.tick(Duration::from_secs(5));
    assert_eq!(reads(&mut h), 3);
    // It does not come back: the facts of before are dropped, and no other starts.
    h.fake().effects_answer = Waited::Overdue;
    h.tick(Duration::from_secs(5));
    assert_eq!(effects_told(&h).map(|told| told.facts), Some(None));
    h.send(UiToAudio::ReadDeviceEffects(5));
    h.tick(Duration::from_secs(9));
    assert_eq!(reads(&mut h), 3);
    // Back at last: taken, and the one asked for since is made.
    h.fake().effects_answer = Waited::Done(facts("late"));
    h.tick(BEAT);
    assert_eq!(
        effects_told(&h).and_then(|told| told.facts),
        Some(facts("late"))
    );
    assert_eq!(reads(&mut h), 4);
    // A read that ended without an answer says nothing and holds nothing up.
    h.fake().effects_answer = Waited::Lost;
    h.tick(BEAT);
    h.send(UiToAudio::ReadDeviceEffects(6));
    h.tick(Duration::from_secs(6));
    assert_eq!(reads(&mut h), 5);
}
